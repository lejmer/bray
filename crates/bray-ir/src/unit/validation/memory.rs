use bray_bound_tree::CheckedMemoryOperationKind;
use bray_diagnostics::DiagnosticMirValidationRule as Rule;

use crate::{MirMemoryOperation, MirOperationId, MirUnit, MirValidationError, MirValidationSite};

use super::place::validate_operand;

pub(super) fn validate_memory_operation(
    unit: &MirUnit,
    block: crate::MirBlockId,
    operation: MirOperationId,
    memory: &MirMemoryOperation,
) -> Result<(), MirValidationError> {
    let site = MirValidationSite::Operation(operation);

    if !memory.kind().has_valid_atomic_ordering() {
        return Err(site.error(Rule::MemoryAtomicOrdering));
    }

    let expected = memory.kind().operand_count();

    if memory.operands().len() != expected {
        return Err(site.error(Rule::MemoryOperandCount));
    }

    if memory.operand_types().len() != expected {
        return Err(site.error(Rule::MemoryOperandTypeCount));
    }

    for (position, (operand, expected_type)) in memory.operands().iter().zip(memory.operand_types()).enumerate() {
        if validate_operand(unit, operand, block, Some(operation))? != *expected_type {
            return Err(site.error(Rule::MemoryOperandType).about_operand(position));
        }
    }

    // Operation result validation already rejects a value-producing kind without a result type.
    if !memory.kind().produces_value() && memory.result_type().is_some() {
        return Err(site.error(Rule::MemoryResultTypeWithoutValue));
    }

    if !matches!(memory.kind(), CheckedMemoryOperationKind::InlineAssembly { .. })
        && !memory.inline_assembly_symbols().is_empty()
    {
        return Err(site.error(Rule::MemoryAssemblySymbols));
    }

    if let CheckedMemoryOperationKind::InlineAssembly { labels, ref contract, .. } = *memory.kind() {
        if labels.is_some() {
            return Err(site.error(Rule::MemoryAssemblyLabels));
        }

        let symbols = contract
            .operands()
            .filter(|operand| operand.kind() == bray_bound_tree::InlineAssemblyOperandKind::Symbol)
            .count();

        if symbols != memory.inline_assembly_symbols().len() {
            return Err(site.error(Rule::AssemblySymbolCount));
        }
    }

    let types = memory.operand_types();
    let result = memory.result_type();

    // Each kind relates its operand and result types to the types the kind names.
    let (operands_fit, result_fits) =
        match *memory.kind() {
            CheckedMemoryOperationKind::UninitNew { .. }
            | CheckedMemoryOperationKind::UninitPointer { .. }
            | CheckedMemoryOperationKind::BorrowFrom { .. }
            | CheckedMemoryOperationKind::Address { .. }
            | CheckedMemoryOperationKind::Null { .. }
            | CheckedMemoryOperationKind::IsNull { .. }
            | CheckedMemoryOperationKind::ByteAddress { .. }
            | CheckedMemoryOperationKind::Reinterpret { .. }
            | CheckedMemoryOperationKind::CallableFromPointer { .. }
            | CheckedMemoryOperationKind::PointerFromCallable { .. }
            | CheckedMemoryOperationKind::ExposeAddress { .. }
            | CheckedMemoryOperationKind::FromExposedAddress { .. }
            | CheckedMemoryOperationKind::CompareAddress { .. }
            | CheckedMemoryOperationKind::LayoutQuery { .. }
            | CheckedMemoryOperationKind::Allocate
            | CheckedMemoryOperationKind::Deallocate
            | CheckedMemoryOperationKind::RawBufferCapacity
            | CheckedMemoryOperationKind::RawBufferInitializedCount
            | CheckedMemoryOperationKind::RawBufferPointer
            | CheckedMemoryOperationKind::RawBufferInitializedSlice
            | CheckedMemoryOperationKind::RawBufferInitializedSliceMut
            | CheckedMemoryOperationKind::RawBufferSparePointer { .. }
            | CheckedMemoryOperationKind::RawBufferSetInitializedCount
            | CheckedMemoryOperationKind::RawBufferRelease { .. }
            | CheckedMemoryOperationKind::RawBufferReplace { .. }
            | CheckedMemoryOperationKind::RawBufferGrow { .. }
            | CheckedMemoryOperationKind::ByteBufferFill
            | CheckedMemoryOperationKind::ByteBufferRead
            | CheckedMemoryOperationKind::SequenceLength
            | CheckedMemoryOperationKind::CallbackState { .. }
            | CheckedMemoryOperationKind::Fence { .. }
            | CheckedMemoryOperationKind::CatastrophicAbort
            | CheckedMemoryOperationKind::DebuggerTrap
            | CheckedMemoryOperationKind::UnreachableTermination
            | CheckedMemoryOperationKind::SpinLoopHint
            | CheckedMemoryOperationKind::AtomicInitialize { .. }
            | CheckedMemoryOperationKind::AtomicNotify { .. } => (true, true),
            // Lowering replaces a target feature query with its answer.
            CheckedMemoryOperationKind::TargetFeatureEnabled { .. } => (false, false),
            CheckedMemoryOperationKind::UninitFrom { element } => (types[0] == element, true),
            CheckedMemoryOperationKind::UninitWrite { element }
            | CheckedMemoryOperationKind::RawBufferPush { element } => (types[1] == element, true),
            CheckedMemoryOperationKind::UninitAssumeInitialized { element }
            | CheckedMemoryOperationKind::UninitMove { element }
            | CheckedMemoryOperationKind::RawBufferPop { element } => (true, result == Some(element)),
            CheckedMemoryOperationKind::Offset { .. } => (true, result == Some(types[0])),
            // Both bounds are indexes of the same type.
            CheckedMemoryOperationKind::BorrowRangeFrom { .. } => (types[2] == types[3], true),
            CheckedMemoryOperationKind::Read { pointee, .. }
            | CheckedMemoryOperationKind::VolatileRead { pointee, .. } => (true, result == Some(pointee)),
            CheckedMemoryOperationKind::Write { pointee }
            | CheckedMemoryOperationKind::VolatileWrite { pointee, .. } => (types[1] == pointee, true),
            CheckedMemoryOperationKind::Copy { .. }
            | CheckedMemoryOperationKind::RawAllocate
            | CheckedMemoryOperationKind::RawBufferRelocate { .. } => (types[0] == types[1], true),
            CheckedMemoryOperationKind::RawDeallocate => (types[1] == types[2], true),
            CheckedMemoryOperationKind::RawBufferAllocate => (types.iter().all(|ty| *ty == types[0]), true),
            CheckedMemoryOperationKind::InlineAssembly { inputs, output, .. } => (types[0] == inputs, result == output),
            CheckedMemoryOperationKind::AtomicLoad { value, .. } => (true, result == Some(value)),
            CheckedMemoryOperationKind::AtomicStore { value, .. }
            | CheckedMemoryOperationKind::AtomicWait { value, .. } => (types[1] == value, true),
            CheckedMemoryOperationKind::AtomicExchange { value, .. }
            | CheckedMemoryOperationKind::AtomicFetch { value, .. } => (types[1] == value, result == Some(value)),
            CheckedMemoryOperationKind::AtomicCompareExchange { value, .. } => {
                (types[1] == value && types[2] == value, true)
            }
        };

    if !operands_fit {
        return Err(site.error(Rule::MemoryKindOperandType));
    }

    if !result_fits {
        return Err(site.error(Rule::MemoryKindResultType));
    }

    Ok(())
}
