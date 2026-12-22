use bray_bound_tree::BoundSourceAnchor;
use bray_checker::{TargetCallableAbiRequirement, TargetValidityRequest, TargetValidityRequirement};
use bray_compiler_known::RepresentationRole;
use bray_diagnostics::{DiagnosticArg, DiagnosticBag};
use bray_symbols::{
    CallableAbi, CallableExecution, CallableSignatureTemplate, CallableTrust, DeclaredLayoutMode, FunctionSymbolId,
    NamedTypeSymbolId, SemanticValueStore, StructSymbolId, TypeData, TypeExpressionTemplate, diagnostic_callable_abi,
};
use bray_syntax::FunctionDeclarationSyntax;

use super::super::super::Compilation;
use super::super::diagnostic::{source_diagnostic, template_diagnostic_type};
use super::abi::{compiler_known_representation, target_abi_value};
use crate::compilation::{ForeignDataKind, ForeignQueryContext, ForeignQueryFailure, ForeignTypeKind};
use crate::fact::{CancellationToken, FactQueryError};

pub(in crate::compilation::foreign) struct CallableBoundarySurface {
    pub(in crate::compilation::foreign) abi: CallableAbi,
    trust: CallableTrust,
    pub(in crate::compilation::foreign) execution: CallableExecution,
    variadic: bool,
    pub(in crate::compilation::foreign) parameters: Vec<TypeExpressionTemplate>,
    pub(in crate::compilation::foreign) result: TypeExpressionTemplate,
}

pub(in crate::compilation::foreign) fn callable_surface(
    function: FunctionSymbolId,
    values: &SemanticValueStore,
    signature: &CallableSignatureTemplate,
) -> Result<CallableBoundarySurface, FactQueryError> {
    let parameters = signature.parameter_type_templates(values).unwrap_or_else(|cause| {
        panic!(
            "foreign CallableSignature construction failed: function={:?}, cause={:?}",
            function, cause
        )
    });

    let (abi, trust, execution, variadic) = match signature.callable_type() {
        TypeExpressionTemplate::Callable(callable) => {
            (callable.abi(), callable.trust(), callable.execution(), callable.is_variadic())
        }
        TypeExpressionTemplate::Resolved(ty) => {
            let data = values.type_data(*ty);

            let TypeData::Callable(callable) = data else {
                // The failure outlives this semantic-store read and therefore retains the
                // immutable semantic payload independently.
                panic!(
                    "foreign UnexpectedSemanticType construction failed: ty={:?}, expected={:?}, actual={:?}",
                    *ty,
                    ForeignTypeKind::Callable,
                    data
                );
            };

            (callable.abi(), callable.trust(), callable.execution(), callable.is_variadic())
        }
        actual => {
            // The failure outlives the borrowed signature query result and therefore retains the
            // immutable template independently.
            panic!(
                "foreign UnexpectedTypeTemplate construction failed: context={:?}, expected={:?}, actual={:?}",
                ForeignQueryContext::Function(function),
                ForeignTypeKind::Callable,
                actual
            );
        }
    };

    Ok(CallableBoundarySurface {
        abi,
        trust,
        execution,
        variadic,
        parameters,
        // The boundary view owns its result template independently of the signature query result.
        result: signature.result().clone(),
    })
}

#[expect(
    clippy::too_many_arguments,
    reason = "native boundary checking joins source syntax, semantic surface, selected runtime role, and diagnostics"
)]
pub(in crate::compilation::foreign) fn validate_callable_surface(
    compilation: &Compilation,
    function: FunctionSymbolId,
    anchor: bray_declarations::SyntaxAnchor,
    syntax: &FunctionDeclarationSyntax,
    callable: &CallableBoundarySurface,
    runtime_role: Option<bray_runtime_interface::RuntimeAbiRole>,
    cancellation: &CancellationToken,
    diagnostics: &mut DiagnosticBag,
) -> Result<(), FactQueryError> {
    let abi = callable.abi;

    if abi == CallableAbi::Bray {
        return Ok(());
    }

    if !abi.supports_execution(callable.execution) {
        diagnostics.add(
            source_diagnostic(
                anchor,
                bray_diagnostics::DiagnosticKind::CheckingForeignCallableExecutionUnsupported,
            )
            .with_arg(DiagnosticArg::callable_abi(diagnostic_callable_abi(abi))),
        );
    }

    if callable.variadic
        && (callable.parameters.is_empty()
            || abi == CallableAbi::Bray
            || syntax.function_modifiers().extern_token().is_none()
            || callable.trust != CallableTrust::Trusted
            || syntax.callable_body_block_expression().is_some()
            || syntax.function_modifiers().const_token().is_some()
            || syntax.function_modifiers().async_token().is_some()
            || syntax
                .parameter_list()
                .parameters()
                .any(|parameter| parameter.equals_token().is_some()))
    {
        diagnostics.add(source_diagnostic(
            anchor,
            bray_diagnostics::DiagnosticKind::CheckingVariadicCallableContractUnsupported,
        ));
    }

    let symbols = compilation.symbol_graph()?;

    let record = symbols.function(function).ok_or_else(|| {
        ForeignQueryFailure::missing(ForeignQueryContext::Function(function), ForeignDataKind::FunctionBindingRecord)
    })?;

    let generic_parameter = match (record.generic_type_parameters(), record.generic_const_parameters()) {
        ([parameter, ..], _) => Some((*parameter).into()),
        ([], [parameter, ..]) => Some((*parameter).into()),
        ([], []) => None,
    };

    if let Some(parameter) = generic_parameter {
        let context = compilation.checker_context(cancellation)?;

        diagnostics.add(
            source_diagnostic(anchor, bray_diagnostics::DiagnosticKind::CheckingForeignAbiTypeUnsupported)
                .with_arg(DiagnosticArg::actual_type(bray_checker::diagnostic_generic_parameter(
                    &context, parameter,
                )?))
                .with_arg(DiagnosticArg::callable_abi(diagnostic_callable_abi(abi))),
        );
    }

    for (ordinal, parameter) in callable.parameters.iter().enumerate() {
        if runtime_role == Some(bray_runtime_interface::RuntimeAbiRole::NativeThreadExecution) && ordinal == 0 {
            continue;
        }

        validate_foreign_type(compilation, parameter, abi, anchor, cancellation, diagnostics)?;
    }

    if !is_unit_template(compilation, &callable.result)? {
        validate_foreign_type(compilation, &callable.result, abi, anchor, cancellation, diagnostics)?;
    }

    let source = compilation.source(anchor.source_id()).ok_or_else(|| {
        ForeignQueryFailure::missing(ForeignQueryContext::Source(anchor.source_id()), ForeignDataKind::SourceSnapshot)
    })?;

    let mut parameters = callable
        .parameters
        .iter()
        .map(|parameter| target_abi_value(compilation, parameter, cancellation))
        .collect::<Result<Vec<_>, _>>()?
        .into_iter()
        .flatten()
        .collect::<Vec<_>>();

    if runtime_role == Some(bray_runtime_interface::RuntimeAbiRole::NativeThreadExecution)
        && let Some(operation) = parameters.first_mut()
    {
        *operation = bray_checker::TargetAbiValue::RawPointer;
    }

    let result = if is_unit_template(compilation, &callable.result)? {
        None
    } else {
        target_abi_value(compilation, &callable.result, cancellation)?
    };

    let request = TargetValidityRequest::new(
        BoundSourceAnchor::new(anchor, source.version()),
        TargetValidityRequirement::CallableAbi(
            TargetCallableAbiRequirement::new(abi, parameters, result).with_variadic(callable.variadic),
        ),
    );

    let target = compilation.target_validity_with_cancellation(request, cancellation)?;

    diagnostics.add_range(target.diagnostics().iter().cloned());

    if syntax.function_modifiers().extern_token().is_some() && callable.trust != CallableTrust::Trusted {
        diagnostics.add(
            source_diagnostic(anchor, bray_diagnostics::DiagnosticKind::CheckingForeignCallableRequiresTrusted)
                .with_arg(DiagnosticArg::callable_abi(diagnostic_callable_abi(abi))),
        );
    }

    Ok(())
}

fn validate_foreign_type(
    compilation: &Compilation,
    template: &TypeExpressionTemplate,
    abi: CallableAbi,
    anchor: bray_declarations::SyntaxAnchor,
    cancellation: &CancellationToken,
    diagnostics: &mut DiagnosticBag,
) -> Result<(), FactQueryError> {
    cancellation.check()?;

    if foreign_type_is_supported(compilation, template, abi, cancellation)?
        && foreign_aggregate_alignment_is_supported(compilation, template, cancellation)?
    {
        return Ok(());
    }

    let diagnostic = source_diagnostic(anchor, bray_diagnostics::DiagnosticKind::CheckingForeignAbiTypeUnsupported)
        .with_arg(DiagnosticArg::actual_type(template_diagnostic_type(
            compilation,
            template,
            cancellation,
        )?))
        .with_arg(DiagnosticArg::callable_abi(diagnostic_callable_abi(abi)));

    diagnostics.add(diagnostic);

    Ok(())
}

fn foreign_aggregate_alignment_is_supported(
    compilation: &Compilation,
    template: &TypeExpressionTemplate,
    cancellation: &CancellationToken,
) -> Result<bool, FactQueryError> {
    let definition = match template {
        TypeExpressionTemplate::Resolved(ty) | TypeExpressionTemplate::InherentTypeMember { ty, .. } => {
            let data = compilation.semantic_value_store()?.type_data(*ty);

            let TypeData::Named { definition, .. } = data else {
                return Ok(true);
            };

            *definition
        }
        TypeExpressionTemplate::Named { definition, .. } => *definition,
        TypeExpressionTemplate::CallableContract { .. }
        | TypeExpressionTemplate::Callable(_)
        | TypeExpressionTemplate::Tuple(_)
        | TypeExpressionTemplate::Array { .. }
        | TypeExpressionTemplate::FlexibleArray(_)
        | TypeExpressionTemplate::Slice(_)
        | TypeExpressionTemplate::Nullable(_)
        | TypeExpressionTemplate::Borrow { .. }
        | TypeExpressionTemplate::TraitView(_)
        | TypeExpressionTemplate::OwnedIndirection { .. }
        | TypeExpressionTemplate::TypeValuedMemberProjection { .. } => return Ok(true),
    };

    if compiler_known_representation(compilation, definition).is_some() {
        return Ok(true);
    }

    Ok(target_abi_value(compilation, template, cancellation)?.is_some())
}

pub(in crate::compilation::foreign) fn foreign_type_is_supported(
    compilation: &Compilation,
    template: &TypeExpressionTemplate,
    abi: CallableAbi,
    cancellation: &CancellationToken,
) -> Result<bool, FactQueryError> {
    match template {
        TypeExpressionTemplate::Resolved(ty) | TypeExpressionTemplate::InherentTypeMember { ty, .. } => {
            let data = compilation.semantic_value_store()?.type_data(*ty);

            foreign_type_data_is_supported(compilation, data, abi, cancellation)
        }
        TypeExpressionTemplate::Named { definition, .. } => {
            named_type_is_supported(compilation, *definition, abi, cancellation)
        }
        TypeExpressionTemplate::CallableContract { target, .. } => {
            foreign_type_is_supported(compilation, target, abi, cancellation)
        }
        TypeExpressionTemplate::Callable(callable) => {
            Ok(callable.abi() == abi && abi.supports_execution(callable.execution()))
        }
        TypeExpressionTemplate::Tuple(_)
        | TypeExpressionTemplate::Array { .. }
        | TypeExpressionTemplate::FlexibleArray(_)
        | TypeExpressionTemplate::Slice(_)
        | TypeExpressionTemplate::Nullable(_)
        | TypeExpressionTemplate::Borrow { .. }
        | TypeExpressionTemplate::TraitView(_)
        | TypeExpressionTemplate::OwnedIndirection { .. }
        | TypeExpressionTemplate::TypeValuedMemberProjection { .. } => Ok(false),
    }
}

fn foreign_type_data_is_supported(
    compilation: &Compilation,
    data: &TypeData,
    abi: CallableAbi,
    cancellation: &CancellationToken,
) -> Result<bool, FactQueryError> {
    match data {
        TypeData::ExactInteger { .. } => {
            panic!("internal exact integer cannot cross a foreign declaration")
        }
        TypeData::Named { definition, .. } => named_type_is_supported(compilation, *definition, abi, cancellation),
        TypeData::Callable(callable) => Ok(callable.abi() == abi && abi.supports_execution(callable.execution())),
        TypeData::Error => Ok(true),
        TypeData::Tuple(_)
        | TypeData::Array { .. }
        | TypeData::FlexibleArray(_)
        | TypeData::Slice(_)
        | TypeData::Generator(_)
        | TypeData::Nullable(_)
        | TypeData::Borrow { .. }
        | TypeData::TraitView(_)
        | TypeData::OwnedIndirection { .. }
        | TypeData::TypeParameter(_)
        | TypeData::ContextualSelf(_)
        | TypeData::TypeValuedMemberProjection { .. } => Ok(false),
    }
}

fn named_type_is_supported(
    compilation: &Compilation,
    definition: NamedTypeSymbolId,
    abi: CallableAbi,
    cancellation: &CancellationToken,
) -> Result<bool, FactQueryError> {
    if compiler_known_representation(compilation, definition).is_some_and(foreign_representation) {
        return Ok(true);
    }

    let representation = compilation.declared_type_representation_with_cancellation(definition, cancellation)?;

    let target = match abi {
        CallableAbi::C => compilation
            .selected_target()
            .target()
            .profile()
            .properties()
            .abis()
            .c_contract(),
        CallableAbi::System => compilation
            .selected_target()
            .target()
            .profile()
            .properties()
            .abis()
            .system_contract(),
        CallableAbi::Bray => None,
    };

    let Some(target) = target else {
        return Ok(false);
    };

    Ok(match representation.value().layout() {
        DeclaredLayoutMode::C => target.c_layout(),
        DeclaredLayoutMode::Transparent => target.transparent_layout(),
        DeclaredLayoutMode::Default | DeclaredLayoutMode::Stable => false,
    })
}

fn is_unit_template(compilation: &Compilation, template: &TypeExpressionTemplate) -> Result<bool, FactQueryError> {
    let TypeExpressionTemplate::Resolved(ty) = template else {
        return Ok(false);
    };

    let unit = compilation
        .available_compiler_known_symbols()
        .representation_symbol::<StructSymbolId>(RepresentationRole::Unit)
        .ok_or_else(|| {
            ForeignQueryFailure::missing(
                ForeignQueryContext::CompilerKnownRepresentation { role: RepresentationRole::Unit, ty: None },
                ForeignDataKind::RepresentationSymbol,
            )
        })?;

    let data = compilation.semantic_value_store()?.type_data(*ty);

    Ok(matches!(
        data,
        TypeData::Named { definition, .. }
            if *definition == NamedTypeSymbolId::Struct(unit)
    ))
}

const fn foreign_representation(role: RepresentationRole) -> bool {
    matches!(
        role,
        RepresentationRole::ScalarBool
            | RepresentationRole::ScalarChar
            | RepresentationRole::ScalarI8
            | RepresentationRole::ScalarI16
            | RepresentationRole::ScalarI32
            | RepresentationRole::ScalarI64
            | RepresentationRole::ScalarI128
            | RepresentationRole::ScalarU8
            | RepresentationRole::ScalarU16
            | RepresentationRole::ScalarU32
            | RepresentationRole::ScalarU64
            | RepresentationRole::ScalarU128
            | RepresentationRole::ScalarIsize
            | RepresentationRole::ScalarUsize
            | RepresentationRole::ScalarR16
            | RepresentationRole::ScalarR32
            | RepresentationRole::ScalarR64
            | RepresentationRole::ScalarR128
            | RepresentationRole::ScalarC32
            | RepresentationRole::ScalarC64
            | RepresentationRole::ScalarC128
            | RepresentationRole::ScalarC256
            | RepresentationRole::RawPointer
            | RepresentationRole::FunctionPointer
    )
}

#[cfg(test)]
mod tests {
    use bray_diagnostics::DiagnosticKind;
    use bray_symbols::{CallableSignatureTemplate, TypeData, TypeExpressionTemplate};
    use bray_testing::assert_goal_state_diagnostic_kind;

    use super::callable_surface;

    use crate::test_support::{compilation, source_function};

    #[test]
    fn invalid_variadic_foreign_callables_publish_the_exact_contract_diagnostic() {
        let compilation = compilation(concat!("module app;\n", "@abi(c)\n", "func variadic(value: i32, ...) {}\n",));

        assert_goal_state_diagnostic_kind(
            compilation.check_diagnostics(),
            DiagnosticKind::CheckingVariadicCallableContractUnsupported,
        );
    }

    #[test]
    fn source_callable_surface_failure_retains_function_and_signature_cause() {
        let compilation = compilation("module app; func main() {}");
        let function = source_function(&compilation, "main");

        let values = compilation
            .semantic_value_store()
            .unwrap_or_else(|error| panic!("semantic values must resolve: {error:?}"));

        let invalid = values
            .intern_type(TypeData::Error)
            .unwrap_or_else(|error| panic!("error type must intern: {error:?}"));

        let signature = CallableSignatureTemplate::new(
            TypeExpressionTemplate::Resolved(invalid),
            None,
            [],
            TypeExpressionTemplate::Resolved(invalid),
        );

        let panic =
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| callable_surface(function, values, &signature)))
                .err()
                .expect("compiler invariant must panic");

        let message = bray_testing::panic_payload_text(panic.as_ref());

        assert!(message.contains("InvalidCallableType"));
    }
}
