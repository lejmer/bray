//! The borrows that the ends of values store.

use std::collections::HashSet;

use bray_ir::{
    MirCall, MirOperand, MirOperation, MirOperationId, MirOperationKind, MirPlace, MirProjectionKind, MirUnit,
};
use bray_symbols::TypeId;

use super::super::dataflow::{BodyLocation, ForwardResults};
use super::super::facts::BodyFacts;
use super::super::initialization::{InitializationAnalysis, InitializationState, InitializationStatus};
use super::analysis::LoanAnalysis;
use super::declared::{DeclaredInputs, EndChanges, InputBorrows, StoredBorrows};
use super::handed::HandedInput;
use super::state::LoanState;

/// The cleanups of places that hold no value there on any path to them.
#[derive(Clone, Debug, Default)]
pub(in crate::body) struct EmptyEnds {
    /// The cleanups that do nothing, because the whole place holds no value.
    pub(in crate::body) values: HashSet<MirOperationId>,
    /// The cleanups of boxes that hold no value, which only end the storage of the box.
    boxes: HashSet<MirOperationId>,
}

impl EmptyEnds {
    pub(super) fn new(unit: &MirUnit, facts: &BodyFacts, initialized: &ForwardResults<InitializationState>) -> Self {
        let analysis = InitializationAnalysis::new(unit, facts);
        let paths = facts.move_paths();

        let cleaned = |id: MirOperationId| match unit.operation(id).map(MirOperation::kind) {
            Some(MirOperationKind::Cleanup { place, .. }) => paths.exact(place.storage(), place.projections()),
            _ => None,
        };

        let mut empty = Self::default();

        for block in facts.order() {
            let operations = unit.block(*block).expect("an ordered block belongs to its body").operations();

            if operations.iter().all(|id| cleaned(*id).is_none()) {
                continue;
            }

            initialized.replay(&analysis, unit, *block, |location, state| {
                let BodyLocation::Operation(id) = location else {
                    return;
                };

                let Some(path) = cleaned(id) else {
                    return;
                };

                let is_empty = |path| state.status(paths, path) == InitializationStatus::Uninitialized;

                if is_empty(path) {
                    empty.values.insert(id);
                } else if paths.child(path, &MirProjectionKind::OwnedTarget).is_some_and(is_empty) {
                    empty.boxes.insert(id);
                }
            });
        }

        empty
    }
}

impl LoanAnalysis<'_> {
    /// Records what the end of a value may store. The body doesn't know what a value of an unknown type does when it ends,
    /// so its end can store a borrow that the body made and that got into the value through a trait. The caller already
    /// counts on what the end does with the borrows that the value came with.
    pub(super) fn end_value(&self, state: &mut LoanState, id: MirOperationId, place: &MirPlace) {
        let EmptyEnds { values, boxes } = &self.loans.empty_ends;

        if values.contains(&id) || boxes.contains(&id) {
            return;
        }

        if (self.loans.rules.end_changes)(place.ty()) != EndChanges::Anything {
            return;
        }

        let value = MirOperand::Move(place.clone());

        if !(self.loans.rules.stores_known)(place.ty()) {
            let held = self.operand_value(state, &value).flat();
            let mut loans = held.own.iter().chain(held.inside.iter());

            if !loans.any(|loan| self.loans.loan(loan).is_made_by_body()) {
                return;
            }
        }

        self.end(state, &value);
    }

    /// Records what a call may store when it ends values whose type its declaration hides. The declaration doesn't show
    /// what their ends do, but the body knows the type. The body still ends a value itself when it only lends it.
    pub(super) fn end_hidden_inputs(&self, state: &mut LoanState, call: &MirCall, declared: &DeclaredInputs) {
        for argument in call.arguments() {
            if declared.stores_behind(call.input_position(argument)) {
                continue;
            }

            let ty = self
                .unit
                .operand_type(argument.value())
                .expect("an input of a call belongs to its body");

            if self.ends_with_store(ty) {
                self.end(state, argument.value());
            }
        }
    }

    /// Whether the type of a value says that its end can store a borrow.
    fn ends_with_store(&self, ty: TypeId) -> bool {
        (self.loans.rules.stores_known)(ty) && (self.loans.rules.end_changes)(ty) == EndChanges::Anything
    }

    /// Records what the destructor of a value may store. It gets the value like a callee does.
    fn end(&self, state: &mut LoanState, value: &MirOperand) {
        let input = HandedInput {
            operand: value,
            position: 0,
            borrows: InputBorrows::Owned,
            stored: StoredBorrows::Nothing,
            leads_to_lent: false,
            leads_to_stored: false,
            stores_behind: true,
        };

        self.hand_over(state, [input].into_iter(), None, &[], None);
    }
}
