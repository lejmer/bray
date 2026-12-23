use bray_binder::SymbolQueryProvider;
use bray_compiler_known::RepresentationRole;
use bray_declarations::SyntaxAnchor;
use bray_diagnostics::{
    Diagnostic, DiagnosticArg, DiagnosticBag, DiagnosticKind, DiagnosticLabel, DiagnosticLabelKind, DiagnosticNote,
    DiagnosticNoteKind, DiagnosticRelatedLocation, DiagnosticRelatedLocationKind, SeverityKind,
};
use bray_source::{SourceSpan, TextRange};
use bray_symbols::{
    AnySymbolId, AvailableCompilerKnownSymbols, CallableContractTemplate, CallableContractTemplateQuery,
    CallableContractsQuery, CallableExecution, CallableSignatureQuery, CallableSignatureTemplate,
    DeclarationPredicateClauseKind, FunctionSymbolId, GenericArgument, GenericArgumentTemplate, NamedTypeSymbolId,
    SemanticValueStore, SymbolGraph, SymbolQueryRequest, TestResultShape, TypeData, TypeExpressionTemplate, TypeId,
};
use bray_syntax::{FunctionDeclarationSyntax, TrustBoundaryExpressionSyntax};

use crate::compilation::binder::{CompilationBindingContext, binding_query_error};
use crate::compilation::diagnostics::labeled_source_diagnostic;
use crate::compilation::product::{ProductDataKind, ProductQueryContext, ProductQueryFailure};
use crate::fact::FactQueryError;

fn duplicate_diagnostic(anchor: SyntaxAnchor) -> Diagnostic {
    labeled_source_diagnostic(
        anchor,
        DiagnosticKind::CheckingDuplicateEntrypoint,
        DiagnosticLabelKind::DuplicateEntrypoint,
    )
}

#[derive(Clone, Copy)]
pub(super) enum ProductEntryKind {
    Executable,
    Test,
}

#[derive(Clone, Copy)]
pub(super) struct ProductEntryValidation {
    execution: CallableExecution,
    test_result: Option<TestResultShape>,
    test_error: Option<TypeId>,
}

impl ProductEntryValidation {
    pub(super) const fn execution(self) -> CallableExecution {
        self.execution
    }

    pub(super) const fn is_async(self) -> bool {
        matches!(self.execution, CallableExecution::Asynchronous)
    }

    pub(super) const fn test_result(self) -> Option<TestResultShape> {
        self.test_result
    }

    pub(super) const fn test_error(self) -> Option<TypeId> {
        self.test_error
    }
}

#[derive(Clone, Copy, Default)]
pub(super) struct EntrypointSelection {
    function: Option<FunctionSymbolId>,
    is_async: bool,
    is_recovered: bool,
}

impl EntrypointSelection {
    pub(super) const fn function(self) -> Option<FunctionSymbolId> {
        self.function
    }

    pub(super) const fn is_async(self) -> bool {
        self.is_async
    }

    pub(super) const fn is_recovered(self) -> bool {
        self.is_recovered
    }
}

#[expect(
    clippy::too_many_arguments,
    reason = "entrypoint selection joins binder and semantic views, compiler-known symbols, candidate identities, and diagnostics"
)]
pub(super) fn select_executable_entrypoint(
    binder: &CompilationBindingContext<'_>,
    semantic_values: &SemanticValueStore,
    available: &AvailableCompilerKnownSymbols,
    symbols: &SymbolGraph,
    functions: &[FunctionSymbolId],
    explicit: &[(FunctionSymbolId, SyntaxAnchor)],
    product_anchor: SyntaxAnchor,
    diagnostics: &mut DiagnosticBag,
) -> Result<EntrypointSelection, FactQueryError> {
    if explicit.len() > 1 {
        let first = symbols.declaration_syntax_anchor(explicit[0].0.into()).unwrap_or(explicit[0].1);

        let count = u64::try_from(explicit.len()).unwrap_or(u64::MAX);

        for (_, anchor) in explicit.iter().skip(1) {
            diagnostics.add(
                duplicate_diagnostic(*anchor)
                    .with_arg(DiagnosticArg::actual_count(count))
                    .with_related_location(DiagnosticRelatedLocation::new(
                        DiagnosticRelatedLocationKind::FirstDeclaration,
                        SourceSpan::new(first.source_id(), first.range()),
                    ))
                    .with_note(DiagnosticNote::new(DiagnosticNoteKind::ExecutableEntrypointRequired)),
            );
        }

        return Ok(EntrypointSelection {
            is_recovered: true,
            ..EntrypointSelection::default()
        });
    }

    if let Some((function, _)) = explicit.first().copied() {
        return validated_selection(binder, semantic_values, available, symbols, function, diagnostics);
    }

    let main_functions = functions
        .iter()
        .copied()
        .filter(|function| {
            matches!(symbols.containing_symbol((*function).into()), Some(AnySymbolId::Module(_)))
                && symbols
                    .member_name((*function).into())
                    .is_some_and(|name| name.as_str() == "main")
        })
        .collect::<Vec<_>>();

    if main_functions.is_empty() {
        diagnostics.add(missing_entrypoint_diagnostic(symbols, product_anchor));

        return Ok(EntrypointSelection {
            is_recovered: true,
            ..EntrypointSelection::default()
        });
    }

    let mut valid = Vec::new();
    let mut rejections = DiagnosticBag::new();

    for function in main_functions {
        let validation = validate_entry(
            binder,
            semantic_values,
            available,
            symbols,
            function,
            ProductEntryKind::Executable,
            &mut rejections,
        )?;

        if let Some(validation) = validation {
            valid.push((function, validation.is_async()));
        }
    }

    match valid.as_slice() {
        [(function, is_async)] => Ok(EntrypointSelection {
            function: Some(*function),
            is_async: *is_async,
            is_recovered: false,
        }),
        // The rejected functions say what is wrong. Next to a valid entry point they are ordinary functions.
        [] => {
            diagnostics.add_range(rejections);

            Ok(EntrypointSelection {
                is_recovered: true,
                ..EntrypointSelection::default()
            })
        }
        [_, rest @ ..] => {
            let first = valid[0].0;
            let first_anchor = symbols.declaration_syntax_anchor(first.into());
            let count = u64::try_from(valid.len()).unwrap_or(u64::MAX);

            for (function, _) in rest {
                if let Some(anchor) = symbols.declaration_syntax_anchor((*function).into()) {
                    let mut diagnostic = duplicate_diagnostic(anchor)
                        .with_arg(DiagnosticArg::actual_count(count))
                        .with_note(DiagnosticNote::new(DiagnosticNoteKind::ExecutableEntrypointRequired));

                    if let Some(first_anchor) = first_anchor {
                        diagnostic = diagnostic.with_related_location(DiagnosticRelatedLocation::new(
                            DiagnosticRelatedLocationKind::FirstDeclaration,
                            SourceSpan::new(first_anchor.source_id(), first_anchor.range()),
                        ));
                    }

                    diagnostics.add(diagnostic);
                }
            }

            Ok(EntrypointSelection {
                is_recovered: true,
                ..EntrypointSelection::default()
            })
        }
    }
}

fn validated_selection(
    binder: &CompilationBindingContext<'_>,
    semantic_values: &SemanticValueStore,
    available: &AvailableCompilerKnownSymbols,
    symbols: &SymbolGraph,
    function: FunctionSymbolId,
    diagnostics: &mut DiagnosticBag,
) -> Result<EntrypointSelection, FactQueryError> {
    let validation = validate_entry(
        binder,
        semantic_values,
        available,
        symbols,
        function,
        ProductEntryKind::Executable,
        diagnostics,
    )?;

    Ok(EntrypointSelection {
        function: validation.map(|_| function),
        is_async: validation.is_some_and(ProductEntryValidation::is_async),
        is_recovered: validation.is_none(),
    })
}

pub(super) fn validate_entry(
    binder: &CompilationBindingContext<'_>,
    semantic_values: &SemanticValueStore,
    available: &AvailableCompilerKnownSymbols,
    symbols: &SymbolGraph,
    function: FunctionSymbolId,
    kind: ProductEntryKind,
    diagnostics: &mut DiagnosticBag,
) -> Result<Option<ProductEntryValidation>, FactQueryError> {
    let Some(symbol) = symbols.function(function) else {
        return Err(
            ProductQueryFailure::missing(ProductQueryContext::Function(function), ProductDataKind::Symbol).into(),
        );
    };

    let Some(anchor) = symbol.syntax_anchor() else {
        return Err(ProductQueryFailure::missing(
            ProductQueryContext::Function(function),
            ProductDataKind::SourceAnchor,
        )
        .into());
    };

    let signature = binder
        .resolve_symbol_query(SymbolQueryRequest::<CallableSignatureQuery>::new(function.into()))
        .map_err(binding_query_error)?;

    diagnostics.add_range(signature.diagnostics().iter().cloned());

    let Some(execution) = callable_execution(signature.value(), semantic_values) else {
        return Ok(None);
    };

    let syntax = anchor
        .find_descendant::<FunctionDeclarationSyntax>(binder.compilation().syntax_tree())
        .expect("a function of the source has its declaration");

    // Each part that an entry function can't have, with the error about it.
    let mut rejected = Vec::new();

    if let Some(parameters) = syntax.generic_parameter_list() {
        rejected.push((parameters.range(), DiagnosticKind::CheckingEntryCannotBeGeneric, None));
    }

    if !signature.value().parameters().is_empty() {
        let parameters = syntax.parameter_list();

        rejected.push((parameters.range(), DiagnosticKind::CheckingEntryCannotTakeParameters, None));
    }

    if let Some(constant) = syntax.function_modifiers().const_token() {
        rejected.push((constant.range(), DiagnosticKind::CheckingEntryCannotBeConstant, None));
    }

    let contracts = binder
        .resolve_symbol_query(SymbolQueryRequest::<CallableContractsQuery>::new(function.into()))
        .map_err(binding_query_error)?;

    diagnostics.add_range(contracts.diagnostics().iter().cloned());

    let contract_template = binder
        .resolve_symbol_query(SymbolQueryRequest::<CallableContractTemplateQuery>::new(function.into()))
        .map_err(binding_query_error)?;

    diagnostics.add_range(contract_template.diagnostics().iter().cloned());

    if let Some(obligation) = trusted_caller_obligation(contract_template.value(), binder) {
        rejected.push((obligation, DiagnosticKind::CheckingEntryCannotRequireTrust, None));
    }

    let unit_result = is_unit(signature.value().result(), semantic_values, available);

    let (recoverable_result, test_error) = result_of_unit(signature.value().result(), semantic_values, available)?;

    let valid_result = match kind {
        ProductEntryKind::Executable => {
            unit_result
                || is_role(
                    signature.value().result(),
                    semantic_values,
                    available,
                    RepresentationRole::ScalarI32,
                )
                || recoverable_result
        }
        ProductEntryKind::Test => unit_result || recoverable_result,
    };

    // A result type with an error was reported where it is written.
    if !valid_result && !signature.diagnostics().has_errors() {
        let result = syntax.callable_result_clause().expect("a result other than `unit` is written");

        let kind = match kind {
            ProductEntryKind::Executable => DiagnosticKind::CheckingInvalidEntrypointResult,
            ProductEntryKind::Test => DiagnosticKind::CheckingInvalidTestResult,
        };

        let actual = crate::compilation::foreign::diagnostic::template_diagnostic_type(
            binder.compilation(),
            signature.value().result(),
            &binder.compilation().state.cancellation,
        )?;

        rejected.push((result.type_expression().range(), kind, Some(actual)));
    }

    let is_valid = !signature.diagnostics().has_errors() && rejected.is_empty();

    let requirements = match kind {
        ProductEntryKind::Executable => DiagnosticNoteKind::ProductEntryRequirements,
        ProductEntryKind::Test => DiagnosticNoteKind::TestEntryRequirements,
    };

    for (part, kind, actual) in rejected {
        let span = SourceSpan::new(anchor.source_id(), part);

        let mut diagnostic = Diagnostic::new(kind, SeverityKind::Error)
            .with_primary_span(span)
            .with_label(DiagnosticLabel::primary(DiagnosticLabelKind::InvalidProductEntry, span))
            .with_note(DiagnosticNote::new(requirements));

        if let Some(actual) = actual {
            diagnostic = diagnostic.with_arg(DiagnosticArg::actual_type(actual));
        }

        diagnostics.add(diagnostic);
    }

    let test_result = match kind {
        ProductEntryKind::Test if unit_result => Some(TestResultShape::Unit),
        ProductEntryKind::Test if recoverable_result => Some(TestResultShape::Recoverable),
        ProductEntryKind::Executable | ProductEntryKind::Test => None,
    };

    Ok(is_valid.then_some(ProductEntryValidation { execution, test_result, test_error }))
}

fn callable_execution(
    signature: &CallableSignatureTemplate,
    semantic_values: &SemanticValueStore,
) -> Option<CallableExecution> {
    match signature.callable_type() {
        TypeExpressionTemplate::Callable(callable) => Some(callable.execution()),
        TypeExpressionTemplate::Resolved(ty) => {
            let data = semantic_values.type_data(*ty);

            let TypeData::Callable(callable) = data else {
                return None;
            };

            Some(callable.execution())
        }
        _ => None,
    }
}

/// Returns the first trusted condition that a function requires from its caller.
fn trusted_caller_obligation(
    template: &CallableContractTemplate,
    binder: &CompilationBindingContext<'_>,
) -> Option<TextRange> {
    let syntax = binder.compilation().syntax_tree();

    template
        .source_template()?
        .expressions()
        .iter()
        .filter(|expression| expression.kind() == DeclarationPredicateClauseKind::Requires)
        .find_map(|expression| {
            let condition = expression
                .expression()
                .syntax()
                .find_descendant::<TrustBoundaryExpressionSyntax>(syntax)?;

            Some(condition.range())
        })
}

fn result_of_unit(
    template: &TypeExpressionTemplate,
    semantic_values: &SemanticValueStore,
    available: &AvailableCompilerKnownSymbols,
) -> Result<(bool, Option<TypeId>), FactQueryError> {
    match template {
        TypeExpressionTemplate::Named { definition, arguments, .. }
            if named_role(*definition, available) == Some(RepresentationRole::Result) =>
        {
            let [result, error] = arguments.as_ref() else {
                return Ok((false, None));
            };

            if !generic_type_argument_is_unit(result, semantic_values, available) {
                return Ok((false, None));
            }

            Ok((true, generic_type_argument_resolved_type(error)))
        }
        TypeExpressionTemplate::Resolved(ty) => {
            let data = semantic_values.type_data(*ty);

            let TypeData::Named { definition, substitution } = data else {
                return Ok((false, None));
            };

            if named_role(*definition, available) != Some(RepresentationRole::Result) {
                return Ok((false, None));
            }

            let substitution = semantic_values.generic_substitution_data(*substitution);

            let [success, error] = substitution.bindings() else {
                return Ok((false, None));
            };

            match (success.argument(), error.argument()) {
                (GenericArgument::Type(result), GenericArgument::Type(error))
                    if resolved_is_unit(result, semantic_values, available) =>
                {
                    Ok((true, Some(error)))
                }
                _ => Ok((false, None)),
            }
        }
        _ => Ok((false, None)),
    }
}

fn generic_type_argument_is_unit(
    argument: &GenericArgumentTemplate,
    semantic_values: &SemanticValueStore,
    available: &AvailableCompilerKnownSymbols,
) -> bool {
    match argument {
        GenericArgumentTemplate::Resolved(GenericArgument::Type(ty)) => {
            resolved_is_unit(*ty, semantic_values, available)
        }
        GenericArgumentTemplate::Type(ty) => is_unit(ty, semantic_values, available),
        GenericArgumentTemplate::Resolved(GenericArgument::Constant(_)) | GenericArgumentTemplate::Constant(_) => false,
    }
}

fn generic_type_argument_resolved_type(argument: &GenericArgumentTemplate) -> Option<TypeId> {
    match argument {
        GenericArgumentTemplate::Resolved(GenericArgument::Type(ty)) => Some(*ty),
        GenericArgumentTemplate::Type(ty) => ty.resolved_type(),
        GenericArgumentTemplate::Resolved(GenericArgument::Constant(_)) | GenericArgumentTemplate::Constant(_) => None,
    }
}

fn is_unit(
    template: &TypeExpressionTemplate,
    semantic_values: &SemanticValueStore,
    available: &AvailableCompilerKnownSymbols,
) -> bool {
    is_role(template, semantic_values, available, RepresentationRole::Unit)
}

fn is_role(
    template: &TypeExpressionTemplate,
    semantic_values: &SemanticValueStore,
    available: &AvailableCompilerKnownSymbols,
    expected: RepresentationRole,
) -> bool {
    match template {
        TypeExpressionTemplate::Named { definition, .. } => named_role(*definition, available) == Some(expected),
        TypeExpressionTemplate::Resolved(ty) => {
            let data = semantic_values.type_data(*ty);

            match data {
                TypeData::Named { definition, .. } => named_role(*definition, available) == Some(expected),
                _ => false,
            }
        }
        _ => false,
    }
}

fn resolved_is_unit(
    ty: TypeId,
    semantic_values: &SemanticValueStore,
    available: &AvailableCompilerKnownSymbols,
) -> bool {
    let data = semantic_values.type_data(ty);

    match data {
        TypeData::Named { definition, .. } => named_role(*definition, available) == Some(RepresentationRole::Unit),
        _ => false,
    }
}

fn named_role(definition: NamedTypeSymbolId, available: &AvailableCompilerKnownSymbols) -> Option<RepresentationRole> {
    match definition {
        NamedTypeSymbolId::Struct(symbol) => available.symbol_representation(symbol),
        NamedTypeSymbolId::Union(symbol) => available.symbol_representation(symbol),
    }
}

fn missing_entrypoint_diagnostic(symbols: &SymbolGraph, product_anchor: SyntaxAnchor) -> Diagnostic {
    let kind = DiagnosticKind::CheckingMissingEntrypoint;

    let anchor = symbols
        .modules()
        .iter()
        .find(|module| module.origin() == bray_symbols::SymbolOrigin::Source)
        .and_then(|module| symbols.declaration_syntax_anchor(module.id().into()));

    labeled_source_diagnostic(anchor.unwrap_or(product_anchor), kind, DiagnosticLabelKind::MissingEntrypoint)
        .with_note(DiagnosticNote::new(DiagnosticNoteKind::ExecutableEntrypointRequired))
}
