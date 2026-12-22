use bray_ir::{MirOperand, MirPlace};

use super::evidence::{IsolatedStorage, Leads};
use super::storage::Isolations;
use crate::body::completion::completion_at;
use crate::body::dataflow::BodyLocation;
use crate::body::known::find::BodyPremises;
use crate::body::loans::{DeclaredIsolation, EndChanges};

impl BodyPremises<'_> {
    /// Returns the `isolated(...)` postconditions of the body's declaration that don't hold wherever the body completes
    /// normally, as far as the body shows.
    pub(in crate::body) fn unproven_isolation_promises(&self) -> Vec<DeclaredIsolation> {
        let promised = self.terms.loans().rules.body.map_or(&[][..], |declared| &declared.isolated);

        if promised.is_empty() {
            return Vec::new();
        }

        let isolations = Isolations::new(self);

        let completions = self
            .facts
            .order()
            .iter()
            .flat_map(|block| {
                let operations = self.block(*block).operations().iter();

                operations
                    .map(|operation| BodyLocation::Operation(*operation))
                    .chain([BodyLocation::Terminator(*block)])
            })
            .filter(|location| completion_at(self.unit, *location).is_some())
            .collect::<Vec<_>>();

        promised
            .iter()
            .filter(|promise| !completions.iter().all(|location| isolations.is_established(*location, promise)))
            .cloned()
            .collect()
    }
}

impl Isolations<'_, '_> {
    /// Whether a postcondition holds where the body completes. The check of the body's loans already found that the body
    /// itself stores no borrow of the storage there, so this is about what the declaration's inputs already led to and
    /// about values whose origin the loans don't tell.
    fn is_established(&self, location: BodyLocation, promise: &DeclaredIsolation) -> bool {
        // The storage of an input itself is gone when the body completes.
        if promise.storage.is_input() {
            return true;
        }

        let storage = IsolatedStorage {
            position: promise.storage.position,
            steps: &promise.storage.steps,
        };

        let from = promise.from.as_ref();

        if from.is_some_and(|from| !self.loans().carries_borrows(self.input_type(from.position))) {
            return true;
        }

        let operand = from
            .and_then(|from| self.input_storage(from.position))
            .map(|storage| MirOperand::Move(MirPlace::new(storage, [], self.storage_type(storage))));

        let reached = self.names.may_reach(location, operand.as_ref());

        if from.is_some_and(|from| self.is_exclusive(storage, self.input_type(from.position), &reached)) {
            return true;
        }

        let keeps_storage = self
            .target_type(self.input_type(storage.position))
            .is_some_and(|target| (self.loans().rules.end_changes)(target) == EndChanges::Nothing)
            || self.leads_at(location, storage.position).contents
                == self.entry_of(self.premises.terms, storage.position);

        if !keeps_storage {
            return false;
        }

        let Some(from) = from else {
            return reached.is_empty() && self.is_declared(storage, None);
        };

        let leads = self.leads_at(location, from.position);

        let is_unchanged = leads.places == self.entry_of(self.place_terms(leads.ty), from.position)
            && leads.contents == self.entry_of(self.premises.terms, from.position);

        // A condition about a part of an input says nothing about what the body moves there from the rest of the input.
        if !from.steps.is_empty() && is_unchanged && self.is_declared(storage, Some(from)) {
            return true;
        }

        self.leads_apart(location, storage, &leads, &reached)
    }

    /// Returns what an input leads to at a location. An input that the body owns can be gone by then, so it counts as it
    /// was when the body started.
    fn leads_at(&self, location: BodyLocation, position: u32) -> Leads {
        let ty = self.input_type(position);

        let read = |terms: &crate::body::terms::BodyTerms<'_>| match self.input_storage(position) {
            Some(storage) if self.target_type(ty).is_some() => {
                terms.at(location, |terms| terms.place(&MirPlace::new(storage, [], ty)))
            }
            _ => self.entry_of(terms, position),
        };

        Leads {
            ty,
            places: read(self.place_terms(ty)),
            contents: read(self.premises.terms),
        }
    }
}
