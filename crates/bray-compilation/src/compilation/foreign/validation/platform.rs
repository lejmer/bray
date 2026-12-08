use bray_binder::SymbolQueryProvider;
use bray_compiler_known::RepresentationRole;
use bray_diagnostics::{DiagnosticArg, DiagnosticBag};
use bray_symbols::{
    CallableAbi, CallableExecution, DeclaredLayoutMode, NamedTypeSymbolId, StructFieldTypeQuery, SymbolQueryRequest,
    TypeData, TypeExpressionTemplate, TypeId, diagnostic_callable_abi, diagnostic_callable_execution,
};

use super::super::super::Compilation;
use super::super::diagnostic::{source_diagnostic, template_diagnostic_type};
use super::check::CallableBoundarySurface;
use super::shape::{
    AbiField, c_struct_matches, raw_pointer_target, raw_pointer_targets, resolve_template_type, type_has_representation,
};
use super::temporal::{DATE_TIME_FIELDS, OBSERVATION_FIELDS, RESOLUTION_FIELDS, VALUE_FIELDS};
use crate::compilation::{ForeignDataKind, ForeignIntegerWidth, ForeignQueryContext, ForeignQueryFailure};
use crate::fact::{CancellationToken, FactQueryError};

pub(in crate::compilation::foreign) fn validate_platform_service_surface(
    compilation: &Compilation,
    role: bray_runtime_interface::PlatformServiceRole,
    anchor: bray_declarations::SyntaxAnchor,
    callable: &CallableBoundarySurface,
    cancellation: &CancellationToken,
    diagnostics: &mut DiagnosticBag,
) -> Result<(), FactQueryError> {
    let expected = role.signature();

    let diagnostic_role = bray_diagnostics::DiagnosticPlatformServiceRole::try_new(role.id())
        .unwrap_or_else(|| panic!("foreign InvalidPlatformServiceRole construction failed: role={:?}", role));

    if callable.abi != CallableAbi::C {
        diagnostics.add(platform_service_signature_diagnostic(
            anchor,
            bray_diagnostics::DiagnosticPlatformServiceSignatureProblem::CallableAbi {
                role: diagnostic_role,
                actual: diagnostic_callable_abi(callable.abi),
            },
        ));
    }

    if callable.execution != CallableExecution::Synchronous {
        diagnostics.add(platform_service_signature_diagnostic(
            anchor,
            bray_diagnostics::DiagnosticPlatformServiceSignatureProblem::Execution {
                role: diagnostic_role,
                actual: diagnostic_callable_execution(callable.execution),
            },
        ));
    }

    if callable.parameters.len() != expected.parameters().len() {
        let actual = u64::try_from(callable.parameters.len()).map_err(|_| ForeignQueryFailure::NumericOverflow {
            context: ForeignQueryContext::PlatformService(role),
            value: callable.parameters.len(),
            target: ForeignIntegerWidth::U64,
        })?;

        let expected_count =
            u64::try_from(expected.parameters().len()).map_err(|_| ForeignQueryFailure::NumericOverflow {
                context: ForeignQueryContext::PlatformService(role),
                value: expected.parameters().len(),
                target: ForeignIntegerWidth::U64,
            })?;

        diagnostics.add(platform_service_signature_diagnostic(
            anchor,
            bray_diagnostics::DiagnosticPlatformServiceSignatureProblem::ParameterCount {
                role: diagnostic_role,
                expected: expected_count,
                actual,
            },
        ));
    }

    for (ordinal, (actual, expected)) in
        (0u64..).zip(callable.parameters.iter().zip(expected.parameters().iter().copied()))
    {
        if platform_abi_type_matches(compilation, actual, expected, cancellation, diagnostics)? {
            continue;
        }

        diagnostics.add(platform_service_signature_diagnostic(
            anchor,
            bray_diagnostics::DiagnosticPlatformServiceSignatureProblem::ParameterType {
                role: diagnostic_role,
                ordinal,
                expected: diagnostic_platform_abi_type(expected),
                actual: template_diagnostic_type(compilation, actual, cancellation)?,
            },
        ));
    }

    if !platform_abi_type_matches(compilation, &callable.result, expected.result(), cancellation, diagnostics)? {
        diagnostics.add(platform_service_signature_diagnostic(
            anchor,
            bray_diagnostics::DiagnosticPlatformServiceSignatureProblem::ResultType {
                role: diagnostic_role,
                expected: diagnostic_platform_abi_type(expected.result()),
                actual: template_diagnostic_type(compilation, &callable.result, cancellation)?,
            },
        ));
    }

    Ok(())
}

fn platform_service_signature_diagnostic(
    anchor: bray_declarations::SyntaxAnchor,
    problem: bray_diagnostics::DiagnosticPlatformServiceSignatureProblem,
) -> bray_diagnostics::Diagnostic {
    source_diagnostic(
        anchor,
        bray_diagnostics::DiagnosticKind::CheckingPlatformServiceSignatureMismatch,
    )
    .with_arg(DiagnosticArg::platform_service_signature_problem(problem))
}

const fn diagnostic_platform_abi_type(
    ty: bray_runtime_interface::PlatformAbiType,
) -> bray_diagnostics::DiagnosticPlatformAbiType {
    use bray_diagnostics::DiagnosticPlatformAbiType as Diagnostic;
    use bray_runtime_interface::PlatformAbiType;

    match ty {
        PlatformAbiType::I32 => Diagnostic::I32,
        PlatformAbiType::U32 => Diagnostic::U32,
        PlatformAbiType::U64 => Diagnostic::U64,
        PlatformAbiType::I64 => Diagnostic::I64,
        PlatformAbiType::FunctionPointer => Diagnostic::FunctionPointer,
        PlatformAbiType::PointerU8 => Diagnostic::PointerU8,
        PlatformAbiType::PointerU32 => Diagnostic::PointerU32,
        PlatformAbiType::PointerU64 => Diagnostic::PointerU64,
        PlatformAbiType::PointerI64 => Diagnostic::PointerI64,
        PlatformAbiType::RawAddressPointer => Diagnostic::RawAddressPointer,
        PlatformAbiType::Path => Diagnostic::Path,
        PlatformAbiType::NativeText => Diagnostic::NativeText,
        PlatformAbiType::FileOptions => Diagnostic::FileOptions,
        PlatformAbiType::FileMetadataPointer => Diagnostic::FileMetadataPointer,
        PlatformAbiType::ChildRequest => Diagnostic::ChildRequest,
        PlatformAbiType::ExitStatusPointer => Diagnostic::ExitStatusPointer,
        PlatformAbiType::TemporalDateTime => Diagnostic::TemporalDateTime,
        PlatformAbiType::TemporalDateTimePointer => Diagnostic::TemporalDateTimePointer,
        PlatformAbiType::TemporalObservationPointer => Diagnostic::TemporalObservationPointer,
        PlatformAbiType::TemporalResolutionPointer => Diagnostic::TemporalResolutionPointer,
        PlatformAbiType::TemporalValue => Diagnostic::TemporalValue,
        PlatformAbiType::TemporalValuePointer => Diagnostic::TemporalValuePointer,
        PlatformAbiType::Status => Diagnostic::Status,
    }
}

fn platform_abi_type_matches(
    compilation: &Compilation,
    template: &TypeExpressionTemplate,
    expected: bray_runtime_interface::PlatformAbiType,
    cancellation: &CancellationToken,
    diagnostics: &mut DiagnosticBag,
) -> Result<bool, FactQueryError> {
    let Some(ty) = resolve_template_type(compilation, template, cancellation, diagnostics)? else {
        return Ok(false);
    };

    match expected {
        bray_runtime_interface::PlatformAbiType::I32 => {
            type_has_representation(compilation, ty, RepresentationRole::ScalarI32)
        }
        bray_runtime_interface::PlatformAbiType::U32 => {
            type_has_representation(compilation, ty, RepresentationRole::ScalarU32)
        }
        bray_runtime_interface::PlatformAbiType::U64 => {
            type_has_representation(compilation, ty, RepresentationRole::ScalarU64)
        }
        bray_runtime_interface::PlatformAbiType::I64 => {
            type_has_representation(compilation, ty, RepresentationRole::ScalarI64)
        }
        bray_runtime_interface::PlatformAbiType::FunctionPointer => {
            type_has_representation(compilation, ty, RepresentationRole::FunctionPointer)
        }
        bray_runtime_interface::PlatformAbiType::PointerU8 => {
            raw_pointer_targets(compilation, ty, RepresentationRole::ScalarU8)
        }
        bray_runtime_interface::PlatformAbiType::PointerU32 => {
            raw_pointer_targets(compilation, ty, RepresentationRole::ScalarU32)
        }
        bray_runtime_interface::PlatformAbiType::PointerU64 => {
            raw_pointer_targets(compilation, ty, RepresentationRole::ScalarU64)
        }
        bray_runtime_interface::PlatformAbiType::PointerI64 => {
            raw_pointer_targets(compilation, ty, RepresentationRole::ScalarI64)
        }
        bray_runtime_interface::PlatformAbiType::RawAddressPointer => {
            let Some(address) = raw_pointer_target(compilation, ty)? else {
                return Ok(false);
            };

            raw_pointer_targets(compilation, address, RepresentationRole::ScalarU8)
        }
        bray_runtime_interface::PlatformAbiType::Path => c_struct_matches(
            compilation,
            ty,
            &[
                AbiField::Pointer(RepresentationRole::ScalarU8),
                AbiField::Scalar(RepresentationRole::ScalarU64),
                AbiField::Scalar(RepresentationRole::ScalarU64),
            ],
            cancellation,
            diagnostics,
        ),
        bray_runtime_interface::PlatformAbiType::NativeText => {
            c_struct_matches(compilation, ty, BYTE_SPAN_FIELDS, cancellation, diagnostics)
        }
        bray_runtime_interface::PlatformAbiType::FileOptions => c_struct_matches(
            compilation,
            ty,
            &[
                AbiField::Scalar(RepresentationRole::ScalarU32),
                AbiField::Scalar(RepresentationRole::ScalarU32),
                AbiField::Scalar(RepresentationRole::ScalarU64),
            ],
            cancellation,
            diagnostics,
        ),
        bray_runtime_interface::PlatformAbiType::FileMetadataPointer => {
            let Some(metadata) = raw_pointer_target(compilation, ty)? else {
                return Ok(false);
            };

            c_struct_matches(
                compilation,
                metadata,
                &[
                    AbiField::Scalar(RepresentationRole::ScalarU32),
                    AbiField::Scalar(RepresentationRole::ScalarU32),
                    AbiField::Scalar(RepresentationRole::ScalarU64),
                    AbiField::Scalar(RepresentationRole::ScalarI64),
                    AbiField::Scalar(RepresentationRole::ScalarU32),
                    AbiField::Scalar(RepresentationRole::ScalarU32),
                ],
                cancellation,
                diagnostics,
            )
        }
        bray_runtime_interface::PlatformAbiType::ChildRequest => {
            c_struct_matches(compilation, ty, CHILD_REQUEST_FIELDS, cancellation, diagnostics)
        }
        bray_runtime_interface::PlatformAbiType::ExitStatusPointer => {
            let Some(status) = raw_pointer_target(compilation, ty)? else {
                return Ok(false);
            };

            c_struct_matches(compilation, status, EXIT_STATUS_FIELDS, cancellation, diagnostics)
        }
        bray_runtime_interface::PlatformAbiType::TemporalDateTime => {
            c_struct_matches(compilation, ty, DATE_TIME_FIELDS, cancellation, diagnostics)
        }
        bray_runtime_interface::PlatformAbiType::TemporalDateTimePointer => {
            pointer_struct_matches(compilation, ty, DATE_TIME_FIELDS, cancellation, diagnostics)
        }
        bray_runtime_interface::PlatformAbiType::TemporalObservationPointer => {
            pointer_struct_matches(compilation, ty, OBSERVATION_FIELDS, cancellation, diagnostics)
        }
        bray_runtime_interface::PlatformAbiType::TemporalResolutionPointer => {
            pointer_struct_matches(compilation, ty, RESOLUTION_FIELDS, cancellation, diagnostics)
        }
        bray_runtime_interface::PlatformAbiType::TemporalValue => {
            c_struct_matches(compilation, ty, VALUE_FIELDS, cancellation, diagnostics)
        }
        bray_runtime_interface::PlatformAbiType::TemporalValuePointer => {
            pointer_struct_matches(compilation, ty, VALUE_FIELDS, cancellation, diagnostics)
        }
        bray_runtime_interface::PlatformAbiType::Status => {
            platform_status_matches(compilation, ty, cancellation, diagnostics)
        }
    }
}

const BYTE_SPAN_FIELDS: &[AbiField] = &[
    AbiField::Pointer(RepresentationRole::ScalarU8),
    AbiField::Scalar(RepresentationRole::ScalarU64),
];

const SPAN_LIST_FIELDS: &[AbiField] = &[
    AbiField::PointerStruct(BYTE_SPAN_FIELDS),
    AbiField::Scalar(RepresentationRole::ScalarU64),
];

const ENVIRONMENT_ENTRY_FIELDS: &[AbiField] = &[
    AbiField::Struct(BYTE_SPAN_FIELDS),
    AbiField::Struct(BYTE_SPAN_FIELDS),
];

const ENVIRONMENT_LIST_FIELDS: &[AbiField] = &[
    AbiField::PointerStruct(ENVIRONMENT_ENTRY_FIELDS),
    AbiField::Scalar(RepresentationRole::ScalarU64),
];

const CHILD_REQUEST_FIELDS: &[AbiField] = &[
    AbiField::Struct(BYTE_SPAN_FIELDS),
    AbiField::Struct(BYTE_SPAN_FIELDS),
    AbiField::Struct(SPAN_LIST_FIELDS),
    AbiField::Struct(ENVIRONMENT_LIST_FIELDS),
    AbiField::Scalar(RepresentationRole::ScalarU32),
    AbiField::Scalar(RepresentationRole::ScalarU32),
    AbiField::Scalar(RepresentationRole::ScalarU32),
    AbiField::Scalar(RepresentationRole::ScalarU32),
];

const EXIT_STATUS_FIELDS: &[AbiField] = &[
    AbiField::Scalar(RepresentationRole::ScalarU32),
    AbiField::Scalar(RepresentationRole::ScalarU32),
    AbiField::Scalar(RepresentationRole::ScalarI64),
];

fn pointer_struct_matches(
    compilation: &Compilation,
    ty: TypeId,
    fields: &[AbiField],
    cancellation: &CancellationToken,
    diagnostics: &mut DiagnosticBag,
) -> Result<bool, FactQueryError> {
    let Some(target) = raw_pointer_target(compilation, ty)? else {
        return Ok(false);
    };

    c_struct_matches(compilation, target, fields, cancellation, diagnostics)
}

fn platform_status_matches(
    compilation: &Compilation,
    ty: TypeId,
    cancellation: &CancellationToken,
    diagnostics: &mut DiagnosticBag,
) -> Result<bool, FactQueryError> {
    let values = compilation.semantic_value_store()?;

    let data = values.type_data(ty);

    let TypeData::Named {
        definition: NamedTypeSymbolId::Struct(structure),
        substitution,
    } = data
    else {
        return Ok(false);
    };

    let representation =
        compilation.declared_type_representation_with_cancellation((*structure).into(), cancellation)?;

    if representation.value().layout() != DeclaredLayoutMode::C {
        return Ok(false);
    }

    let binding_context = compilation.binding_context(cancellation)?;

    let structure = binding_context
        .structure(*structure)
        .map_err(super::super::super::binder::binding_query_error)?
        .ok_or_else(|| {
            ForeignQueryFailure::missing(
                ForeignQueryContext::Symbol((*structure).into()),
                ForeignDataKind::StructureRecord,
            )
        })?;

    if !structure.generic_type_parameters().is_empty()
        || !structure.generic_const_parameters().is_empty()
        || structure.fields().len() != 3
    {
        return Ok(false);
    }

    let substitution = values.generic_substitution_data(*substitution);

    if !substitution.bindings().is_empty() {
        return Ok(false);
    }

    for (field, expected) in structure.fields().iter().zip([
        RepresentationRole::ScalarU32,
        RepresentationRole::ScalarU32,
        RepresentationRole::ScalarI64,
    ]) {
        let field = binding_context
            .resolve_symbol_query(SymbolQueryRequest::<StructFieldTypeQuery>::new(*field))
            .map_err(super::super::super::binder::binding_query_error)?;

        diagnostics.extend(field.diagnostics().iter().cloned());

        let Some(field_ty) = resolve_template_type(compilation, field.value(), cancellation, diagnostics)? else {
            return Ok(false);
        };

        if !type_has_representation(compilation, field_ty, expected)? {
            return Ok(false);
        }
    }

    Ok(true)
}
