//! Whether a cursor gets closer to its end.

use bray_bound_tree::{BoundOperator, StorageProjection};
use bray_declarations::SyntaxAnchor;
use bray_ir::{
    MirBlock, MirBlockId, MirOperand, MirOperationId, MirOperationKind, MirPlace, MirPlaceEffect, MirProjection,
    MirProjectionKind, MirStorageKind, MirTerminatorKind,
};
use bray_symbols::{BorrowKind, SizeChange, TypeData, TypeId};
use num_bigint::BigInt;

use super::find::{BodyPremises, KnownFacts};
use super::promises::{compare, integer};
use super::sizes::PassedInputs;
use crate::ExecutionCondition;
use crate::body::accesses::source;
use crate::body::apart::{Overlap, overlap_by_shape};
use crate::body::dataflow::BodyLocation;
use crate::body::parts::component;
use crate::body::promises::stepped_cursor;
use crate::body::recursion::{CallSizes, InputSize, RemainingFunction};
use crate::body::terms::{absent, changes};
use crate::execution_guarantees::Facts;

/// A cursor that ends. In the blocks that it was looked for in, only its own `next` changes it.
pub(super) struct HeldCursor<'body> {
    place: &'body MirPlace,
    /// The calls of its `next`, each with the operation that lends the cursor to the call.
    steps: Vec<(MirOperationId, MirOperationId)>,
}

/// What `remaining` returns for a cursor.
pub(in crate::body) struct RemainingCount {
    /// The condition that it is a number.
    pub(in crate::body) is_known: ExecutionCondition,
    /// The number.
    pub(in crate::body) count: ExecutionCondition,
}

impl BodyPremises<'_> {
    /// Returns how what is left of a cursor compares to what was left when the body started, at each return of an
    /// element. Each return counts as a call from the body to itself.
    pub(in crate::body) fn element_sizes(
        &self,
        known: &KnownFacts,
        sizes: &[InputSize],
        remaining: Option<&RemainingFunction>,
    ) -> Vec<CallSizes> {
        let inputs = self.inputs.iter().map(|input| input.entry.clone()).collect::<Vec<_>>();

        // Only the cursors inside of the receiver are still there in the next call.
        let held = self
            .held_cursors(self.facts.order())
            .into_iter()
            .filter(|cursor| self.is_in_receiver(cursor.place))
            .collect::<Vec<_>>();

        let mut found = Vec::new();

        for (location, value, ty) in self.returned_values() {
            let mut facts = self.at(known, location);
            let value = self.terms.observed_at(location, value);

            if !value.contains_unknown() {
                self.add(&mut facts, &(self.is_absent_value(value, ty), false));
            }

            // The body returns `none` here, or never gets here.
            if facts.contradict(&self.groups) {
                continue;
            }

            let returned = self.terms.at(location, |terms| {
                self.inputs.iter().map(|input| input.completed(terms)).collect::<Vec<_>>()
            });

            let results = self.results_at(known, location);

            let passed = PassedInputs {
                start: &inputs,
                next: &returned,
                inside: false,
                results: &results,
            };

            let mut compared = CallSizes::unknown(0, 0, source(self.unit, location));

            compared.changes = self.changes(&mut facts, sizes, sizes, passed);

            for cursor in &held {
                compared.add_own_size(self.elements_left(&mut facts, cursor));
            }

            compared.add_own_size(self.remaining_change(facts, remaining, &inputs[0], &returned[0]));
            found.push(compared);
        }

        found
    }

    /// Returns each value that the body returns, with its type and where the body returns it. A place that several blocks
    /// store to counts at the end of each of them, where more is known about it.
    fn returned_values(&self) -> Vec<(BodyLocation, &MirOperand, TypeId)> {
        let mut found = Vec::new();

        for (id, block) in self.unit.blocks_with_ids() {
            let MirTerminatorKind::Return { value: Some(value) } = block.terminator().kind() else {
                continue;
            };

            if self.facts.position(id).is_none() {
                continue;
            }

            let ty = self.unit.operand_type(value).expect("a returned value belongs to its body");

            let ways = match value {
                MirOperand::Copy(place) | MirOperand::Move(place) if !self.stores_to(block, place) => {
                    self.facts.predecessors(id)
                }
                _ => &[],
            };

            if ways.is_empty() {
                found.push((BodyLocation::Terminator(id), value, ty));
            } else {
                found.extend(ways.iter().map(|way| (BodyLocation::Terminator(*way), value, ty)));
            }
        }

        found
    }

    /// Whether an operation of a block may change the storage of a place.
    fn stores_to(&self, block: &MirBlock, place: &MirPlace) -> bool {
        let mut is_changed = false;

        for id in block.operations() {
            self.operation(*id)
                .kind()
                .for_each_place_effect(&mut |storage, _: &[MirProjection], effect| {
                    is_changed |= storage == place.storage() && changes(effect);
                });
        }

        is_changed
    }

    /// Returns the cursors that some blocks take elements from, that end, and that nothing in the blocks but their own
    /// `next` changes.
    pub(super) fn held_cursors(&self, blocks: &[MirBlockId]) -> Vec<HeldCursor<'_>> {
        let mut held = Vec::<HeldCursor<'_>>::new();

        for step in self.operations_of(blocks).filter(|id| self.finite_steps.contains(id)) {
            let MirOperationKind::Call(call) = self.operation(step).kind() else {
                panic!("a cursor gives an element through a call of its `next`");
            };

            let Some((lent, place)) = stepped_cursor(self.unit, call) else {
                continue;
            };

            if !self.is_one_place(place) {
                continue;
            }

            match held.iter_mut().find(|cursor| cursor.place == place) {
                Some(cursor) => cursor.steps.push((lent, step)),
                None => held.push(HeldCursor { place, steps: vec![(lent, step)] }),
            }
        }

        held.retain(|cursor| !self.is_changed_otherwise(cursor, blocks));

        held
    }

    fn operations_of(&self, blocks: &[MirBlockId]) -> impl Iterator<Item = MirOperationId> {
        blocks
            .iter()
            .flat_map(|block| self.unit.block(*block).expect("a body has its blocks").operations())
            .copied()
    }

    /// Whether a place stays the same one until its storage changes. An element at a run-time index can be another one
    /// each time, and so can what a reference inside of a value leads to. The storage itself can hold a mutable
    /// reference, because nothing else leads to the same place while it's in use.
    fn is_one_place(&self, place: &MirPlace) -> bool {
        let parts = match place.projections() {
            [first, parts @ ..] if *first.kind() == MirProjectionKind::Dereference => {
                let holder = self.constants.type_data(first.source_type());

                if !matches!(holder, TypeData::Borrow { kind: BorrowKind::Mutable, .. }) {
                    return false;
                }

                parts
            }
            parts => parts,
        };

        parts.iter().all(|part| component(part.kind()).is_some())
    }

    fn is_in_receiver(&self, place: &MirPlace) -> bool {
        let storage = self.unit.storage(place.storage()).expect("a place has a storage of its body");

        matches!(
            storage.kind(),
            MirStorageKind::Parameter(0) | MirStorageKind::BorrowedParameter(0)
        ) && place
            .projections()
            .first()
            .is_some_and(|first| *first.kind() == MirProjectionKind::Dereference)
    }

    /// Whether something in some blocks other than the calls of its `next` may change a cursor.
    fn is_changed_otherwise(&self, cursor: &HeldCursor<'_>, blocks: &[MirBlockId]) -> bool {
        let mut is_changed = false;

        let mut visit = |storage, projections: &[MirProjection], effect| {
            is_changed |= storage == cursor.place.storage()
                && (changes(effect) || matches!(effect, MirPlaceEffect::Borrow(BorrowKind::Mutable)))
                && overlap_by_shape(cursor.place.projections(), projections) != Overlap::Apart;
        };

        for id in self.operations_of(blocks) {
            if !cursor.steps.iter().any(|(lent, _)| *lent == id) {
                self.operation(id).kind().for_each_place_effect(&mut visit);
            }
        }

        for block in blocks {
            let terminator = self.unit.block(*block).expect("a body has its blocks").terminator().kind();

            terminator.for_each_place_effect(&mut visit);
            terminator.for_each_successor_edge(|successor| successor.for_each_place_effect(&mut visit));
        }

        is_changed
    }

    /// Returns how the number of elements that an inner cursor still gives compares to the one when the body started.
    /// Taking an element makes it smaller, and nothing makes it larger.
    fn elements_left(&self, facts: &mut Facts, cursor: &HeldCursor<'_>) -> SizeChange {
        if self.elements_taken(cursor).iter().any(|taken| self.prove(facts, taken)) {
            SizeChange::Smaller
        } else {
            SizeChange::NotLarger
        }
    }

    /// Returns, for each call of a cursor's `next`, the condition that the call returned an element.
    pub(super) fn elements_taken(&self, cursor: &HeldCursor<'_>) -> Vec<ExecutionCondition> {
        cursor
            .steps
            .iter()
            .map(|(_, step)| {
                let result = self.operation(*step).result().expect("`next` has a result");
                let ty = self.unit.value(result).expect("a result belongs to its body").ty();

                self.is_present_value(self.terms.value(result), ty)
            })
            .collect()
    }

    /// Returns how the result of `remaining` compares to the one when the body started. It has to be a value there. Every
    /// return of an element needs that, so it also counts as one here.
    fn remaining_change(
        &self,
        mut facts: Facts,
        remaining: Option<&RemainingFunction>,
        start: &ExecutionCondition,
        next: &ExecutionCondition,
    ) -> SizeChange {
        let Some([start, next]) = remaining.and_then(|remaining| self.remaining_of(remaining, [start, next])) else {
            return SizeChange::Unknown;
        };

        if !self.prove(&mut facts, &start.is_known) {
            return SizeChange::Unknown;
        }

        self.add(&mut facts, &(next.is_known, true));

        self.ordered(&mut facts, |operator| {
            vec![vec![compare(
                operator,
                next.count.clone(),
                start.count.clone(),
            )]]
        })
    }

    /// Returns where the body can return without following what `remaining` returned when it started. At zero it returns
    /// `none`. Above zero it returns an element, and then `remaining` is one lower.
    pub(in crate::body) fn inexact_remaining(
        &self,
        known: &KnownFacts,
        remaining: &RemainingFunction,
    ) -> Option<SyntaxAnchor> {
        let receiver = self.inputs.first().expect("`next` has a receiver");
        let count_type = remaining.count_type(self.constants);

        for (location, value, ty) in self.returned_values() {
            let after = self.terms.at(location, |terms| receiver.completed(terms));

            let Some([start, next]) = self.remaining_of(remaining, [&receiver.entry, &after]) else {
                return source(self.unit, location);
            };

            // The number of elements is never negative.
            let above_zero = compare(BoundOperator::Greater, start.count.clone(), integer(count_type, BigInt::ZERO));

            let lowered = ExecutionCondition::operation(
                BoundOperator::Subtract,
                vec![start.count, integer(count_type, BigInt::from(1))],
            );

            let one_lower = compare(BoundOperator::Equal, lowered, next.count);
            let is_absent = self.is_absent_value(self.terms.observed_at(location, value), ty);

            let follows = |absent: bool, goals: &[(&ExecutionCondition, bool)]| {
                let mut facts = self.at(known, location);

                self.add(&mut facts, &(start.is_known.clone(), true));
                self.add(&mut facts, &(is_absent.clone(), absent));

                facts.contradict(&self.groups)
                    || goals.iter().all(|(goal, holds)| self.decide(&mut facts, goal) == Some(*holds))
            };

            let gives_none = follows(true, &[(&above_zero, false)]);

            if !gives_none
                || !follows(
                    false,
                    &[
                        (&above_zero, true),
                        (&next.is_known, true),
                        (&one_lower, true),
                    ],
                )
            {
                return source(self.unit, location);
            }
        }

        None
    }

    /// Returns what `remaining` returns for some values of a cursor, or `None` when one of the values isn't known.
    pub(in crate::body) fn remaining_of<const N: usize>(
        &self,
        remaining: &RemainingFunction,
        cursors: [&ExecutionCondition; N],
    ) -> Option<[RemainingCount; N]> {
        let counts = cursors.map(|cursor| {
            let returned = remaining.call(self.constants, cursor.clone());

            if matches!(self.constants.type_data(remaining.result), TypeData::Nullable(_)) {
                RemainingCount {
                    is_known: self.is_present_value(returned.clone(), remaining.result),
                    count: returned.project(StorageProjection::NullableValue),
                }
            } else {
                RemainingCount {
                    is_known: ExecutionCondition::boolean(true),
                    count: returned,
                }
            }
        });

        counts.iter().all(|count| !count.count.is_unknown()).then_some(counts)
    }

    /// Returns the condition that a nullable value is `none`.
    fn is_absent_value(&self, value: ExecutionCondition, ty: TypeId) -> ExecutionCondition {
        compare(BoundOperator::Equal, value, absent(self.constants, ty))
    }

    /// Returns the condition that a nullable value isn't `none`.
    fn is_present_value(&self, value: ExecutionCondition, ty: TypeId) -> ExecutionCondition {
        ExecutionCondition::operation(BoundOperator::LogicalNot, vec![self.is_absent_value(value, ty)])
    }
}
