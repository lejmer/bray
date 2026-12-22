use bray_bound_tree::BoundSourceAnchor;
use bray_ir::{MirOperand, MirOperationId, MirStorageId};
use bray_symbols::{AccessPathStep, CallableInstanceData};

use super::evidence::IsolatedStorage;
use super::storage::Isolations;
use crate::body::accesses::source;
use crate::body::apart::{Overlap, overlap_by_shape};
use crate::body::dataflow::BodyLocation;
use crate::body::known::find::BodyPremises;
use crate::body::known::operations::ContractCall;
use crate::body::loans::{DeclaredIsolation, EndChanges, LoanId, Loans};

/// An `isolated(...)` condition of a call that the body doesn't establish.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct UnprovenIsolation {
    /// Where the body calls.
    pub source: Option<BoundSourceAnchor>,
    /// The declaration that requires the condition.
    pub callable: Option<CallableInstanceData>,
    /// The position of the input whose storage may be reached.
    pub storage: u32,
}

impl<'body> BodyPremises<'body> {
    /// Returns the `isolated(...)` conditions of calls that the body doesn't establish.
    pub(in crate::body) fn unproven_isolations(&self) -> Vec<UnprovenIsolation> {
        let mut unproven = Vec::new();
        let mut isolations = None;

        for block in self.facts.order() {
            for id in self.block(*block).operations() {
                let operation = self.operation(*id);

                let Some(declared) = (self.terms.loans().rules.declared)(operation.kind()) else {
                    continue;
                };

                if declared.required.is_empty() {
                    continue;
                }

                let call = ContractCall::of(operation).expect("a call that requires something has a contract");
                let arguments = call.arguments();

                let isolations = isolations.get_or_insert_with(|| Isolations::new(self));

                for required in &declared.required {
                    if !isolations.holds(*id, &arguments, required) {
                        unproven.push(UnprovenIsolation {
                            source: source(self.unit, BodyLocation::Operation(*id)),
                            callable: call.callable(),
                            storage: required.storage.position,
                        });
                    }
                }
            }
        }

        unproven
    }
}

impl Isolations<'_, '_> {
    fn holds(&self, call: MirOperationId, arguments: &[Option<&MirOperand>], required: &DeclaredIsolation) -> bool {
        let argument = |position: u32| {
            usize::try_from(position)
                .ok()
                .and_then(|position| arguments.get(position).copied().flatten())
        };

        let location = BodyLocation::Operation(call);
        let loans = self.loans();

        let from = match &required.from {
            None => None,
            Some(from) => match argument(from.position) {
                Some(from) if !loans.carries_borrows(self.type_of(from)) => return true,
                Some(from) => Some(from),
                None => return false,
            },
        };

        // The storage of an input itself is new in each call, so nothing can point into it yet.
        if required.storage.is_input() {
            return true;
        }

        let Some(storage) = argument(required.storage.position).filter(|_| required.storage.in_target()) else {
            return false;
        };

        let Some(target) = self.target_type(self.type_of(storage)) else {
            return false;
        };

        let Some(named) = self.named_storage(self.target_name(location, storage)) else {
            return false;
        };

        let owns_memory = (loans.rules.end_changes)(target) != EndChanges::Nothing;
        let reached = self.names.may_reach(location, from);

        // What owned memory a raw pointer addresses doesn't show in the storage that the pointer was made from.
        let follows_pointers = from.is_none_or(|from| (loans.rules.leads_to_pointers)(self.type_of(from)));

        if !named.is_behind {
            return !(follows_pointers && owns_memory)
                && !self.reaches_place(loans, &reached, named.storage, location, storage);
        }

        // Until a postcondition is evaluated, the declaration may have stored a borrow of what its inputs lead to.
        if self.premises.clauses.completion.is_some() {
            return false;
        }

        let Some(position) = self.input_position(named.storage) else {
            return false;
        };

        let isolated = IsolatedStorage { position, steps: &[AccessPathStep::Target] };

        let Some(from) = from else {
            return (!owns_memory || self.is_unchanged(location, storage, position))
                && self.is_declared(isolated, None)
                && reached.is_empty();
        };

        self.is_exclusive(isolated, self.type_of(from), &reached)
            || self.leads_into_body_only(location, from)
            || (!owns_memory || self.is_unchanged(location, storage, position))
                && self.leads_apart(location, isolated, &self.leads_of(location, from), &reached)
    }

    /// Whether an operand only leads to storage of the body, which no input can lead to.
    fn leads_into_body_only(&self, location: BodyLocation, operand: &MirOperand) -> bool {
        self.is_flat(self.type_of(operand))
            && self
                .named_storage(self.target_name(location, operand))
                .is_some_and(|named| !named.is_behind)
    }

    /// Whether an operand is an input of the body and everything that it reaches is as it was when the body started.
    fn is_unchanged(&self, location: BodyLocation, operand: &MirOperand, position: u32) -> bool {
        let term = self.premises.terms.observed_at(location, operand);

        !term.contains_unknown() && self.entry_of(self.premises.terms, position) == term
    }

    /// Whether a loan borrows storage of the body that overlaps what the operand `storage` borrows of it.
    fn reaches_place(
        &self,
        loans: &Loans<'_>,
        reached: &[LoanId],
        named: MirStorageId,
        location: BodyLocation,
        storage: &MirOperand,
    ) -> bool {
        let own = self.names.reached_at(location, storage);

        let places = own
            .iter()
            .filter(|place| place.storage() == named)
            .map(|place| place.projections())
            .collect::<Vec<_>>();

        reached
            .iter()
            .map(|loan| loans.loan(*loan).place())
            .filter(|place| place.storage() == named)
            .any(|reached| {
                places.is_empty()
                    || places
                        .iter()
                        .any(|place| overlap_by_shape(place, reached.projections()) != Overlap::Apart)
            })
    }
}
