use std::cell::OnceCell;
use std::sync::Arc;

use bray_bound_tree::BoundOperator;
use bray_diagnostics::DiagnosticExecutionProofFailure as Cause;
use bray_ir::{
    MirBinaryOperator, MirBlockId, MirCallTarget, MirOperand, MirOperationKind, MirPlace, MirPredicateReference,
    MirProjection, MirProjectionKind, MirStorageId, MirTerminatorKind, MirValueOrigin,
};
use bray_symbols::{ConstantTermId, ConstantValueData, ConstantValueKind, SemanticValueStoreError, TypeId};
use num_bigint::BigInt;

use super::cycles::CycleSearch;
use super::find::{BodyPremises, Fact, KnownFacts};
use super::isolation::Isolations;
use super::memory::MemoryOrigins;
use super::operations::StartedCall;
use super::paths::not;
use super::point_facts::PointFacts;
use crate::execution_guarantees::{
    ExecutionDescriptorKind, Facts, Range, array_length, decode_condition, is_arithmetic,
};
use crate::flow::accesses::{for_each_planned_place, locations, source};
use crate::flow::dataflow::BodyLocation;
use crate::flow::promises::{
    Breach, BrokenPromise, ChangedPlace, EndingGuard, Excuse, MissingElement, PlaceStart, PromisedEffect, selects,
    selects_element,
};
use crate::flow::terms::{TermsAt, calculates_exactly};
use crate::{ExecutionCondition, ExecutionConditionKind};

/// What only some breaches need, found once for all of them.
#[derive(Default)]
struct Origins<'find, 'body> {
    memory: OnceCell<MemoryOrigins<'find, 'body>>,
    places: OnceCell<Isolations<'find, 'body>>,
}

/// Conditions that show a promise together. Each group is enough on its own.
type Alternatives = Vec<Vec<ExecutionCondition>>;

/// A breach that still needs a proof, for one of the promises it breaks.
struct Open<'breach> {
    promise: usize,
    breach: &'breach Breach,
    /// What the report points at.
    location: BodyLocation,
    entry: Vec<ExecutionCondition>,
    alternatives: Alternatives,
    element: Option<MissingElement>,
}

impl<'body> BodyPremises<'body> {
    /// Returns the promises that nothing known about the body keeps, with what breaks them.
    pub(in crate::flow) fn broken_promises(
        &self,
        known: &KnownFacts,
        breaches: &[Breach],
    ) -> Result<Vec<BrokenPromise>, SemanticValueStoreError> {
        let inputs = self.inputs.iter().map(|input| input.entry.clone()).collect::<Vec<_>>();
        let mut open = Vec::new();
        let origins = Origins::default();

        for breach in breaches {
            let alternatives = self.alternatives(breach)?;

            for (position, promise) in self.clauses.promises.iter().enumerate() {
                if promise.effect != breach.effect {
                    continue;
                }

                let entry = self.decoded(&promise.entry, &inputs)?;

                let mut unproven = Open {
                    promise: position,
                    breach,
                    location: breach.location,
                    entry,
                    alternatives: alternatives.clone(),
                    element: None,
                };

                if !self.keeps(known, &origins, &mut unproven) {
                    open.push(unproven);
                }
            }
        }

        if !open.is_empty() {
            let goals = open.iter().flat_map(|open| self.goals(open)).collect::<Vec<_>>();

            // A merge on the way may keep what the promises need.
            if !goals.is_empty() {
                let known = self.find_with_merges(self.facts.order(), known.clone(), &goals, true, None)?;

                open.retain_mut(|open| !self.keeps(&known, &origins, open));
            }
        }

        Ok(open
            .into_iter()
            .map(|open| BrokenPromise {
                promise: open.promise,
                source: source(self.unit, open.location),
                cause: open.element.map_or(open.breach.cause, |_| Cause::MissingElement),
                requirement: self.asserted_requirement(open.location),
                element: open.element,
            })
            .collect())
    }

    /// Returns the asserted requirement of a call whose check panics in a block, when the block is where the check of
    /// one fails.
    fn asserted_requirement(&self, location: BodyLocation) -> Option<ConstantTermId> {
        self.failed_checks(location).find_map(|(check, _)| {
            let MirOperationKind::Call(call) = check else {
                return None;
            };

            // Only the check of a call's requirement evaluates a clause or an erased condition there.
            match call.target() {
                MirCallTarget::Predicate(
                    MirPredicateReference::Clause { .. } | MirPredicateReference::Condition { .. },
                ) => self.terms.condition_of(call.target()).map(|predicate| predicate.condition),
                _ => None,
            }
        })
    }

    /// Returns the operations whose result decides whether control gets to a panic, each with the block where control goes
    /// otherwise.
    fn failed_checks(&self, location: BodyLocation) -> impl Iterator<Item = (&'body MirOperationKind, MirBlockId)> {
        let unit = self.unit;

        let panicking = match location {
            BodyLocation::Terminator(block) => Some(block),
            BodyLocation::Operation(_) => None,
        }
        .filter(|block| {
            unit.block(*block)
                .is_some_and(|data| matches!(data.terminator().kind(), MirTerminatorKind::Panic { .. }))
        });

        panicking
            .into_iter()
            .flat_map(|block| self.facts.predecessors(block))
            .filter_map(move |predecessor| {
                let MirTerminatorKind::Branch { condition: MirOperand::Value(value), then_edge, .. } =
                    unit.block(*predecessor)?.terminator().kind()
                else {
                    return None;
                };

                let MirValueOrigin::Operation(operation) = unit.value(*value)?.origin() else {
                    return None;
                };

                Some((unit.operation(operation)?.kind(), then_edge.target()))
            })
    }

    /// Returns the access whose check leads to a panic when the element that it selects doesn't exist.
    fn checked_element(&self, location: BodyLocation) -> Option<MissingElement> {
        self.failed_checks(location).find_map(|(check, passed)| {
            let MirOperationKind::Binary {
                operator: MirBinaryOperator::LessThan | MirBinaryOperator::LessThanOrEqual,
                left,
                ..
            } = check
            else {
                return None;
            };

            let is_checked = |projection: &MirProjection| match projection.kind() {
                MirProjectionKind::Index(index) => index == left,
                MirProjectionKind::Slice { start, end } => {
                    [start, end].into_iter().flatten().any(|limit| limit == left)
                }
                _ => false,
            };

            let mut element = None;

            // The access follows its checks.
            for block in self.facts.order().iter().filter(|block| self.facts.dominates(passed, **block)) {
                for location in locations(self.unit, *block) {
                    for_each_planned_place(self.unit, location, |place, _| {
                        let mut selected = place.projections().iter().filter(|projection| selects(projection));

                        if element.is_none()
                            && let Some(access) = place.access()
                            && selected.any(is_checked)
                        {
                            element = Some(MissingElement { access, selected_inside: selected.count() });
                        }
                    });
                }
            }

            element
        })
    }

    /// Returns what is known at a location when some conditions hold at the entry of the body, or `None` when control
    /// never gets there then.
    pub(in crate::flow) fn at_with_entry(
        &self,
        known: &KnownFacts,
        location: BodyLocation,
        entry: &[ExecutionCondition],
    ) -> Option<PointFacts<'_>> {
        let mut facts = self.at(known, location);

        for condition in entry {
            self.held(condition).for_each(|fact| self.add(&mut facts, &fact));
        }

        (!facts.contradict(&self.groups)).then_some(facts)
    }

    /// Whether the facts show that a breach doesn't happen while its promise holds.
    fn keeps<'find>(&'find self, known: &KnownFacts, origins: &Origins<'find, 'body>, open: &mut Open<'_>) -> bool {
        let Some(mut facts) = self.at_with_entry(known, open.breach.location, &open.entry) else {
            return true;
        };

        if let PromisedEffect::Writes(permitted) = &open.breach.effect {
            // The other places that the location changes lie in memory that raw pointers lead to.
            let memory = || origins.memory.get_or_init(|| MemoryOrigins::find(self));

            let stays_in_memory = |location| match location {
                BodyLocation::Operation(id) => memory().stays_within(permitted, id),
                BodyLocation::Terminator(_) => true,
            };

            let location = open.breach.location;

            match &open.breach.excuse {
                Excuse::InWriteSet => return stays_in_memory(location),
                Excuse::InWrittenParts(changed) => {
                    let places = origins.places.get_or_init(|| Isolations::new(self, None));

                    let stays = |place: &ChangedPlace| {
                        // The indices on the way to the place have the values from there.
                        self.at_with_entry(known, place.at, &open.entry).is_none_or(|mut facts| {
                            let stays = places.stays_in_written_parts(permitted, location, place, &mut |condition| {
                                self.prove(&mut facts, condition)
                            });

                            stays.unwrap_or_else(|| match &place.from {
                                PlaceStart::Memory(pointer) => memory().leads_within(permitted, place.at, pointer),
                                PlaceStart::Value(_) | PlaceStart::Storage(_) => false,
                            })
                        })
                    };

                    if changed.iter().all(|change| {
                        change.by_loans.as_ref().is_some_and(|places| places.iter().all(stays))
                            || change.by_terms.iter().all(stays)
                    }) && stays_in_memory(location)
                    {
                        return true;
                    }
                }
                _ => {}
            }
        }

        if let Excuse::Ends(cycle) = &open.breach.excuse {
            let mut search = CycleSearch::new(self, known, &open.entry);

            let Some(start) = search.endless(cycle) else {
                return true;
            };

            open.location = BodyLocation::Terminator(start);
            open.alternatives = vec![search.unproven];

            return false;
        }

        let is_kept = open
            .alternatives
            .iter()
            .any(|conditions| conditions.iter().all(|condition| self.prove(&mut facts, condition)));

        if !is_kept {
            open.element = match open.breach.excuse {
                Excuse::InRange => self.missing_element(open.breach.location, &mut facts),
                Excuse::Unreached | Excuse::InWrittenParts(_) => self.checked_element(open.breach.location),
                _ => None,
            };
        }

        is_kept
    }

    /// Returns the access of the source at a location that may select an element that doesn't exist.
    fn missing_element(&self, location: BodyLocation, facts: &mut Facts) -> Option<MissingElement> {
        self.terms.at(location, |terms| {
            let mut missing = None;

            for_each_planned_place(self.unit, location, |place, effect| {
                let projections = place.projections();

                if missing.is_some() || !selects_element(projections, effect) {
                    return;
                }

                missing = place.access().and_then(|access| {
                    let selected = (0..projections.len()).filter(|position| selects(&projections[*position]));

                    let failed = selected.clone().position(|position| {
                        let mut conditions = Vec::new();

                        self.add_selected_range(place.storage(), projections, position, terms, &mut conditions);

                        !conditions.iter().all(|condition| self.prove(facts, condition))
                    })?;

                    Some(MissingElement {
                        access,
                        selected_inside: selected.count() - failed - 1,
                    })
                });
            });

            missing
        })
    }

    /// Returns the conditions whose proof at a merge would help to keep a promise.
    fn goals(&self, open: &Open<'_>) -> Vec<ExecutionCondition> {
        let mut goals = open.alternatives.iter().flatten().cloned().collect::<Vec<_>>();

        // A place that control doesn't reach has no condition of its own. It isn't reached when the branch that leads to
        // it isn't taken.
        if matches!(open.breach.excuse, Excuse::Unreached | Excuse::InWrittenParts(_)) {
            goals.extend(self.nearest_branch(self.facts.block(open.breach.location)).into_iter().map(
                |(condition, holds)| {
                    if holds {
                        not(condition)
                    } else {
                        condition
                    }
                },
            ));
        }

        let guarded = |goal: ExecutionCondition| {
            if open.entry.is_empty() {
                return goal;
            }

            let mut cases = open.entry.iter().cloned().map(not).collect::<Vec<_>>();

            cases.push(goal);

            ExecutionCondition::operation(BoundOperator::LogicalOr, cases)
        };

        goals.into_iter().map(guarded).filter(|goal| !goal.contains_unknown()).collect()
    }

    /// Returns what the last branch on every path to a block says.
    fn nearest_branch(&self, mut block: MirBlockId) -> Vec<Fact> {
        while let Some(dominator) = self.facts.immediate_dominator(block) {
            if self.facts.predecessors(block) == [dominator] {
                let facts = self.edge_facts(dominator, block);

                if !facts.is_empty() {
                    return facts;
                }
            }

            block = dominator;
        }

        Vec::new()
    }

    /// Returns what would show that the location of a breach keeps the limit, other than that control never gets there.
    fn alternatives(&self, breach: &Breach) -> Result<Alternatives, SemanticValueStoreError> {
        match &breach.excuse {
            Excuse::Unreached | Excuse::InWriteSet | Excuse::InWrittenParts(_) | Excuse::Ends(_) => Ok(Vec::new()),
            Excuse::Promised(entries) => self
                .terms
                .at(breach.location, |terms| self.promised(breach.location, entries, terms)),
            Excuse::Ended(values) => {
                let mut conditions = Vec::new();

                for (place, guard) in values {
                    self.add_guard(breach.location, place, guard, &mut conditions)?;
                }

                Ok(vec![conditions])
            }
            Excuse::Fits => Ok(vec![
                self.terms
                    .at(breach.location, |terms| self.fitting_result(breach.location, terms)),
            ]),
            Excuse::InRange => Ok(vec![
                self.terms.at(breach.location, |terms| self.in_range(breach.location, terms)),
            ]),
        }
    }

    /// Adds the conditions under which the end of a value keeps the limit.
    fn add_guard(
        &self,
        location: BodyLocation,
        place: &MirPlace,
        guard: &EndingGuard,
        conditions: &mut Vec<ExecutionCondition>,
    ) -> Result<(), SemanticValueStoreError> {
        match guard {
            EndingGuard::Promised(entries) => {
                let value = self.terms.at(location, |terms| terms.place(place));

                let domains = entries
                    .iter()
                    .map(|entry| Ok(all_of(self.decoded(entry, std::slice::from_ref(&value))?)))
                    .collect::<Result<Vec<_>, SemanticValueStoreError>>()?;

                conditions.push(ExecutionCondition::operation(BoundOperator::LogicalOr, domains));
            }
            EndingGuard::Unmatched(patterns) => {
                conditions.extend(patterns.iter().map(|(path, pattern)| {
                    let part = path.iter().fold(place.clone(), |part, field| {
                        part.project(field.kind().clone(), field.result_type())
                    });

                    self.pattern_test(location, &MirOperand::Copy(part), *pattern)
                        .map_or_else(ExecutionCondition::unknown, not)
                }));
            }
        }

        Ok(())
    }

    /// Returns the entry conditions of the domains in which the callee of a call promises to keep the limit.
    pub(in crate::flow) fn promised(
        &self,
        location: BodyLocation,
        entries: &[Arc<[ConstantTermId]>],
        terms: &TermsAt<'_>,
    ) -> Result<Alternatives, SemanticValueStoreError> {
        let BodyLocation::Operation(id) = location else {
            panic!("only an operation calls something with a contract");
        };

        let arguments = StartedCall::new(id, self.operation(id), terms).before();

        entries.iter().map(|entry| self.decoded(entry, &arguments)).collect()
    }

    /// Returns the conditions that some terms state about the given inputs.
    pub(in crate::flow) fn decoded(
        &self,
        terms: &[ConstantTermId],
        inputs: &[ExecutionCondition],
    ) -> Result<Vec<ExecutionCondition>, SemanticValueStoreError> {
        terms
            .iter()
            .map(|term| decode_condition(self.constants, *term, inputs))
            .collect()
    }

    /// Returns the conditions under which the exact result of the operator at a location fits the type of its operands.
    fn fitting_result(&self, location: BodyLocation, terms: &TermsAt<'_>) -> Vec<ExecutionCondition> {
        let BodyLocation::Operation(id) = location else {
            panic!("only an operation applies an operator: {location:?}");
        };

        let operation = self.operation(id);

        let (MirOperationKind::Binary { left: operand, .. } | MirOperationKind::Unary { operand, .. }) =
            operation.kind()
        else {
            panic!("only an operator calculates a number: {operation:?}");
        };

        let mut conditions = Vec::new();

        let value = terms.calculation(operation).unwrap_or_else(ExecutionCondition::unknown);

        self.add_within_type(value, self.operand_type(operand), &mut conditions);

        conditions
    }

    /// Returns the conditions under which the operands of a location are in the range it is defined for.
    fn in_range(&self, location: BodyLocation, terms: &TermsAt<'_>) -> Vec<ExecutionCondition> {
        let mut conditions = Vec::new();

        let mut selected = |storage, projections: &[MirProjection], effect| {
            if selects_element(projections, effect) {
                for position in 0..projections.len() {
                    self.add_selected_range(storage, projections, position, terms, &mut conditions);
                }
            }
        };

        match location {
            BodyLocation::Operation(id) => {
                let kind = self.operation(id).kind();

                kind.for_each_place_effect(&mut selected);

                match kind {
                    MirOperationKind::Binary { operator, left, right } => {
                        self.add_defined_operands(*operator, left, right, terms, &mut conditions);
                    }
                    MirOperationKind::Unary { .. } => {}
                    MirOperationKind::Store { destination, .. } if self.only_keeps_numbers(destination.storage()) => {}
                    _ => kind.for_each_operand(|operand| self.add_fitting(operand, terms, &mut conditions)),
                }
            }
            BodyLocation::Terminator(block) => {
                let kind = self.block(block).terminator().kind();

                kind.for_each_place_effect(&mut selected);
                kind.for_each_input(|operand| self.add_fitting(operand, terms, &mut conditions));

                kind.for_each_successor_edge(|successor| {
                    for argument in successor.arguments() {
                        self.add_fitting(argument, terms, &mut conditions);
                    }
                });
            }
        }

        conditions
    }

    /// Whether a storage only keeps a value until the same unit reads it again, as an operand before a later call. A
    /// condition doesn't hand the value on there. A borrow of the storage would show the value to others.
    fn only_keeps_numbers(&self, storage: MirStorageId) -> bool {
        let data = self.unit.storage(storage).expect("a storage belongs to its body");

        data.kind().is_temporary()
            && !self.unit.operations().iter().any(
                |operation| matches!(operation.kind(), MirOperationKind::Borrow { place, .. } if place.storage() == storage),
            )
    }

    /// Adds that a number that a condition calculates exactly fits the type of the operand that holds it.
    fn add_fitting(&self, operand: &MirOperand, terms: &TermsAt<'_>, conditions: &mut Vec<ExecutionCondition>) {
        let value = terms.operand(operand);

        let ExecutionConditionKind::Operation(operator, _) = value.kind() else {
            return;
        };

        if is_arithmetic(*operator) {
            self.add_within_type(value, self.operand_type(operand), conditions);
        }
    }

    /// Adds that a number is within the range of an integer type.
    fn add_within_type(&self, value: ExecutionCondition, ty: TypeId, conditions: &mut Vec<ExecutionCondition>) {
        let Some(range) = self.groups.types().range_of(ty).cloned() else {
            return;
        };

        for (operator, limit) in [
            (BoundOperator::GreaterEqual, &range.minimum),
            (BoundOperator::LessEqual, &range.maximum),
        ] {
            if let Some(limit) = limit {
                conditions.push(compare(operator, value.clone(), integer(ty, limit.clone())));
            }
        }
    }

    /// Adds the conditions under which the element or the range exists that a place selects with one of its projections.
    fn add_selected_range(
        &self,
        storage: MirStorageId,
        projections: &[MirProjection],
        position: usize,
        terms: &TermsAt<'_>,
        conditions: &mut Vec<ExecutionCondition>,
    ) {
        let projection = &projections[position];

        let length = || {
            let whole = MirPlace::new(storage, projections[..position].iter().cloned(), projection.source_type());

            self.slice_extent(&whole, terms)
                .or_else(|| self.length(&terms.place(&whole), projection.source_type()))
                .unwrap_or_else(ExecutionCondition::unknown)
        };

        let at_most = |operator, value: &MirOperand, limit| compare(operator, terms.operand(value), limit);

        match projection.kind() {
            MirProjectionKind::Index(index) => {
                self.add_not_negative(index, terms, conditions);
                conditions.push(at_most(BoundOperator::Less, index, length()));
            }
            MirProjectionKind::ElementFromStart(index) | MirProjectionKind::ElementFromEnd(index) => {
                conditions.push(self.length.map_or_else(ExecutionCondition::unknown, |(_, returned)| {
                    compare(BoundOperator::Less, integer(returned.ty, BigInt::from(*index)), length())
                }));
            }
            MirProjectionKind::Slice { start, end } => {
                if let Some(start) = start.as_ref().or(end.as_ref()) {
                    self.add_not_negative(start, terms, conditions);
                }

                if let Some(start) = start {
                    let end = end.as_ref().map_or_else(length, |end| terms.operand(end));

                    conditions.push(at_most(BoundOperator::LessEqual, start, end));
                }

                if let Some(end) = end {
                    conditions.push(at_most(BoundOperator::LessEqual, end, length()));
                }
            }
            _ => {}
        }
    }

    /// Adds the conditions under which an operator on integers is defined. Other numbers have no such conditions.
    fn add_defined_operands(
        &self,
        operator: MirBinaryOperator,
        left: &MirOperand,
        right: &MirOperand,
        terms: &TermsAt<'_>,
        conditions: &mut Vec<ExecutionCondition>,
    ) {
        let is_not = |operand: &MirOperand, value| {
            compare(
                BoundOperator::NotEqual,
                terms.operand(operand),
                integer(self.operand_type(operand), value),
            )
        };

        // Exact numbers have no width, and every quotient of them fits.
        if calculates_exactly(self.unit) {
            if !self.groups.types().is_integer(&terms.operand(left)) {
                return;
            }

            match operator {
                MirBinaryOperator::Divide | MirBinaryOperator::Remainder => {
                    conditions.push(is_not(right, BigInt::ZERO));
                }
                MirBinaryOperator::ShiftLeft | MirBinaryOperator::ShiftRight | MirBinaryOperator::Exponentiate => {
                    self.add_not_negative(right, terms, conditions);
                }
                _ => {}
            }

            return;
        }

        let range = self.groups.types().range(&terms.operand(left)).cloned();

        let Some(Range { minimum: Some(minimum), maximum: Some(maximum) }) = range else {
            return;
        };

        match operator {
            MirBinaryOperator::Divide | MirBinaryOperator::Remainder => {
                conditions.push(is_not(right, BigInt::ZERO));

                // The quotient of the lowest signed integer and -1 doesn't fit.
                if minimum < BigInt::ZERO {
                    conditions.push(ExecutionCondition::operation(
                        BoundOperator::LogicalOr,
                        vec![is_not(left, minimum), is_not(right, BigInt::from(-1))],
                    ));
                }
            }
            MirBinaryOperator::ShiftLeft | MirBinaryOperator::ShiftRight => {
                let width = integer(self.operand_type(right), BigInt::from((maximum - minimum).bits()));

                self.add_not_negative(right, terms, conditions);
                conditions.push(compare(BoundOperator::Less, terms.operand(right), width));
            }
            MirBinaryOperator::Exponentiate => self.add_not_negative(right, terms, conditions),
            _ => {}
        }
    }

    /// Adds that an operand isn't negative, unless its type already says so.
    fn add_not_negative(&self, operand: &MirOperand, terms: &TermsAt<'_>, conditions: &mut Vec<ExecutionCondition>) {
        let value = terms.operand(operand);
        let types = self.groups.types();
        let minimum = types.range(&value).and_then(|range| range.minimum.as_ref());

        if minimum.is_none_or(|minimum| *minimum < BigInt::ZERO) {
            conditions.push(compare(
                BoundOperator::GreaterEqual,
                value,
                integer(self.operand_type(operand), BigInt::ZERO),
            ));
        }
    }

    fn operand_type(&self, operand: &MirOperand) -> TypeId {
        self.unit
            .operand_type(operand)
            .expect("an operand of a checked body has a type")
    }

    /// Returns the length of a place that is a range of a slice or an array, from the bounds of the range.
    pub(super) fn slice_extent(&self, place: &MirPlace, terms: &TermsAt<'_>) -> Option<ExecutionCondition> {
        let (range, whole) = place.projections().split_last()?;

        let MirProjectionKind::Slice { start, end } = range.kind() else {
            return None;
        };

        let end = match end {
            Some(end) => terms.operand(end),
            None => {
                let whole = MirPlace::new(place.storage(), whole.iter().cloned(), range.source_type());

                self.length(&terms.place(&whole), range.source_type())?
            }
        };

        let length = match start {
            Some(start) => ExecutionCondition::operation(BoundOperator::Subtract, vec![end, terms.operand(start)]),
            None => end,
        };

        (!length.contains_unknown()).then_some(length)
    }

    /// Returns how a condition names the length of a slice or an array that holds a value.
    pub(super) fn length(&self, value: &ExecutionCondition, ty: TypeId) -> Option<ExecutionCondition> {
        let (length, returned) = self.length?;

        array_length(self.constants, ty, returned.ty).or_else(|| {
            let sequence = value.descriptor(ExecutionDescriptorKind::Reference);

            Some(ExecutionCondition::call(length, None, vec![sequence], Some(returned)))
                .filter(|length| !length.is_unknown())
        })
    }
}

/// Returns the condition that all of some conditions hold.
pub(super) fn all_of(mut conditions: Vec<ExecutionCondition>) -> ExecutionCondition {
    match conditions.len() {
        1 => conditions.remove(0),
        _ => ExecutionCondition::operation(BoundOperator::LogicalAnd, conditions),
    }
}

pub(in crate::flow) fn compare(
    operator: BoundOperator,
    left: ExecutionCondition,
    right: ExecutionCondition,
) -> ExecutionCondition {
    ExecutionCondition::operation(operator, vec![left, right])
}

/// Returns an integer as a condition names it.
pub(in crate::flow) fn integer(ty: TypeId, value: BigInt) -> ExecutionCondition {
    let value = ConstantValueKind::Integer(crate::constant::from_big_integer(value));

    ExecutionCondition::new(ExecutionConditionKind::Literal(ConstantValueData::new(ty, value).into()))
}
