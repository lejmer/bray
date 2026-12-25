//! What the operations of a body do to raw memory.

use bray_bound_tree::CheckedMemoryOperationKind;
use bray_ir::{
    MirMemoryOperation, MirOperand, MirOperation, MirOperationId, MirOperationKind, MirPlaceEffect, MirTerminatorKind,
};
use bray_symbols::TypeId;

use super::lent::lent_operands;
use super::memory::MemoryOrigins;
use super::origins::{Extent, Origin, Origins};
use super::pointed::PointedMemory;
use crate::flow::loans::is_behind_reference;
use crate::flow::terms::{TermsAt, evaluates_default};

/// What an operation does to raw memory.
pub(super) struct MemoryChange {
    pub(super) kind: MemoryChangeKind,
    /// The memory that it changes.
    pub(super) changed: Origins,
    /// The memory that other code or other memory knows afterwards.
    pub(super) shared: Origins,
    /// The values that it changes, when it changes them through a pointer.
    pub(super) reached: Option<Extent>,
    /// Whether it changes a storage of the body, or a place that an input borrows. The body never owns an allocation
    /// there: a storage is none, and what someone else borrows can't move to the body.
    pub(super) is_lent: bool,
    /// What the body knows about the memory, when it changes the memory through a pointer.
    pub(super) pointed: PointedMemory,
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
    /// Values move out of the memory, of this type when they move through a pointer.
    MoveOut(Option<TypeId>),
    /// Values of this type are stored in the memory.
    Store(TypeId),
}

impl MemoryChange {
    /// Whether the change can matter for some memory.
    pub(super) fn affects_memory(&self) -> bool {
        !self.changed.is_empty()
            || !self.shared.is_empty()
            || self.kind == MemoryChangeKind::OtherCode { outside: true }
    }
}

impl MemoryOrigins<'_, '_> {
    /// Returns what an operation does to raw memory, without what the code that it runs can find in there.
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
            kind: MemoryChangeKind::MoveOut(None),
            changed,
            shared: Origins::new(),
            reached: None,
            is_lent: true,
            pointed: PointedMemory::default(),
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
                    reached: None,
                    is_lent: false,
                    pointed: PointedMemory::default(),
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
                reached: None,
                is_lent: false,
                pointed: PointedMemory::default(),
            });
        }

        // Only the pointers that lead to the memory of the value are lost. Nothing else learns of them.
        if self.premises.terms.releases_owned(id) {
            return Some(MemoryChange {
                kind: MemoryChangeKind::OtherCode { outside: false },
                changed: self.of_uses(kind, |operand| self.of_operand(operand, terms), terms),
                shared: Origins::new(),
                reached: None,
                is_lent: false,
                pointed: PointedMemory::default(),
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
            reached: None,
            is_lent: false,
            pointed: PointedMemory::default(),
        })
    }

    /// Returns what a raw memory access through a pointer does.
    fn access(&self, memory: &MirMemoryOperation, terms: &TermsAt<'_>) -> Option<MemoryChange> {
        let operands = memory.operands();

        let (kind, pointer, count, stored) = match memory.kind() {
            CheckedMemoryOperationKind::Copy { pointee, .. } => {
                (MemoryChangeKind::Store(*pointee), 1, operands.get(2), Some(&operands[0]))
            }
            CheckedMemoryOperationKind::Write { pointee }
            | CheckedMemoryOperationKind::VolatileWrite { pointee, .. } => {
                (MemoryChangeKind::Store(*pointee), 0, None, operands.get(1))
            }
            // The storage stays a value of its own type, which holds any value of the type that it is for.
            CheckedMemoryOperationKind::UninitWrite { .. } => {
                let storage = self.premises.constants.unborrowed_type(memory.operand_types()[0]);

                (MemoryChangeKind::Store(storage), 0, None, operands.get(1))
            }
            kind => {
                let moved = kind.moving_read_type()?;

                (MemoryChangeKind::MoveOut(Some(moved)), 0, None, None)
            }
        };

        let pointed = terms.operand(&operands[pointer]);

        Some(MemoryChange {
            kind,
            is_lent: self.is_lent(&pointed),
            pointed: PointedMemory::default(),
            changed: self.of_operand(&operands[pointer], terms),
            shared: self.of_operands(stored, terms),
            reached: Some(Extent {
                pointer: pointed,
                count: count.map(|count| terms.operand(count)),
            }),
        })
    }

    /// Returns what happens to raw memory between a terminator and its successors, without what other code can find in
    /// there.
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
            reached: None,
            is_lent: false,
            pointed: PointedMemory::default(),
        })
    }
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
            | Kind::BorrowRangeFrom { .. }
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

/// Whether an operation may take a pointer out of raw memory, instead of only making or checking one or storing a value.
pub(super) const fn loads_memory(operation: &CheckedMemoryOperationKind) -> bool {
    use CheckedMemoryOperationKind as Kind;

    !matches!(
        operation,
        Kind::UninitNew { .. }
            | Kind::UninitFrom { .. }
            | Kind::UninitPointer { .. }
            | Kind::Address { .. }
            | Kind::Null { .. }
            | Kind::IsNull { .. }
            | Kind::Offset { .. }
            | Kind::ByteAddress { .. }
            | Kind::Reinterpret { .. }
            | Kind::CallableFromPointer { .. }
            | Kind::PointerFromCallable { .. }
            | Kind::Write { .. }
            | Kind::VolatileWrite { .. }
            | Kind::LayoutQuery { .. }
            | Kind::RawAllocate
            | Kind::RawDeallocate
            | Kind::Allocate
            | Kind::Deallocate
            | Kind::RawBufferAllocate
            | Kind::RawBufferCapacity
            | Kind::RawBufferInitializedCount
            | Kind::RawBufferPointer
            | Kind::RawBufferSparePointer { .. }
            | Kind::ExposeAddress { .. }
            | Kind::FromExposedAddress { .. }
            | Kind::CompareAddress { .. }
    )
}

/// Whether an operation only makes a pointer to the place at its first operand.
pub(super) const fn makes_pointer(operation: &CheckedMemoryOperationKind) -> bool {
    use CheckedMemoryOperationKind as Kind;

    matches!(
        operation,
        Kind::UninitPointer { .. }
            | Kind::Address { .. }
            | Kind::Offset { .. }
            | Kind::ByteAddress { .. }
            | Kind::Reinterpret { .. }
    )
}

/// Whether an operation takes a value of its own out of the memory at its first operand.
pub(super) const fn reads_value(operation: &CheckedMemoryOperationKind) -> bool {
    use CheckedMemoryOperationKind as Kind;

    matches!(operation, Kind::Read { .. } | Kind::VolatileRead { .. })
}
