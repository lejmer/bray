//! Whether a cursor gets closer to its end.

use bray_bound_tree::{BoundOperator, StorageProjection};
use bray_ir::{
    MirBlock, MirBlockId, MirOperand, MirOperationId, MirOperationKind, MirPlace, MirPlaceEffect, MirProjection,
    MirProjectionKind, MirStorageKind, MirTerminatorKind,
};
use bray_symbols::{BorrowKind, CallImplementation, SizeChange, TypeData, TypeId};

use super::find::{BodyPremises, KnownFacts};
use super::promises::compare;
use super::sizes::PassedInputs;
use crate::ExecutionCondition;
use crate::body::accesses::source;
use crate::body::apart::{Overlap, overlap_by_shape};
use crate::body::dataflow::BodyLocation;
use crate::body::parts::component;
use crate::body::promises::stepped_cursor;
use crate::body::recursion::{CallSizes, InputSize, RemainingFunction};
use crate::body::terms::{absent, changes};
use crate::execution_guarantees::{ExecutionCallResult, Facts};

/// A cursor that ends. In the blocks that it was looked for in, only its own `next` changes it.
pub(super) struct HeldCursor<'body> {
    place: &'body MirPlace,
    /// The calls of its `next`, each with the operation that lends the cursor to the call.
    steps: Vec<(MirOperationId, MirOperationId)>,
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
        let Some(&RemainingFunction { callable, implementation, result: ty }) = remaining else {
            return SizeChange::Unknown;
        };

        let remaining = |cursor: &ExecutionCondition| {
            ExecutionCondition::call(
                callable,
                Some(CallImplementation::Selected(implementation)),
                [implementation],
                vec![cursor.clone()],
                Some(ExecutionCallResult::new(self.constants, ty)),
            )
        };

        let (start, next) = (remaining(start), remaining(next));

        if start.is_unknown() || next.is_unknown() {
            return SizeChange::Unknown;
        }

        if !self.prove(&mut facts, &self.is_present_value(start.clone(), ty)) {
            return SizeChange::Unknown;
        }

        self.add(&mut facts, &(self.is_absent_value(next.clone(), ty), false));

        let [start, next] = [start, next].map(|remaining| remaining.project(StorageProjection::NullableValue));

        self.ordered(&mut facts, |operator| {
            vec![vec![compare(operator, next.clone(), start.clone())]]
        })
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
