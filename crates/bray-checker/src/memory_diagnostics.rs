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

pub(crate) const fn diagnostic_memory_operation(hook: ImplementationHook) -> Option<DiagnosticMemoryOperation> {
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
        Hook::SingleThreadFence => Operation::SingleThreadFence,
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

#[cfg(test)]
mod tests {
    use bray_compiler_known::ImplementationHook;

    use super::diagnostic_memory_operation;

    #[test]
    fn single_thread_and_hardware_fences_keep_distinct_structured_categories() {
        let single_thread = diagnostic_memory_operation(ImplementationHook::SingleThreadFence)
            .unwrap_or_else(|| panic!("single-thread fence must have a diagnostic category"));

        let hardware = diagnostic_memory_operation(ImplementationHook::HardwareFence)
            .unwrap_or_else(|| panic!("hardware fence must have a diagnostic category"));

        assert_eq!(single_thread.as_str(), "single_thread_fence");
        assert_eq!(hardware.as_str(), "hardware_fence");
        assert_ne!(single_thread, hardware);
    }
}
