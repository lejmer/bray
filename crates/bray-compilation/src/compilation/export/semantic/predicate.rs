use crate::compilation::template::generic_template_inputs;
use bray_binder::SymbolQueryProvider;
use bray_bound_tree::{BoundReferenceTarget, CheckedTemplateInputKind, CheckedTemplateKind};
use bray_package_interface::InterfacePredicateDefinition;
use bray_symbols::{
    AnySymbolId, PredicateDefinitionState, PredicateDefinitionSymbolId, PredicateSignatureTemplateQuery, SymbolOrdinal,
    SymbolQueryRequest,
};

use super::super::PackageInterfaceExportError;
use super::super::template::export_checked_source_template;
use super::context::SemanticExporter;
use super::declarations::ExportedDeclarations;
use super::defaults::{generic_parameters, push_declaration_template};
use super::implementation::predicate_definition;
use super::templates::incomplete;
use crate::compilation::Compilation;
use crate::compilation::binder::CompilationBindingContext;
use crate::compilation::template::SourceTemplateInput;

pub(super) fn export_predicate_semantics(
    compilation: &Compilation,
    binder: &CompilationBindingContext<'_>,
    symbol: AnySymbolId,
    export: &mut SemanticExporter<'_>,
    semantics: &mut ExportedDeclarations,
) -> Result<(), PackageInterfaceExportError> {
    let Some(definition) = predicate_definition(binder, symbol)? else {
        return Ok(());
    };

    if matches!(definition, PredicateDefinitionState::Error) {
        return Err(incomplete(symbol));
    }

    let owner = PredicateDefinitionSymbolId::try_from_any(symbol).ok_or_else(|| incomplete(symbol))?;

    let signature = binder
        .resolve_symbol_query(SymbolQueryRequest::<PredicateSignatureTemplateQuery>::new(owner))
        .map_err(super::super::binding_query_export_error)?;

    if signature.diagnostics().has_errors() {
        return Err(incomplete(symbol));
    }

    semantics.predicate_definitions.push(InterfacePredicateDefinition::new(
        export.value(signature.value())?,
        export.value(&definition)?,
    ));

    let PredicateDefinitionState::Defined(_) = definition else {
        return Ok(());
    };

    let key = compilation
        .predicate_definition_key(owner)
        .map_err(super::super::fact_query_export_error)?
        .ok_or_else(|| incomplete(symbol))?;

    let expression = key.source().syntax();
    let mut inputs = Vec::new();

    for (index, parameter) in signature.value().parameters().iter().enumerate() {
        let ordinal = u32::try_from(index).map_err(|_| {
            super::super::capacity_export_error(
                bray_diagnostics::DiagnosticInterfaceCapacity::PredicateParameters,
                index,
            )
        })?;

        inputs.push(SourceTemplateInput::new(
            CheckedTemplateInputKind::Parameter(SymbolOrdinal::new(ordinal)),
            Some(BoundReferenceTarget::Surface(parameter.parameter().into())),
            export.resolve_type_template(symbol, parameter.ty())?,
        ));
    }

    inputs.extend(
        generic_template_inputs(compilation, generic_parameters(binder, symbol)?)
            .map_err(super::super::fact_query_export_error)?,
    );

    let kind = CheckedTemplateKind::PredicateDefinition;

    let template = export_checked_source_template(
        compilation,
        export,
        key,
        kind,
        expression,
        inputs,
        super::declarations::empty_dependency_contract(export),
    )?;

    push_declaration_template(export, symbol, SymbolOrdinal::new(0), template, semantics)
}
