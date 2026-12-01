use std::collections::BTreeMap;

use bray_bound_tree::{
    CheckedMemoryOperationKind, CheckedMemoryOperations, MemoryAddressKind, MemoryCopyKind,
    MemoryLayoutQueryKind, MemoryOffsetUnit, MemoryReadKind,
};
use bray_compiler_known::ImplementationHook;
use bray_diagnostics::{
    Diagnostic, DiagnosticArg, DiagnosticBag, DiagnosticKind, DiagnosticLabel, DiagnosticLabelKind,
    SeverityKind,
};
use bray_symbols::{GenericArgument, TypeId};

use crate::{CheckerOutcome, CheckerRequestContext, CheckerUnitView, type_is_copyable};

pub(super) fn classify_operation<C>(
    request: CheckerUnitView<'_, C>,
    hook: ImplementationHook,
    generic_arguments: &[GenericArgument],
    expression: bray_bound_tree::BoundExpressionId,
    read_kinds: &mut BTreeMap<TypeId, MemoryReadKind>,
    diagnostics: &mut DiagnosticBag,
) -> Result<
    Option<CheckedMemoryOperationKind>,
    CheckerOutcome<CheckedMemoryOperations, C::UpstreamError>,
>
where
    C: CheckerRequestContext + ?Sized,
{
    if crate::atomic::atomic_hook(hook) {
        return crate::atomic::classify_atomic_operation(
            request,
            hook,
            generic_arguments,
            expression,
            diagnostics,
        );
    }

    let types = memory_type_arguments(generic_arguments)?;

    if let Some(kind) =
        crate::target_control::classify_operation(request, hook, &types, read_kinds, diagnostics)?
    {
        return Ok(Some(kind));
    }

    classify_core_operation(request, hook, &types, expression, read_kinds, diagnostics)
}

fn memory_type_arguments<Upstream>(
    arguments: &[GenericArgument],
) -> Result<Vec<TypeId>, CheckerOutcome<CheckedMemoryOperations, Upstream>> {
    arguments
        .iter()
        .enumerate()
        .map(|(ordinal, argument)| match argument {
            GenericArgument::Type(ty) => Ok(*ty),
            GenericArgument::Constant(_) => panic!("A memory operation received a generic argument with the wrong category. in memory_type_arguments, ordinal: {:?}, actual: {:?}", ordinal, argument.kind()),
        })
        .collect()
}

fn classify_core_operation<C>(
    request: CheckerUnitView<'_, C>,
    hook: ImplementationHook,
    types: &[TypeId],
    expression: bray_bound_tree::BoundExpressionId,
    read_kinds: &mut BTreeMap<TypeId, MemoryReadKind>,
    diagnostics: &mut DiagnosticBag,
) -> Result<
    Option<CheckedMemoryOperationKind>,
    CheckerOutcome<CheckedMemoryOperations, C::UpstreamError>,
>
where
    C: CheckerRequestContext + ?Sized,
{
    if matches!(
        hook,
        ImplementationHook::CallableFromPointer | ImplementationHook::PointerFromCallable
    ) && !validate_callable_address_type(request, hook, types, expression, diagnostics)?
    {
        return Ok(None);
    }

    if matches!(
        hook,
        ImplementationHook::FunctionPointerReinterpret
            | ImplementationHook::FunctionPointerFromData
            | ImplementationHook::FunctionPointerToData
    ) && !validate_function_pointer_target(request, hook, expression, diagnostics)
    {
        return Ok(None);
    }

    if let Some(kind) = MemoryLayoutQueryKind::for_implementation_hook(hook)
        && !validate_layout_query_type(request, hook, kind, types, expression, diagnostics)?
    {
        return Ok(None);
    }

    if memory_operation_requires_complete_pointee(hook)
        && !validate_memory_pointee_type(request, hook, types, expression, diagnostics)?
    {
        return Ok(None);
    }

    if let Some(kind) =
        classify_direct_memory_operation(request, hook, types, read_kinds, diagnostics)?
    {
        return Ok(Some(kind));
    }

    match hook {
        ImplementationHook::RawAllocate
        | ImplementationHook::RawDeallocate
        | ImplementationHook::Allocate
        | ImplementationHook::Deallocate
        | ImplementationHook::RawBufferPush
        | ImplementationHook::RawBufferPop
        | ImplementationHook::RawBufferAllocate
        | ImplementationHook::RawBufferCapacity
        | ImplementationHook::RawBufferInitializedCount
        | ImplementationHook::RawBufferPointer
        | ImplementationHook::RawBufferInitializedSlice
        | ImplementationHook::RawBufferInitializedSliceMut
        | ImplementationHook::RawBufferSparePointer
        | ImplementationHook::RawBufferSetInitializedCount
        | ImplementationHook::RawBufferRelease
        | ImplementationHook::RawBufferReplace
        | ImplementationHook::RawBufferRelocate
        | ImplementationHook::ByteBufferFill
        | ImplementationHook::ByteBufferRead => {
            classify_allocation_and_buffer_operation(hook, types)
        }
        ImplementationHook::VolatileLoad
        | ImplementationHook::VolatileStore
        | ImplementationHook::DeviceVolatileLoad
        | ImplementationHook::DeviceVolatileStore
        | ImplementationHook::PointerExposeAddress
        | ImplementationHook::PointerFromExposedAddress
        | ImplementationHook::PointerAddressEqual
        | ImplementationHook::PointerAddressLess
        | ImplementationHook::CompilerFence
        | ImplementationHook::HardwareFence
        | ImplementationHook::CatastrophicAbort
        | ImplementationHook::DebuggerTrap
        | ImplementationHook::UnreachableTermination
        | ImplementationHook::SpinLoopHint
        | ImplementationHook::TargetFeatureEnabled
        | ImplementationHook::InlineAssembly
        | ImplementationHook::DivergingInlineAssembly
        | ImplementationHook::BranchingInlineAssembly
        | ImplementationHook::AtomicInitialize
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
        | ImplementationHook::AtomicCompilerFence
        | ImplementationHook::AtomicWait
        | ImplementationHook::AtomicNotifyOne
        | ImplementationHook::AtomicNotifyAll => panic!(
            "Semantic-selection inputs do not describe the requested bound unit or operation category. in classify_core_operation"
        ),
        ImplementationHook::FutureStart
        | ImplementationHook::TaskJoin
        | ImplementationHook::TaskCancel
        | ImplementationHook::BlockingExecution
        | ImplementationHook::ComputeExecution
        | ImplementationHook::MainThreadExecution
        | ImplementationHook::CurrentRunCancellationObservation
        | ImplementationHook::CurrentRunCancellationPropagation
        | ImplementationHook::NativeThreadExecution
        | ImplementationHook::NativeThreadStart
        | ImplementationHook::CurrentNativeThreadIdentity
        | ImplementationHook::MainNativeThreadIdentity
        | ImplementationHook::NativeThreadPanicReporting
        | ImplementationHook::TaskEventCreation
        | ImplementationHook::TaskEventSignal
        | ImplementationHook::TaskEventDestruction
        | ImplementationHook::TaskEventWait
        | ImplementationHook::TaskYield
        | ImplementationHook::SequenceLength
        | ImplementationHook::SequenceIsEmpty
        | ImplementationHook::NullableIsPresent
        | ImplementationHook::NullableIsAbsent
        | ImplementationHook::StringScalarCount
        | ImplementationHook::StringIsEmpty
        | ImplementationHook::StringEquals
        | ImplementationHook::StringScalarAt
        | ImplementationHook::StringScalarSlice
        | ImplementationHook::StringUtf8
        | ImplementationHook::StringFromUtf8
        | ImplementationHook::CharacterScalarValue
        | ImplementationHook::CharacterFromScalarValue
        | ImplementationHook::CharacterUtf8Length
        | ImplementationHook::CharacterUtf8Byte
        | ImplementationHook::CharacterIsAlphabetic
        | ImplementationHook::CharacterIsNumeric
        | ImplementationHook::CharacterIsWhitespace
        | ImplementationHook::NumericTruncate
        | ImplementationHook::NumericTruncationSupported
        | ImplementationHook::NumericTruncationDomain
        | ImplementationHook::RangeSharedIterate
        | ImplementationHook::RangeMoveIterate
        | ImplementationHook::RangeNext
        | ImplementationHook::GeneratorSharedIterate
        | ImplementationHook::GeneratorSharedNext
        | ImplementationHook::GeneratorMoveIterate
        | ImplementationHook::GeneratorMoveNext
        | ImplementationHook::TestingFail => Ok(None),
        hook => panic!(
            "Memory-operation classification received a hook outside its operation catalog. in classify_core_operation, hook: {:?}",
            hook
        ),
    }
}

fn classify_direct_memory_operation<C>(
    request: CheckerUnitView<'_, C>,
    hook: ImplementationHook,
    types: &[TypeId],
    read_kinds: &mut BTreeMap<TypeId, MemoryReadKind>,
    diagnostics: &mut DiagnosticBag,
) -> Result<
    Option<CheckedMemoryOperationKind>,
    CheckerOutcome<CheckedMemoryOperations, C::UpstreamError>,
>
where
    C: CheckerRequestContext + ?Sized,
{
    let kind = match hook {
        ImplementationHook::UninitNew => CheckedMemoryOperationKind::UninitNew {
            element: one_type_argument(types)?,
        },
        ImplementationHook::UninitFrom => CheckedMemoryOperationKind::UninitFrom {
            element: one_type_argument(types)?,
        },
        ImplementationHook::UninitPointer => CheckedMemoryOperationKind::UninitPointer {
            kind: MemoryAddressKind::Shared,
            element: one_type_argument(types)?,
        },
        ImplementationHook::UninitPointerMut => CheckedMemoryOperationKind::UninitPointer {
            kind: MemoryAddressKind::Mutable,
            element: one_type_argument(types)?,
        },
        ImplementationHook::UninitWrite => CheckedMemoryOperationKind::UninitWrite {
            element: one_type_argument(types)?,
        },
        ImplementationHook::UninitAssumeInitialized => {
            CheckedMemoryOperationKind::UninitAssumeInitialized {
                element: one_type_argument(types)?,
            }
        }
        ImplementationHook::UninitMove => CheckedMemoryOperationKind::UninitMove {
            element: one_type_argument(types)?,
        },
        ImplementationHook::BorrowFrom | ImplementationHook::BorrowMutFrom => {
            let [pointee, _authority] = types else {
                panic!("Semantic-selection inputs do not describe the requested bound unit or operation category. in classify_direct_memory_operation");
            };

            CheckedMemoryOperationKind::BorrowFrom {
                kind: if hook == ImplementationHook::BorrowFrom {
                    MemoryAddressKind::Shared
                } else {
                    MemoryAddressKind::Mutable
                },
                pointee: *pointee,
            }
        }
        ImplementationHook::AddressOf | ImplementationHook::AddressOfMut => {
            CheckedMemoryOperationKind::Address {
                kind: if hook == ImplementationHook::AddressOf {
                    MemoryAddressKind::Shared
                } else {
                    MemoryAddressKind::Mutable
                },
                pointee: one_type_argument(types)?,
            }
        }
        ImplementationHook::RawPointerNull => CheckedMemoryOperationKind::Null {
            pointee: one_type_argument(types)?,
        },
        ImplementationHook::RawPointerIsNull => CheckedMemoryOperationKind::IsNull {
            pointee: one_type_argument(types)?,
        },
        ImplementationHook::RawPointerOffset | ImplementationHook::RawPointerByteOffset => {
            CheckedMemoryOperationKind::Offset {
                unit: if hook == ImplementationHook::RawPointerOffset {
                    MemoryOffsetUnit::Element
                } else {
                    MemoryOffsetUnit::Byte
                },
                pointee: one_type_argument(types)?,
            }
        }
        ImplementationHook::RawPointerByteAddress => CheckedMemoryOperationKind::ByteAddress {
            pointee: one_type_argument(types)?,
        },
        ImplementationHook::RawPointerReinterpret | ImplementationHook::FunctionPointerReinterpret => {
            let [target, source] = types else {
                panic!("Semantic-selection inputs do not describe the requested bound unit or operation category. in classify_direct_memory_operation");
            };

            CheckedMemoryOperationKind::Reinterpret {
                source: *source,
                target: *target,
            }
        }
        ImplementationHook::FunctionPointerFromData | ImplementationHook::FunctionPointerToData => {
            let callable = one_type_argument(types)?;

            let byte = crate::representation::representation_type(
                request,
                bray_compiler_known::RepresentationRole::ScalarU8,
            );

            let (source, target) = if hook == ImplementationHook::FunctionPointerFromData {
                (byte, callable)
            } else {
                (callable, byte)
            };

            CheckedMemoryOperationKind::Reinterpret { source, target }
        }
        ImplementationHook::CallableFromPointer => {
            CheckedMemoryOperationKind::CallableFromPointer {
                callable: one_type_argument(types)?,
            }
        }
        ImplementationHook::PointerFromCallable => {
            CheckedMemoryOperationKind::PointerFromCallable {
                callable: one_type_argument(types)?,
            }
        }
        ImplementationHook::CallbackState | ImplementationHook::TransferredValueBorrow => {
            CheckedMemoryOperationKind::CallbackState {
                state: one_type_argument(types)?,
            }
        }
        ImplementationHook::RawPointerRead => {
            let pointee = one_type_argument(types)?;
            let kind = memory_read_kind(request, pointee, read_kinds, diagnostics)?;

            CheckedMemoryOperationKind::Read { pointee, kind }
        }
        ImplementationHook::RawPointerWrite => CheckedMemoryOperationKind::Write {
            pointee: one_type_argument(types)?,
        },
        ImplementationHook::MemoryCopy | ImplementationHook::MemoryCopyOverlapping => {
            CheckedMemoryOperationKind::Copy {
                pointee: one_type_argument(types)?,
                kind: if hook == ImplementationHook::MemoryCopy {
                    MemoryCopyKind::NonOverlapping
                } else {
                    MemoryCopyKind::Overlapping
                },
            }
        }
        ImplementationHook::MemorySizeOf
        | ImplementationHook::MemoryAlignOf
        | ImplementationHook::MemoryStrideOf
        | ImplementationHook::MemoryLayoutOf
        | ImplementationHook::MemoryTrailingLayoutOf => CheckedMemoryOperationKind::LayoutQuery {
            ty: one_type_argument(types)?,
            kind: MemoryLayoutQueryKind::for_implementation_hook(hook).unwrap_or_else(|| panic!("classify_direct_memory_operation requires layout query classification, hook: {hook:?}")),
        },
        _ => return Ok(None),
    };

    Ok(Some(kind))
}

fn one_type_argument<Upstream>(
    types: &[TypeId],
) -> Result<TypeId, CheckerOutcome<CheckedMemoryOperations, Upstream>> {
    let [ty] = types else {
        panic!(
            "Semantic-selection inputs do not describe the requested bound unit or operation category. in one_type_argument"
        );
    };

    Ok(*ty)
}

const fn memory_operation_requires_complete_pointee(hook: ImplementationHook) -> bool {
    matches!(
        hook,
        ImplementationHook::UninitFrom
            | ImplementationHook::UninitNew
            | ImplementationHook::UninitPointer
            | ImplementationHook::UninitPointerMut
            | ImplementationHook::UninitWrite
            | ImplementationHook::UninitAssumeInitialized
            | ImplementationHook::UninitMove
            | ImplementationHook::BorrowFrom
            | ImplementationHook::BorrowMutFrom
            | ImplementationHook::RawPointerOffset
            | ImplementationHook::RawPointerRead
            | ImplementationHook::RawPointerWrite
            | ImplementationHook::MemoryCopy
            | ImplementationHook::MemoryCopyOverlapping
            | ImplementationHook::RawBufferAllocate
            | ImplementationHook::RawBufferPush
            | ImplementationHook::RawBufferPop
    )
}

fn validate_memory_pointee_type<C>(
    request: CheckerUnitView<'_, C>,
    hook: ImplementationHook,
    types: &[TypeId],
    expression: bray_bound_tree::BoundExpressionId,
    diagnostics: &mut DiagnosticBag,
) -> Result<bool, CheckerOutcome<CheckedMemoryOperations, C::UpstreamError>>
where
    C: CheckerRequestContext + ?Sized,
{
    let Some(pointee) = types.first().copied() else {
        panic!(
            "Semantic-selection inputs do not describe the requested bound unit or operation category. in validate_memory_pointee_type"
        );
    };

    let complete =
        crate::representation::type_supports_complete_fixed_layout(request.context(), pointee)
            .map_err(CheckerOutcome::from_query_error)?;

    let data = request.semantic_values().type_data(pointee);

    if matches!(data, bray_symbols::TypeData::Error) || complete {
        return Ok(true);
    }

    let operation =
        crate::memory_diagnostics::diagnostic_memory_operation(hook).unwrap_or_else(|| panic!("validate_memory_pointee_type requires memory operation diagnostic classification, expression: {expression:?}, hook: {hook:?}"));

    let span = crate::diagnostic::expression_extent_span(request, expression);

    diagnostics.add(
        Diagnostic::new(
            crate::diagnostic::diagnostic_id(diagnostics.len()),
            DiagnosticKind::CheckingMemoryPointeeTypeUnsupported,
            SeverityKind::Error,
        )
        .with_primary_span(span)
        .with_label(DiagnosticLabel::primary(
            DiagnosticLabelKind::MemoryOperationFailure,
            span,
        ))
        .with_arg(DiagnosticArg::memory_operation(operation)),
    );

    Ok(false)
}

fn validate_layout_query_type<C>(
    request: CheckerUnitView<'_, C>,
    hook: ImplementationHook,
    kind: MemoryLayoutQueryKind,
    types: &[TypeId],
    expression: bray_bound_tree::BoundExpressionId,
    diagnostics: &mut DiagnosticBag,
) -> Result<bool, CheckerOutcome<CheckedMemoryOperations, C::UpstreamError>>
where
    C: CheckerRequestContext + ?Sized,
{
    let [ty] = types else {
        panic!(
            "Semantic-selection inputs do not describe the requested bound unit or operation category. in validate_layout_query_type"
        );
    };

    if layout_query_type_supported(request.context(), *ty, kind)
        .map_err(CheckerOutcome::from_query_error)?
    {
        return Ok(true);
    }

    let span = crate::diagnostic::expression_extent_span(request, expression);

    diagnostics.add(layout_query_type_diagnostic(
        kind,
        hook,
        diagnostics.len(),
        Some(span),
    ));

    Ok(false)
}

pub(crate) fn layout_query_type_supported<C: CheckerRequestContext + ?Sized>(
    context: &C,
    ty: TypeId,
    kind: MemoryLayoutQueryKind,
) -> Result<bool, crate::CheckerQueryError<C::UpstreamError>> {
    let fixed = crate::representation::type_supports_complete_fixed_layout(context, ty)?;
    let flexible = crate::representation::type_supports_flexible_c_layout(context, ty)?;

    Ok(match kind {
        MemoryLayoutQueryKind::Alignment => fixed || flexible,
        MemoryLayoutQueryKind::Trailing => flexible,
        MemoryLayoutQueryKind::Size
        | MemoryLayoutQueryKind::Stride
        | MemoryLayoutQueryKind::Layout
        | MemoryLayoutQueryKind::LayoutStatus => fixed,
    })
}

pub(crate) fn layout_query_type_diagnostic(
    kind: MemoryLayoutQueryKind,
    hook: ImplementationHook,
    index: usize,
    span: Option<bray_source::SourceSpan>,
) -> Diagnostic {
    let mut diagnostic = Diagnostic::new(
        crate::diagnostic::diagnostic_id(index),
        if kind == MemoryLayoutQueryKind::Trailing {
            DiagnosticKind::CheckingTrailingLayoutQueryTypeUnsupported
        } else {
            DiagnosticKind::CheckingFixedLayoutQueryTypeUnsupported
        },
        SeverityKind::Error,
    );

    if let Some(span) = span {
        diagnostic = diagnostic
            .with_primary_span(span)
            .with_label(DiagnosticLabel::primary(
                DiagnosticLabelKind::MemoryOperationFailure,
                span,
            ));
    }

    if kind != MemoryLayoutQueryKind::Trailing {
        diagnostic = diagnostic.with_arg(DiagnosticArg::memory_operation(
            crate::memory_diagnostics::diagnostic_memory_operation(hook)
                .expect("layout hook has a diagnostic operation"),
        ));
    }

    diagnostic
}

fn validate_callable_address_type<C>(
    request: CheckerUnitView<'_, C>,
    hook: ImplementationHook,
    types: &[TypeId],
    expression: bray_bound_tree::BoundExpressionId,
    diagnostics: &mut DiagnosticBag,
) -> Result<bool, CheckerOutcome<CheckedMemoryOperations, C::UpstreamError>>
where
    C: CheckerRequestContext + ?Sized,
{
    let [callable] = types else {
        panic!(
            "Semantic-selection inputs do not describe the requested bound unit or operation category. in validate_callable_address_type"
        );
    };

    let data = request.semantic_values().type_data(*callable);

    let valid_type = matches!(
        data,
        bray_symbols::TypeData::Callable(callable)
            if callable.abi() != bray_symbols::CallableAbi::Bray
                && callable.abi().supports_execution(callable.execution())
    );

    let span = crate::diagnostic::expression_extent_span(request, expression);

    if !valid_type {
        diagnostics.add(
            Diagnostic::new(
                crate::diagnostic::diagnostic_id(diagnostics.len()),
                DiagnosticKind::CheckingCallableAddressTypeUnsupported,
                SeverityKind::Error,
            )
            .with_primary_span(span)
            .with_label(DiagnosticLabel::primary(
                DiagnosticLabelKind::MemoryOperationFailure,
                span,
            )),
        );

        return Ok(false);
    }

    if hook == ImplementationHook::CallableFromPointer
        && let bray_symbols::TypeData::Callable(callable) = data
    {
        let behavior = callable.phase_behaviors().invocation();

        if let Some(property) = behavior
            .execution_properties()
            .iter()
            .chain(
                behavior
                    .execution_domains()
                    .iter()
                    .flat_map(|domain| domain.properties.iter()),
            )
            .next()
        {
            diagnostics.add(
                Diagnostic::new(
                    crate::diagnostic::diagnostic_id(diagnostics.len()),
                    DiagnosticKind::CheckingExecutionGuaranteeNotProven,
                    SeverityKind::Error,
                )
                .with_primary_span(span)
                .with_label(DiagnosticLabel::primary(
                    DiagnosticLabelKind::ExecutionGuaranteeFailure,
                    span,
                ))
                .with_arg(DiagnosticArg::referenced_name(property.as_str())),
            );

            return Ok(false);
        }
    }

    Ok(validate_function_pointer_target(
        request,
        hook,
        expression,
        diagnostics,
    ))
}

fn validate_function_pointer_target<C>(
    request: CheckerUnitView<'_, C>,
    hook: ImplementationHook,
    expression: bray_bound_tree::BoundExpressionId,
    diagnostics: &mut DiagnosticBag,
) -> bool
where
    C: CheckerRequestContext + ?Sized,
{
    if request
        .selected_target()
        .properties()
        .operations()
        .callable_addresses()
    {
        return true;
    }

    let span = crate::diagnostic::expression_extent_span(request, expression);

    let operation = crate::memory_diagnostics::diagnostic_memory_operation(hook)
        .expect("function-pointer operations retain their diagnostic classification");

    crate::memory_diagnostics::add_target_memory_operation_unavailable(
        span,
        request.selected_target().identity().as_str(),
        operation,
        diagnostics,
    );

    false
}

fn classify_allocation_and_buffer_operation<Upstream>(
    hook: ImplementationHook,
    types: &[TypeId],
) -> Result<Option<CheckedMemoryOperationKind>, CheckerOutcome<CheckedMemoryOperations, Upstream>> {
    let kind = match hook {
        ImplementationHook::RawAllocate => {
            ensure_no_type_arguments(types)?;

            CheckedMemoryOperationKind::RawAllocate
        }
        ImplementationHook::RawDeallocate => {
            ensure_no_type_arguments(types)?;

            CheckedMemoryOperationKind::RawDeallocate
        }
        ImplementationHook::Allocate => {
            ensure_no_type_arguments(types)?;

            CheckedMemoryOperationKind::Allocate
        }
        ImplementationHook::Deallocate => {
            ensure_no_type_arguments(types)?;

            CheckedMemoryOperationKind::Deallocate
        }
        ImplementationHook::RawBufferPush => CheckedMemoryOperationKind::RawBufferPush {
            element: one_type_argument(types)?,
        },
        ImplementationHook::RawBufferPop => CheckedMemoryOperationKind::RawBufferPop {
            element: one_type_argument(types)?,
        },
        ImplementationHook::RawBufferAllocate => {
            one_type_argument(types)?;

            CheckedMemoryOperationKind::RawBufferAllocate
        }
        ImplementationHook::RawBufferCapacity => {
            one_type_argument(types)?;

            CheckedMemoryOperationKind::RawBufferCapacity
        }
        ImplementationHook::RawBufferInitializedCount => {
            one_type_argument(types)?;

            CheckedMemoryOperationKind::RawBufferInitializedCount
        }
        ImplementationHook::RawBufferPointer => {
            one_type_argument(types)?;

            CheckedMemoryOperationKind::RawBufferPointer
        }
        ImplementationHook::RawBufferInitializedSlice => {
            one_type_argument(types)?;

            CheckedMemoryOperationKind::RawBufferInitializedSlice
        }
        ImplementationHook::RawBufferInitializedSliceMut => {
            one_type_argument(types)?;

            CheckedMemoryOperationKind::RawBufferInitializedSliceMut
        }
        ImplementationHook::RawBufferSparePointer => {
            CheckedMemoryOperationKind::RawBufferSparePointer {
                element: one_type_argument(types)?,
            }
        }
        ImplementationHook::RawBufferSetInitializedCount => {
            one_type_argument(types)?;

            CheckedMemoryOperationKind::RawBufferSetInitializedCount
        }
        ImplementationHook::RawBufferRelease => CheckedMemoryOperationKind::RawBufferRelease {
            element: one_type_argument(types)?,
        },
        ImplementationHook::RawBufferReplace => CheckedMemoryOperationKind::RawBufferReplace {
            element: one_type_argument(types)?,
        },
        ImplementationHook::RawBufferRelocate => CheckedMemoryOperationKind::RawBufferRelocate {
            element: one_type_argument(types)?,
        },
        ImplementationHook::ByteBufferFill => {
            ensure_no_type_arguments(types)?;

            CheckedMemoryOperationKind::ByteBufferFill
        }
        ImplementationHook::ByteBufferRead => {
            ensure_no_type_arguments(types)?;

            CheckedMemoryOperationKind::ByteBufferRead
        }
        hook => {
            panic!(
                "Memory-operation classification received a hook outside its operation catalog. in classify_allocation_and_buffer_operation, hook: {:?}",
                hook
            );
        }
    };

    Ok(Some(kind))
}

pub(crate) fn memory_read_kind<C>(
    request: CheckerUnitView<'_, C>,
    pointee: TypeId,
    read_kinds: &mut BTreeMap<TypeId, MemoryReadKind>,
    diagnostics: &mut DiagnosticBag,
) -> Result<MemoryReadKind, CheckerOutcome<CheckedMemoryOperations, C::UpstreamError>>
where
    C: CheckerRequestContext + ?Sized,
{
    if let Some(kind) = read_kinds.get(&pointee).copied() {
        return Ok(kind);
    }

    let result = match type_is_copyable(request, pointee) {
        CheckerOutcome::Complete(result) => result,
        CheckerOutcome::Cancelled => return Err(CheckerOutcome::Cancelled),
        CheckerOutcome::UpstreamFailure(error) => {
            return Err(CheckerOutcome::UpstreamFailure(error));
        }
    };

    diagnostics.add_range(result.diagnostics().iter().cloned());

    let kind = if *result.value() {
        MemoryReadKind::Copy
    } else {
        MemoryReadKind::Move
    };

    read_kinds.insert(pointee, kind);

    Ok(kind)
}

fn ensure_no_type_arguments<Upstream>(
    types: &[TypeId],
) -> Result<(), CheckerOutcome<CheckedMemoryOperations, Upstream>> {
    if !types.is_empty() {
        panic!(
            "Semantic-selection inputs do not describe the requested bound unit or operation category. in ensure_no_type_arguments"
        );
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use bray_bound_tree::{
        BoundErrorExpression, BoundExpression, BoundUnitId, CheckedMemoryOperationKind,
        MemoryAddressKind, MemoryCopyKind, MemoryLayoutQueryKind, MemoryOffsetUnit, MemoryReadKind,
    };
    use bray_compiler_known::ImplementationHook;
    use bray_diagnostics::{DiagnosticBag, DiagnosticKind};
    use bray_symbols::{GenericArgument, GenericTypeParameterSymbolId, SymbolId, TypeData};
    use bray_testing::assert_goal_state_diagnostic_kind;

    use super::classify_operation;
    use crate::CheckerUnitView;
    use crate::test_support::{
        TestCheckerContext, callable_entry, error_type, expression_unit, push_expression,
        semantic_values,
    };

    #[test]
    fn hooks_classify_without_source_name_matching() {
        with_request(|request| {
            let ty = error_type();
            let mut read_kinds = BTreeMap::new();
            let mut diagnostics = DiagnosticBag::new();

            let cases = [
                (
                    ImplementationHook::UninitNew,
                    vec![ty],
                    CheckedMemoryOperationKind::UninitNew { element: ty },
                ),
                (
                    ImplementationHook::UninitPointer,
                    vec![ty],
                    CheckedMemoryOperationKind::UninitPointer {
                        kind: MemoryAddressKind::Shared,
                        element: ty,
                    },
                ),
                (
                    ImplementationHook::UninitPointerMut,
                    vec![ty],
                    CheckedMemoryOperationKind::UninitPointer {
                        kind: MemoryAddressKind::Mutable,
                        element: ty,
                    },
                ),
                (
                    ImplementationHook::UninitWrite,
                    vec![ty],
                    CheckedMemoryOperationKind::UninitWrite { element: ty },
                ),
                (
                    ImplementationHook::UninitAssumeInitialized,
                    vec![ty],
                    CheckedMemoryOperationKind::UninitAssumeInitialized { element: ty },
                ),
                (
                    ImplementationHook::UninitMove,
                    vec![ty],
                    CheckedMemoryOperationKind::UninitMove { element: ty },
                ),
                (
                    ImplementationHook::BorrowFrom,
                    vec![ty, ty],
                    CheckedMemoryOperationKind::BorrowFrom {
                        kind: MemoryAddressKind::Shared,
                        pointee: ty,
                    },
                ),
                (
                    ImplementationHook::BorrowMutFrom,
                    vec![ty, ty],
                    CheckedMemoryOperationKind::BorrowFrom {
                        kind: MemoryAddressKind::Mutable,
                        pointee: ty,
                    },
                ),
                (
                    ImplementationHook::AddressOf,
                    vec![ty],
                    CheckedMemoryOperationKind::Address {
                        kind: MemoryAddressKind::Shared,
                        pointee: ty,
                    },
                ),
                (
                    ImplementationHook::AddressOfMut,
                    vec![ty],
                    CheckedMemoryOperationKind::Address {
                        kind: MemoryAddressKind::Mutable,
                        pointee: ty,
                    },
                ),
                (
                    ImplementationHook::RawPointerNull,
                    vec![ty],
                    CheckedMemoryOperationKind::Null { pointee: ty },
                ),
                (
                    ImplementationHook::RawPointerIsNull,
                    vec![ty],
                    CheckedMemoryOperationKind::IsNull { pointee: ty },
                ),
                (
                    ImplementationHook::RawPointerOffset,
                    vec![ty],
                    CheckedMemoryOperationKind::Offset {
                        unit: MemoryOffsetUnit::Element,
                        pointee: ty,
                    },
                ),
                (
                    ImplementationHook::RawPointerByteOffset,
                    vec![ty],
                    CheckedMemoryOperationKind::Offset {
                        unit: MemoryOffsetUnit::Byte,
                        pointee: ty,
                    },
                ),
                (
                    ImplementationHook::RawPointerReinterpret,
                    vec![ty, ty],
                    CheckedMemoryOperationKind::Reinterpret {
                        source: ty,
                        target: ty,
                    },
                ),
                (
                    ImplementationHook::RawPointerRead,
                    vec![ty],
                    CheckedMemoryOperationKind::Read {
                        pointee: ty,
                        kind: MemoryReadKind::Copy,
                    },
                ),
                (
                    ImplementationHook::RawPointerWrite,
                    vec![ty],
                    CheckedMemoryOperationKind::Write { pointee: ty },
                ),
                (
                    ImplementationHook::MemoryCopy,
                    vec![ty],
                    CheckedMemoryOperationKind::Copy {
                        pointee: ty,
                        kind: MemoryCopyKind::NonOverlapping,
                    },
                ),
                (
                    ImplementationHook::MemoryCopyOverlapping,
                    vec![ty],
                    CheckedMemoryOperationKind::Copy {
                        pointee: ty,
                        kind: MemoryCopyKind::Overlapping,
                    },
                ),
                (
                    ImplementationHook::MemorySizeOf,
                    vec![ty],
                    CheckedMemoryOperationKind::LayoutQuery {
                        ty,
                        kind: MemoryLayoutQueryKind::Size,
                    },
                ),
                (
                    ImplementationHook::MemoryAlignOf,
                    vec![ty],
                    CheckedMemoryOperationKind::LayoutQuery {
                        ty,
                        kind: MemoryLayoutQueryKind::Alignment,
                    },
                ),
                (
                    ImplementationHook::MemoryStrideOf,
                    vec![ty],
                    CheckedMemoryOperationKind::LayoutQuery {
                        ty,
                        kind: MemoryLayoutQueryKind::Stride,
                    },
                ),
                (
                    ImplementationHook::MemoryLayoutOf,
                    vec![ty],
                    CheckedMemoryOperationKind::LayoutQuery {
                        ty,
                        kind: MemoryLayoutQueryKind::Layout,
                    },
                ),
                (
                    ImplementationHook::RawAllocate,
                    vec![],
                    CheckedMemoryOperationKind::RawAllocate,
                ),
                (
                    ImplementationHook::RawDeallocate,
                    vec![],
                    CheckedMemoryOperationKind::RawDeallocate,
                ),
                (
                    ImplementationHook::Allocate,
                    vec![],
                    CheckedMemoryOperationKind::Allocate,
                ),
                (
                    ImplementationHook::Deallocate,
                    vec![],
                    CheckedMemoryOperationKind::Deallocate,
                ),
            ];

            for (hook, types, expected) in cases {
                let arguments = types
                    .into_iter()
                    .map(GenericArgument::Type)
                    .collect::<Vec<_>>();

                let expression = first_expression(request);

                let result = classify_operation(
                    request,
                    hook,
                    &arguments,
                    expression,
                    &mut read_kinds,
                    &mut diagnostics,
                );

                assert_eq!(result, Ok(Some(expected)));
            }

            assert!(diagnostics.is_empty());
        });
    }

    #[test]
    fn raw_reads_reject_dynamically_sized_pointees() {
        with_request(|request| {
            let copyable = error_type();

            let non_copyable = semantic_values()
                .intern_type(TypeData::Slice(copyable))
                .unwrap_or_else(|error| panic!("slice type must intern: {error:?}"));

            let mut read_kinds = BTreeMap::new();
            let mut diagnostics = DiagnosticBag::new();
            let expression = first_expression(request);

            let copy = classify_operation(
                request,
                ImplementationHook::RawPointerRead,
                &[GenericArgument::Type(copyable)],
                expression,
                &mut read_kinds,
                &mut diagnostics,
            );

            let moved = classify_operation(
                request,
                ImplementationHook::RawPointerRead,
                &[GenericArgument::Type(non_copyable)],
                expression,
                &mut read_kinds,
                &mut diagnostics,
            );

            assert_eq!(
                copy,
                Ok(Some(CheckedMemoryOperationKind::Read {
                    pointee: copyable,
                    kind: MemoryReadKind::Copy,
                }))
            );

            assert_eq!(moved, Ok(None));

            assert_eq!(
                diagnostics
                    .iter()
                    .filter(|diagnostic| {
                        diagnostic.kind() == DiagnosticKind::CheckingMemoryPointeeTypeUnsupported
                    })
                    .count(),
                1
            );

            assert_goal_state_diagnostic_kind(
                &diagnostics,
                DiagnosticKind::CheckingMemoryPointeeTypeUnsupported,
            );
        });
    }

    #[test]
    fn raw_buffer_prefix_operations_reject_dynamically_sized_elements() {
        with_request(|request| {
            let element = semantic_values()
                .intern_type(TypeData::Slice(error_type()))
                .expect("slice element type must intern");

            let expression = first_expression(request);
            let mut read_kinds = BTreeMap::new();

            for hook in [
                ImplementationHook::RawBufferAllocate,
                ImplementationHook::RawBufferPush,
                ImplementationHook::RawBufferPop,
            ] {
                let mut diagnostics = DiagnosticBag::new();

                let result = classify_operation(
                    request,
                    hook,
                    &[GenericArgument::Type(element)],
                    expression,
                    &mut read_kinds,
                    &mut diagnostics,
                );

                assert_eq!(result, Ok(None));

                assert_goal_state_diagnostic_kind(
                    &diagnostics,
                    DiagnosticKind::CheckingMemoryPointeeTypeUnsupported,
                );
            }
        });
    }

    #[test]
    fn native_code_addresses_cannot_construct_async_factories() {
        with_request(|request| {
            let dependency = crate::test_support::empty_callable_phase_behaviors()
                .dependency_contracts()
                .invocation();

            for abi in [
                bray_symbols::CallableAbi::C,
                bray_symbols::CallableAbi::System,
            ] {
                let callable = bray_symbols::CallableTypeData::new(
                    [],
                    error_type(),
                    bray_symbols::CallableConstness::Runtime,
                    bray_symbols::CallableTrust::Safe,
                    abi,
                    bray_symbols::CallableDependencyContracts::asynchronous(dependency, dependency),
                );

                let ty = semantic_values()
                    .intern_type(TypeData::Callable(callable))
                    .expect("fixture type must be interned");

                for hook in [
                    ImplementationHook::CallableFromPointer,
                    ImplementationHook::PointerFromCallable,
                ] {
                    let mut diagnostics = DiagnosticBag::new();

                    let operation = classify_operation(
                        request,
                        hook,
                        &[GenericArgument::Type(ty)],
                        first_expression(request),
                        &mut BTreeMap::new(),
                        &mut diagnostics,
                    );

                    assert_eq!(operation, Ok(None));

                    assert_goal_state_diagnostic_kind(
                        &diagnostics,
                        DiagnosticKind::CheckingCallableAddressTypeUnsupported,
                    );
                }
            }
        });
    }

    #[test]
    fn raw_pointers_cannot_supply_execution_evidence() {
        with_request(|request| {
            let values = semantic_values();

            let boolean = crate::representation::representation_type(
                request,
                bray_compiler_known::RepresentationRole::ScalarBool,
            );

            let truth = values
                .intern_constant_value(bray_symbols::ConstantValueData::new(
                    boolean,
                    bray_symbols::ConstantValueKind::Boolean(true),
                ))
                .expect("fixture Boolean value must be valid");

            let truth = values
                .intern_constant_term(bray_symbols::ConstantTermData::Value(truth))
                .expect("fixture Boolean term must be valid");

            for property in [
                bray_symbols::ExecutionProperty::Pure,
                bray_symbols::ExecutionProperty::Total,
            ] {
                for abi in [
                    bray_symbols::CallableAbi::C,
                    bray_symbols::CallableAbi::System,
                ] {
                    for guarded in [false, true] {
                        let phases = crate::test_support::empty_callable_phase_behaviors();

                        let phases = if guarded {
                            let predicate = bray_symbols::PredicateSemanticSummary::new(
                                phases.dependency_contracts().invocation(),
                            )
                            .with_condition(Some(truth), bray_symbols::PredicateDomain::Value);

                            phases.with_execution_domains([bray_symbols::CallableExecutionDomain {
                                ordinal: bray_symbols::SymbolOrdinal::new(0),
                                entry: [predicate].into(),
                                properties: [property].into(),
                                postconditions: Default::default(),
                            }])
                        } else {
                            phases.with_execution_properties([property])
                        };

                        let callable = bray_symbols::CallableTypeData::new(
                            [],
                            error_type(),
                            bray_symbols::CallableConstness::Runtime,
                            bray_symbols::CallableTrust::Safe,
                            abi,
                            phases.dependency_contracts(),
                        )
                        .with_phase_behaviors(phases);

                        let ty = semantic_values()
                            .intern_type(TypeData::Callable(callable))
                            .unwrap_or_else(|error| panic!("callable must intern: {error:?}"));

                        let mut diagnostics = DiagnosticBag::new();

                        let operation = classify_operation(
                            request,
                            ImplementationHook::CallableFromPointer,
                            &[GenericArgument::Type(ty)],
                            first_expression(request),
                            &mut BTreeMap::new(),
                            &mut diagnostics,
                        );

                        assert_eq!(operation, Ok(None));

                        assert_goal_state_diagnostic_kind(
                            &diagnostics,
                            DiagnosticKind::CheckingExecutionGuaranteeNotProven,
                        );
                    }
                }
            }
        });
    }

    #[test]
    fn invalid_layout_and_callable_address_types_publish_exact_diagnostics() {
        with_request(|request| {
            let element = error_type();

            let unsupported = semantic_values()
                .intern_type(TypeData::Slice(element))
                .unwrap_or_else(|error| panic!("slice type must intern: {error:?}"));

            let mut read_kinds = BTreeMap::new();
            let mut diagnostics = DiagnosticBag::new();
            let expression = first_expression(request);

            let fixed = classify_operation(
                request,
                ImplementationHook::MemorySizeOf,
                &[GenericArgument::Type(unsupported)],
                expression,
                &mut read_kinds,
                &mut diagnostics,
            );

            assert_eq!(fixed, Ok(None));

            assert_goal_state_diagnostic_kind(
                &diagnostics,
                DiagnosticKind::CheckingFixedLayoutQueryTypeUnsupported,
            );

            let trailing = classify_operation(
                request,
                ImplementationHook::MemoryTrailingLayoutOf,
                &[GenericArgument::Type(unsupported)],
                expression,
                &mut read_kinds,
                &mut diagnostics,
            );

            assert_eq!(trailing, Ok(None));

            assert_goal_state_diagnostic_kind(
                &diagnostics,
                DiagnosticKind::CheckingTrailingLayoutQueryTypeUnsupported,
            );

            let callable = classify_operation(
                request,
                ImplementationHook::PointerFromCallable,
                &[GenericArgument::Type(unsupported)],
                expression,
                &mut read_kinds,
                &mut diagnostics,
            );

            assert_eq!(callable, Ok(None));

            assert_goal_state_diagnostic_kind(
                &diagnostics,
                DiagnosticKind::CheckingCallableAddressTypeUnsupported,
            );
        });
    }

    #[test]
    fn generic_layout_requirements_defer_to_instantiation() {
        with_request(|request| {
            let parameter = GenericTypeParameterSymbolId::from_symbol_id(SymbolId::new(8_001));

            let ty = semantic_values()
                .intern_type(TypeData::TypeParameter(parameter))
                .unwrap_or_else(|error| panic!("generic parameter type must intern: {error:?}"));

            assert_eq!(
                crate::representation::type_supports_complete_fixed_layout(request.context(), ty),
                Ok(true)
            );

            assert_eq!(
                crate::representation::type_supports_flexible_c_layout(request.context(), ty),
                Ok(true)
            );
        });
    }

    fn with_request<T>(action: impl FnOnce(CheckerUnitView<'_, TestCheckerContext>) -> T) -> T {
        let (unit, _) = expression_unit(BoundUnitId::new(41), |tree, origin| {
            vec![push_expression(
                tree,
                BoundExpression::Error(BoundErrorExpression::new(origin, error_type())),
            )]
        });

        let entry = callable_entry(unit.key());
        let context = TestCheckerContext::new(false);

        let request = CheckerUnitView::new(&unit, &entry, &context);

        action(request)
    }

    fn first_expression(
        request: CheckerUnitView<'_, TestCheckerContext>,
    ) -> bray_bound_tree::BoundExpressionId {
        request
            .unit()
            .tree()
            .expressions()
            .next()
            .map(|(expression, _)| expression)
            .unwrap_or_else(|| panic!("memory checker test requires one expression"))
    }
}
