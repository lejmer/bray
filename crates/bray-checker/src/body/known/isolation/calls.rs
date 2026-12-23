use bray_declarations::SyntaxAnchor;
use bray_ir::{MirOperand, MirOperationId, MirStorageId};
use bray_symbols::{AccessPathStep, CallableInstanceData};

use super::evidence::IsolatedStorage;
use super::storage::Isolations;
use crate::body::accesses::source;
use crate::body::apart::{Overlap, overlap_by_shape};
use crate::body::dataflow::BodyLocation;
use crate::body::known::find::BodyPremises;
use crate::body::known::operations::ContractCall;
use crate::body::loans::{DeclaredIsolation, EndChanges, InputPath, LoanId, Loans};
use crate::execution_guarantees::parts::overlay;

/// An `isolated(...)` condition of a call that the body doesn't establish.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct UnprovenIsolation {
    /// Where the body calls.
    pub source: Option<SyntaxAnchor>,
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

                let isolations = isolations.get_or_insert_with(|| Isolations::new(self, None));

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
        self.proves(call, arguments, required)
            || self
                .owner_of(arguments, required)
                .is_some_and(|owner| self.proves(call, arguments, &owner))
    }

    /// Returns the condition about the whole target of an argument, when the required storage is memory that the target
    /// owns. A value without references and raw pointers leads on only through boxes.
    fn owner_of(&self, arguments: &[Option<&MirOperand>], required: &DeclaredIsolation) -> Option<DeclaredIsolation> {
        let [AccessPathStep::Target, within @ ..] = &*required.storage.steps else {
            return None;
        };

        let ty = self.type_of(argument(arguments, required.storage.position)?);

        let is_owned =
            within.contains(&AccessPathStep::Target) && self.is_flat(ty) && !(self.loans().rules.leads_to_pointers)(ty);

        is_owned.then(|| DeclaredIsolation {
            storage: InputPath {
                position: required.storage.position,
                steps: [AccessPathStep::Target].into(),
            },
            from: required.from.clone(),
        })
    }

    fn proves(&self, call: MirOperationId, arguments: &[Option<&MirOperand>], required: &DeclaredIsolation) -> bool {
        let location = BodyLocation::Operation(call);
        let loans = self.loans();

        // The storage of an input itself is new in each call, so nothing can point into it yet.
        if required.storage.is_input() {
            return true;
        }

        let Some(storage) = argument(arguments, required.storage.position) else {
            return false;
        };

        let by_address = || self.comes_from_address(location, storage);

        let from = match &required.from {
            None => None,
            Some(from) => match argument(arguments, from.position) {
                Some(from) if !self.can_lead(self.type_of(from), by_address()) => return true,
                Some(from) => Some(from),
                None => return false,
            },
        };

        let Some(target) = self.target_type(self.type_of(storage)).filter(|_| required.storage.in_target()) else {
            return false;
        };

        let name = self.target_name(location, storage);

        let Some(named) = self.named_storage(storage, &name) else {
            return false;
        };

        let owns_memory = named.is_owned || (loans.rules.end_changes)(target) != EndChanges::Nothing;
        let reached = self.names.may_reach(location, from, self.paths);
        let is_published = || from.is_none() && self.publishes_pointers(location);

        // What the required storage is behind the argument's own target, when its path goes on through a reference, a raw
        // pointer or a box there. Only a condition can say something about that.
        let nested = Some(&required.storage.steps[1..]).filter(|steps| steps.contains(&AccessPathStep::Target));

        if !named.is_behind() {
            if nested.is_some() {
                return false;
            }

            // An address in a value that other code may have changed or made can lead to storage whose address it got.
            let picks_up_address = |from| {
                self.gives_address_of(location, named.storage)
                    && !self.is_all_known(location, &self.leads_of(location, from))
            };

            // What owned memory a raw pointer addresses doesn't show in the storage that the pointer was made from.
            let follows_pointers = from.is_none_or(|from| (loans.rules.leads_to_pointers)(self.type_of(from)));

            return !(follows_pointers && owns_memory)
                && !self.reaches_place(loans, &reached, named.storage, location, storage)
                && !is_published()
                && !(follows_pointers && from.is_some_and(picks_up_address));
        }

        // Until a postcondition is evaluated, the declaration may have stored a borrow of what its inputs lead to.
        if self.premises.clauses.completion.is_some() {
            return false;
        }

        let Some(position) = self.input_position(named.storage) else {
            return false;
        };

        let steps = [&named.steps, nested.unwrap_or_default()].concat();

        let isolated = IsolatedStorage {
            position,
            steps: &steps,
            behind: match nested {
                // The path of a declaration doesn't tell a box from a reference.
                Some(_) => steps
                    .iter()
                    .rposition(|step| *step == AccessPathStep::Target)
                    .map_or(0, |last| last + 1),
                None => named.behind,
            },
        };

        if let Some(from) = from
            && nested.is_none()
            && (self.is_exclusive(isolated, self.type_of(from), &reached)
                || self.leads_into_body_only(location, from, by_address()))
        {
            return true;
        }

        // The term of a changed place has another value or new parts.
        let is_unchanged = || {
            let contents = self.premises.terms.observed_at(location, storage);

            // Both terms show what the body wrote there itself, and an earlier condition says nothing about that.
            let is_written = nested.is_some() && !overlay(&contents).1.is_empty();

            !contents.contains_unknown() && !is_written && contents == name
        };

        if !self.keeps_storage(location, isolated, owns_memory, is_unchanged) {
            return false;
        }

        match from {
            Some(from) => self.leads_apart(location, isolated, &self.leads_of(location, from), &reached),
            None => {
                self.is_declared(isolated, None)
                    && reached.is_empty()
                    && !is_published()
                    && !self.publishes_borrows(location)
            }
        }
    }

    /// Whether an operand only leads to storage of the body, which nothing from elsewhere can lead to. A raw pointer may
    /// lead to memory that the storage owns, or that the body got in a box.
    fn leads_into_body_only(&self, location: BodyLocation, operand: &MirOperand, by_address: bool) -> bool {
        self.target_type(self.type_of(operand))
            .is_some_and(|target| !self.can_lead(target, by_address))
            && self
                .named_storage(operand, &self.target_name(location, operand))
                .is_some_and(|named| !named.is_behind() && !(named.is_owned && by_address))
    }

    /// Whether a loan borrows storage of the body that overlaps what the operand `storage` borrows, which `named` names.
    fn reaches_place(
        &self,
        loans: &Loans<'_>,
        reached: &[LoanId],
        named: MirStorageId,
        location: BodyLocation,
        storage: &MirOperand,
    ) -> bool {
        let own = self.names.reached_at(location, storage);

        // A name can stand for what a box contained before it moved to where the operand reaches it now.
        let is_named = own.iter().any(|place| place.storage() == named);

        reached.iter().map(|loan| loans.loan(*loan).place()).any(|reached| {
            !is_named && reached.storage() == named
                || own.iter().any(|place| {
                    place.storage() == reached.storage()
                        && overlap_by_shape(place.projections(), reached.projections()) != Overlap::Apart
                })
        })
    }
}

fn argument<'call>(arguments: &[Option<&'call MirOperand>], position: u32) -> Option<&'call MirOperand> {
    usize::try_from(position)
        .ok()
        .and_then(|position| arguments.get(position).copied().flatten())
}
