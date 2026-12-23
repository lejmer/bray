use bray_ir::{MirOperand, MirOperationId};
use bray_symbols::TypeData;

use super::super::dense::DenseSet;
use super::super::writes::WriteSet;
use super::analysis::LoanAnalysis;
use super::declared::{BorrowRules, DeclaredIsolation, InputBorrows, StoredBorrows};
use super::held::Held;
use super::model::LoanId;
use super::places::Loans;
use super::state::LoanState;

/// One input that other code gets from the body.
pub(super) struct HandedInput<'operand> {
    pub(super) operand: &'operand MirOperand,
    pub(super) position: u32,
    pub(super) borrows: InputBorrows,
    /// Whether the result can keep the borrows stored directly in the input.
    pub(super) stored: StoredBorrows,
    /// Whether the references in the result can lead to the lent borrow when the result keeps it.
    pub(super) leads_to_lent: bool,
    /// Whether the references in the result can lead to a borrow stored directly in the input.
    pub(super) leads_to_stored: bool,
    /// Whether the code can store a borrow behind the borrows that are already inside the input.
    pub(super) stores_behind: bool,
}

/// The loans that other code gets from the body.
pub(super) struct Given {
    /// The loans that the inputs hold.
    pub(super) arguments: DenseSet<LoanId>,
    /// The loans that the result may lead to.
    pub(super) result_leads_to: DenseSet<LoanId>,
    /// The loans that its result may hold.
    pub(super) result: DenseSet<LoanId>,
}

/// What a callee gets from the body through one input.
struct HandedOver {
    /// The position of the input in the declaration.
    position: u32,
    /// The loans of the input itself, without what lies inside what it borrows.
    own: DenseSet<LoanId>,
    /// Whether the input is a borrow that is only lent to the callee.
    is_lent: bool,
    /// Whether the callee can store a borrow behind the borrows that are already inside the input.
    stores_behind: bool,
    /// Whether the input can hold more than one borrow.
    holds_several: bool,
    /// Whether the input is a reference that may lead outside the body and that the callee can store a borrow behind.
    stores_outside: bool,
    /// The loans that the callee may store in what it can change.
    passed_on: DenseSet<LoanId>,
    /// The loans of which the input may hold more than one borrow, such as the borrows of two parts of one value.
    several: DenseSet<LoanId>,
    /// Whether the callee can store a borrow that the body can name in what the input leads to.
    stores_named: bool,
    /// The loans through which the callee may store a borrow in what the input leads to.
    changed: DenseSet<LoanId>,
}

impl LoanAnalysis<'_> {
    /// Records what code that gets these inputs may store, and returns what it got. `writes` limits what the code may
    /// change. A call `operation` can keep only parts of an input in its result.
    ///
    /// The code can pass on whatever lies inside its inputs. A borrow that is only lent to it outlives it in other storage
    /// and in the result only when the declaration says so.
    pub(super) fn hand_over<'operand>(
        &self,
        state: &mut LoanState,
        inputs: impl Iterator<Item = HandedInput<'operand>>,
        writes: Option<&WriteSet>,
        isolated: &[DeclaredIsolation],
        operation: Option<MirOperationId>,
    ) -> Given {
        let mut given = Given {
            arguments: DenseSet::empty(self.loans.len()),
            result_leads_to: DenseSet::empty(self.loans.len()),
            result: DenseSet::empty(self.loans.len()),
        };

        let mut handed = Vec::new();

        for input in inputs {
            let HandedInput { operand, position, borrows, .. } = input;
            let value = self.operand_value(state, operand);
            let held = value.clone().flat();

            let mut passed_on = self.reached_through_value(state, operand, &held);

            // What the references in the result lead to through this input.
            let leads_to_result = match (input.stored, borrows) {
                (StoredBorrows::Nothing, _) => Some(self.nothing().own),
                (StoredBorrows::Kept, InputBorrows::Owned) if input.leads_to_stored => {
                    let mut leads_to = passed_on.clone();

                    leads_to.union_with(&held.own);

                    Some(leads_to)
                }
                _ if !self.leads_further(operand) => None,
                // What is stored behind a raw pointer in an owned input.
                (StoredBorrows::Behind, InputBorrows::Owned) => {
                    Some(self.behind_stored(state, &held).unwrap_or_else(|| {
                        let behind = Held {
                            own: held.own.clone(),
                            inside: held.clone().behind_pointer(),
                        };

                        state.reached_through(self.loans, &behind)
                    }))
                }
                // What is stored behind a lent borrow.
                (StoredBorrows::Behind, InputBorrows::Lent { .. }) => self.behind_stored(state, &held),
                (StoredBorrows::Kept, InputBorrows::Lent { .. }) if !input.leads_to_stored => {
                    self.behind_stored(state, &held)
                }
                (StoredBorrows::Kept, _) => None,
            };

            let leads_to_result = leads_to_result.as_ref().unwrap_or(&passed_on);

            given.result_leads_to.union_with(leads_to_result);

            given.result.union_with(if input.stored == StoredBorrows::Kept {
                &passed_on
            } else {
                leads_to_result
            });

            let mut stored = None;

            match borrows {
                InputBorrows::Owned => {
                    if input.stored == StoredBorrows::Kept {
                        given.result.union_with(&held.own);
                    }

                    passed_on.union_with(&held.own);
                }
                InputBorrows::Lent { kept, stored: is_stored } => {
                    let parts = operation.and_then(|operation| self.loans.call_parts(operation, position));

                    match parts {
                        // The result is a borrow of each part that it keeps, made where the call is.
                        Some(parts) if kept => {
                            for part in parts.iter().filter(|part| part.kept) {
                                let part = self.borrow(state, &part.place, part.loan);

                                given.result.union_with(&part.own);
                                given.result_leads_to.union_with(&part.inside);

                                if input.leads_to_lent {
                                    given.result_leads_to.union_with(&part.own);
                                }
                            }
                        }
                        _ if kept => {
                            given.result.union_with(&held.own);

                            if input.leads_to_lent {
                                given.result_leads_to.union_with(&held.own);
                            }
                        }
                        _ => {}
                    }

                    // The callee stores the borrow only in what it can change, so the result doesn't get it that way.
                    if is_stored {
                        let mut with_lent = passed_on.clone();

                        with_lent.union_with(&held.own);
                        stored = Some(with_lent);
                    }
                }
            }

            let ty = self
                .loans
                .given_type(self.unit, operand)
                .expect("an input of a call belongs to its body");

            let several = state.several(self.loans, ty, value);
            let own = held.own.clone();
            let mut leads_to = held.own;

            leads_to.union_with(&held.inside);
            given.arguments.union_with(&leads_to);

            let BorrowRules {
                stores_named,
                leads_to_borrows,
                stores_behind_target,
                ..
            } = self.loans.rules;

            // Code that gets `&mut [u64]` can only store numbers, whatever the value around them holds. Code that gets
            // `&mut &[Item]` can't store anything in the items, though the inner borrow can come from a mutable one.
            let changed = if !leads_to_borrows(ty) || writes.is_some_and(|writes| !writes.includes(position)) {
                self.nothing().own
            } else if stores_behind_target(ty) {
                state.changeable(self.loans, &leads_to)
            } else {
                state.directly_changeable(self.loans, &own)
            };

            let stores_outside = state.may_lead_outside(self.loans, &own)
                && leads_to_borrows(ty)
                && writes.is_none_or(|writes| writes.includes(position))
                && matches!(self.loans.values.type_data(ty), TypeData::Borrow { .. });

            // A call stores what lies inside its inputs only in the storage that it can change. When the declaration
            // names parts of this input, those are all it can change.
            let written_parts = operation
                .and_then(|operation| self.loans.call_parts(operation, position))
                .map(|parts| parts.iter().filter(|part| part.written).collect::<Vec<_>>())
                .filter(|written| !written.is_empty());

            handed.push(HandedOver {
                position,
                own,
                is_lent: matches!(borrows, InputBorrows::Lent { .. }),
                stores_behind: input.stores_behind,
                holds_several: (self.loans.rules.holds_several)(ty),
                stores_outside,
                passed_on: stored.unwrap_or(passed_on),
                several,
                changed,
                stores_named: match written_parts {
                    Some(written) => written.iter().any(|part| stores_named(part.place.ty())),
                    None => stores_named(ty),
                },
            });
        }

        state.store_by_callee(self.loans, &handed, isolated);
        given.result.union_with(&given.result_leads_to);

        given
    }

    /// Returns what the borrows stored in what a lent input's borrow reaches lead to, without those borrows, when the
    /// borrow can lead only to places that the body borrowed itself.
    fn behind_stored(&self, state: &LoanState, held: &Held) -> Option<DenseSet<LoanId>> {
        // A reference that holds no loan of the body may lead anywhere.
        held.own.iter().next()?;

        let mut behind = DenseSet::empty(self.loans.len());

        for loan in held.own.iter() {
            if self.loans.loan(loan).is_behind_reference() {
                return None;
            }

            if self.loans.leaves_out_pointer(loan) {
                behind.union_with(&state.behind_raw_place(self.loans, loan));
            } else {
                let target = state.borrowed(self.loans, loan);

                behind.union_with(&state.reached_through(self.loans, &target));
            }
        }

        Some(behind)
    }
}

impl LoanState {
    /// Records what a callee may store behind the mutable borrows in its inputs.
    ///
    /// It can't store a borrow in what that same borrow or one made from it leads to, which the check of its own body
    /// makes sure of. What another borrow leads to can take it in, also when both come from one loan of the body. An
    /// `isolated(...)` postcondition says that the callee stores nothing that points into the first input in what the
    /// second one leads to.
    fn store_by_callee(&mut self, loans: &Loans<'_>, inputs: &[HandedOver], isolated: &[DeclaredIsolation]) {
        let mut stored = Vec::new();
        let mut split = Vec::new();

        for (target, into) in inputs.iter().enumerate() {
            let written = into
                .changed
                .iter()
                .filter(|loan| loans.loan(*loan).carries_borrows())
                .filter(|loan| into.stores_behind || into.is_lent && into.own.contains(*loan))
                .map(|loan| (loan, self.borrows_around(loans, loan)))
                .collect::<Vec<_>>();

            if into.stores_outside {
                for (source, from) in inputs.iter().enumerate() {
                    if source != target {
                        self.stored_outside
                            .union_with(&loans.taken_in(&from.passed_on, into.stores_named));
                    }
                }
            }

            if written.is_empty() {
                continue;
            }

            for (source, from) in inputs.iter().enumerate() {
                let mut passed_on = loans.taken_in(&from.passed_on, into.stores_named);

                // A condition about one of several borrows in an input doesn't say what happened to the others.
                if !from.holds_several
                    && isolated
                        .iter()
                        .any(|isolation| isolation.isolates_borrow(from.position, into.position))
                {
                    passed_on.to_mut().subtract(&from.own);
                }

                for loan in passed_on.iter() {
                    let mut held = DenseSet::empty(loans.len());

                    held.insert(loan);

                    let leads_to = (source == target).then(|| {
                        let mut leads_to = held.clone();

                        self.close_over_referents(loans, &mut leads_to);

                        leads_to
                    });

                    let is_split = from.several.contains(loan);

                    let same_borrow = |written: LoanId, around: &DenseSet<LoanId>| {
                        !is_split
                            && leads_to
                                .as_ref()
                                .is_some_and(|leads_to| leads_to.contains(written) || around.contains(loan))
                    };

                    // What takes in the borrow is also a part of what the borrows around it lead to.
                    let mut takes_in = DenseSet::empty(loans.len());

                    for (written, around) in &written {
                        if !same_borrow(*written, around) {
                            takes_in.insert(*written);
                            takes_in.union_with(around);
                        }
                    }

                    let takes_in = written
                        .iter()
                        .map(|(written, _)| *written)
                        .filter(|written| takes_in.contains(*written));

                    for written in takes_in {
                        self.note_unseen(loans, &held, written);

                        // The caller knows only one borrow here, so it can't tell that one part of it got into another.
                        if is_split
                            && loans.takes_in_borrows(loan)
                            && leads_to.as_ref().is_some_and(|leads_to| leads_to.contains(written))
                            && let Some(unseen) = &mut self.unseen
                        {
                            unseen.circular.insert(loan);
                        }

                        if loans.is_outside(written) {
                            let takes_named = loans.loan(written).takes_named();

                            self.stored_outside.union_with(&loans.taken_in(&held, takes_named));
                        }

                        // The callee may have stored a borrow of one part here and one of another part there. What it
                        // did with borrows that were already behind the same input is for the caller to see.
                        if (source != target || loans.loan(loan).is_made_by_body())
                            && (loans.rules.holds_several)(loans.loan(written).place().ty())
                        {
                            split.push(loan);
                        }

                        stored.push((written, loan));
                    }
                }
            }
        }

        for loan in split {
            self.split.insert(loan);
        }

        stored.sort_unstable();
        stored.dedup();

        for (target, loan) in stored {
            let mut held = DenseSet::empty(loans.len());

            held.insert(loan);

            self.hold_in_borrowed(loans, target, &Held::anywhere(held));
        }
    }
}
