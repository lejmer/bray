use bray_bound_tree::{
    AtomicFetchKind, BoundExpressionId, CheckedMemoryOperationKind, CheckedMemoryOperations, MemoryOrder,
};
use bray_compiler_known::{ImplementationHook, RepresentationRole};
use bray_diagnostics::{
    Diagnostic, DiagnosticArg, DiagnosticBag, DiagnosticKind, DiagnosticLabel, DiagnosticLabelKind,
    DiagnosticMemoryOperation, SeverityKind,
};
use bray_symbols::{GenericArgument, TypeId};
use bray_target::TargetAtomicRepresentation;

use crate::diagnostic::expression_span;
use crate::{CheckerOutcome, CheckerRequestContext, CheckerUnitView};

pub(crate) const fn atomic_hook(hook: ImplementationHook) -> bool {
    matches!(
        hook,
        ImplementationHook::AtomicInitialize
            | ImplementationHook::AtomicLoad
            | ImplementationHook::AtomicStore
            | ImplementationHook::AtomicExchange
            | ImplementationHook::AtomicCompareExchange
            | ImplementationHook::AtomicCompareExchangeWeak
            | ImplementationHook::AtomicFetchAdd
            | ImplementationHook::AtomicFetchSub
            | ImplementationHook::AtomicFetchAnd
            | ImplementationHook::AtomicFetchOr
            | ImplementationHook::AtomicFetchXor
            | ImplementationHook::AtomicFence
            | ImplementationHook::AtomicSingleThreadFence
            | ImplementationHook::AtomicWait
            | ImplementationHook::AtomicNotifyOne
            | ImplementationHook::AtomicNotifyAll
    )
}

pub(crate) const fn diagnostic_hook(hook: ImplementationHook) -> Option<DiagnosticMemoryOperation> {
    use DiagnosticMemoryOperation as Operation;
    use ImplementationHook as Hook;

    Some(match hook {
        Hook::AtomicInitialize => Operation::AtomicInitialization,
        Hook::AtomicLoad => Operation::AtomicLoad,
        Hook::AtomicStore => Operation::AtomicStore,
        Hook::AtomicExchange => Operation::AtomicExchange,
        Hook::AtomicCompareExchange => Operation::AtomicCompareExchange,
        Hook::AtomicCompareExchangeWeak => Operation::AtomicCompareExchangeWeak,
        Hook::AtomicFetchAdd => Operation::AtomicFetchAdd,
        Hook::AtomicFetchSub => Operation::AtomicFetchSubtract,
        Hook::AtomicFetchAnd => Operation::AtomicFetchAnd,
        Hook::AtomicFetchOr => Operation::AtomicFetchOr,
        Hook::AtomicFetchXor => Operation::AtomicFetchXor,
        Hook::AtomicFence => Operation::AtomicFence,
        Hook::AtomicSingleThreadFence => Operation::AtomicSingleThreadFence,
        Hook::AtomicWait => Operation::AtomicWait,
        Hook::AtomicNotifyOne => Operation::AtomicNotifyOne,
        Hook::AtomicNotifyAll => Operation::AtomicNotifyAll,
        _ => return None,
    })
}

pub(crate) fn classify_atomic_operation<C>(
    request: CheckerUnitView<'_, C>,
    hook: ImplementationHook,
    arguments: &[GenericArgument],
    expression: BoundExpressionId,
    diagnostics: &mut DiagnosticBag,
) -> Result<Option<CheckedMemoryOperationKind>, CheckerOutcome<CheckedMemoryOperations, C::UpstreamError>>
where
    C: CheckerRequestContext + ?Sized,
{
    use CheckedMemoryOperationKind as Kind;
    use ImplementationHook as Hook;

    let operation =
        crate::memory::diagnostics::diagnostic_memory_operation(hook).unwrap_or_else(|| panic!("classify_atomic_operation requires memory operation diagnostic classification, expression: {expression:?}, hook: {hook:?}"));

    let parsed = match parse_atomic_arguments(request, arguments) {
        Some(parsed) => parsed,
        None => {
            add_invalid_atomic_order_diagnostic(request, expression, operation, diagnostics)?;

            return Ok(None);
        }
    };

    // The conditions of the call show that the other operations are available for the type.
    if matches!(hook, Hook::AtomicWait | Hook::AtomicNotifyOne | Hook::AtomicNotifyAll)
        && !can_park_a_thread(request, &parsed)?
    {
        add_unavailable_atomic_operation_diagnostic(request, expression, operation, diagnostics)?;

        return Ok(None);
    }

    let kind = match (hook, parsed.as_slice()) {
        (Hook::AtomicInitialize, [AtomicGenericArgument::Type(value)]) => Kind::AtomicInitialize { value: *value },
        (
            Hook::AtomicLoad,
            [
                AtomicGenericArgument::Type(value),
                AtomicGenericArgument::Order(order),
            ],
        ) if order.valid_for_load() => Kind::AtomicLoad { value: *value, order: *order },
        (
            Hook::AtomicStore,
            [
                AtomicGenericArgument::Type(value),
                AtomicGenericArgument::Order(order),
            ],
        ) if order.valid_for_store() => Kind::AtomicStore { value: *value, order: *order },
        (
            Hook::AtomicExchange,
            [
                AtomicGenericArgument::Type(value),
                AtomicGenericArgument::Order(order),
            ],
        ) => Kind::AtomicExchange { value: *value, order: *order },
        (
            Hook::AtomicCompareExchange | Hook::AtomicCompareExchangeWeak,
            [
                AtomicGenericArgument::Type(value),
                AtomicGenericArgument::Order(success),
                AtomicGenericArgument::Order(failure),
            ],
        ) if success.permits_failure(*failure) => Kind::AtomicCompareExchange {
            value: *value,
            weak: hook == Hook::AtomicCompareExchangeWeak,
            success: *success,
            failure: *failure,
        },
        (
            Hook::AtomicFetchAdd
            | Hook::AtomicFetchSub
            | Hook::AtomicFetchAnd
            | Hook::AtomicFetchOr
            | Hook::AtomicFetchXor,
            [
                AtomicGenericArgument::Type(value),
                AtomicGenericArgument::Order(order),
            ],
        ) => Kind::AtomicFetch {
            value: *value,
            kind: fetch_kind(hook),
            order: *order,
        },
        (Hook::AtomicFence | Hook::AtomicSingleThreadFence, [AtomicGenericArgument::Order(order)])
            if order.valid_for_fence() =>
        {
            Kind::Fence {
                compiler_only: hook == Hook::AtomicSingleThreadFence,
                order: *order,
            }
        }
        (
            Hook::AtomicWait,
            [
                AtomicGenericArgument::Type(value),
                AtomicGenericArgument::Order(order),
            ],
        ) if order.valid_for_load() => Kind::AtomicWait { value: *value, order: *order },
        (Hook::AtomicNotifyOne | Hook::AtomicNotifyAll, [AtomicGenericArgument::Type(value)]) => {
            Kind::AtomicNotify { value: *value, all: hook == Hook::AtomicNotifyAll }
        }
        (hook, _) if atomic_hook(hook) => {
            add_invalid_atomic_order_diagnostic(request, expression, operation, diagnostics)?;

            return Ok(None);
        }
        (hook, _) => {
            panic!(
                "Atomic classification received a hook outside the atomic operation catalog. in classify_atomic_operation, hook: {:?}, argument_count: {:?}",
                hook,
                parsed.len()
            );
        }
    };

    Ok(Some(kind))
}

/// Returns the target atomic representation for one compiler-known value representation.
///
/// Target-sized integers use `pointer_width_bits` to select their integer storage width.
pub const fn atomic_target_representation(
    role: RepresentationRole,
    pointer_width_bits: u16,
) -> Option<TargetAtomicRepresentation> {
    match role {
        RepresentationRole::ScalarBool | RepresentationRole::ScalarI8 | RepresentationRole::ScalarU8 => {
            Some(TargetAtomicRepresentation::U8)
        }
        RepresentationRole::ScalarI16 | RepresentationRole::ScalarU16 => Some(TargetAtomicRepresentation::U16),
        RepresentationRole::ScalarI32 | RepresentationRole::ScalarU32 => Some(TargetAtomicRepresentation::U32),
        RepresentationRole::ScalarI64 | RepresentationRole::ScalarU64 => Some(TargetAtomicRepresentation::U64),
        RepresentationRole::ScalarI128 | RepresentationRole::ScalarU128 => Some(TargetAtomicRepresentation::U128),
        RepresentationRole::ScalarIsize | RepresentationRole::ScalarUsize => {
            TargetAtomicRepresentation::for_storage_size((pointer_width_bits / 8) as u64)
        }
        RepresentationRole::RawPointer | RepresentationRole::FunctionPointer => {
            Some(TargetAtomicRepresentation::Pointer)
        }
        _ => None,
    }
}

#[derive(Clone, Copy)]
enum AtomicGenericArgument {
    Type(TypeId),
    Order(MemoryOrder),
}

fn parse_atomic_arguments<C>(
    request: CheckerUnitView<'_, C>,
    arguments: &[GenericArgument],
) -> Option<Vec<AtomicGenericArgument>>
where
    C: CheckerRequestContext + ?Sized,
{
    arguments
        .iter()
        .map(|argument| match argument {
            GenericArgument::Type(ty) => Some(AtomicGenericArgument::Type(*ty)),
            GenericArgument::Constant(term) => {
                let value = request.semantic_values().constant_term_integer(*term);

                value
                    .and_then(|value| value.to_u64())
                    .and_then(MemoryOrder::from_u64)
                    .map(AtomicGenericArgument::Order)
            }
        })
        .collect()
}

/// Whether the target can wait for a change of an atomic value. An open type doesn't show whether it can.
fn can_park_a_thread<C>(
    request: CheckerUnitView<'_, C>,
    arguments: &[AtomicGenericArgument],
) -> Result<bool, CheckerOutcome<CheckedMemoryOperations, C::UpstreamError>>
where
    C: CheckerRequestContext + ?Sized,
{
    let Some(AtomicGenericArgument::Type(value)) = arguments.first() else {
        panic!("waiting and notifying name the type of the atomic value first");
    };

    let representation = request
        .context()
        .atomic_representation(*value)
        .map_err(CheckerOutcome::from_query_error)?;

    let atomics = request.selected_target().properties().atomics();

    Ok(representation.is_some_and(|representation| atomics.representation(representation).wait_notify()))
}

const fn fetch_kind(hook: ImplementationHook) -> AtomicFetchKind {
    match hook {
        ImplementationHook::AtomicFetchAdd => AtomicFetchKind::Add,
        ImplementationHook::AtomicFetchSub => AtomicFetchKind::Subtract,
        ImplementationHook::AtomicFetchAnd => AtomicFetchKind::And,
        ImplementationHook::AtomicFetchOr => AtomicFetchKind::Or,
        ImplementationHook::AtomicFetchXor => AtomicFetchKind::Xor,
        _ => panic!("atomic fetch hook required"),
    }
}

fn add_invalid_atomic_order_diagnostic<C>(
    request: CheckerUnitView<'_, C>,
    expression: BoundExpressionId,
    operation: DiagnosticMemoryOperation,
    diagnostics: &mut DiagnosticBag,
) -> Result<(), CheckerOutcome<CheckedMemoryOperations, C::UpstreamError>>
where
    C: CheckerRequestContext + ?Sized,
{
    let span = expression_span(request, expression);

    diagnostics.add(
        Diagnostic::new(DiagnosticKind::CheckingInvalidAtomicMemoryOrder, SeverityKind::Error)
            .with_primary_span(span)
            .with_label(DiagnosticLabel::primary(DiagnosticLabelKind::MemoryOperationFailure, span))
            .with_arg(DiagnosticArg::memory_operation(operation)),
    );

    Ok(())
}

fn add_unavailable_atomic_operation_diagnostic<C>(
    request: CheckerUnitView<'_, C>,
    expression: BoundExpressionId,
    operation: DiagnosticMemoryOperation,
    diagnostics: &mut DiagnosticBag,
) -> Result<(), CheckerOutcome<CheckedMemoryOperations, C::UpstreamError>>
where
    C: CheckerRequestContext + ?Sized,
{
    let span = expression_span(request, expression);

    crate::memory::diagnostics::add_target_memory_operation_unavailable(
        span,
        request.selected_target().identity(),
        operation,
        diagnostics,
    );

    Ok(())
}

#[cfg(test)]
mod tests {
    use bray_compiler_known::RepresentationRole;
    use bray_target::TargetAtomicRepresentation;

    use super::atomic_target_representation;

    #[test]
    fn language_scalar_roles_map_to_exact_target_atomic_representations() {
        assert_eq!(
            atomic_target_representation(RepresentationRole::ScalarBool, 64),
            Some(TargetAtomicRepresentation::U8)
        );

        assert_eq!(
            atomic_target_representation(RepresentationRole::ScalarI32, 64),
            Some(TargetAtomicRepresentation::U32)
        );

        assert_eq!(
            atomic_target_representation(RepresentationRole::ScalarU128, 64),
            Some(TargetAtomicRepresentation::U128)
        );

        assert_eq!(
            atomic_target_representation(RepresentationRole::RawPointer, 64),
            Some(TargetAtomicRepresentation::Pointer)
        );

        assert_eq!(atomic_target_representation(RepresentationRole::ScalarR32, 64), None);

        assert_eq!(
            atomic_target_representation(RepresentationRole::ScalarUsize, 32),
            Some(TargetAtomicRepresentation::U32)
        );

        assert_eq!(
            atomic_target_representation(RepresentationRole::ScalarIsize, 64),
            Some(TargetAtomicRepresentation::U64)
        );
    }
}
