use std::sync::Arc;

use bray_symbols::{ConstantValueId, TypeId};

use super::assembly::{InlineAssemblyContract, MAX_INLINE_ASSEMBLY_CONTRACT_CONSTANTS};

/// Whether an address operation exposes shared or mutable storage.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum MemoryAddressKind {
    /// Form a raw pointer from shared storage.
    Shared,
    /// Form a raw pointer from mutable storage.
    Mutable,
}

/// Unit used by a checked raw-pointer offset.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum MemoryOffsetUnit {
    /// Offset by elements of the pointer's element type.
    Element,
    /// Offset by bytes.
    Byte,
}

/// Ownership effect of reading a value from raw storage.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum MemoryReadKind {
    /// Copy the value while preserving the source initialization state.
    Copy,
    /// Move the value and invalidate the source initialization state.
    Move,
}

/// Whether a representation-level memory copy permits overlap.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum MemoryCopyKind {
    /// Source and destination ranges must not overlap.
    NonOverlapping,
    /// Source and destination ranges may overlap.
    Overlapping,
}

/// Address space selected for an explicit volatile operation.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum VolatileAddressSpace {
    /// Ordinary host-visible storage.
    Host,
    /// Target device storage with device-memory semantics.
    Device,
}

/// Provenance-losing comparison performed on exposed pointer addresses.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum PointerAddressComparison {
    /// Compare exposed addresses for equality.
    Equal,
    /// Compare exposed addresses using unsigned ordering.
    Less,
}

/// Ordering strength shared by hardware and compiler synchronization fences.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum MemoryOrder {
    /// No ordering beyond atomicity.
    Relaxed,
    /// Prevent later operations from moving before the fence.
    Acquire,
    /// Prevent earlier operations from moving after the fence.
    Release,
    /// Apply both acquire and release ordering.
    AcquireRelease,
    /// Participate in the single sequentially consistent order.
    SequentiallyConsistent,
}

impl MemoryOrder {
    /// Returns whether the order is meaningful for a synchronization fence.
    pub const fn valid_for_fence(self) -> bool {
        !matches!(self, Self::Relaxed)
    }

    /// Returns the stable package-interface encoding.
    pub const fn to_u32(self) -> u32 {
        match self {
            Self::Relaxed => 0,
            Self::Acquire => 1,
            Self::Release => 2,
            Self::AcquireRelease => 3,
            Self::SequentiallyConsistent => 4,
        }
    }

    /// Decodes one stable package-interface value.
    pub const fn from_u64(value: u64) -> Option<Self> {
        match value {
            0 => Some(Self::Relaxed),
            1 => Some(Self::Acquire),
            2 => Some(Self::Release),
            3 => Some(Self::AcquireRelease),
            4 => Some(Self::SequentiallyConsistent),
            _ => None,
        }
    }

    /// Returns the stable inspection spelling.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Relaxed => "relaxed",
            Self::Acquire => "acquire",
            Self::Release => "release",
            Self::AcquireRelease => "acquire_release",
            Self::SequentiallyConsistent => "sequentially_consistent",
        }
    }

    /// Returns whether this ordering is valid for an atomic load.
    pub const fn valid_for_load(self) -> bool {
        !matches!(self, Self::Release | Self::AcquireRelease)
    }

    /// Returns whether this ordering is valid for an atomic store.
    pub const fn valid_for_store(self) -> bool {
        !matches!(self, Self::Acquire | Self::AcquireRelease)
    }

    /// Returns whether this success ordering permits the supplied failure ordering.
    pub const fn permits_failure(self, failure: Self) -> bool {
        match (self, failure) {
            (_, Self::Release | Self::AcquireRelease) => false,
            (Self::Relaxed | Self::Release, Self::Relaxed) => true,
            (Self::Acquire | Self::AcquireRelease, Self::Relaxed | Self::Acquire) => true,
            (Self::SequentiallyConsistent, Self::Relaxed | Self::Acquire | Self::SequentiallyConsistent) => true,
            _ => false,
        }
    }
}

/// Target-layout value requested by a compiler-provided memory declaration.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum MemoryLayoutQueryKind {
    /// Size of one initialized value in bytes.
    Size,
    /// Required alignment of a value in bytes.
    Alignment,
    /// Distance between adjacent values in contiguous storage.
    Stride,
    /// Allocation layout for a requested element count.
    Layout,
    /// Internal allocation layout check: zero is valid, one is size overflow, and two is unsupported alignment.
    LayoutStatus,
    /// Allocation layout for one flexible product prefix and a requested trailing count.
    Trailing,
}

impl MemoryLayoutQueryKind {
    /// Classifies the established implementation hook of a target-layout declaration.
    pub const fn for_implementation_hook(hook: bray_compiler_known::ImplementationHook) -> Option<Self> {
        use bray_compiler_known::ImplementationHook;

        match hook {
            ImplementationHook::MemorySizeOf => Some(Self::Size),
            ImplementationHook::MemoryAlignOf => Some(Self::Alignment),
            ImplementationHook::MemoryStrideOf => Some(Self::Stride),
            ImplementationHook::MemoryLayoutOf => Some(Self::Layout),
            ImplementationHook::MemoryTrailingLayoutOf => Some(Self::Trailing),
            _ => None,
        }
    }
}

/// Integer fetch behavior selected for protected atomic storage.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum AtomicFetchKind {
    /// Wrapping integer addition.
    Add,
    /// Wrapping integer subtraction.
    Subtract,
    /// Bitwise conjunction.
    And,
    /// Bitwise disjunction.
    Or,
    /// Bitwise exclusive disjunction.
    Xor,
}

/// Checked compiler-provided memory behavior at one call expression.
/// Assembly contracts share their operand tables so ordinary operations stay compact.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum CheckedMemoryOperationKind {
    /// Create protected storage with the representation of `element` but no initialized value.
    UninitNew {
        /// Value type whose size and alignment govern the storage.
        element: TypeId,
    },
    /// Move one initialized value into protected storage.
    UninitFrom {
        /// Value type whose ownership moves into the storage.
        element: TypeId,
    },
    /// Form a raw pointer to protected uninitialized storage.
    UninitPointer {
        /// Authority exposed by the source storage reference.
        kind: MemoryAddressKind,
        /// Pointed-to value type.
        element: TypeId,
    },
    /// Commit one value into protected storage and borrow the initialized value.
    UninitWrite {
        /// Written value type.
        element: TypeId,
    },
    /// Consume protected storage after trusted initialization proof.
    UninitAssumeInitialized {
        /// Produced value type.
        element: TypeId,
    },
    /// Move a value out of protected storage after trusted initialization proof.
    UninitMove {
        /// Produced value type.
        element: TypeId,
    },
    /// Create a borrow from a raw pointer under explicit owner or capability authority.
    BorrowFrom {
        /// Authority granted by the dependency root.
        kind: MemoryAddressKind,
        /// Borrowed value type.
        pointee: TypeId,
    },
    /// Create a borrow of the elements from `start` up to, but not including, `end`, counted from the element at a raw
    /// pointer, under owner authority. The operands are the authority, the pointer, `start` and `end`.
    BorrowRangeFrom {
        /// Authority granted by the dependency root.
        kind: MemoryAddressKind,
        /// Borrowed element type.
        element: TypeId,
    },
    /// Form a raw pointer from an ordinary storage reference.
    Address {
        /// Authority exposed by the source reference.
        kind: MemoryAddressKind,
        /// Pointed-to value type.
        pointee: TypeId,
    },
    /// Produce a null raw pointer.
    Null {
        /// Pointed-to value type.
        pointee: TypeId,
    },
    /// Test a raw pointer for null.
    IsNull {
        /// Pointed-to value type.
        pointee: TypeId,
    },
    /// Offset a raw pointer.
    Offset {
        /// Offset unit selected by the declaration.
        unit: MemoryOffsetUnit,
        /// Pointed-to value type.
        pointee: TypeId,
    },
    /// Observe a data pointer's exact address without granting memory authority.
    ByteAddress {
        /// Original data pointee type.
        pointee: TypeId,
    },
    /// Reinterpret a raw pointer's element type.
    Reinterpret {
        /// Source element type.
        source: TypeId,
        /// Target element type.
        target: TypeId,
    },
    /// Create an ABI-qualified callable from a checked code pointer.
    CallableFromPointer {
        /// Exact ABI-qualified callable type.
        callable: TypeId,
    },
    /// Expose an ABI-qualified callable's code pointer.
    PointerFromCallable {
        /// Exact ABI-qualified callable type.
        callable: TypeId,
    },
    /// Read one value from raw storage.
    Read {
        /// Read value type.
        pointee: TypeId,
        /// Ownership effect selected from the type's copy contract.
        kind: MemoryReadKind,
    },
    /// Write one value into raw storage and establish its initialization state.
    Write {
        /// Written value type.
        pointee: TypeId,
    },
    /// Copy a representation-level range and establish destination initialization state.
    Copy {
        /// Copied element type.
        pointee: TypeId,
        /// Checked overlap policy.
        kind: MemoryCopyKind,
    },
    /// Request one selected-target layout value.
    LayoutQuery {
        /// Queried value type.
        ty: TypeId,
        /// Requested layout property.
        kind: MemoryLayoutQueryKind,
    },
    /// Create raw storage from separate byte count and alignment values.
    RawAllocate,
    /// Release raw storage described by separate pointer and layout values.
    RawDeallocate,
    /// Create a distinct owned writable allocation from a layout value.
    Allocate,
    /// Release an owned allocation and invalidate its dependent state.
    Deallocate,
    /// Create an empty raw-buffer owner from its validated element layout.
    RawBufferAllocate,
    /// Transfers a value into the spare prefix slot and commits its ownership.
    RawBufferPush {
        element: TypeId,
    },
    /// Transfers the last initialized value out and shortens the prefix.
    RawBufferPop {
        element: TypeId,
    },
    /// Read a raw buffer's capacity.
    RawBufferCapacity,
    /// Read a raw buffer's initialized element count.
    RawBufferInitializedCount,
    /// Read a raw buffer's storage pointer.
    RawBufferPointer,
    /// Borrow a raw buffer's initialized elements.
    RawBufferInitializedSlice,
    /// Mutably borrow a raw buffer's initialized elements.
    RawBufferInitializedSliceMut,
    /// Produce a pointer to a raw buffer's spare storage.
    RawBufferSparePointer {
        /// Buffered element type governing pointer arithmetic.
        element: TypeId,
    },
    /// Update a raw buffer's initialized element count.
    RawBufferSetInitializedCount,
    /// Destroy initialized elements and release a raw buffer in place.
    RawBufferRelease {
        /// Buffered element type governing cleanup and allocation layout.
        element: TypeId,
    },
    /// Release a destination raw buffer and transfer a source owner into it.
    RawBufferReplace {
        /// Buffered element type governing cleanup and allocation layout.
        element: TypeId,
    },
    /// Relocate initialized elements between distinct raw-buffer owners.
    RawBufferRelocate {
        /// Buffered element type governing representation and alignment.
        element: TypeId,
    },
    /// Give a raw buffer memory for more elements and keep the initialized ones, when memory is available.
    RawBufferGrow {
        /// Buffered element type governing representation and alignment.
        element: TypeId,
    },
    /// Initialize a byte-buffer range to one repeated byte.
    ByteBufferFill,
    /// Read one initialized byte from byte-buffer storage.
    ByteBufferRead,
    /// Read the element count of a slice or fixed array.
    SequenceLength,
    /// Reconstruct a state borrow from a checked foreign-callback context parameter.
    CallbackState {
        /// Borrowed callback state type.
        state: TypeId,
    },
    /// Read initialized storage with volatile access semantics.
    VolatileRead {
        /// Read value type.
        pointee: TypeId,
        /// Address space governing the access.
        address_space: VolatileAddressSpace,
        /// Ownership effect selected from the value's copy contract.
        kind: MemoryReadKind,
    },
    /// Write storage with volatile access semantics.
    VolatileWrite {
        /// Written value type.
        pointee: TypeId,
        /// Address space governing the access.
        address_space: VolatileAddressSpace,
    },
    /// Expose a raw pointer's target address as a provenance-free integer.
    ExposeAddress {
        /// Pointed-to value type.
        pointee: TypeId,
    },
    /// Reconstruct a raw pointer from a provenance-free target address.
    FromExposedAddress {
        /// Pointed-to value type.
        pointee: TypeId,
    },
    /// Compare two provenance-free pointer addresses.
    CompareAddress {
        /// Pointed-to value type.
        pointee: TypeId,
        /// Exact comparison performed after exposure.
        comparison: PointerAddressComparison,
    },
    /// Apply one checked hardware or compiler synchronization fence.
    Fence {
        /// Whether the barrier applies only to compiler reordering.
        compiler_only: bool,
        /// Checked synchronization ordering.
        order: MemoryOrder,
    },
    /// Terminate the product catastrophically without source cleanup.
    CatastrophicAbort,
    /// Request a debugger trap and continue when the debugger resumes.
    DebuggerTrap,
    /// Terminate a path whose reachability violates a trusted contract.
    UnreachableTermination,
    /// Emit the selected target's spin-loop hint.
    SpinLoopHint,
    /// Test one statically named target instruction feature.
    TargetFeatureEnabled {
        /// Checked target-feature literal identity.
        feature: ConstantValueId,
    },
    /// Execute exactly checked trusted target-gated inline assembly.
    InlineAssembly {
        /// Structural tuple of typed input operands.
        inputs: TypeId,
        /// Structural tuple of typed outputs, absent when assembly cannot continue normally.
        output: Option<TypeId>,
        /// Structural tuple of typed label callables for alternate control flow.
        labels: Option<TypeId>,
        /// Checked compile-time assembly contract.
        contract: Arc<InlineAssemblyContract>,
    },
    /// Initialize protected atomic storage before it becomes shared.
    AtomicInitialize {
        /// Stored atomic-compatible value type.
        value: TypeId,
    },
    /// Atomically load protected storage.
    AtomicLoad {
        /// Stored atomic-compatible value type.
        value: TypeId,
        /// Compile-time load ordering.
        order: MemoryOrder,
    },
    /// Atomically store protected storage.
    AtomicStore {
        /// Stored atomic-compatible value type.
        value: TypeId,
        /// Compile-time store ordering.
        order: MemoryOrder,
    },
    /// Atomically exchange protected storage.
    AtomicExchange {
        /// Stored atomic-compatible value type.
        value: TypeId,
        /// Compile-time read-modify-write ordering.
        order: MemoryOrder,
    },
    /// Perform atomic compare-exchange.
    AtomicCompareExchange {
        /// Stored atomic-compatible value type.
        value: TypeId,
        /// Whether spurious failure is permitted.
        weak: bool,
        /// Compile-time success ordering.
        success: MemoryOrder,
        /// Compile-time failure ordering.
        failure: MemoryOrder,
    },
    /// Perform an integer atomic fetch operation.
    AtomicFetch {
        /// Stored integer value type.
        value: TypeId,
        /// Arithmetic or bitwise operation.
        kind: AtomicFetchKind,
        /// Compile-time read-modify-write ordering.
        order: MemoryOrder,
    },
    /// Wait while protected atomic storage equals one expected value.
    AtomicWait {
        /// Stored atomic-compatible value type.
        value: TypeId,
        /// Compile-time load ordering used by the wait.
        order: MemoryOrder,
    },
    /// Notify waiters observing protected atomic storage.
    AtomicNotify {
        /// Stored atomic-compatible value type.
        value: TypeId,
        /// Whether every waiter is notified instead of at most one.
        all: bool,
    },
}

impl CheckedMemoryOperationKind {
    /// Whether the operation hands control to code that the compiler doesn't see.
    pub const fn runs_outside_code(&self) -> bool {
        matches!(self, Self::InlineAssembly { .. } | Self::DebuggerTrap)
    }

    /// Returns the owned value type extracted by a moving raw read.
    pub const fn moving_read_type(&self) -> Option<TypeId> {
        match self {
            Self::Read { pointee, kind: MemoryReadKind::Move }
            | Self::VolatileRead { pointee, kind: MemoryReadKind::Move, .. } => Some(*pointee),
            _ => None,
        }
    }

    /// Returns the type of the values that the operation stores in raw storage.
    pub const fn stored_type(&self) -> Option<TypeId> {
        match self {
            Self::Copy { pointee, .. } | Self::Write { pointee } | Self::VolatileWrite { pointee, .. } => {
                Some(*pointee)
            }
            _ => None,
        }
    }

    /// Returns whether the operation stores one value in raw storage.
    pub const fn is_raw_write(&self) -> bool {
        matches!(self, Self::Write { .. } | Self::VolatileWrite { .. })
    }

    /// Returns whether every atomic ordering carried by this operation is legal for its role.
    pub const fn has_valid_atomic_ordering(&self) -> bool {
        match self {
            Self::AtomicLoad { order, .. } | Self::AtomicWait { order, .. } => order.valid_for_load(),
            Self::AtomicStore { order, .. } => order.valid_for_store(),
            Self::AtomicCompareExchange { success, failure, .. } => success.permits_failure(*failure),
            _ => true,
        }
    }

    /// Iterates compile-time values that form part of the checked operation contract.
    pub fn contract_constants(&self) -> impl Iterator<Item = ConstantValueId> {
        let mut values = [None; MAX_INLINE_ASSEMBLY_CONTRACT_CONSTANTS];

        match self {
            Self::TargetFeatureEnabled { feature } => values[0] = Some(*feature),
            Self::InlineAssembly { contract, .. } => {
                for (destination, value) in values.iter_mut().zip(contract.constant_values()) {
                    *destination = Some(value);
                }
            }
            _ => {}
        }

        values.into_iter().flatten()
    }

    /// Returns the exact number of runtime operands required by this operation.
    pub const fn operand_count(&self) -> usize {
        match self {
            Self::UninitFrom { .. }
            | Self::UninitPointer { .. }
            | Self::UninitAssumeInitialized { .. }
            | Self::UninitMove { .. }
            | Self::Address { .. }
            | Self::IsNull { .. }
            | Self::ByteAddress { .. }
            | Self::Reinterpret { .. }
            | Self::CallableFromPointer { .. }
            | Self::PointerFromCallable { .. }
            | Self::Read { .. }
            | Self::Allocate
            | Self::Deallocate
            | Self::RawBufferPop { .. }
            | Self::RawBufferCapacity
            | Self::RawBufferInitializedCount
            | Self::RawBufferPointer
            | Self::RawBufferInitializedSlice
            | Self::RawBufferInitializedSliceMut
            | Self::RawBufferSparePointer { .. }
            | Self::RawBufferRelease { .. }
            | Self::SequenceLength
            | Self::CallbackState { .. }
            | Self::AtomicInitialize { .. }
            | Self::AtomicLoad { .. }
            | Self::AtomicNotify { .. } => 1,
            Self::VolatileRead { .. } | Self::ExposeAddress { .. } | Self::FromExposedAddress { .. } => 1,
            Self::UninitWrite { .. }
            | Self::BorrowFrom { .. }
            | Self::Offset { .. }
            | Self::Write { .. }
            | Self::RawAllocate
            | Self::RawBufferPush { .. }
            | Self::RawBufferReplace { .. }
            | Self::RawBufferRelocate { .. }
            | Self::RawBufferGrow { .. }
            | Self::RawBufferSetInitializedCount
            | Self::ByteBufferRead
            | Self::AtomicStore { .. }
            | Self::AtomicExchange { .. }
            | Self::AtomicFetch { .. }
            | Self::AtomicWait { .. } => 2,
            Self::VolatileWrite { .. } | Self::CompareAddress { .. } => 2,
            Self::Copy { .. }
            | Self::RawDeallocate
            | Self::RawBufferAllocate
            | Self::ByteBufferFill
            | Self::AtomicCompareExchange { .. } => 3,
            Self::BorrowRangeFrom { .. } => 4,
            Self::LayoutQuery {
                kind:
                    MemoryLayoutQueryKind::Layout | MemoryLayoutQueryKind::LayoutStatus | MemoryLayoutQueryKind::Trailing,
                ..
            } => 1,
            Self::InlineAssembly { .. } => 1,
            Self::UninitNew { .. }
            | Self::Null { .. }
            | Self::LayoutQuery { .. }
            | Self::Fence { .. }
            | Self::CatastrophicAbort
            | Self::DebuggerTrap
            | Self::UnreachableTermination
            | Self::SpinLoopHint
            | Self::TargetFeatureEnabled { .. } => 0,
        }
    }

    /// Maps a selected source-argument ordinal to its runtime MIR operand index.
    pub const fn runtime_argument_index(&self, ordinal: usize) -> Option<usize> {
        match self {
            Self::UninitFrom { .. }
            | Self::UninitPointer { .. }
            | Self::UninitAssumeInitialized { .. }
            | Self::UninitMove { .. }
            | Self::Address { .. }
            | Self::IsNull { .. }
            | Self::ByteAddress { .. }
            | Self::Reinterpret { .. }
            | Self::CallableFromPointer { .. }
            | Self::PointerFromCallable { .. }
            | Self::Read { .. }
            | Self::Allocate
            | Self::Deallocate
            | Self::RawBufferPop { .. }
            | Self::RawBufferCapacity
            | Self::RawBufferInitializedCount
            | Self::RawBufferPointer
            | Self::RawBufferInitializedSlice
            | Self::RawBufferInitializedSliceMut
            | Self::RawBufferSparePointer { .. }
            | Self::RawBufferRelease { .. }
            | Self::SequenceLength
            | Self::CallbackState { .. }
            | Self::AtomicInitialize { .. }
            | Self::AtomicLoad { .. }
            | Self::AtomicNotify { .. }
            | Self::VolatileRead { .. }
            | Self::ExposeAddress { .. }
            | Self::FromExposedAddress { .. }
            | Self::LayoutQuery {
                kind:
                    MemoryLayoutQueryKind::Layout | MemoryLayoutQueryKind::LayoutStatus | MemoryLayoutQueryKind::Trailing,
                ..
            } => {
                if ordinal == 0 {
                    Some(0)
                } else {
                    None
                }
            }
            Self::UninitWrite { .. }
            | Self::BorrowFrom { .. }
            | Self::Offset { .. }
            | Self::Write { .. }
            | Self::RawAllocate
            | Self::RawBufferPush { .. }
            | Self::RawBufferReplace { .. }
            | Self::RawBufferRelocate { .. }
            | Self::RawBufferGrow { .. }
            | Self::RawBufferSetInitializedCount
            | Self::ByteBufferRead
            | Self::VolatileWrite { .. }
            | Self::CompareAddress { .. }
            | Self::AtomicStore { .. }
            | Self::AtomicExchange { .. }
            | Self::AtomicFetch { .. }
            | Self::AtomicWait { .. } => {
                if ordinal < 2 {
                    Some(ordinal)
                } else {
                    None
                }
            }
            Self::Copy { .. }
            | Self::RawDeallocate
            | Self::RawBufferAllocate
            | Self::ByteBufferFill
            | Self::AtomicCompareExchange { .. } => {
                if ordinal < 3 {
                    Some(ordinal)
                } else {
                    None
                }
            }
            Self::BorrowRangeFrom { .. } => {
                if ordinal < 4 {
                    Some(ordinal)
                } else {
                    None
                }
            }
            Self::InlineAssembly { .. } => {
                if ordinal == 5 {
                    Some(0)
                } else {
                    None
                }
            }
            Self::UninitNew { .. }
            | Self::Null { .. }
            | Self::LayoutQuery { .. }
            | Self::Fence { .. }
            | Self::CatastrophicAbort
            | Self::DebuggerTrap
            | Self::UnreachableTermination
            | Self::SpinLoopHint
            | Self::TargetFeatureEnabled { .. } => None,
        }
    }

    /// Returns whether the operation takes over the value of the operand at an index. The other operands only say where
    /// it works.
    pub const fn takes_value(&self, index: usize) -> bool {
        match self {
            Self::UninitFrom { .. } | Self::AtomicInitialize { .. } => index == 0,
            Self::UninitWrite { .. }
            | Self::Write { .. }
            | Self::VolatileWrite { .. }
            | Self::RawBufferPush { .. }
            | Self::AtomicStore { .. }
            | Self::AtomicExchange { .. }
            | Self::AtomicCompareExchange { .. }
            | Self::AtomicFetch { .. }
            | Self::AtomicWait { .. } => index > 0,
            _ => false,
        }
    }

    /// Returns whether the result is a borrow of the storage that an operand borrows.
    pub const fn returns_borrow(&self) -> bool {
        matches!(
            self,
            Self::UninitWrite { .. }
                | Self::BorrowFrom { .. }
                | Self::BorrowRangeFrom { .. }
                | Self::RawBufferInitializedSlice
                | Self::RawBufferInitializedSliceMut
                | Self::CallbackState { .. }
        )
    }

    /// Returns whether the operation produces a value instead of only changing memory state.
    pub const fn produces_value(&self) -> bool {
        !matches!(
            self,
            Self::Write { .. }
                | Self::Copy { .. }
                | Self::RawDeallocate
                | Self::Deallocate
                | Self::RawBufferSetInitializedCount
                | Self::RawBufferRelease { .. }
                | Self::RawBufferPush { .. }
                | Self::RawBufferReplace { .. }
                | Self::RawBufferRelocate { .. }
                | Self::ByteBufferFill
                | Self::VolatileWrite { .. }
                | Self::Fence { .. }
                | Self::CatastrophicAbort
                | Self::DebuggerTrap
                | Self::UnreachableTermination
                | Self::SpinLoopHint
                | Self::InlineAssembly { output: None, .. }
                | Self::AtomicStore { .. }
                | Self::AtomicWait { .. }
                | Self::AtomicNotify { .. }
        )
    }

    /// Returns whether this operation can propagate a helper's panic outcome. Releasing memory never fails.
    pub const fn requires_checked_outcome(&self) -> bool {
        matches!(self, Self::RawAllocate | Self::RawBufferAllocate | Self::Allocate)
    }

    /// Returns whether this operation releases the memory of a buffer, which first ends the values in it.
    pub const fn releases_buffer(&self) -> bool {
        matches!(self, Self::RawBufferRelease { .. } | Self::RawBufferReplace { .. })
    }
}

#[cfg(test)]
mod atomic_order_tests {
    use bray_symbols::{SemanticValueStore, TypeData};

    use super::{CheckedMemoryOperationKind, MemoryOrder};
    use crate::CheckedMemoryOperation;

    #[test]
    fn ordinary_memory_kinds_do_not_inline_assembly_operand_tables() {
        assert!(std::mem::size_of::<super::CheckedMemoryOperationKind>() <= 96);
        assert!(std::mem::size_of::<CheckedMemoryOperation>() <= 128);
    }

    #[test]
    fn operation_specific_ordering_matrix_is_exact() {
        use MemoryOrder as Order;

        assert!(Order::Relaxed.valid_for_load());
        assert!(Order::Acquire.valid_for_load());
        assert!(!Order::Release.valid_for_load());
        assert!(!Order::AcquireRelease.valid_for_load());
        assert!(Order::SequentiallyConsistent.valid_for_load());

        assert!(Order::Relaxed.valid_for_store());
        assert!(!Order::Acquire.valid_for_store());
        assert!(Order::Release.valid_for_store());
        assert!(!Order::AcquireRelease.valid_for_store());
        assert!(Order::SequentiallyConsistent.valid_for_store());

        assert!(!Order::Relaxed.valid_for_fence());
        assert!(Order::Acquire.valid_for_fence());
        assert!(Order::Release.valid_for_fence());
        assert!(Order::AcquireRelease.valid_for_fence());
        assert!(Order::SequentiallyConsistent.valid_for_fence());
    }

    #[test]
    fn compare_exchange_failure_order_never_has_release_behavior() {
        use MemoryOrder as Order;

        for success in [
            Order::Relaxed,
            Order::Acquire,
            Order::Release,
            Order::AcquireRelease,
            Order::SequentiallyConsistent,
        ] {
            assert!(!success.permits_failure(Order::Release));
            assert!(!success.permits_failure(Order::AcquireRelease));
        }

        assert!(Order::Relaxed.permits_failure(Order::Relaxed));
        assert!(!Order::Relaxed.permits_failure(Order::Acquire));
        assert!(Order::AcquireRelease.permits_failure(Order::Acquire));
        assert!(Order::SequentiallyConsistent.permits_failure(Order::SequentiallyConsistent));
    }

    #[test]
    fn checked_atomic_kinds_apply_operation_specific_ordering_legality() {
        let values = SemanticValueStore::try_new()
            .unwrap_or_else(|error| panic!("test semantic values must be available: {error:?}"));

        let value = values
            .intern_type(TypeData::Error)
            .unwrap_or_else(|error| panic!("test atomic type must intern: {error:?}"));

        assert!(
            CheckedMemoryOperationKind::AtomicLoad { value, order: MemoryOrder::Acquire }.has_valid_atomic_ordering()
        );

        assert!(
            !CheckedMemoryOperationKind::AtomicLoad { value, order: MemoryOrder::Release }.has_valid_atomic_ordering()
        );

        assert!(
            !CheckedMemoryOperationKind::AtomicStore { value, order: MemoryOrder::Acquire }.has_valid_atomic_ordering()
        );

        assert!(
            !CheckedMemoryOperationKind::AtomicCompareExchange {
                value,
                weak: false,
                success: MemoryOrder::Relaxed,
                failure: MemoryOrder::Acquire,
            }
            .has_valid_atomic_ordering()
        );
    }
}

#[cfg(test)]
mod tests {
    use super::{CheckedMemoryOperationKind, MemoryAddressKind};
    use crate::test_support::error_type;

    #[test]
    fn uninitialized_storage_operations_expose_exact_mir_shapes() {
        let element = error_type();

        let cases = [
            (CheckedMemoryOperationKind::UninitNew { element }, 0, true),
            (CheckedMemoryOperationKind::UninitFrom { element }, 1, true),
            (
                CheckedMemoryOperationKind::UninitPointer { kind: MemoryAddressKind::Shared, element },
                1,
                true,
            ),
            (CheckedMemoryOperationKind::UninitWrite { element }, 2, true),
            (CheckedMemoryOperationKind::UninitAssumeInitialized { element }, 1, true),
            (CheckedMemoryOperationKind::UninitMove { element }, 1, true),
            (
                CheckedMemoryOperationKind::BorrowFrom { kind: MemoryAddressKind::Mutable, pointee: element },
                2,
                true,
            ),
        ];

        for (kind, operands, produces_value) in cases {
            assert_eq!(kind.operand_count(), operands);
            assert_eq!(kind.produces_value(), produces_value);
        }
    }
}
