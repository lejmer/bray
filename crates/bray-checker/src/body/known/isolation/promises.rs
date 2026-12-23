use bray_diagnostics::DiagnosticOwnedInputChange;
use bray_ir::{MirOperand, MirPlace};
use bray_symbols::TypeId;

use super::evidence::{IsolatedStorage, Leads};
use super::storage::Isolations;
use crate::body::completion::{changed_inputs, completion_at};
use crate::body::dataflow::BodyLocation;
use crate::body::escapes::EntryPaths;
use crate::body::known::find::BodyPremises;
use crate::body::loans::{DeclaredIsolation, EndChanges, InputPath};
use crate::body::terms::BodyTerms;

impl BodyPremises<'_> {
    /// Returns the `isolated(...)` postconditions of the body's declaration that don't hold wherever the body completes
    /// normally, as far as the body shows. When there are `paths`, only the completions on them count.
    pub(in crate::body) fn unproven_isolation_promises(&self, paths: Option<&EntryPaths>) -> Vec<DeclaredIsolation> {
        let promised = self.terms.loans().rules.body.map_or(&[][..], |declared| &declared.isolated);

        if promised.is_empty() {
            return Vec::new();
        }

        let isolations = Isolations::new(self, paths);
        let changed = changed_inputs(self.unit, self.facts, self.constants, isolations.unreached());

        let completions = self
            .facts
            .order()
            .iter()
            .filter(|block| isolations.is_reached(**block))
            .flat_map(|block| {
                let operations = self.block(*block).operations().iter();

                operations
                    .map(|operation| BodyLocation::Operation(*operation))
                    .chain([BodyLocation::Terminator(*block)])
            })
            .filter(|location| completion_at(self.unit, *location).is_some())
            .collect::<Vec<_>>();

        // Callers read the paths from the inputs that they passed. The references of an input that the body owns stay what
        // they were for the caller.
        let names_passed = |path: &InputPath| {
            isolations.target_type(isolations.input_type(path.position)).is_none()
                || changed.get(&path.position) != Some(&DiagnosticOwnedInputChange::Changed)
        };

        promised
            .iter()
            .filter(|promise| {
                let holds = |location: &BodyLocation| {
                    names_passed(&promise.storage)
                        && promise.from.as_ref().is_none_or(names_passed)
                        && isolations.is_established(*location, promise)
                };

                !completions.iter().all(holds)
            })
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

        let from = promise.from.as_ref();

        if from.is_some_and(|from| !self.loans().carries_borrows(self.input_type(from.position))) {
            return true;
        }

        let storage = IsolatedStorage {
            position: promise.storage.position,
            steps: &promise.storage.steps,
        };

        if promise.leads_to_itself() {
            return false;
        }

        let operand = from
            .and_then(|from| self.input_storage(from.position))
            .map(|storage| MirOperand::Move(MirPlace::new(storage, [], self.storage_type(storage))));

        let reached = self.names.may_reach(location, operand.as_ref(), self.paths);

        let leads = from.map(|from| (from, self.leads_at(location, from.position)));

        if let Some((_, leads)) = &leads {
            if self.changes_owned(location, leads.ty) {
                return false;
            }

            if self.is_exclusive(storage, leads.ty, &reached) {
                return true;
            }
        }

        let owns_memory = self
            .target_type(self.input_type(storage.position))
            .is_some_and(|target| (self.loans().rules.end_changes)(target) != EndChanges::Nothing);

        let is_unchanged = || self.is_as_at_start(&self.leads_at(location, storage.position), storage.position);

        if !self.keeps_storage(location, storage, owns_memory, is_unchanged) {
            return false;
        }

        let Some((from, leads)) = leads else {
            return reached.is_empty()
                && self.is_declared(storage, None)
                && !self.publishes_pointers(location)
                && !self.publishes_borrows(location);
        };

        // A condition about a part of an input says nothing about what the body moves there from the rest of the input.
        let keeps_part = !from.is_input()
            && self.is_as_at_start(&leads, from.position)
            && self.shows_borrows(location, leads.ty)
            && self.is_declared(storage, Some(from));

        keeps_part || self.leads_apart(location, storage, &leads, &reached)
    }

    /// Whether everything that terms say about an input is as it was when the body started.
    fn is_as_at_start(&self, leads: &Leads, position: u32) -> bool {
        !leads.contents.contains_unknown() && leads.contents == self.entry_of(self.premises.terms, position)
    }

    /// Whether the body may have stored a borrow behind a reference in an input that it owns. The input can be gone by
    /// then, so no term says what its references lead to.
    fn changes_owned(&self, location: BodyLocation, ty: TypeId) -> bool {
        self.target_type(ty).is_none()
            && (self.loans().rules.leads_to_borrows)(ty)
            && self.changes_targets(location, &|ty| self.loans().carries_borrows(ty))
    }

    /// Returns what an input leads to at a location. An input that the body owns can be gone by then, so it counts as it
    /// was when the body started.
    fn leads_at(&self, location: BodyLocation, position: u32) -> Leads {
        let ty = self.input_type(position);

        let read = |terms: &BodyTerms<'_>| match self.input_storage(position) {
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
