//! The borrows that the ends of values store.

use bray_ir::{MirCall, MirOperand, MirPlace};
use bray_symbols::TypeId;

use super::analysis::LoanAnalysis;
use super::declared::{DeclaredInputs, EndChanges, InputBorrows, StoredBorrows};
use super::handed::HandedInput;
use super::state::LoanState;

impl LoanAnalysis<'_> {
    /// Records what the end of a value may store. The body doesn't know what a value of an unknown type does when it ends,
    /// so its end can store a borrow that the body made and that got into the value through a trait. The caller already
    /// counts on what the end does with the borrows that the value came with.
    pub(super) fn end_value(&self, state: &mut LoanState, place: &MirPlace) {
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
