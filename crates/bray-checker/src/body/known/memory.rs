use std::collections::{BTreeSet, HashMap};
use std::hash::Hash;

use bray_bound_tree::{CheckedMemoryOperationKind, StorageProjection};
use bray_ir::{
    MirAsyncOperation, MirBlockId, MirMemoryOperation, MirOperand, MirOperation, MirOperationId, MirOperationKind,
    MirPlace, MirPlaceEffect, MirStorage, MirStorageId, MirStorageKind, MirTerminatorKind, MirValueId, MirValueOrigin,
};
use bray_symbols::{BorrowKind, TypeData, TypeId};

use super::find::BodyPremises;
use super::lent::lent_operands;
use super::operations::ContractCall;
use super::paths::MetEdge;
use crate::body::dataflow::BodyLocation;
use crate::body::loans::is_behind_reference;
use crate::body::paths::MovePathId;
use crate::body::terms::{BodyTerms, BodyValueName, TermsAt, created_parts, evaluates_default};
use crate::body::writes::{WriteSet, changed_operands};
use crate::{ExecutionCondition, ExecutionConditionKind};

/// Where a body got a pointer to raw memory, which says what can reach the memory besides the pointer.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub(super) enum Origin {
    /// The body allocated the memory.
    Allocation(MirValueId),
    /// A call gave the memory to the body with this result. Code outside the body may know it too, unless the call
    /// promises that the body owns it.
    Given(MirValueId),
    /// The memory is a storage of the body itself.
    Storage(MovePathId),
    /// What a storage held when the body started, or got from other code, leads to the memory.
    Reached(MovePathId),
    /// Code outside the body may know the memory.
    Outside,
    /// The memory may be any other memory, because the check doesn't follow which pointer this is.
    Anywhere,
}

impl Origin {
    /// Whether only the body can reach the memory, when nothing in `shared` is handed to other code.
    fn is_private(self, shared: &Origins) -> bool {
        matches!(self, Self::Allocation(_) | Self::Storage(_)) && !shared.contains(&self)
    }
}

/// Whether a pointer to some memory was made from a pointer that other code got. Other code changes only what it
/// reaches through the pointers that it got, even where another pointer leads to the same memory.
pub(super) fn is_handed_over(memory: &Origins, handed: &Origins) -> bool {
    !memory.is_disjoint(handed)
        || !memory.is_empty() && handed.contains(&Origin::Anywhere)
        || !handed.is_empty() && memory.contains(&Origin::Anywhere)
}

/// Whether two pointers may lead to the same memory, after the body has handed `shared` to other code.
pub(super) fn may_overlap(left: &Origins, right: &Origins, shared: &Origins) -> bool {
    left.iter().any(|left| {
        right.iter().any(|right| {
            left == right
                || [left, right].contains(&&Origin::Anywhere)
                || !left.is_private(shared) && !right.is_private(shared)
        })
    })
}

/// Whether code outside the body may know memory, after the body has handed `shared` to other code.
pub(super) fn is_known_outside(origins: &Origins, shared: &Origins) -> bool {
    origins
        .iter()
        .any(|origin| matches!(origin, Origin::Outside | Origin::Anywhere) || shared.contains(origin))
}

pub(super) type Origins = BTreeSet<Origin>;

/// What an operation does to raw memory.
pub(super) struct MemoryChange {
    pub(super) kind: MemoryChangeKind,
    /// The memory that it changes.
    pub(super) changed: Origins,
    /// The memory that other code or other memory knows afterwards.
    pub(super) shared: Origins,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum MemoryChangeKind {
    /// Other code runs with the memory, and may do anything with it. `outside` says whether it may also do anything with
    /// memory that code outside the body knows.
    OtherCode {
        outside: bool,
    },
    /// Code that owns the memory may end it.
    End,
    /// Values move out of the memory.
    MoveOut,
    /// Values of this type are stored in the memory.
    Store(TypeId),
}

/// The origins of the pointers in a body.
pub(super) struct MemoryOrigins<'find, 'body> {
    premises: &'find BodyPremises<'body>,
    /// The origins of what the body's operations and merges name. What a name stands for may lead to several memories.
    names: HashMap<BodyValueName, Origins>,
    /// The origins of what the values behind some borrows lead to, without where the borrows themselves point.
    behind: HashMap<BodyValueName, Origins>,
    /// The origins of what each location may leave in the places that it writes.
    written: HashMap<BodyLocation, Origins>,
    /// What the names that paths meet with stand for on each of the paths, by the block where they meet.
    merges: HashMap<MirBlockId, Vec<MetEdge>>,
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

        // Without loops, every name comes before its uses.
        let has_loops = order.iter().any(|block| premises.starts_loop(*block));

        let mut origins = Self {
            premises,
            names: HashMap::new(),
            behind: HashMap::new(),
            written: HashMap::new(),
            merges,
            has_seen_names: !has_loops,
        };

        while origins.add_names() && has_loops {
            origins.has_seen_names = true;
        }

        origins
    }

    /// Returns what the names that paths meet with at a block stand for on each of the paths.
    pub(super) fn merge(&self, block: MirBlockId) -> Option<&[MetEdge]> {
        self.merges.get(&block).map(Vec::as_slice)
    }

    /// Adds the origins of every name in the body, and returns whether some are new.
    fn add_names(&mut self) -> bool {
        let premises = self.premises;
        let mut changed = false;

        for block in premises.facts.order() {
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

            premises.terms.visit_block(*block, |location, terms| {
                if let BodyLocation::Operation(id) = location {
                    changed |= self.add_operation(id, premises.operation(id), terms);
                }
            });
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
                self.add_term(held, into);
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
                    BodyValueName::Written(location, _) => self.written.get(&location),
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
            BodyValueName::Entry(path) => {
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

                into.insert(self.reached(paths.root(place.storage())));
            }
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

    fn is_static(&self, storage: MirStorageId) -> bool {
        let storage = self.premises.unit.storage(storage).expect("a place belongs to its body");

        matches!(storage.kind(), MirStorageKind::Static(_) | MirStorageKind::NativeStatic(_))
    }

    fn of_operand(&self, operand: &MirOperand, terms: &TermsAt<'_>) -> Origins {
        let mut origins = self.of_term(&terms.operand(operand));

        origins.extend(self.of_values(operand, terms));

        origins
    }

    /// Returns the origins of the pointers in an operand and in what it borrows, without the storage that it borrows.
    fn of_values(&self, operand: &MirOperand, terms: &TermsAt<'_>) -> Origins {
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
    fn changed_through(&self, operand: &MirOperand, terms: &TermsAt<'_>) -> Origins {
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

    fn borrow_kind(&self, ty: TypeId) -> Option<BorrowKind> {
        match self.premises.constants.type_data(ty) {
            TypeData::Borrow { kind, .. } => Some(*kind),
            _ => None,
        }
    }

    fn of_operands<'a>(&self, operands: impl IntoIterator<Item = &'a MirOperand>, terms: &TermsAt<'_>) -> Origins {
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

            let mut written =
                self.of_kept(kind, &lent_operands(self.premises.terms, kind, |_, _| !stores_pointer), terms);

            let mut result = self.of_kept(
                kind,
                &lent_operands(self.premises.terms, kind, |declared, kept| declared.lists_borrows && !kept),
                terms,
            );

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

        changed | add(&mut self.written, BodyLocation::Operation(id), written)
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
    fn of_uses(
        &self,
        operation: &MirOperationKind,
        of_operand: impl Fn(&MirOperand) -> Origins,
        terms: &TermsAt<'_>,
    ) -> Origins {
        let mut origins = Origins::new();

        operation.for_each_operand(|operand| origins.extend(of_operand(operand)));

        let is_access = matches!(operation, MirOperationKind::Memory(_));

        operation.for_each_place_effect(|storage, projections, effect| {
            // The operands are already counted. Only a raw memory access also takes values from another place.
            if matches!(effect, MirPlaceEffect::Read | MirPlaceEffect::Move) && !is_access {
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

    /// Returns what an operation does to raw memory.
    pub(super) fn changes(
        &self,
        id: MirOperationId,
        operation: &MirOperation,
        terms: &TermsAt<'_>,
    ) -> Vec<MemoryChange> {
        let emptied = self.emptied(operation.kind());

        self.accessed(id, operation.kind(), terms).into_iter().chain(emptied).collect()
    }

    /// Returns the change of the body's own storage that loses its value.
    fn emptied(&self, operation: &MirOperationKind) -> Option<MemoryChange> {
        let mut changed = Origins::new();

        operation.for_each_place_effect(|storage, projections, effect| {
            if matches!(effect, MirPlaceEffect::Move | MirPlaceEffect::End) && !is_behind_reference(projections) {
                changed.insert(Origin::Storage(self.premises.facts.move_paths().root(storage)));
            }
        });

        (!changed.is_empty()).then(|| MemoryChange {
            kind: MemoryChangeKind::MoveOut,
            changed,
            shared: Origins::new(),
        })
    }

    fn accessed(&self, id: MirOperationId, kind: &MirOperationKind, terms: &TermsAt<'_>) -> Option<MemoryChange> {
        if let MirOperationKind::Memory(memory) = kind {
            if let Some(change) = self.access(memory, terms) {
                return Some(change);
            }

            // Code that knows the address can make a pointer from it.
            if let CheckedMemoryOperationKind::ExposeAddress { .. } = memory.kind() {
                return Some(MemoryChange {
                    kind: MemoryChangeKind::OtherCode { outside: false },
                    changed: Origins::new(),
                    shared: self.of_operands(memory.operands(), terms),
                });
            }

            if leaves_memory(memory.kind()) {
                return None;
            }
        }

        if let MirOperationKind::Store { destination, value, .. } = kind
            && (is_behind_reference(destination.projections()) || self.is_static(destination.storage()))
        {
            return Some(MemoryChange {
                kind: MemoryChangeKind::OtherCode { outside: false },
                changed: Origins::new(),
                shared: self.of_operand(value, terms),
            });
        }

        // Only the pointers that lead to the memory of the value are lost. Nothing else learns of them.
        if self.premises.terms.releases_owned(id) {
            return Some(MemoryChange {
                kind: MemoryChangeKind::OtherCode { outside: false },
                changed: self.of_uses(kind, |operand| self.of_operand(operand, terms), terms),
                shared: Origins::new(),
            });
        }

        let writes = self.premises.terms.other_code(id);

        if writes.is_nothing() {
            return None;
        }

        let is_memory = matches!(kind, MirOperationKind::Memory(memory)
            if !matches!(memory.kind(), CheckedMemoryOperationKind::InlineAssembly { .. }));

        let outside = writes.reaches_outside() && !is_memory;

        let through = |lent: &[&MirOperand]| {
            self.of_uses(
                kind,
                |operand| {
                    if evaluates_default(kind) {
                        self.of_term(&terms.observed(operand))
                    } else if lent.contains(&operand) {
                        self.of_values(operand, terms)
                    } else {
                        self.changed_through(operand, terms)
                    }
                },
                terms,
            )
        };

        let changed = if writes.is_unlimited() {
            through(&[])
        } else {
            self.changed_by_inputs(writes, kind, terms)
        };

        Some(MemoryChange {
            kind: MemoryChangeKind::OtherCode { outside },
            // What code gets to know, it can put wherever it writes, except for a borrow that ends with the call.
            shared: if outside {
                through(&lent_operands(self.premises.terms, kind, |_, _| true))
            } else {
                Origins::new()
            },
            changed,
        })
    }

    /// Whether the other code that an operation runs can change nothing that it gets.
    fn changes_nothing(&self, id: MirOperationId, operation: &MirOperationKind, terms: &TermsAt<'_>) -> bool {
        let writes = self.premises.terms.other_code(id);

        writes.is_nothing() || !writes.reaches_outside() && self.changed_by_inputs(writes, operation, terms).is_empty()
    }

    /// Returns the origins of the memory that a call with a limited write set can change through its inputs.
    fn changed_by_inputs(&self, writes: &WriteSet, call: &MirOperationKind, terms: &TermsAt<'_>) -> Origins {
        let mut changed = Origins::new();

        writes.for_each_operand(call, |operand, _| {
            if writes.passes_shared_borrows() || self.borrow_kind(self.type_of(operand)) != Some(BorrowKind::Shared) {
                changed.extend(self.changed_through(operand, terms));
            }
        });

        changed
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
            _ => {
                let writes = self.premises.terms.other_code(id);
                let mut changed = Origins::new();

                writes.for_each_operand(kind, |operand, _| {
                    if self.leads_to_memory(self.type_of(operand)) {
                        changed.extend(self.changed_through(operand, terms));
                    }
                });

                changed
            }
        });

        changed.iter().all(|origin| match origin {
            Origin::Allocation(_) | Origin::Storage(_) => true,
            Origin::Reached(path) => {
                let storage = self
                    .premises
                    .facts
                    .move_paths()
                    .place(self.premises.unit.unit(), *path)
                    .storage();

                match self.premises.unit.storage(storage).map(MirStorage::kind) {
                    Some(MirStorageKind::Parameter(position)) => permitted.includes(*position),
                    _ => false,
                }
            }
            Origin::Given(_) | Origin::Outside => permitted.reaches_outside(),
            Origin::Anywhere => false,
        })
    }

    /// Returns what a raw memory access through a pointer does.
    fn access(&self, memory: &MirMemoryOperation, terms: &TermsAt<'_>) -> Option<MemoryChange> {
        let operands = memory.operands();

        let (kind, pointer, stored) = match memory.kind() {
            CheckedMemoryOperationKind::Copy { pointee, .. } => {
                (MemoryChangeKind::Store(*pointee), 1, Some(&operands[0]))
            }
            CheckedMemoryOperationKind::Write { pointee }
            | CheckedMemoryOperationKind::VolatileWrite { pointee, .. } => {
                (MemoryChangeKind::Store(*pointee), 0, operands.get(1))
            }
            // The storage stays a value of its own type, which holds any value of the type that it is for.
            CheckedMemoryOperationKind::UninitWrite { .. } => {
                let storage = self.premises.constants.unborrowed_type(memory.operand_types()[0]);

                (MemoryChangeKind::Store(storage), 0, operands.get(1))
            }
            kind => {
                kind.moving_read_type()?;

                (MemoryChangeKind::MoveOut, 0, None)
            }
        };

        Some(MemoryChange {
            kind,
            changed: self.of_operand(&operands[pointer], terms),
            shared: self.of_operands(stored, terms),
        })
    }

    /// Returns what happens to raw memory between a terminator and its successors.
    pub(super) fn change_between(&self, terminator: &MirTerminatorKind, terms: &TermsAt<'_>) -> Option<MemoryChange> {
        let changed = match terminator {
            MirTerminatorKind::Suspend { .. } => Origins::new(),
            MirTerminatorKind::InlineAssembly(assembly) => self.of_operand(assembly.inputs(), terms),
            _ => return None,
        };

        Some(MemoryChange {
            kind: MemoryChangeKind::OtherCode { outside: true },
            shared: changed.clone(),
            changed,
        })
    }
}

/// Adds origins to those of a key, and returns whether some are new.
fn add<Key: Eq + Hash>(into: &mut HashMap<Key, Origins>, key: Key, origins: Origins) -> bool {
    let known = into.entry(key).or_default();
    let before = known.len();

    known.extend(origins);

    known.len() > before
}

/// Whether an operation only reads raw memory, makes pointers to it, or changes it in the way that its contract says.
const fn leaves_memory(operation: &CheckedMemoryOperationKind) -> bool {
    use CheckedMemoryOperationKind as Kind;

    matches!(
        operation,
        Kind::UninitNew { .. }
            | Kind::UninitFrom { .. }
            | Kind::UninitPointer { .. }
            | Kind::BorrowFrom { .. }
            | Kind::Address { .. }
            | Kind::Null { .. }
            | Kind::IsNull { .. }
            | Kind::Offset { .. }
            | Kind::ByteAddress { .. }
            | Kind::Reinterpret { .. }
            | Kind::CallableFromPointer { .. }
            | Kind::PointerFromCallable { .. }
            | Kind::Read { .. }
            | Kind::VolatileRead { .. }
            | Kind::LayoutQuery { .. }
            | Kind::RawAllocate
            | Kind::RawDeallocate
            | Kind::Allocate
            | Kind::Deallocate
            | Kind::RawBufferAllocate
            | Kind::RawBufferCapacity
            | Kind::RawBufferInitializedCount
            | Kind::RawBufferPointer
            | Kind::RawBufferInitializedSlice
            | Kind::RawBufferInitializedSliceMut
            | Kind::RawBufferSparePointer { .. }
            | Kind::ByteBufferRead
            | Kind::SequenceLength
            | Kind::FromExposedAddress { .. }
            | Kind::CompareAddress { .. }
            | Kind::TargetFeatureEnabled { .. }
            | Kind::SpinLoopHint
            | Kind::AtomicLoad { .. }
    )
}

/// Returns the origin of the memory that a call may give to the body with its result. Code outside the body may know
/// the memory too, unless the call or the type of its result says that the body owns it.
pub(super) fn given_memory(terms: &BodyTerms<'_>, id: MirOperationId, operation: &MirOperation) -> Option<Origin> {
    ContractCall::of(operation)?;

    operation.result().filter(|_| terms.uses_outside(id)).map(Origin::Given)
}
