use std::collections::{HashMap, HashSet};
use std::hash::Hash;
use std::rc::Rc;

use bray_bound_tree::{CheckedMemoryOperationKind, StorageProjection};
use bray_ir::{
    MirAsyncOperation, MirBlockId, MirOperand, MirOperation, MirOperationId, MirOperationKind, MirPlace,
    MirPlaceEffect, MirProjectionKind, MirStorage, MirStorageId, MirStorageKind, MirValueOrigin,
};
use bray_symbols::{BorrowKind, TypeData, TypeId};

use super::changes::{MemoryChange, makes_pointer, reads_value};
use super::find::BodyPremises;
use super::lent::lent_operands;
use super::operations::ContractCall;
use super::origins::{Origin, Origins};
use super::stored::{HeldPointers, share};
use crate::flow::dataflow::BodyLocation;
use crate::flow::loans::{is_behind_reference, reference_depth};
use crate::flow::paths::MovePathId;
use crate::flow::terms::{BodyTerms, BodyValueName, MetEdge, TermsAt, created_parts};
use crate::flow::writes::{WriteSet, changed_operands};
use crate::{ExecutionCondition, ExecutionConditionKind};

/// The origins of the pointers in a body.
pub(super) struct MemoryOrigins<'find, 'body> {
    pub(super) premises: &'find BodyPremises<'body>,
    /// The origins of what the body's operations and merges name. What a name stands for may lead to several memories.
    names: HashMap<BodyValueName, Origins>,
    /// The origins of what the values behind some borrows lead to, without where the borrows themselves point.
    behind: HashMap<BodyValueName, Origins>,
    /// The origins of what each location may leave in the places that it writes.
    written: HashMap<BodyLocation, Rc<Origins>>,
    /// What memory may hold where the search is, and after each block.
    pub(super) held: HeldPointers,
    held_after: HashMap<MirBlockId, HeldPointers>,
    /// What each location does to raw memory.
    pub(super) changes: HashMap<BodyLocation, Vec<MemoryChange>>,
    /// The raw memory that each call can change through what it gets.
    given: HashMap<MirOperationId, Origins>,
    /// What the names that paths meet with stand for on each of the paths, by the block where they meet.
    merges: HashMap<MirBlockId, Rc<[MetEdge]>>,
    /// Whether the search has seen every name that it can follow.
    has_seen_names: bool,
}

impl<'find, 'body> MemoryOrigins<'find, 'body> {
    pub(super) fn find(premises: &'find BodyPremises<'body>) -> Self {
        let order = premises.facts.order();

        let merges = order
            .iter()
            .filter(|block| premises.facts.entry_count(**block) > 1)
            .filter_map(|block| Some((*block, premises.met_edges(*block)?)))
            .collect();

        // Only a block on the way to the end of a loop can get a name from a later one. In all others, every name comes
        // before its uses.
        let first_loop = order.iter().position(|block| premises.starts_loop(*block));

        let (before, others) = order.split_at(first_loop.unwrap_or(order.len()));

        let looping = premises
            .facts
            .leading_to(others.iter().flat_map(|block| premises.loop_ends(*block)))
            .into_iter()
            .collect::<HashSet<_>>();

        let (looping, after) = others.iter().copied().partition::<Vec<_>, _>(|block| looping.contains(block));

        let mut origins = Self {
            premises,
            names: HashMap::new(),
            behind: HashMap::new(),
            written: HashMap::new(),
            held: HeldPointers::default(),
            held_after: HashMap::new(),
            changes: HashMap::new(),
            given: HashMap::new(),
            merges,
            has_seen_names: true,
        };

        origins.add_names(before);

        origins.has_seen_names = false;
        origins.add_names(&looping);
        origins.has_seen_names = true;

        while origins.add_names(&looping) {}

        origins.add_names(&after);

        origins
    }

    /// Returns what the names that paths meet with at a block stand for on each of the paths.
    pub(super) fn merge(&self, block: MirBlockId) -> Option<&[MetEdge]> {
        self.merges.get(&block).map(|edges| &**edges)
    }

    /// Adds the origins of every name in some blocks, and returns whether some are new.
    fn add_names(&mut self, blocks: &[MirBlockId]) -> bool {
        let premises = self.premises;
        let mut changed = false;

        for block in blocks {
            let met = self
                .merge(*block)
                .into_iter()
                .flatten()
                .flat_map(|(_, values)| values)
                .filter_map(|(name, value)| match name.kind() {
                    ExecutionConditionKind::BodyValue(name, _) => Some((*name, self.of_term(value))),
                    _ => None,
                })
                .collect::<Vec<_>>();

            for (name, origins) in met {
                changed |= add(&mut self.names, name, origins);
            }

            self.held = HeldPointers::default();

            for before in premises.facts.predecessors(*block) {
                if let Some(held) = self.held_after.get(before) {
                    self.held.extend(held);
                }
            }

            premises.terms.visit_block(*block, |location, terms| match location {
                BodyLocation::Operation(id) => {
                    changed |= self.add_operation(id, premises.operation(id), terms);
                }
                BodyLocation::Terminator(block) => {
                    let terminator = premises.block(block).terminator().kind();

                    if let Some(change) = self.change_between(terminator, terms) {
                        let written = change.changed.iter().copied().chain([Origin::Outside]).collect();

                        self.add_changes(location, vec![change], &Rc::new(written), terms);
                    }
                }
            });

            changed |= self.held_after.entry(*block).or_default().extend(&self.held);
        }

        changed
    }

    /// Returns the variables of the body that some pointer in it leads to.
    pub(super) fn addressed(&self) -> Origins {
        self.names
            .values()
            .flatten()
            .filter(|origin| matches!(origin, Origin::Storage(_)))
            .copied()
            .collect()
    }

    /// Whether a value of a type may lead to raw memory.
    pub(super) fn leads_to_memory(&self, ty: TypeId) -> bool {
        !self.premises.trusted.pointer_free.contains(&ty)
    }

    /// Whether a pointer is the address of a storage of the body, or of a place that an input borrows.
    pub(super) fn is_lent(&self, pointer: &ExecutionCondition) -> bool {
        match pointer.kind() {
            ExecutionConditionKind::BodyValue(BodyValueName::Address(path) | BodyValueName::Borrow(path), _) => {
                matches!(self.reached(*path), Origin::Reached(_))
            }
            ExecutionConditionKind::BodyValue(
                BodyValueName::ReborrowAddress(operation) | BodyValueName::Reborrow(operation),
                _,
            ) => {
                let place = self.premises.terms.borrowed_place(*operation);
                let paths = self.premises.facts.move_paths();

                let (storage, projections) = paths.named(place.storage(), place.projections());

                if is_behind_reference(&projections) {
                    self.is_borrowed_by_input(place)
                } else {
                    matches!(self.reached(paths.root(storage)), Origin::Reached(_))
                }
            }
            _ => false,
        }
    }

    /// Whether a place lies directly behind a reference that the body got as an input and never replaces.
    fn is_borrowed_by_input(&self, place: &MirPlace) -> bool {
        let Some((reference, inner)) = place.projections().split_first() else {
            return false;
        };

        *reference.kind() == MirProjectionKind::Dereference
            && !is_behind_reference(inner)
            && self.premises.kept_inputs().contains(&place.storage())
    }

    /// Whether a term names atomic or guarded storage through a shared borrow of memory that the body doesn't have
    /// alone. Other code that has a shared borrow of the same place can change it.
    pub(super) fn shares_changes(&self, term: &ExecutionCondition, ty: TypeId) -> bool {
        let types = self.premises.groups.types();

        // The term itself, or the value that it is a part of, is the shared borrow.
        let (borrow, changed) = match self.premises.constants.type_data(ty) {
            TypeData::Borrow { kind: BorrowKind::Shared, target } => (term, *target),
            TypeData::Borrow { .. } => return false,
            _ => {
                let mut whole = term;

                loop {
                    let ExecutionConditionKind::Projection(_, inner) = whole.kind() else {
                        return false;
                    };

                    whole = inner;

                    if types
                        .type_of(whole)
                        .is_some_and(|ty| self.borrow_kind(ty) == Some(BorrowKind::Shared))
                    {
                        break (whole, ty);
                    }
                }
            }
        };

        if self.premises.trusted.unchanged_through_shared.contains(&changed) {
            return false;
        }

        // What the body borrows from its own storages, only the body has.
        let reached = self.of_term(borrow);

        reached.is_empty()
            || reached
                .iter()
                .any(|origin| !matches!(origin, Origin::Storage(_) | Origin::Allocation(_)))
    }

    /// Returns the origins of the pointers that a term leads to.
    pub(super) fn of_term(&self, term: &ExecutionCondition) -> Origins {
        let mut origins = Origins::new();

        self.add_term(term, &mut origins);

        origins
    }

    fn add_term(&self, term: &ExecutionCondition, into: &mut Origins) {
        if let ExecutionConditionKind::Constructed(value, parts) = term.kind() {
            // A value that the body made holds only what its parts hold, once each part that it made has its own term.
            if !self.is_made_of(value, parts.iter().map(|(part, _)| *part)) {
                self.add_term(value, into);
            }

            for (_, held) in parts.iter() {
                // A number copied from somewhere doesn't lead there.
                let leads_nowhere = self
                    .premises
                    .groups
                    .types()
                    .type_of(held)
                    .is_some_and(|ty| !self.leads_to_memory(ty) && self.borrow_kind(ty).is_none());

                if !leads_nowhere {
                    self.add_term(held, into);
                }
            }

            return;
        }

        if let ExecutionConditionKind::BodyValue(name, ty) | ExecutionConditionKind::BodyOwner(name, ty) = term.kind()
            && (self.leads_to_memory(*ty) || self.borrow_kind(*ty).is_some())
        {
            self.add_name(*name, into);
        }

        for child in term.children() {
            self.add_term(child, into);
        }
    }

    /// Whether a value is one that an operation of the body made with no other parts than these.
    fn is_made_of(&self, value: &ExecutionCondition, parts: impl Iterator<Item = StorageProjection> + Clone) -> bool {
        let value = match value.kind() {
            ExecutionConditionKind::Tagged(_, value) => value,
            _ => value,
        };

        let ExecutionConditionKind::BodyValue(BodyValueName::Value(value), _) = value.kind() else {
            return false;
        };

        let MirValueOrigin::Operation(operation) = self
            .premises
            .unit
            .value(*value)
            .expect("a named value belongs to its body")
            .origin()
        else {
            return false;
        };

        let made = created_parts(self.premises.operation(operation));

        !made.is_empty() && made.iter().all(|made| parts.clone().any(|part| part == *made))
    }

    fn add_name(&self, name: BodyValueName, into: &mut Origins) {
        let paths = self.premises.facts.move_paths();

        match name {
            BodyValueName::Value(_) | BodyValueName::Written(..) | BodyValueName::Joined(..) => {
                let is_followed = self.premises.terms.definition(name).is_none_or(|block| {
                    self.premises.facts.entry_count(block) <= 1 || self.merges.contains_key(&block)
                });

                let origins = match name {
                    BodyValueName::Written(location, _) => self.written.get(&location).map(|origins| &**origins),
                    name => self.names.get(&name),
                };

                match origins {
                    Some(origins) => into.extend(origins),
                    None if is_followed && !self.has_seen_names => {}
                    None => {
                        into.insert(Origin::Anywhere);
                    }
                }
            }
            BodyValueName::Entry(path) | BodyValueName::MovedInput(path) => {
                into.insert(self.reached(path));
            }
            BodyValueName::Borrow(path) | BodyValueName::Address(path) => {
                into.insert(match self.reached(path) {
                    Origin::Reached(root) => Origin::Storage(root),
                    outside => outside,
                });
            }
            BodyValueName::Reborrow(operation) | BodyValueName::ReborrowAddress(operation) => {
                let place = self.premises.terms.borrowed_place(operation);

                let (storage, projections) = paths.named(place.storage(), place.projections());

                into.insert(match self.reached(paths.root(storage)) {
                    Origin::Reached(root) if !is_behind_reference(&projections) => Origin::Storage(root),
                    // The storage only says where the first reference leads, and another one behind it can lead elsewhere.
                    _ if reference_depth(&projections) > 1 => Origin::Anywhere,
                    reached => reached,
                });
            }
            // An index leads nowhere.
            BodyValueName::AnyIndex => {}
            BodyValueName::Unused(_) | BodyValueName::Inside { .. } => {
                into.insert(Origin::Outside);
            }
        }
    }

    /// Returns the origin of what a path of the body leads to.
    fn reached(&self, path: MovePathId) -> Origin {
        let paths = self.premises.facts.move_paths();
        let storage = paths.place(self.premises.unit.unit(), path).storage();

        if self.is_static(storage) {
            Origin::Outside
        } else {
            Origin::Reached(paths.root(storage))
        }
    }

    pub(super) fn is_static(&self, storage: MirStorageId) -> bool {
        let storage = self.premises.unit.storage(storage).expect("a place belongs to its body");

        matches!(storage.kind(), MirStorageKind::Static(_) | MirStorageKind::NativeStatic(_))
    }

    pub(super) fn of_operand(&self, operand: &MirOperand, terms: &TermsAt<'_>) -> Origins {
        let mut origins = self.of_term(&terms.operand(operand));

        origins.extend(self.of_values(operand, terms));

        origins
    }

    /// Returns the origins of the pointers in an operand and in what it borrows, without the storage that it borrows.
    pub(super) fn of_values(&self, operand: &MirOperand, terms: &TermsAt<'_>) -> Origins {
        if !self.leads_to_memory(self.type_of(operand)) {
            return Origins::new();
        }

        let observed = terms.observed(operand);

        let behind = match observed.kind() {
            ExecutionConditionKind::BodyValue(name, _) => self.behind.get(name),
            _ => None,
        };

        behind.map_or_else(|| self.of_term(&observed), Origins::clone)
    }

    /// Returns the origins of the memory that code can change because it gets an operand. A shared borrow lets nobody
    /// replace what it borrows by a value of another type.
    pub(super) fn changed_through(&self, operand: &MirOperand, terms: &TermsAt<'_>) -> Origins {
        if self.borrow_kind(self.type_of(operand)) == Some(BorrowKind::Shared) {
            self.of_values(operand, terms)
        } else {
            self.of_operand(operand, terms)
        }
    }

    fn type_of(&self, operand: &MirOperand) -> TypeId {
        self.premises
            .unit
            .operand_type(operand)
            .expect("an operand belongs to its body")
    }

    pub(super) fn borrow_kind(&self, ty: TypeId) -> Option<BorrowKind> {
        match self.premises.constants.type_data(ty) {
            TypeData::Borrow { kind, .. } => Some(*kind),
            _ => None,
        }
    }

    pub(super) fn of_operands<'a>(
        &self,
        operands: impl IntoIterator<Item = &'a MirOperand>,
        terms: &TermsAt<'_>,
    ) -> Origins {
        operands
            .into_iter()
            .flat_map(|operand| self.of_operand(operand, terms))
            .collect()
    }

    /// Adds the origins of what an operation results in and of what it leaves in the places that it writes.
    fn add_operation(&mut self, id: MirOperationId, operation: &MirOperation, terms: &TermsAt<'_>) -> bool {
        let allocated = match (operation.kind(), operation.result()) {
            (MirOperationKind::Memory(memory), Some(result)) => match memory.kind() {
                CheckedMemoryOperationKind::Allocate | CheckedMemoryOperationKind::RawAllocate => {
                    Some(Origin::Allocation(result))
                }
                CheckedMemoryOperationKind::FromExposedAddress { .. } => Some(Origin::Outside),
                _ => None,
            },
            _ => None,
        };

        // An awaited call leaves its result where the body takes the outcome of its frame. The frame holds what the call
        // got.
        let awaited = match operation.kind() {
            MirOperationKind::Async(MirAsyncOperation::CommitAwaitedCompletion { .. }) => self
                .premises
                .awaited
                .get(&self.premises.facts.block(BodyLocation::Operation(id)))
                .and_then(|frame| self.premises.operation(*frame).result())
                .map(|frame| self.names.get(&BodyValueName::Value(frame)).cloned().unwrap_or_default()),
            _ => None,
        };

        let (written, result) = if let Some(origin) = allocated {
            (Origins::from([origin]), Origins::from([origin]))
        } else if let Some(frame) = awaited {
            (frame.clone(), frame)
        } else {
            let kind = operation.kind();

            // What the call promises about a pointer that it left in an input can speak of what the call was only lent.
            let stores_pointer = self.premises.promises_stored_pointer(operation);

            // A raw memory operation never leaves the address of what it borrows in there.
            let lent = match kind {
                MirOperationKind::Memory(memory)
                    if !matches!(memory.kind(), CheckedMemoryOperationKind::InlineAssembly { .. }) =>
                {
                    memory
                        .operands()
                        .iter()
                        .filter(|operand| self.borrow_kind(self.type_of(operand)).is_some())
                        .collect()
                }
                _ => lent_operands(self.premises.terms, kind, |_, _| !stores_pointer),
            };

            let mut written = self.of_kept(kind, &lent, terms);

            let mut result = self.of_kept(
                kind,
                &lent_operands(self.premises.terms, kind, |declared, kept| declared.lists_borrows && !kept),
                terms,
            );

            // A borrow of a place of the body leads to its storage, also where an index chosen at run time leaves the
            // borrow without a name of its own.
            if let MirOperationKind::Borrow { place, .. } = kind
                && !is_behind_reference(place.projections())
            {
                let paths = self.premises.facts.move_paths();

                result.insert(match self.reached(paths.root(place.storage())) {
                    Origin::Reached(root) => Origin::Storage(root),
                    outside => outside,
                });
            }

            if self.premises.terms.uses_outside(id) {
                let outside = given_memory(self.premises.terms, id, operation)
                    .into_iter()
                    .chain([Origin::Outside])
                    .collect::<Origins>();

                written.extend(&outside);
                result.extend(outside);
            }

            (written, result)
        };

        let (written, result) = match operation.kind() {
            // A value that the body reads leads to what the memory holds, and not to the memory itself.
            MirOperationKind::Memory(memory) if reads_value(memory.kind()) => {
                let held = self.held_in(&self.held, &self.of_operand(&memory.operands()[0], terms), terms);

                (held.clone(), held)
            }
            // A pointer leads to a place, and what the place holds is up to who reads it.
            MirOperationKind::Memory(memory) if makes_pointer(memory.kind()) => {
                let pointed = self.of_term(&terms.operand(&memory.operands()[0]));

                (pointed.clone(), pointed)
            }
            // Code can keep what it finds in memory, also where it can't keep the borrow that leads there.
            _ if self.loads_memory(operation) => {
                let memory = self.of_uses(operation.kind(), |operand| self.of_operand(operand, terms), terms);
                let stored = self.held.stored_in(&memory);

                (
                    self.reachable(&self.held, &written | &stored, terms),
                    self.reachable(&self.held, &result | &stored, terms),
                )
            }
            _ => (written, result),
        };

        let given = self.given_to_call(id, operation.kind(), terms);

        if !given.is_empty() {
            self.given.insert(id, given);
        }

        let written = Rc::new(written);

        self.add_stored(id, operation, &written, terms);

        let mut changed = false;

        if let Some(value) = operation.result() {
            let name = BodyValueName::Value(value);

            // A call that changes nothing leaves no new pointer in what the borrow that it returns leads to.
            if matches!(operation.kind(), MirOperationKind::Call(_))
                && self.changes_nothing(id, operation.kind(), terms)
                && self
                    .premises
                    .unit
                    .value(value)
                    .is_some_and(|value| self.borrow_kind(value.ty()).is_some())
            {
                let mut behind = self.of_uses(operation.kind(), |operand| self.of_values(operand, terms), terms);

                if result.contains(&Origin::Outside) {
                    behind.insert(Origin::Outside);
                }

                changed |= add(&mut self.behind, name, behind);
            }

            changed |= add(&mut self.names, name, result);
        }

        changed | share(self.written.entry(BodyLocation::Operation(id)).or_default(), &written)
    }

    /// Returns the origins of what can still lead to memory after an operation that can't keep the borrows in `lent`.
    /// What such a borrow leads to holds pointers that the operation can keep.
    fn of_kept(&self, operation: &MirOperationKind, lent: &[&MirOperand], terms: &TermsAt<'_>) -> Origins {
        self.of_uses(
            operation,
            |operand| {
                if lent.contains(&operand) {
                    self.of_values(operand, terms)
                } else {
                    self.of_operand(operand, terms)
                }
            },
            terms,
        )
    }

    /// Returns the origins of what the operands and the places of an operation lead to.
    pub(super) fn of_uses(
        &self,
        operation: &MirOperationKind,
        of_operand: impl Fn(&MirOperand) -> Origins,
        terms: &TermsAt<'_>,
    ) -> Origins {
        let mut origins = Origins::new();

        operation.for_each_operand(|operand| origins.extend(of_operand(operand)));

        let accessed = match operation {
            MirOperationKind::Memory(memory) => memory.accessed(),
            _ => None,
        };

        operation.for_each_place_effect(|storage, projections, effect| {
            let is_accessed =
                accessed.is_some_and(|place| place.storage() == storage && place.projections() == projections);

            // The operands are already counted. Only a raw memory access also takes values from another place.
            if matches!(effect, MirPlaceEffect::Read | MirPlaceEffect::Move) && !is_accessed {
                return;
            }

            let Some(ty) = projections
                .last()
                .map(|projection| projection.result_type())
                .or_else(|| self.premises.unit.storage(storage).map(|storage| storage.ty()))
            else {
                return;
            };

            if self.leads_to_memory(ty) {
                let place = MirPlace::new(storage, projections.iter().cloned(), ty);

                origins.extend(self.of_term(&terms.place(&place)));
            }
        });

        origins
    }

    /// Whether the other code that an operation runs can change nothing that it gets.
    fn changes_nothing(&self, id: MirOperationId, operation: &MirOperationKind, terms: &TermsAt<'_>) -> bool {
        let writes = self.premises.terms.other_code(id);

        writes.is_nothing() || !writes.reaches_outside() && self.changed_by_inputs(writes, operation, terms).is_empty()
    }

    /// Returns the origins of the memory that a call with a limited write set can change through its inputs.
    pub(super) fn changed_by_inputs(&self, writes: &WriteSet, call: &MirOperationKind, terms: &TermsAt<'_>) -> Origins {
        let mut changed = Origins::new();

        writes.for_each_operand(call, |operand, _| {
            if writes.passes_shared_borrows() || self.borrow_kind(self.type_of(operand)) != Some(BorrowKind::Shared) {
                changed.extend(self.changed_through(operand, terms));
            }
        });

        changed
    }

    /// Returns the origins of the raw memory that a call with a limited write set can change through what it gets, also
    /// through pointers that lie in memory. The loans tell what the call changes through a borrow itself.
    fn given_to_call(&self, id: MirOperationId, call: &MirOperationKind, terms: &TermsAt<'_>) -> Origins {
        let writes = self.premises.terms.other_code(id);
        let mut given = Origins::new();

        if matches!(call, MirOperationKind::Memory(_)) || writes.is_unlimited() {
            return given;
        }

        writes.for_each_operand(call, |operand, _| {
            let ty = self.type_of(operand);

            if !writes.passes_shared_borrows() && !self.premises.trusted.kept_by_const.contains(&ty) {
                given.extend(self.of_values(operand, terms));
            } else if writes.passes_shared_borrows() && self.leads_to_memory(ty) {
                given.extend(self.changed_through(operand, terms));
            }
        });

        self.with_held(&self.held, given, terms)
    }

    /// Whether the raw memory that an operation changes belongs to the body or to what a write set has.
    pub(super) fn stays_within(&self, permitted: &WriteSet, id: MirOperationId) -> bool {
        let kind = self.premises.operation(id).kind();

        let changed = self.premises.terms.at(BodyLocation::Operation(id), |terms| match kind {
            // The loans tell what an operation changes through a borrow.
            MirOperationKind::Memory(memory) => changed_operands(memory)
                .filter(|(_, ty)| self.borrow_kind(*ty).is_none())
                .flat_map(|(operand, _)| self.of_operand(operand, terms))
                .collect(),
            _ => self.given.get(&id).cloned().unwrap_or_default(),
        });

        changed.iter().all(|origin| match origin {
            Origin::Allocation(_) | Origin::Storage(_) => true,
            Origin::Reached(path) => {
                let place = self.premises.facts.move_paths().place(self.premises.unit.unit(), *path);

                match self.premises.unit.storage(place.storage()).map(MirStorage::kind) {
                    Some(MirStorageKind::Parameter(position)) => permitted.includes(*position),
                    Some(kind) => kind
                        .static_reference()
                        .is_some_and(|reference| permitted.includes_static(reference, place.projections())),
                    None => false,
                }
            }
            Origin::Given(_) | Origin::Outside => permitted.includes_external(),
            Origin::Anywhere => false,
        })
    }
}

/// Adds origins to those of a key, and returns whether some are new.
fn add<Key: Eq + Hash>(into: &mut HashMap<Key, Origins>, key: Key, origins: Origins) -> bool {
    extend(into.entry(key).or_default(), &origins)
}

/// Adds origins to others, and returns whether some are new.
pub(super) fn extend(known: &mut Origins, origins: &Origins) -> bool {
    let before = known.len();

    known.extend(origins);

    known.len() > before
}

/// Returns the origin of the memory that a call may give to the body with its result. Code outside the body may know
/// the memory too, unless the call or the type of its result says that the body owns it.
pub(super) fn given_memory(terms: &BodyTerms<'_>, id: MirOperationId, operation: &MirOperation) -> Option<Origin> {
    ContractCall::of(operation)?;

    operation.result().filter(|_| terms.uses_outside(id)).map(Origin::Given)
}
