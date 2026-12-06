use bray_bound_tree::{
    CheckedMemoryOperationKind, MemoryAddressKind, MemoryCopyKind, MemoryLayoutQueryKind,
    MemoryOffsetUnit,
};
use bray_compiler_known::ImplementationHook;
use bray_diagnostics::{
    Diagnostic, DiagnosticArg, DiagnosticBag, DiagnosticKind, DiagnosticLabel, DiagnosticLabelKind,
    DiagnosticMemoryOperation, SeverityKind,
};
use bray_source::SourceSpan;

use crate::diagnostic::diagnostic_id;

pub(crate) fn add_target_memory_operation_unavailable(
    span: SourceSpan,
    target: &bray_target::TargetIdentity,
    operation: DiagnosticMemoryOperation,
    diagnostics: &mut DiagnosticBag,
) {
    diagnostics.add(
        Diagnostic::new(
            diagnostic_id(diagnostics.len()),
            DiagnosticKind::CheckingTargetMemoryOperationUnavailable,
            SeverityKind::Error,
        )
        .with_primary_span(span)
        .with_label(DiagnosticLabel::primary(
            DiagnosticLabelKind::UnsupportedTargetRequirement,
            span,
        ))
        .with_arg(DiagnosticArg::target_triple(bray_diagnostics::DiagnosticName::of(target)))
        .with_arg(DiagnosticArg::memory_operation(operation)),
    );
}

pub(crate) const fn diagnostic_memory_operation(
    hook: ImplementationHook,
) -> Option<DiagnosticMemoryOperation> {
    if let Some(operation) = crate::atomic::diagnostic_hook(hook) {
        return Some(operation);
    }

    use DiagnosticMemoryOperation as Operation;
    use ImplementationHook as Hook;

    Some(match hook {
        Hook::UninitNew => Operation::UninitializedStorage,
        Hook::UninitPointer => Operation::UninitializedStoragePointer,
        Hook::UninitPointerMut => Operation::MutableUninitializedStoragePointer,
        Hook::UninitFrom | Hook::UninitWrite => Operation::ProtectedStorageWrite,
        Hook::UninitAssumeInitialized => Operation::AssumeInitialized,
        Hook::UninitMove => Operation::MoveInitialized,
        Hook::BorrowFrom => Operation::AnchoredSharedBorrow,
        Hook::BorrowMutFrom => Operation::AnchoredMutableBorrow,
        Hook::AddressOf => Operation::AddressOf,
        Hook::AddressOfMut => Operation::MutableAddressOf,
        Hook::RawPointerNull => Operation::NullPointer,
        Hook::RawPointerIsNull => Operation::PointerNullCheck,
        Hook::RawPointerOffset => Operation::PointerElementOffset,
        Hook::RawPointerByteOffset => Operation::PointerByteOffset,
        Hook::RawPointerByteAddress
        | Hook::RawPointerReinterpret
        | Hook::FunctionPointerReinterpret
        | Hook::FunctionPointerFromData
        | Hook::FunctionPointerToData => Operation::PointerReinterpretation,
        Hook::CallableFromPointer => Operation::CallableFromPointer,
        Hook::PointerFromCallable => Operation::PointerFromCallable,
        Hook::CallbackState | Hook::TransferredValueBorrow => Operation::CallbackState,
        Hook::RawPointerRead => Operation::PointerRead,
        Hook::RawPointerWrite => Operation::PointerWrite,
        Hook::MemoryCopy => Operation::MemoryCopy,
        Hook::MemoryCopyOverlapping => Operation::OverlappingMemoryCopy,
        Hook::MemorySizeOf => Operation::SizeDetermination,
        Hook::MemoryAlignOf => Operation::AlignmentDetermination,
        Hook::MemoryStrideOf => Operation::StrideDetermination,
        Hook::MemoryLayoutOf => Operation::LayoutDetermination,
        Hook::MemoryTrailingLayoutOf => Operation::TrailingLayoutDetermination,
        Hook::RawAllocate => Operation::RawAllocation,
        Hook::RawDeallocate => Operation::RawDeallocation,
        Hook::Allocate => Operation::Allocation,
        Hook::RawBufferAllocate => Operation::Allocation,
        Hook::RawBufferPush => Operation::RawBufferPush,
        Hook::RawBufferPop => Operation::RawBufferPop,
        Hook::Deallocate => Operation::Deallocation,
        Hook::RawBufferCapacity => Operation::RawBufferCapacity,
        Hook::RawBufferInitializedCount => Operation::RawBufferInitializedCount,
        Hook::RawBufferPointer => Operation::RawBufferPointer,
        Hook::RawBufferInitializedSlice => Operation::RawBufferInitializedSlice,
        Hook::RawBufferInitializedSliceMut => Operation::MutableRawBufferInitializedSlice,
        Hook::RawBufferSparePointer => Operation::RawBufferSparePointer,
        Hook::RawBufferSetInitializedCount => Operation::RawBufferSetInitializedCount,
        Hook::RawBufferRelease => Operation::RawBufferRelease,
        Hook::RawBufferReplace => Operation::RawBufferReplace,
        Hook::RawBufferRelocate => Operation::RawBufferRelocate,
        Hook::ByteBufferFill => Operation::ByteBufferFill,
        Hook::ByteBufferRead => Operation::ByteBufferRead,
        Hook::VolatileLoad | Hook::DeviceVolatileLoad => Operation::VolatileRead,
        Hook::VolatileStore | Hook::DeviceVolatileStore => Operation::VolatileWrite,
        Hook::PointerExposeAddress => Operation::PointerExposeAddress,
        Hook::PointerFromExposedAddress => Operation::PointerFromExposedAddress,
        Hook::PointerAddressEqual | Hook::PointerAddressLess => Operation::PointerAddressComparison,
        Hook::CompilerFence => Operation::CompilerFence,
        Hook::HardwareFence => Operation::HardwareFence,
        Hook::CatastrophicAbort => Operation::CatastrophicAbort,
        Hook::DebuggerTrap => Operation::DebuggerTrap,
        Hook::UnreachableTermination => Operation::UnreachableTermination,
        Hook::SpinLoopHint => Operation::SpinLoopHint,
        Hook::TargetFeatureEnabled => Operation::TargetFeatureCheck,
        Hook::InlineAssembly | Hook::DivergingInlineAssembly | Hook::BranchingInlineAssembly => {
            Operation::InlineAssembly
        }
        _ => return None,
    })
}

pub(crate) const fn diagnostic_checked_memory_operation(
    kind: &CheckedMemoryOperationKind,
) -> DiagnosticMemoryOperation {
    if let Some(operation) = crate::atomic::diagnostic_checked_operation(kind) {
        return operation;
    }

    use DiagnosticMemoryOperation as Operation;

    match kind {
        CheckedMemoryOperationKind::UninitNew { .. } => Operation::UninitializedStorage,
        CheckedMemoryOperationKind::UninitPointer {
            kind: MemoryAddressKind::Shared,
            ..
        } => Operation::UninitializedStoragePointer,
        CheckedMemoryOperationKind::UninitPointer {
            kind: MemoryAddressKind::Mutable,
            ..
        } => Operation::MutableUninitializedStoragePointer,
        CheckedMemoryOperationKind::UninitFrom { .. }
        | CheckedMemoryOperationKind::UninitWrite { .. } => Operation::ProtectedStorageWrite,
        CheckedMemoryOperationKind::UninitAssumeInitialized { .. } => Operation::AssumeInitialized,
        CheckedMemoryOperationKind::UninitMove { .. } => Operation::MoveInitialized,
        CheckedMemoryOperationKind::BorrowFrom {
            kind: MemoryAddressKind::Shared,
            ..
        } => Operation::AnchoredSharedBorrow,
        CheckedMemoryOperationKind::BorrowFrom {
            kind: MemoryAddressKind::Mutable,
            ..
        } => Operation::AnchoredMutableBorrow,
        CheckedMemoryOperationKind::Address {
            kind: MemoryAddressKind::Shared,
            ..
        } => Operation::AddressOf,
        CheckedMemoryOperationKind::Address {
            kind: MemoryAddressKind::Mutable,
            ..
        } => Operation::MutableAddressOf,
        CheckedMemoryOperationKind::Null { .. } => Operation::NullPointer,
        CheckedMemoryOperationKind::IsNull { .. } => Operation::PointerNullCheck,
        CheckedMemoryOperationKind::Offset {
            unit: MemoryOffsetUnit::Element,
            ..
        } => Operation::PointerElementOffset,
        CheckedMemoryOperationKind::Offset {
            unit: MemoryOffsetUnit::Byte,
            ..
        } => Operation::PointerByteOffset,
        CheckedMemoryOperationKind::ByteAddress { .. }
        | CheckedMemoryOperationKind::Reinterpret { .. } => Operation::PointerReinterpretation,
        CheckedMemoryOperationKind::CallableFromPointer { .. } => Operation::CallableFromPointer,
        CheckedMemoryOperationKind::PointerFromCallable { .. } => Operation::PointerFromCallable,
        CheckedMemoryOperationKind::Read { .. } => Operation::PointerRead,
        CheckedMemoryOperationKind::Write { .. } => Operation::PointerWrite,
        CheckedMemoryOperationKind::Copy {
            kind: MemoryCopyKind::NonOverlapping,
            ..
        } => Operation::MemoryCopy,
        CheckedMemoryOperationKind::Copy {
            kind: MemoryCopyKind::Overlapping,
            ..
        } => Operation::OverlappingMemoryCopy,
        CheckedMemoryOperationKind::LayoutQuery {
            kind: MemoryLayoutQueryKind::Size,
            ..
        } => Operation::SizeDetermination,
        CheckedMemoryOperationKind::LayoutQuery {
            kind: MemoryLayoutQueryKind::Alignment,
            ..
        } => Operation::AlignmentDetermination,
        CheckedMemoryOperationKind::LayoutQuery {
            kind: MemoryLayoutQueryKind::Stride,
            ..
        } => Operation::StrideDetermination,
        CheckedMemoryOperationKind::LayoutQuery {
            kind: MemoryLayoutQueryKind::Layout | MemoryLayoutQueryKind::LayoutStatus,
            ..
        } => Operation::LayoutDetermination,
        CheckedMemoryOperationKind::LayoutQuery {
            kind: MemoryLayoutQueryKind::Trailing,
            ..
        } => Operation::TrailingLayoutDetermination,
        CheckedMemoryOperationKind::RawAllocate => Operation::RawAllocation,
        CheckedMemoryOperationKind::RawDeallocate => Operation::RawDeallocation,
        CheckedMemoryOperationKind::Allocate => Operation::Allocation,
        CheckedMemoryOperationKind::RawBufferAllocate => Operation::Allocation,
        CheckedMemoryOperationKind::RawBufferPush { .. } => Operation::RawBufferPush,
        CheckedMemoryOperationKind::RawBufferPop { .. } => Operation::RawBufferPop,
        CheckedMemoryOperationKind::Deallocate => Operation::Deallocation,
        CheckedMemoryOperationKind::RawBufferCapacity => Operation::RawBufferCapacity,
        CheckedMemoryOperationKind::RawBufferInitializedCount => {
            Operation::RawBufferInitializedCount
        }
        CheckedMemoryOperationKind::RawBufferPointer => Operation::RawBufferPointer,
        CheckedMemoryOperationKind::RawBufferInitializedSlice => {
            Operation::RawBufferInitializedSlice
        }
        CheckedMemoryOperationKind::RawBufferInitializedSliceMut => {
            Operation::MutableRawBufferInitializedSlice
        }
        CheckedMemoryOperationKind::RawBufferSparePointer { .. } => {
            Operation::RawBufferSparePointer
        }
        CheckedMemoryOperationKind::RawBufferSetInitializedCount => {
            Operation::RawBufferSetInitializedCount
        }
        CheckedMemoryOperationKind::RawBufferRelease { .. } => Operation::RawBufferRelease,
        CheckedMemoryOperationKind::RawBufferReplace { .. } => Operation::RawBufferReplace,
        CheckedMemoryOperationKind::RawBufferRelocate { .. } => Operation::RawBufferRelocate,
        CheckedMemoryOperationKind::ByteBufferFill => Operation::ByteBufferFill,
        CheckedMemoryOperationKind::ByteBufferRead => Operation::ByteBufferRead,
        CheckedMemoryOperationKind::SequenceLength => Operation::SequenceLength,
        CheckedMemoryOperationKind::CallbackState { .. } => Operation::CallbackState,
        CheckedMemoryOperationKind::VolatileRead { .. } => Operation::VolatileRead,
        CheckedMemoryOperationKind::VolatileWrite { .. } => Operation::VolatileWrite,
        CheckedMemoryOperationKind::ExposeAddress { .. } => Operation::PointerExposeAddress,
        CheckedMemoryOperationKind::FromExposedAddress { .. } => {
            Operation::PointerFromExposedAddress
        }
        CheckedMemoryOperationKind::CompareAddress { .. } => Operation::PointerAddressComparison,
        CheckedMemoryOperationKind::Fence {
            compiler_only: true,
            ..
        } => Operation::CompilerFence,
        CheckedMemoryOperationKind::Fence {
            compiler_only: false,
            ..
        } => Operation::HardwareFence,
        CheckedMemoryOperationKind::CatastrophicAbort => Operation::CatastrophicAbort,
        CheckedMemoryOperationKind::DebuggerTrap => Operation::DebuggerTrap,
        CheckedMemoryOperationKind::UnreachableTermination => Operation::UnreachableTermination,
        CheckedMemoryOperationKind::SpinLoopHint => Operation::SpinLoopHint,
        CheckedMemoryOperationKind::TargetFeatureEnabled { .. } => Operation::TargetFeatureCheck,
        CheckedMemoryOperationKind::InlineAssembly { .. } => Operation::InlineAssembly,
        CheckedMemoryOperationKind::AtomicInitialize { .. }
        | CheckedMemoryOperationKind::AtomicLoad { .. }
        | CheckedMemoryOperationKind::AtomicStore { .. }
        | CheckedMemoryOperationKind::AtomicExchange { .. }
        | CheckedMemoryOperationKind::AtomicCompareExchange { .. }
        | CheckedMemoryOperationKind::AtomicFetch { .. }
        | CheckedMemoryOperationKind::AtomicWait { .. }
        | CheckedMemoryOperationKind::AtomicNotify { .. } => {
            panic!("atomic diagnostic operation must be classified above")
        }
    }
}

#[cfg(test)]
mod tests {
    use bray_bound_tree::{CheckedMemoryOperationKind, MemoryOrder};
    use bray_compiler_known::ImplementationHook;

    use super::{diagnostic_checked_memory_operation, diagnostic_memory_operation};

    #[test]
    fn compiler_and_hardware_fences_keep_distinct_structured_categories() {
        let compiler = diagnostic_memory_operation(ImplementationHook::CompilerFence)
            .unwrap_or_else(|| panic!("compiler fence must have a diagnostic category"));

        let hardware = diagnostic_memory_operation(ImplementationHook::HardwareFence)
            .unwrap_or_else(|| panic!("hardware fence must have a diagnostic category"));

        assert_eq!(compiler.as_str(), "compiler_fence");
        assert_eq!(hardware.as_str(), "hardware_fence");
        assert_ne!(compiler, hardware);

        assert_eq!(
            diagnostic_checked_memory_operation(&CheckedMemoryOperationKind::Fence {
                compiler_only: true,
                order: MemoryOrder::SequentiallyConsistent,
            }),
            compiler
        );

        assert_eq!(
            diagnostic_checked_memory_operation(&CheckedMemoryOperationKind::Fence {
                compiler_only: false,
                order: MemoryOrder::SequentiallyConsistent,
            }),
            hardware
        );
    }
}
