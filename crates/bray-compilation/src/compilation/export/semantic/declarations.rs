use crate::compilation::template::callable_template_inputs;
use std::sync::Arc;

use bray_binder::SymbolQueryProvider;
use bray_bound_tree::{BoundUnitKey, CheckedTemplateKind};
use bray_diagnostics::DiagnosticResult;
use bray_package_interface::{
    ImportedCallFacts, ImportedGenericNeeds, ImportedTraitRefinement, ImportedTypeRequirements, InterfaceCallFacts,
    InterfaceCallableParameterDefault, InterfaceCallableSignature, InterfaceConstraint, InterfaceDeclarationTemplate,
    InterfaceDeclaredType, InterfaceGenericDeclaration, InterfaceGenericNeeds, InterfacePredicateDefinition,
    InterfaceTraitRefinement, InterfaceTypeRepresentation, InterfaceTypeRequirements,
};
use bray_symbols::{
    AnySymbolId, CallableContractClauseKind, CallableContractSet, CallableContractTemplate,
    CallableContractTemplateQuery, CallableContractsQuery, CallableDefinitionId, CallableParameterDefaultTemplateQuery,
    CallableParameterDefaultValue, CallablePredicateContractsQuery, CallableSignatureQuery, CallableSymbolId,
    CheckedConstraintKind, DeclarationPredicateClauseKind, GenericConstraintsQuery, GenericDeclarationTemplateQuery,
    GenericOwnerId, NamedTypeSymbolId, RuntimeDefaultPresence, SelfTypeContext, StructFieldDefaultValue,
    SymbolQueryRequest, UnionPayloadDefaultValue,
};

use super::super::PackageInterfaceExportError;
use super::super::template::export_checked_source_template;
use crate::compilation::Compilation;
use crate::compilation::binder::{CompilationBindingContext, own_entry_count};
use crate::compilation::trait_refinement::refined_trait_application;

use super::context::SemanticExporter;
use super::defaults::{generic_parameters, push_declaration_template};

use super::templates::{checked_constraint_expression, incomplete};

#[derive(Default)]
pub(super) struct ExportedDeclarations {
    pub(super) callable_contract: Option<Arc<DiagnosticResult<CallableContractSet>>>,
    pub(super) signatures: Vec<InterfaceCallableSignature>,
    pub(super) generic_declarations: Vec<InterfaceGenericDeclaration>,
    pub(super) parameter_defaults: Vec<InterfaceCallableParameterDefault>,
    pub(super) constraints: Vec<InterfaceConstraint>,
    pub(super) call_facts: Vec<InterfaceCallFacts>,
    pub(super) type_requirements: Vec<InterfaceTypeRequirements>,
    pub(super) trait_refinements: Vec<InterfaceTraitRefinement>,
    pub(super) generic_needs: Vec<InterfaceGenericNeeds>,
    pub(super) predicate_definitions: Vec<InterfacePredicateDefinition>,
    pub(super) declared_types: Vec<InterfaceDeclaredType>,
    pub(super) type_representations: Vec<InterfaceTypeRepresentation>,
    pub(super) declaration_templates: Vec<InterfaceDeclarationTemplate>,
}

pub(super) fn export_callable_semantics(
    compilation: &Compilation,
    graph: &bray_symbols::SymbolGraph,
    binder: &CompilationBindingContext<'_>,
    symbol: AnySymbolId,
    export: &mut SemanticExporter<'_>,
    semantics: &mut ExportedDeclarations,
) -> Result<(), PackageInterfaceExportError> {
    let Some(callable) = CallableSymbolId::try_from_any(symbol) else {
        return Ok(());
    };

    let signature = binder
        .resolve_symbol_query(SymbolQueryRequest::<CallableSignatureQuery>::new(callable))
        .map_err(super::super::binding_query_export_error)?;

    if signature.diagnostics().has_errors() {
        return Err(incomplete(symbol));
    }

    let output = compilation
        .published_body_output(symbol)
        .map_err(super::super::fact_query_export_error)?;

    semantics.signatures.push(InterfaceCallableSignature::new(
        export.symbol_reference(symbol)?,
        export.value(signature.value())?,
    ));

    let completed_contract = output
        .as_ref()
        .and_then(|output| output.callable_contract.as_ref())
        .map(Arc::clone);

    let contracts = match completed_contract.or(compilation
        .published_callable_contract(callable, &compilation.state.cancellation)
        .map_err(super::super::fact_query_export_error)?)
    {
        Some(contracts) => contracts,
        None => binder
            .resolve_symbol_query(SymbolQueryRequest::<CallableContractsQuery>::new(callable))
            .map_err(super::super::binding_query_export_error)?,
    };

    if contracts.diagnostics().has_errors() {
        return Err(incomplete(symbol));
    }

    semantics.callable_contract = Some(Arc::clone(&contracts));

    let template = binder
        .resolve_symbol_query(SymbolQueryRequest::<CallableContractTemplateQuery>::new(callable))
        .map_err(super::super::binding_query_export_error)?;

    if template.diagnostics().has_errors() {
        return Err(incomplete(symbol));
    }

    let CallableContractTemplate::Source(template) = template.value() else {
        return Ok(());
    };

    // Only the declaration's own package evaluates an assertion under a static guard, which holds for some types.
    let static_groups = crate::compilation::binder::static_groups(
        binder,
        crate::compilation::binder::ContractOwner::declaration(symbol),
    )
    .map_err(super::super::binding_query_export_error)?;

    // Only the callable's own body evaluates the guards of its `when` groups.
    for expression in template.expressions() {
        if matches!(
            expression.kind(),
            DeclarationPredicateClauseKind::Static | DeclarationPredicateClauseKind::Guard
        ) || static_groups
            .iter()
            .any(|group| group.range().contains_range(expression.unit_syntax().range()))
        {
            continue;
        }

        let predicate = crate::compilation::binder::contract_entry_predicate(
            binder,
            callable,
            template.expressions(),
            expression.ordinal(),
        )
        .map_err(super::super::binding_query_export_error)?;

        if predicate.diagnostics().has_errors() {
            return Err(incomplete(symbol));
        }

        let predicate = predicate.into_parts().0.ok_or_else(|| incomplete(symbol))?;

        // Nothing evaluates a postcondition that the body proves.
        if expression.kind() == DeclarationPredicateClauseKind::Ensures && predicate.assertion().is_none() {
            continue;
        }

        // The unit key must own its Arc-backed symbol identity beyond this graph borrow.
        let owner = graph.symbol_key(symbol).cloned().ok_or_else(|| incomplete(symbol))?;

        let key = BoundUnitKey::contract_clause(owner, expression.unit_syntax()).ok_or_else(|| incomplete(symbol))?;

        let inputs = callable_template_inputs(compilation, signature.value(), generic_parameters(binder, symbol)?)
            .map_err(super::super::fact_query_export_error)?;

        let checked = export_checked_source_template(
            compilation,
            export,
            key,
            CheckedTemplateKind::CallableContract,
            expression.expression().syntax(),
            inputs,
        )?;

        push_declaration_template(export, symbol, expression.ordinal(), checked, semantics)?;
    }

    export_inherited_templates(compilation, binder, callable, export, semantics)
}

/// Exports the checked entries that a declaration takes on from the trait member that it fulfills or restates, numbered
/// past those of its own contract.
fn export_inherited_templates(
    compilation: &Compilation,
    binder: &CompilationBindingContext<'_>,
    callable: CallableSymbolId,
    export: &mut SemanticExporter<'_>,
    semantics: &mut ExportedDeclarations,
) -> Result<(), PackageInterfaceExportError> {
    if !matches!(
        callable,
        CallableSymbolId::TraitFulfillment(_) | CallableSymbolId::TraitMember(_)
    ) {
        return Ok(());
    }

    let symbol = callable.into_any();
    let definition = CallableDefinitionId::try_new(symbol).expect("a member has a definition");
    let first = own_entry_count(binder, callable).map_err(super::super::binding_query_export_error)?;

    let clauses = binder
        .resolve_symbol_query(SymbolQueryRequest::<CallablePredicateContractsQuery>::new(callable))
        .map_err(super::super::binding_query_export_error)?;

    for clause in clauses.value().iter().filter(|clause| clause.ordinal().raw() >= first) {
        let is_asserted = clause.predicate().is_some_and(|predicate| predicate.assertion().is_some());

        // Nothing evaluates a postcondition that the body proves.
        if clause.kind() == CallableContractClauseKind::Ensures && !is_asserted {
            continue;
        }

        let template = compilation
            .declared_predicate_template(definition, clause.ordinal(), &compilation.state.cancellation)
            .map_err(super::super::fact_query_export_error)?;

        let template = template.value().as_ref().ok_or_else(|| incomplete(symbol))?;
        let template = export.value(template)?;

        push_declaration_template(export, symbol, clause.ordinal(), template, semantics)?;
    }

    Ok(())
}

pub(super) fn export_generic_semantics(
    compilation: &Compilation,
    binder: &CompilationBindingContext<'_>,
    symbol: AnySymbolId,
    export: &mut SemanticExporter<'_>,
    semantics: &mut ExportedDeclarations,
) -> Result<(), PackageInterfaceExportError> {
    let Some(owner) = GenericOwnerId::try_new(symbol) else {
        return Ok(());
    };

    let generic = binder
        .resolve_symbol_query(SymbolQueryRequest::<GenericDeclarationTemplateQuery>::new(owner))
        .map_err(super::super::binding_query_export_error)?;

    if generic.diagnostics().has_errors() {
        return Err(incomplete(symbol));
    }

    let parameters = generic
        .value()
        .parameters()
        .iter()
        .map(|parameter| export.symbol_reference(parameter.into_any()))
        .collect::<Result<Vec<_>, _>>()?;

    semantics
        .generic_declarations
        .push(InterfaceGenericDeclaration::new(export.symbol_reference(symbol)?, parameters));

    let checked = binder
        .resolve_symbol_query(SymbolQueryRequest::<GenericConstraintsQuery>::new(owner))
        .map_err(super::super::binding_query_export_error)?;

    if checked.diagnostics().has_errors() {
        return Err(incomplete(symbol));
    }

    semantics
        .constraints
        .extend(export.generic_constraints(symbol, checked.value())?);

    for constraint in checked.value().constraints() {
        let CheckedConstraintKind::Predicate(_) = constraint.kind() else {
            continue;
        };

        let source = generic
            .value()
            .constraints()
            .iter()
            .find(|source| source.ordinal() == constraint.ordinal())
            .ok_or_else(|| incomplete(symbol))?;

        let unit = source.unit_syntax().ok_or_else(|| incomplete(symbol))?;
        let expression = source.expression().ok_or_else(|| incomplete(symbol))?;

        let checked_expression = checked_constraint_expression(compilation, unit, expression)?;

        let template = export.checked_constant_template(CheckedTemplateKind::GenericConstraint, checked_expression)?;

        push_declaration_template(export, symbol, constraint.ordinal(), template, semantics)?;
    }

    Ok(())
}

pub(super) fn export_default_semantics(
    compilation: &Compilation,
    graph: &bray_symbols::SymbolGraph,
    binder: &CompilationBindingContext<'_>,
    symbol: AnySymbolId,
    export: &mut SemanticExporter<'_>,
    semantics: &mut ExportedDeclarations,
) -> Result<(), PackageInterfaceExportError> {
    match symbol {
        AnySymbolId::CallableParameter(parameter) => {
            let default = binder
                .resolve_symbol_query(SymbolQueryRequest::<CallableParameterDefaultTemplateQuery>::new(parameter))
                .map_err(super::super::binding_query_export_error)?;

            if default.diagnostics().has_errors() {
                return Err(incomplete(symbol));
            }

            semantics.parameter_defaults.push(InterfaceCallableParameterDefault::new(
                export.symbol_reference(symbol)?,
                default.value().is_present(),
            ));

            if default.value().is_present() {
                let checked = compilation
                    .callable_parameter_default(parameter)
                    .map_err(super::super::fact_query_export_error)?;

                if checked.diagnostics().has_errors() {
                    return Err(incomplete(symbol));
                }

                let CallableParameterDefaultValue::Valid(_) = checked.value().value() else {
                    return Err(incomplete(symbol));
                };

                export_runtime_default(compilation, export, checked.value().provider().into(), semantics)?;
            }
        }
        AnySymbolId::StructField(field) => {
            let Some(field) = graph.struct_field(field) else {
                return Err(incomplete(symbol));
            };

            if field.default_presence() != RuntimeDefaultPresence::Absent {
                let checked = compilation
                    .struct_field_default(field.id())
                    .map_err(super::super::fact_query_export_error)?;

                if checked.diagnostics().has_errors() {
                    return Err(incomplete(symbol));
                }

                let StructFieldDefaultValue::Valid(_) = checked.value().value() else {
                    return Err(incomplete(symbol));
                };

                export_runtime_default(compilation, export, checked.value().provider().into(), semantics)?;
            }
        }
        AnySymbolId::UnionPayloadField(field) => {
            let Some(field) = graph.union_payload_field(field) else {
                return Err(incomplete(symbol));
            };

            if field.default_presence() != RuntimeDefaultPresence::Absent {
                let checked = compilation
                    .union_payload_field_default(field.id())
                    .map_err(super::super::fact_query_export_error)?;

                if checked.diagnostics().has_errors() {
                    return Err(incomplete(symbol));
                }

                let UnionPayloadDefaultValue::Valid(_) = checked.value().value() else {
                    return Err(incomplete(symbol));
                };

                export_runtime_default(compilation, export, checked.value().provider().into(), semantics)?;
            }
        }
        _ => {}
    }

    Ok(())
}

/// Exports what is known about the body of a `const` function, a default value or a static.
pub(super) fn export_call_facts(
    compilation: &Compilation,
    symbol: AnySymbolId,
    export: &mut SemanticExporter<'_>,
    semantics: &mut ExportedDeclarations,
) -> Result<(), PackageInterfaceExportError> {
    let Some(body) = compilation
        .declared_visible_body(symbol, &compilation.state.cancellation)
        .map_err(super::super::fact_query_export_error)?
    else {
        return Ok(());
    };

    let Some(body) = body.result().value() else {
        return Err(super::super::error::source_diagnostic_export_error(body.result().diagnostics())
            .expect("a body that can't be lowered has an error"));
    };

    let record = ImportedCallFacts::new(symbol, body.facts().clone());

    semantics.call_facts.push(export.value(&record)?);

    Ok(())
}

/// Exports what the body of a generic callable needs from its generic arguments.
pub(super) fn export_generic_needs(
    compilation: &Compilation,
    symbol: AnySymbolId,
    export: &mut SemanticExporter<'_>,
    semantics: &mut ExportedDeclarations,
) -> Result<(), PackageInterfaceExportError> {
    let (Some(callable), Some(definition)) =
        (CallableSymbolId::try_from_any(symbol), CallableDefinitionId::try_new(symbol))
    else {
        return Ok(());
    };

    let needs = compilation
        .generic_needs(definition, &compilation.state.cancellation)
        .map_err(super::super::fact_query_export_error)?;

    if !needs.is_empty() {
        let record = ImportedGenericNeeds::new(callable, needs.iter().map(|(need, _)| need.clone()));

        semantics.generic_needs.push(export.value(&record)?);
    }

    Ok(())
}

/// Exports what a type or a trait requires of every value.
pub(super) fn export_type_requirements(
    compilation: &Compilation,
    symbol: AnySymbolId,
    export: &mut SemanticExporter<'_>,
    semantics: &mut ExportedDeclarations,
) -> Result<(), PackageInterfaceExportError> {
    let Some(SelfTypeContext::NamedType(_) | SelfTypeContext::Trait(_)) = SelfTypeContext::try_new(symbol) else {
        return Ok(());
    };

    let requirements = compilation
        .declared_type_requirements(symbol, &compilation.state.cancellation)
        .map_err(super::super::fact_query_export_error)?;

    if requirements.diagnostics().has_errors() {
        return Err(incomplete(symbol));
    }

    if !requirements.value().is_empty() {
        let record = ImportedTypeRequirements::new(symbol, requirements.value().clone());

        semantics.type_requirements.push(export.value(&record)?);
    }

    Ok(())
}

/// Exports which trait application a refinement refines.
pub(super) fn export_trait_refinement(
    binder: &CompilationBindingContext<'_>,
    symbol: AnySymbolId,
    export: &mut SemanticExporter<'_>,
    semantics: &mut ExportedDeclarations,
) -> Result<(), PackageInterfaceExportError> {
    let AnySymbolId::Trait(refinement) = symbol else {
        return Ok(());
    };

    let refined = refined_trait_application(binder, refinement).map_err(super::super::binding_query_export_error)?;

    if let Some(refined) = refined {
        let record = ImportedTraitRefinement::new(symbol, refined);

        semantics.trait_refinements.push(export.value(&record)?);
    }

    Ok(())
}

pub(super) fn export_type_semantics(
    compilation: &Compilation,
    symbol: AnySymbolId,
    export: &mut SemanticExporter<'_>,
    semantics: &mut ExportedDeclarations,
) -> Result<(), PackageInterfaceExportError> {
    if let Some(template) = compilation
        .symbol_type_template(symbol)
        .map_err(super::super::fact_query_export_error)?
    {
        if template.diagnostics().has_errors() {
            return Err(incomplete(symbol));
        }

        let ty = export.resolve_type_template(symbol, template.value())?;

        semantics.declared_types.push(InterfaceDeclaredType::new(
            export.symbol_reference(symbol)?,
            export.type_id(ty)?,
        ));
    }

    let Some(named_type) = NamedTypeSymbolId::try_from_any(symbol) else {
        return Ok(());
    };

    let representation = compilation
        .declared_type_representation(named_type)
        .map_err(super::super::fact_query_export_error)?;

    if representation.diagnostics().has_errors() || representation.value().is_recovered() {
        return Err(incomplete(symbol));
    }

    let visible = representation
        .value()
        .clone()
        .with_visible_fields(|field| export.keys.contains_key(&field));

    semantics.type_representations.push(export.value(&visible)?);

    Ok(())
}

fn export_runtime_default(
    compilation: &Compilation,
    export: &mut SemanticExporter<'_>,
    provider: AnySymbolId,
    semantics: &mut ExportedDeclarations,
) -> Result<(), PackageInterfaceExportError> {
    let key = compilation
        .declared_unit_key(provider, bray_bound_tree::BoundUnitKind::RuntimeDefault)
        .map_err(super::super::fact_query_export_error)?
        .expect("source default retains its declaration-owned unit");

    let cached = compilation
        .constant_body_template(key, &compilation.state.cancellation)
        .map_err(super::super::fact_query_export_error)?;

    let template = cached.result().value().as_ref().ok_or_else(|| {
        super::super::error::source_diagnostic_export_error(cached.result().diagnostics())
            .expect("missing checked source default retains its diagnostics")
    })?;

    let checked = export.value(&template.template)?;

    push_declaration_template(export, provider, bray_symbols::SymbolOrdinal::new(0), checked, semantics)
}
