use std::collections::BTreeMap;
use std::rc::Rc;

use bray_ir::{MirAsyncOperation, MirOperation, MirOperationId, MirOperationKind};

use super::changes::{MemoryChange, MemoryChangeKind, loads_memory};
use super::memory::{MemoryOrigins, extend};
use super::operations::ContractCall;
use super::origins::{Origin, Origins, is_handed_over, is_known_outside};
use crate::flow::dataflow::BodyLocation;
use crate::flow::loans::is_behind_reference;
use crate::flow::terms::TermsAt;

impl MemoryOrigins<'_, '_> {
    /// Whether an operation may take a pointer out of memory that its operands lead to.
    pub(super) fn loads_memory(&self, operation: &MirOperation) -> bool {
        match operation.kind() {
            MirOperationKind::Memory(memory) => loads_memory(memory.kind()),
            MirOperationKind::Async(
                MirAsyncOperation::CommitAwaitedCompletion { .. } | MirAsyncOperation::ResolveTask { .. },
            ) => true,
            kind => matches!(kind, MirOperationKind::Call(_)) || ContractCall::of(operation).is_some(),
        }
    }

    /// Returns some origins with those of every pointer that code can find in memory from there on.
    pub(super) fn reachable(&self, held: &HeldPointers, mut found: Origins, terms: &TermsAt<'_>) -> Origins {
        loop {
            let next = self.held_in(held, &found, terms);

            if !extend(&mut found, &next) {
                return found;
            }
        }
    }

    /// Returns some origins with those of every pointer that code can find from there on in memory that only the body has.
    /// What other memory holds has the origin of that memory.
    pub(super) fn with_held(&self, held: &HeldPointers, mut found: Origins, terms: &TermsAt<'_>) -> Origins {
        loop {
            let own = found
                .iter()
                .filter(|origin| matches!(origin, Origin::Allocation(_) | Origin::Storage(_)))
                .copied()
                .collect();

            let next = self.held_in(held, &own, terms);

            if !extend(&mut found, &next) {
                return found;
            }
        }
    }

    /// Returns the origins of the pointers that memory with these origins may hold.
    pub(super) fn held_in(&self, held: &HeldPointers, memory: &Origins, terms: &TermsAt<'_>) -> Origins {
        let mut found = held.stored_in(memory);

        for origin in memory {
            // The terms follow what the body stores in its storages and behind the references in them.
            if let Origin::Storage(path) | Origin::Reached(path) = origin {
                let place = self.premises.facts.move_paths().place(self.premises.unit.unit(), *path);

                found.extend(self.of_term(&terms.place(&place)));
            }

            // What memory from elsewhere held already is from there too. New memory holds nothing yet.
            if !matches!(origin, Origin::Allocation(_) | Origin::Storage(_)) {
                found.insert(*origin);
            }
        }

        found
    }

    /// Adds what an operation does to raw memory, given the origins of what it may leave where it writes.
    pub(super) fn add_stored(
        &mut self,
        id: MirOperationId,
        operation: &MirOperation,
        written: &Rc<Origins>,
        terms: &TermsAt<'_>,
    ) {
        let changes = self.changes(id, operation, terms);

        self.add_changes(BodyLocation::Operation(id), changes, written, terms);

        if let MirOperationKind::Store { destination, value, .. } = operation.kind()
            && is_behind_reference(destination.projections())
        {
            let stored = Rc::new(self.of_operand(value, terms));

            for memory in self.of_term(&terms.place(destination)) {
                store(&mut self.held.stored, memory, &stored);
            }
        }
    }

    /// Adds what a location does to raw memory, given the origins of what other code may leave there.
    pub(super) fn add_changes(
        &mut self,
        location: BodyLocation,
        mut changes: Vec<MemoryChange>,
        written: &Rc<Origins>,
        terms: &TermsAt<'_>,
    ) {
        for change in &mut changes {
            // Code that gets to know memory can use what the memory holds.
            change.shared = self.with_held(&self.held, std::mem::take(&mut change.shared), terms);

            let (stored, places) = match change.kind {
                MemoryChangeKind::OtherCode { .. } => {
                    change.changed = self.with_held(&self.held, std::mem::take(&mut change.changed), terms);

                    (written, &mut self.held.stored_by_calls)
                }
                // The change keeps its own set, because it outlives what is held here.
                MemoryChangeKind::Store(_) => (&Rc::new(change.shared.clone()), &mut self.held.stored),
                MemoryChangeKind::MoveOut(_) | MemoryChangeKind::End => (&Rc::default(), &mut self.held.stored),
            };

            if !stored.is_empty() {
                for memory in &change.changed {
                    store(places, *memory, stored);
                }
            }

            if !change.shared.is_subset(&self.held.shared) {
                Rc::make_mut(&mut self.held.shared).extend(&change.shared);
            }
        }

        self.changes.insert(location, changes);
    }
}

/// The pointers that some code may have stored in memory, by where a pointer to that memory came from.
type StoredPointers = BTreeMap<Origin, Rc<Origins>>;

/// The origins of what memory may hold at some point of a body. Most blocks add nothing, so they share what they hold.
#[derive(Default)]
pub(super) struct HeldPointers {
    /// What the body may have stored.
    stored: Rc<StoredPointers>,
    /// The same for the code that it called.
    stored_by_calls: Rc<StoredPointers>,
    /// The memory that other code or other memory got to know.
    shared: Rc<Origins>,
}

impl HeldPointers {
    /// Returns the origins of the pointers that something other than a store to a storage may have put in memory with
    /// these origins.
    pub(super) fn stored_in(&self, memory: &Origins) -> Origins {
        let mut found = Origins::new();

        for (place, stored) in &*self.stored {
            if memory.iter().any(|origin| origin.may_overlap(*place, &self.shared)) {
                found.extend(&**stored);
            }
        }

        for (place, stored) in &*self.stored_by_calls {
            if is_handed_over(memory, *place) {
                found.extend(&**stored);
            }
        }

        // Other code can store everything that it knows in memory that it knows.
        if is_known_outside(memory, &self.shared) {
            found.insert(Origin::Outside);
        }

        found
    }

    /// Adds what memory may hold elsewhere, and returns whether some of it is new.
    pub(super) fn extend(&mut self, other: &Self) -> bool {
        let mut is_changed = share(&mut self.shared, &other.shared);

        for (places, added) in [
            (&mut self.stored, &other.stored),
            (&mut self.stored_by_calls, &other.stored_by_calls),
        ] {
            if Rc::ptr_eq(places, added) {
                continue;
            }

            if places.is_empty() {
                *places = Rc::clone(added);
                is_changed |= !added.is_empty();

                continue;
            }

            for (memory, stored) in &**added {
                is_changed |= store(places, *memory, stored);
            }
        }

        is_changed
    }
}

/// Adds the origins of pointers stored in some memory, and returns whether some are new.
fn store(places: &mut Rc<StoredPointers>, memory: Origin, stored: &Rc<Origins>) -> bool {
    let is_known = places
        .get(&memory)
        .is_some_and(|known| Rc::ptr_eq(known, stored) || stored.is_subset(known));

    !is_known && share(Rc::make_mut(places).entry(memory).or_default(), stored)
}

/// Adds origins to others, which stay the same set as long as they can, and returns whether some are new.
pub(super) fn share(known: &mut Rc<Origins>, origins: &Rc<Origins>) -> bool {
    if Rc::ptr_eq(known, origins) || origins.is_subset(known) {
        return false;
    }

    if known.is_empty() {
        *known = Rc::clone(origins);

        return true;
    }

    extend(Rc::make_mut(known), origins)
}
