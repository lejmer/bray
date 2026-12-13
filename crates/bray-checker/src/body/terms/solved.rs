use std::cell::OnceCell;

use bray_ir::{MirOperand, MirOperationId, MirPredicateReference, MirUnit, MirValueId};
use bray_symbols::SemanticValueStore;

use super::analysis::{BodyValueName, PredicateCondition, TermAnalysis, TermState, borrowed_path};
use crate::body::dataflow::{BodyLocation, ForwardAnalysis, ForwardResults, solve_forward};
use crate::body::facts::BodyFacts;
use crate::body::loans::BodyLoans;
use crate::body::paths::MovePathId;
use crate::{ExecutionCondition, ExecutionConditionKind};

/// The terms of one body, solved once and replayed inside a block on demand.
pub struct BodyTerms<'body> {
    analysis: TermAnalysis<'body>,
    /// Solved when the first obligation asks for a term, because most bodies have none.
    results: OnceCell<ForwardResults<TermState>>,
}

impl<'body> BodyTerms<'body> {
    /// Prepares the terms of one body, given its loans. `conditions` says what a predicate evaluates, where a proof can
    /// read it.
    pub fn new(
        unit: &'body MirUnit,
        facts: &'body BodyFacts,
        constants: &'body SemanticValueStore,
        loans: &'body BodyLoans<'body>,
        conditions: &'body dyn Fn(&MirPredicateReference) -> Option<PredicateCondition>,
    ) -> Self {
        Self {
            analysis: TermAnalysis::new(unit, facts, constants, loans, conditions),
            results: OnceCell::new(),
        }
    }

    /// Returns the term of a value that the body can't compute from other values, such as the result of a call.
    pub fn value(&self, value: MirValueId) -> ExecutionCondition {
        self.analysis.opaque_value(value)
    }

    /// Returns the term of an operand when the body starts.
    pub fn operand_at_entry(&self, operand: &MirOperand) -> ExecutionCondition {
        self.analysis.operand(&self.analysis.entry(), operand)
    }

    /// Returns the term of an operand before the effects of a location.
    pub fn operand_at(&self, location: BodyLocation, operand: &MirOperand) -> ExecutionCondition {
        self.state_at(location, |state| self.analysis.operand(state, operand))
    }

    /// Returns the move path that a raw pointer addresses before the effects of a location, when the body knows it.
    pub(in crate::body) fn addressed_at(&self, location: BodyLocation, pointer: &MirOperand) -> Option<MovePathId> {
        match self.operand_at(location, pointer).kind() {
            ExecutionConditionKind::BodyValue(BodyValueName::Address(path), _) => Some(*path),
            _ => None,
        }
    }

    /// Returns what a contract says of a call's argument when the call starts and when it completes. An argument that
    /// borrows a place stands for what the place holds at that time.
    pub(in crate::body) fn argument(
        &self,
        call: MirOperationId,
        operand: &MirOperand,
    ) -> (ExecutionCondition, ExecutionCondition) {
        let location = BodyLocation::Operation(call);
        let term = self.operand_at(location, operand);
        let before = self.state_at(location, |state| self.analysis.observed(state, term.clone()));

        if borrowed_path(&term).is_some() {
            let after = self.state_after(call, |state| self.analysis.observed(state, term));

            return (before, after);
        }

        // The call may change what another reference in the argument reaches.
        let after = if self.analysis.refers(operand) {
            ExecutionCondition::unknown()
        } else {
            before.clone()
        };

        (before, after)
    }

    fn state_at<T>(&self, location: BodyLocation, read: impl FnOnce(&TermState) -> T) -> T {
        let block = self.analysis.facts.block(location);
        let mut read = Some(read);
        let mut result = None;

        let analysis = &self.analysis;

        let results = self
            .results
            .get_or_init(|| solve_forward(analysis.unit, analysis.facts, analysis));

        results.replay(analysis, analysis.unit, block, |at, state| {
            if at == location
                && let Some(read) = read.take()
            {
                result = Some(read(state));
            }
        });

        result.unwrap_or_else(|| panic!("{location:?} lies in its block"))
    }

    fn state_after<T>(&self, operation: MirOperationId, read: impl FnOnce(&TermState) -> T) -> T {
        let block = self.analysis.facts.block(BodyLocation::Operation(operation));

        let next = self
            .analysis
            .unit
            .block(block)
            .unwrap_or_else(|| panic!("{block:?} belongs to its body"))
            .operations()
            .iter()
            .skip_while(|current| **current != operation)
            .nth(1);

        self.state_at(
            next.map_or(BodyLocation::Terminator(block), |next| BodyLocation::Operation(*next)),
            read,
        )
    }
}

#[cfg(test)]
mod tests {
    use bray_bound_tree::BoundOperator;
    use bray_ir::{MirBinaryOperator, MirEdge, MirOperand, MirPlace, MirStorageKind, MirTerminatorKind};
    use bray_symbols::BorrowKind;

    use super::BodyTerms;
    use crate::body::dataflow::BodyLocation;
    use crate::body::facts::BodyFacts;
    use crate::body::loans::BodyLoans;
    use crate::body::terms::BodyValueName;
    use crate::body::test_support::{Body, NO_CONDITIONS, RETURN, branch, exact_path, goto, rules};
    use crate::{ExecutionCondition, ExecutionConditionKind};

    #[test]
    fn a_write_at_a_run_time_index_forgets_the_element_at_each_fixed_position() {
        let mut body = Body::new();
        let parameter = body.storage(MirStorageKind::Parameter(0));
        let index = body.storage(MirStorageKind::Parameter(1));
        let array = body.storage(MirStorageKind::Local);

        let (first, picked) = (body.element(&array, 0), body.index(&array, &index));

        let [entry, written] = [body.block(), body.block()];

        body.store(entry, &array, MirOperand::Copy(parameter.clone()));
        body.store(entry, &first, MirOperand::Copy(parameter.clone()));
        body.end(entry, goto(written));
        body.store(written, &picked, MirOperand::Copy(index));
        body.end(written, RETURN);

        let (unit, constants) = body.finish_with_constants(entry);

        let facts = BodyFacts::new(&unit);
        let loans = BodyLoans::new(&unit, &facts, &constants, rules(&|_| false));
        let terms = BodyTerms::new(&unit, &facts, &constants, &loans, NO_CONDITIONS);
        let stored = terms.operand_at(BodyLocation::Terminator(entry), &MirOperand::Copy(parameter));

        assert_eq!(
            terms.operand_at(BodyLocation::Terminator(entry), &MirOperand::Copy(first.clone())),
            stored
        );

        // The write may have replaced the first element, so its old term no longer holds.
        assert_ne!(
            terms.operand_at(BodyLocation::Terminator(written), &MirOperand::Copy(first)),
            stored
        );

        assert_eq!(
            terms.operand_at(BodyLocation::Terminator(written), &MirOperand::Copy(picked)),
            ExecutionCondition::new(ExecutionConditionKind::Unknown)
        );
    }

    #[test]
    fn reads_of_an_unchanged_storage_share_one_term() {
        let mut body = Body::new();
        let parameter = body.storage(MirStorageKind::Parameter(0));
        let local = body.storage(MirStorageKind::Local);

        let [entry, then, otherwise] = [body.block(), body.block(), body.block()];

        let zero = body.constant(0);

        body.store(entry, &local, MirOperand::Copy(parameter));

        let positive = body.binary(
            entry,
            MirBinaryOperator::GreaterThan,
            MirOperand::Copy(local.clone()),
            zero.clone(),
        );

        body.end(
            entry,
            MirTerminatorKind::Branch {
                condition: MirOperand::Value(positive),
                then_edge: MirEdge::new(then, []),
                else_edge: MirEdge::new(otherwise, []),
            },
        );

        body.end(then, RETURN);
        body.end(otherwise, RETURN);

        let (unit, constants) = body.finish_with_constants(entry);

        let facts = BodyFacts::new(&unit);
        let loans = BodyLoans::new(&unit, &facts, &constants, rules(&|_| false));
        let terms = BodyTerms::new(&unit, &facts, &constants, &loans, NO_CONDITIONS);
        let read = terms.operand_at(BodyLocation::Terminator(then), &MirOperand::Copy(local));

        assert_eq!(
            terms.operand_at(BodyLocation::Terminator(entry), &MirOperand::Value(positive)),
            ExecutionCondition::operation(
                BoundOperator::Greater,
                vec![
                    read,
                    terms.operand_at(BodyLocation::Terminator(entry), &zero)
                ]
            )
        );
    }

    #[test]
    fn a_store_gives_the_storage_the_stored_term_and_a_join_names_different_terms() {
        for same in [true, false] {
            let mut body = Body::new();

            let [first, second] = [
                body.storage(MirStorageKind::Parameter(0)),
                body.storage(MirStorageKind::Parameter(1)),
            ];

            let local = body.storage(MirStorageKind::Local);

            let [entry, left, right, join] = [body.block(), body.block(), body.block(), body.block()];

            body.end(entry, branch(&first, MirEdge::new(left, []), MirEdge::new(right, [])));

            body.store(left, &local, MirOperand::Copy(first.clone()));
            body.end(left, goto(join));

            body.store(
                right,
                &local,
                MirOperand::Copy(if same {
                    first.clone()
                } else {
                    second
                }),
            );

            body.end(right, goto(join));
            body.end(join, RETURN);

            let (unit, constants) = body.finish_with_constants(entry);

            let facts = BodyFacts::new(&unit);
            let loans = BodyLoans::new(&unit, &facts, &constants, rules(&|_| false));
            let terms = BodyTerms::new(&unit, &facts, &constants, &loans, NO_CONDITIONS);
            let joined = terms.operand_at(BodyLocation::Terminator(join), &MirOperand::Copy(local.clone()));

            let expected = if same {
                terms.operand_at(BodyLocation::Terminator(entry), &MirOperand::Copy(first))
            } else {
                let path = exact_path(facts.move_paths(), &local);

                ExecutionCondition::new(ExecutionConditionKind::BodyValue(
                    BodyValueName::Joined(join, path),
                    facts.move_paths().ty(path),
                ))
            };

            assert_eq!(joined, expected);
        }
    }

    #[test]
    fn a_write_to_one_part_keeps_the_terms_of_the_others_and_shows_in_the_whole() {
        let mut body = Body::new();
        let parameter = body.storage(MirStorageKind::Parameter(0));
        let other = body.storage(MirStorageKind::Parameter(1));
        let copy = body.storage(MirStorageKind::Local);

        let (first, second) = (body.part(&parameter, 0), body.part(&parameter, 1));

        let copied = body.part(&copy, 0);
        let entry = body.block();

        body.store(entry, &first, MirOperand::Copy(other.clone()));
        body.store(entry, &copy, MirOperand::Copy(parameter.clone()));
        body.store(entry, &copied, MirOperand::Copy(second.clone()));
        body.store(entry, &copied, MirOperand::Copy(first.clone()));
        body.end(entry, RETURN);

        let (unit, constants) = body.finish_with_constants(entry);

        let facts = BodyFacts::new(&unit);
        let loans = BodyLoans::new(&unit, &facts, &constants, rules(&|_| false));
        let terms = BodyTerms::new(&unit, &facts, &constants, &loans, NO_CONDITIONS);

        let at_end =
            |place: &_| terms.operand_at(BodyLocation::Terminator(entry), &MirOperand::Copy(Clone::clone(place)));

        let at_entry = |place: &_| terms.operand_at_entry(&MirOperand::Copy(Clone::clone(place)));

        assert_eq!(at_end(&second), at_entry(&second));
        assert_eq!(at_end(&first), at_entry(&other));

        // The copy of the whole has the written part, and writing the same part there changes nothing.
        assert_eq!(at_end(&copied), at_entry(&other));
        assert_eq!(at_end(&copy), at_end(&parameter));
    }

    #[test]
    fn a_join_of_paths_that_write_one_part_keeps_the_terms_of_the_others() {
        // `then` writes the first part, also in a loop that ends where the paths meet.
        for looped in [false, true] {
            let mut body = Body::new();
            let parameter = body.storage(MirStorageKind::Parameter(0));
            let other = body.storage(MirStorageKind::Parameter(1));
            let sink = body.storage(MirStorageKind::Local);

            let (first, second) = (body.part(&parameter, 0), body.part(&parameter, 1));

            let [entry, then, join] = [body.block(), body.block(), body.block()];

            let to = |target| MirEdge::new(target, []);

            body.store(entry, &sink, MirOperand::Copy(second.clone()));

            if looped {
                body.end(entry, goto(join));
                body.end(join, branch(&other, to(then), to(then)));
            } else {
                body.end(entry, branch(&other, to(then), to(join)));
                body.end(join, RETURN);
            }

            body.store(then, &first, MirOperand::Copy(other.clone()));
            body.end(then, goto(join));

            let (unit, constants) = body.finish_with_constants(entry);

            let facts = BodyFacts::new(&unit);
            let loans = BodyLoans::new(&unit, &facts, &constants, rules(&|_| false));
            let terms = BodyTerms::new(&unit, &facts, &constants, &loans, NO_CONDITIONS);

            let at_join =
                |place: &_| terms.operand_at(BodyLocation::Terminator(join), &MirOperand::Copy(Clone::clone(place)));

            let at_entry = |place: &_| terms.operand_at_entry(&MirOperand::Copy(Clone::clone(place)));
            let path = exact_path(facts.move_paths(), &first);

            assert_eq!(at_join(&second), at_entry(&second));

            assert_eq!(
                at_join(&first),
                ExecutionCondition::new(ExecutionConditionKind::BodyValue(
                    BodyValueName::Joined(join, path),
                    facts.move_paths().ty(path),
                ))
            );
        }
    }

    #[test]
    fn a_write_behind_a_reference_renames_borrowed_storage_only() {
        let mut body = Body::new();
        let parameter = body.storage(MirStorageKind::Parameter(0));

        let [borrowed, kept, reference] = [
            body.storage(MirStorageKind::Local),
            body.storage(MirStorageKind::Local),
            body.storage(MirStorageKind::Local),
        ];

        let entry = body.block();

        body.store(entry, &borrowed, MirOperand::Copy(parameter.clone()));
        body.store(entry, &kept, MirOperand::Copy(parameter.clone()));

        let borrow = body.borrow(entry, BorrowKind::Mutable, &borrowed);

        body.store(entry, &reference, MirOperand::Value(borrow));
        body.store(entry, &body.deref(&reference), body.constant(1));
        body.end(entry, RETURN);

        let (unit, constants) = body.finish_with_constants(entry);

        let facts = BodyFacts::new(&unit);
        let loans = BodyLoans::new(&unit, &facts, &constants, rules(&|_| true));
        let terms = BodyTerms::new(&unit, &facts, &constants, &loans, NO_CONDITIONS);
        let at_end = |place| terms.operand_at(BodyLocation::Terminator(entry), &MirOperand::Copy(place));
        let original = at_end(parameter);

        assert_eq!(at_end(kept), original);

        assert_ne!(at_end(borrowed), original);
    }

    #[test]
    fn a_call_changes_only_what_it_borrows_mutably() {
        let mut body = Body::new();
        let parameter = body.storage(MirStorageKind::Parameter(0));
        let reference = body.storage(MirStorageKind::Parameter(1));

        let [changed, kept] = [
            body.storage(MirStorageKind::Local),
            body.storage(MirStorageKind::Local),
        ];

        let entry = body.block();

        body.store(entry, &changed, MirOperand::Copy(parameter.clone()));
        body.store(entry, &kept, MirOperand::Copy(parameter.clone()));

        let arguments = [
            body.borrow(entry, BorrowKind::Mutable, &body.part(&changed, 0)),
            body.borrow(entry, BorrowKind::Mutable, &body.deref(&reference)),
            body.borrow(entry, BorrowKind::Shared, &kept),
        ];

        body.call(entry, arguments.map(MirOperand::Value));

        let parts = [0, 1].map(|ordinal| body.part(&changed, ordinal));
        let original = [0, 1].map(|ordinal| body.part(&parameter, ordinal));

        for part in parts.iter().chain(&original) {
            let read = body.storage(MirStorageKind::Temporary);

            body.store(entry, &read, MirOperand::Copy(part.clone()));
        }

        body.end(entry, RETURN);

        let (unit, constants) = body.finish_with_constants(entry);

        let facts = BodyFacts::new(&unit);
        let loans = BodyLoans::new(&unit, &facts, &constants, rules(&|_| true));
        let terms = BodyTerms::new(&unit, &facts, &constants, &loans, NO_CONDITIONS);

        let at_end =
            |place: &MirPlace| terms.operand_at(BodyLocation::Terminator(entry), &MirOperand::Copy(place.clone()));

        let at_entry = |place: &MirPlace| terms.operand_at_entry(&MirOperand::Copy(place.clone()));

        assert_eq!(at_end(&parameter), at_entry(&parameter));
        assert_eq!(at_end(&kept), at_end(&parameter));
        assert_ne!(at_end(&reference), at_entry(&reference));
        assert_ne!(at_end(&parts[0]), at_end(&original[0]));
        assert_eq!(at_end(&parts[1]), at_end(&original[1]));
    }

    #[test]
    fn the_body_of_a_loop_sees_the_same_value_as_its_header() {
        let mut body = Body::new();
        let parameter = body.storage(MirStorageKind::Parameter(0));
        let value = body.storage(MirStorageKind::Local);

        let [entry, header, repeated, exit] = [body.block(), body.block(), body.block(), body.block()];

        body.store(entry, &value, MirOperand::Copy(parameter.clone()));
        body.end(entry, goto(header));
        body.end(header, branch(&parameter, MirEdge::new(repeated, []), MirEdge::new(exit, [])));
        body.store(repeated, &value, body.constant(1));
        body.end(repeated, goto(header));
        body.end(exit, RETURN);

        let (unit, constants) = body.finish_with_constants(entry);

        let facts = BodyFacts::new(&unit);
        let loans = BodyLoans::new(&unit, &facts, &constants, rules(&|_| false));
        let terms = BodyTerms::new(&unit, &facts, &constants, &loans, NO_CONDITIONS);
        let read = MirOperand::Copy(value);

        let first = unit.block(repeated).expect("the loop has a body").operations()[0];
        let in_header = terms.operand_at(BodyLocation::Terminator(header), &read);

        assert_ne!(in_header, terms.operand_at(BodyLocation::Terminator(entry), &read));
        assert_eq!(terms.operand_at(BodyLocation::Operation(first), &read), in_header);
        assert_eq!(terms.operand_at(BodyLocation::Terminator(exit), &read), in_header);
    }
}
