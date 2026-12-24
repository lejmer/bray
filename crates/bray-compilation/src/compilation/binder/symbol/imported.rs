use std::sync::Arc;

use crate::compilation::binder::BindingQueryResult;
use bray_binder::BindingQueryError;
use bray_diagnostics::{DiagnosticBag, DiagnosticResult};
use bray_package_interface::{ImportedImplementation, ImportedSemanticRecord, InterfaceSemanticRecordKind};
use bray_symbols::{
    AnySymbolId, CallFacts, CallableContractTemplate, CallableSignatureTemplate, GenericArgumentTemplate,
    GenericDeclarationTemplate, GenericNeed, GenericOwnerId, ImportedSemanticAddress, PredicateDefinitionState,
    PredicateDefinitionSymbolId, PredicateSemanticSummary, TraitApplicationId, TraitApplicationTemplate,
    UnevaluatedDefaultTemplate,
};

use crate::compilation::binder::CompilationBindingContext;
use crate::compilation::{SemanticDataKind, SemanticQueryContext, SemanticQueryViolation};
use crate::fact::{CompilationFactKey, ImportedSemanticRecordKey};

pub(super) fn imported_callable_signature(
    context: &CompilationBindingContext<'_>,
    address: ImportedSemanticAddress,
) -> BindingQueryResult<DiagnosticResult<CallableSignatureTemplate>> {
    let result = imported_records(context, address, InterfaceSemanticRecordKind::CallableSignature)?;

    let [ImportedSemanticRecord::CallableSignature(signature)] = result.value().as_ref() else {
        return Err(invalid_imported_record_set(
            address,
            InterfaceSemanticRecordKind::CallableSignature,
            result.value(),
        ));
    };

    // Candidate-facing results retain shallow Arc-backed templates and diagnostics.
    Ok(DiagnosticResult::new(
        signature.signature().clone(),
        result.diagnostics().clone(),
    ))
}

pub(super) fn imported_generic_declaration(
    context: &CompilationBindingContext<'_>,
    owner: GenericOwnerId,
    address: ImportedSemanticAddress,
) -> BindingQueryResult<DiagnosticResult<GenericDeclarationTemplate>> {
    let result = imported_records(context, address, InterfaceSemanticRecordKind::GenericDeclaration)?;

    let declaration = match result.value().as_ref() {
        [ImportedSemanticRecord::GenericDeclaration(declaration)] => declaration.declaration().clone(),
        [] => GenericDeclarationTemplate::new(owner, [], []),
        records => {
            return Err(invalid_imported_record_set(
                address,
                InterfaceSemanticRecordKind::GenericDeclaration,
                records,
            ));
        }
    };

    // The returned result owns immutable declaration data and diagnostics beyond this exact query.
    Ok(DiagnosticResult::new(declaration, result.diagnostics().clone()))
}

pub(super) fn imported_callable_parameter_default(
    context: &CompilationBindingContext<'_>,
    address: ImportedSemanticAddress,
) -> BindingQueryResult<DiagnosticResult<UnevaluatedDefaultTemplate>> {
    let result = imported_records(context, address, InterfaceSemanticRecordKind::CallableParameterDefault)?;

    let [ImportedSemanticRecord::CallableParameterDefault(default)] = result.value().as_ref() else {
        return Err(invalid_imported_record_set(
            address,
            InterfaceSemanticRecordKind::CallableParameterDefault,
            result.value(),
        ));
    };

    // Imported results share immutable diagnostic storage.
    Ok(DiagnosticResult::new(default.default(), result.diagnostics().clone()))
}

pub(super) fn imported_predicate_definition(
    context: &CompilationBindingContext<'_>,
    owner: PredicateDefinitionSymbolId,
    address: ImportedSemanticAddress,
) -> BindingQueryResult<DiagnosticResult<PredicateDefinitionState>> {
    let result = imported_records(context, address, InterfaceSemanticRecordKind::PredicateDefinition)?;

    let [ImportedSemanticRecord::PredicateDefinition(definition)] = result.value().as_ref() else {
        return Err(invalid_imported_record_set(
            address,
            InterfaceSemanticRecordKind::PredicateDefinition,
            result.value(),
        ));
    };

    let rejection = target_mismatch(context, owner.into_any(), address)?;

    Ok(DiagnosticResult::new(
        *definition.state(),
        result.diagnostics().merged(&rejection),
    ))
}

pub(super) fn imported_predicate_signature(
    context: &CompilationBindingContext<'_>,
    address: ImportedSemanticAddress,
) -> BindingQueryResult<DiagnosticResult<bray_symbols::PredicateSignatureTemplate>> {
    let result = imported_records(context, address, InterfaceSemanticRecordKind::PredicateDefinition)?;

    let [ImportedSemanticRecord::PredicateDefinition(definition)] = result.value().as_ref() else {
        return Err(invalid_imported_record_set(
            address,
            InterfaceSemanticRecordKind::PredicateDefinition,
            result.value(),
        ));
    };

    // Candidate queries share the immutable parameter signature and diagnostics.
    Ok(DiagnosticResult::new(
        definition.signature().clone(),
        result.diagnostics().clone(),
    ))
}

pub(super) fn imported_declared_type(
    context: &CompilationBindingContext<'_>,
    address: ImportedSemanticAddress,
) -> BindingQueryResult<DiagnosticResult<bray_symbols::TypeExpressionTemplate>> {
    let result = imported_records(context, address, InterfaceSemanticRecordKind::DeclaredType)?;

    let [ImportedSemanticRecord::DeclaredType(declared)] = result.value().as_ref() else {
        return Err(invalid_imported_record_set(
            address,
            InterfaceSemanticRecordKind::DeclaredType,
            result.value(),
        ));
    };

    Ok(DiagnosticResult::new(
        bray_symbols::TypeExpressionTemplate::Resolved(declared.ty()),
        result.diagnostics().clone(),
    ))
}

pub(super) fn imported_callable_contract(
    context: &CompilationBindingContext<'_>,
    address: ImportedSemanticAddress,
) -> BindingQueryResult<DiagnosticResult<CallableContractTemplate>> {
    let result = imported_records(context, address, InterfaceSemanticRecordKind::CallableContracts)?;

    let [ImportedSemanticRecord::CallableContracts(contracts)] = result.value().as_ref() else {
        return Err(invalid_imported_record_set(
            address,
            InterfaceSemanticRecordKind::CallableContracts,
            result.value(),
        ));
    };

    // The candidate-facing result shares the imported contract and diagnostics.
    Ok(DiagnosticResult::new(
        CallableContractTemplate::Resolved(contracts.contract().clone()),
        result.diagnostics().clone(),
    ))
}

pub(super) fn imported_callable_contracts(
    context: &CompilationBindingContext<'_>,
    address: ImportedSemanticAddress,
) -> BindingQueryResult<DiagnosticResult<bray_symbols::CallableContractSet>> {
    let result = imported_records(context, address, InterfaceSemanticRecordKind::CallableContracts)?;

    let [ImportedSemanticRecord::CallableContracts(contracts)] = result.value().as_ref() else {
        return Err(invalid_imported_record_set(
            address,
            InterfaceSemanticRecordKind::CallableContracts,
            result.value(),
        ));
    };

    Ok(DiagnosticResult::new(
        contracts.contract().clone(),
        result.diagnostics().clone(),
    ))
}

/// Returns what callers know about an imported body, or `None` when it isn't visible to them. What a body does on
/// another target says nothing here.
pub(in crate::compilation) fn imported_call_facts(
    context: &CompilationBindingContext<'_>,
    address: ImportedSemanticAddress,
) -> BindingQueryResult<Option<CallFacts>> {
    let result = imported_records(context, address, InterfaceSemanticRecordKind::CallFacts)?;

    match result.value().as_ref() {
        [] => Ok(None),
        [ImportedSemanticRecord::CallFacts(record)] => {
            let targets = imported_target_dependencies(context, address)?;

            let mismatch = context
                .compilation
                .target_dependency_mismatch(&targets)
                .map_err(super::binding::binder_error)?;

            Ok(mismatch.is_none().then(|| record.facts().clone()))
        }
        records => Err(invalid_imported_record_set(
            address,
            InterfaceSemanticRecordKind::CallFacts,
            records,
        )),
    }
}

/// Returns what the body of an imported generic callable needs from its generic arguments.
pub(in crate::compilation) fn imported_generic_needs(
    context: &CompilationBindingContext<'_>,
    address: ImportedSemanticAddress,
) -> BindingQueryResult<Arc<[GenericNeed]>> {
    let result = imported_records(context, address, InterfaceSemanticRecordKind::GenericNeeds)?;

    match result.value().as_ref() {
        [] => Ok(Arc::default()),
        [ImportedSemanticRecord::GenericNeeds(record)] => Ok(Arc::clone(record.needs())),
        records => Err(invalid_imported_record_set(
            address,
            InterfaceSemanticRecordKind::GenericNeeds,
            records,
        )),
    }
}

/// Returns what an imported type or trait requires of every value.
pub(in crate::compilation) fn imported_type_requirements(
    context: &CompilationBindingContext<'_>,
    address: ImportedSemanticAddress,
) -> BindingQueryResult<Vec<PredicateSemanticSummary>> {
    let result = imported_records(context, address, InterfaceSemanticRecordKind::TypeRequirements)?;

    match result.value().as_ref() {
        [] => Ok(Vec::new()),
        [ImportedSemanticRecord::TypeRequirements(record)] => Ok(record.requirements().to_vec()),
        records => Err(invalid_imported_record_set(
            address,
            InterfaceSemanticRecordKind::TypeRequirements,
            records,
        )),
    }
}

pub(in crate::compilation) fn imported_declaration_template(
    context: &CompilationBindingContext<'_>,
    address: ImportedSemanticAddress,
    kind: bray_bound_tree::CheckedTemplateKind,
) -> BindingQueryResult<DiagnosticResult<Option<bray_package_interface::ImportedDeclarationTemplate>>> {
    imported_declaration_template_at(context, address, kind, bray_symbols::SymbolOrdinal::new(0))
}

pub(in crate::compilation) fn imported_declaration_template_at(
    context: &CompilationBindingContext<'_>,
    address: ImportedSemanticAddress,
    kind: bray_bound_tree::CheckedTemplateKind,
    ordinal: bray_symbols::SymbolOrdinal,
) -> BindingQueryResult<DiagnosticResult<Option<bray_package_interface::ImportedDeclarationTemplate>>> {
    let result = imported_records(context, address, InterfaceSemanticRecordKind::DeclarationTemplate)?;

    let templates = result
        .value()
        .iter()
        .filter_map(|record| match record {
            ImportedSemanticRecord::DeclarationTemplate(template)
                if template.kind() == kind && template.ordinal() == ordinal =>
            {
                Some(template)
            }
            _ => None,
        })
        .collect::<Vec<_>>();

    if templates.len() > 1 {
        return Err(imported_record_count_mismatch(
            address,
            InterfaceSemanticRecordKind::DeclarationTemplate,
            1,
            templates.len(),
        ));
    }

    let template = templates.first().copied();

    // The imported result and this typed view share the same immutable template graph.
    Ok(DiagnosticResult::new(template.cloned(), result.diagnostics().clone()))
}

pub(in crate::compilation) fn imported_implementation(
    context: &CompilationBindingContext<'_>,
    address: ImportedSemanticAddress,
) -> BindingQueryResult<DiagnosticResult<ImportedImplementation>> {
    let result = imported_records(context, address, InterfaceSemanticRecordKind::Implementation)?;

    let [ImportedSemanticRecord::Implementation(implementation)] = result.value().as_ref() else {
        return Err(invalid_imported_record_set(
            address,
            InterfaceSemanticRecordKind::Implementation,
            result.value(),
        ));
    };

    // The adapter owns an Arc-backed header independently of the exact query result.
    Ok(DiagnosticResult::new(implementation.clone(), result.diagnostics().clone()))
}

/// Returns the application that an imported trait refines, or nothing for an ordinary trait.
pub(super) fn imported_refined_trait_application(
    context: &CompilationBindingContext<'_>,
    address: ImportedSemanticAddress,
) -> BindingQueryResult<DiagnosticResult<Option<TraitApplicationTemplate>>> {
    let result = imported_records(context, address, InterfaceSemanticRecordKind::TraitRefinement)?;

    let application = match result.value().as_ref() {
        [] => None,
        [ImportedSemanticRecord::TraitRefinement(record)] => Some(application_template(context, *record.application())),
        records => {
            return Err(invalid_imported_record_set(
                address,
                InterfaceSemanticRecordKind::TraitRefinement,
                records,
            ));
        }
    };

    Ok(DiagnosticResult::new(application, result.diagnostics().clone()))
}

pub(super) fn imported_implemented_trait_application(
    context: &CompilationBindingContext<'_>,
    address: ImportedSemanticAddress,
) -> BindingQueryResult<DiagnosticResult<Option<TraitApplicationTemplate>>> {
    let result = imported_records(context, address, InterfaceSemanticRecordKind::Implementation)?;

    let [ImportedSemanticRecord::Implementation(implementation)] = result.value().as_ref() else {
        return Err(invalid_imported_record_set(
            address,
            InterfaceSemanticRecordKind::Implementation,
            result.value(),
        ));
    };

    let Some(application) = implementation.trait_application() else {
        return Ok(DiagnosticResult::new(None, result.diagnostics().clone()));
    };

    let template = application_template(context, application);

    // The reconstructed result owns imported diagnostics beyond the shared interface query.
    Ok(DiagnosticResult::new(Some(template), result.diagnostics().clone()))
}

/// Returns the template of an application whose arguments are resolved.
fn application_template(
    context: &CompilationBindingContext<'_>,
    application: TraitApplicationId,
) -> TraitApplicationTemplate {
    let application = context.semantic_values.trait_application_data(application);
    let substitution = context.semantic_values.generic_substitution_data(application.substitution());

    TraitApplicationTemplate::new(
        application.definition(),
        substitution.bindings().iter().map(|binding| binding.parameter()),
        substitution
            .bindings()
            .iter()
            .map(|binding| GenericArgumentTemplate::Resolved(binding.argument())),
    )
}

/// Returns the target properties and layouts that an imported record depends on.
pub(in crate::compilation) fn imported_target_dependencies(
    context: &CompilationBindingContext<'_>,
    address: ImportedSemanticAddress,
) -> BindingQueryResult<Vec<bray_symbols::TargetDependency>> {
    let result = imported_records(context, address, InterfaceSemanticRecordKind::TargetProperty)?;

    Ok(result
        .value()
        .iter()
        .map(|record| match record {
            ImportedSemanticRecord::TargetProperty(dependency) => *dependency,
            _ => panic!("target property records hold only target dependencies: {record:?}"),
        })
        .collect())
}

/// Returns which target properties and layouts an imported record depends on.
pub(in crate::compilation) fn imported_target_inputs(
    context: &CompilationBindingContext<'_>,
    address: ImportedSemanticAddress,
) -> BindingQueryResult<bray_symbols::TargetInputs> {
    let recorded = imported_target_dependencies(context, address)?;

    Ok(bray_symbols::TargetInputs::new(
        recorded.iter().map(bray_symbols::TargetDependency::input),
    ))
}

/// Rejects an imported declaration whose results, contract or condition read target facts that differ here.
pub(in crate::compilation) fn target_mismatch(
    context: &CompilationBindingContext<'_>,
    owner: AnySymbolId,
    address: ImportedSemanticAddress,
) -> BindingQueryResult<DiagnosticBag> {
    let dependencies = imported_target_dependencies(context, address)?;

    context
        .compilation
        .target_mismatch_diagnostics(owner, &dependencies)
        .map_err(super::binding::binder_error)
}

fn imported_records(
    context: &CompilationBindingContext<'_>,
    address: ImportedSemanticAddress,
    kind: InterfaceSemanticRecordKind,
) -> BindingQueryResult<std::sync::Arc<DiagnosticResult<std::sync::Arc<[ImportedSemanticRecord]>>>> {
    context
        .compilation
        .imported_semantics_with_cancellation(
            ImportedSemanticRecordKey::new(address.interface(), address.symbol(), kind),
            context.cancellation,
        )
        .map_err(super::binding::binder_error)
}

fn invalid_imported_record_set(
    address: ImportedSemanticAddress,
    kind: InterfaceSemanticRecordKind,
    records: &[ImportedSemanticRecord],
) -> BindingQueryError<crate::fact::FactQueryError> {
    if records.len() != 1 {
        return imported_record_count_mismatch(address, kind, 1, records.len());
    }

    imported_record_contract(
        address,
        kind,
        SemanticQueryViolation::ImportedRecordKindMismatch { expected: kind, actual: records[0].kind() },
    )
}

fn imported_record_count_mismatch(
    address: ImportedSemanticAddress,
    kind: InterfaceSemanticRecordKind,
    expected: usize,
    actual: usize,
) -> BindingQueryError<crate::fact::FactQueryError> {
    imported_record_contract(
        address,
        kind,
        SemanticQueryViolation::CountMismatch {
            data: SemanticDataKind::DeclarationRecord,
            expected,
            actual,
        },
    )
}

pub(in crate::compilation) fn missing_imported_template(
    address: ImportedSemanticAddress,
    kind: InterfaceSemanticRecordKind,
) -> BindingQueryError<crate::fact::FactQueryError> {
    imported_record_contract(
        address,
        kind,
        SemanticQueryViolation::Missing(SemanticDataKind::ImportedTemplate),
    )
}

fn imported_record_contract(
    address: ImportedSemanticAddress,
    kind: InterfaceSemanticRecordKind,
    violation: SemanticQueryViolation,
) -> BindingQueryError<crate::fact::FactQueryError> {
    let key = ImportedSemanticRecordKey::new(address.interface(), address.symbol(), kind);

    crate::compilation::binder::semantic_contract_binding_error(
        SemanticQueryContext::Fact(CompilationFactKey::ImportedSemanticRecord(key)),
        violation,
    )
}

#[cfg(test)]
mod tests {
    use bray_package_interface::{InterfaceSemanticRecordKind, test_support::encoded_semantic_test_interface};

    use super::{invalid_imported_record_set, missing_imported_template};
    use crate::compilation::binder::binding_query_error;

    use crate::fact::ImportedSemanticRecordKey;
    use crate::test_support::{compilation_with_dependencies, encoded_semantic_dependency};

    #[test]
    fn imported_record_failures_retain_exact_artifact_address_and_kinds() {
        let fixture = encoded_semantic_test_interface();

        let compilation = compilation_with_dependencies("module app;", [encoded_semantic_dependency(&fixture)]);

        let skeleton = compilation
            .imported_symbol_skeleton_result()
            .unwrap_or_else(|error| panic!("imported skeleton must load: {error:?}"));

        let skeleton = skeleton
            .value()
            .as_deref()
            .unwrap_or_else(|| panic!("valid dependency must publish its symbol skeleton"));

        let function = skeleton
            .functions()
            .iter()
            .find(|function| {
                function
                    .imported_semantic_key()
                    .is_some_and(|key| key.symbol() == fixture.template_owner)
            })
            .unwrap_or_else(|| panic!("fixture function must be imported"));

        let address = skeleton
            .imported_semantic_address(function.id().into())
            .unwrap_or_else(|| panic!("imported function must retain its semantic address"));

        let kind = InterfaceSemanticRecordKind::CallableSignature;

        let panic = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            binding_query_error(invalid_imported_record_set(address, kind, &[]))
        }))
        .expect_err("compiler invariant must panic");

        let message = bray_testing::panic_payload_text(panic.as_ref());

        assert!(message.contains("CountMismatch"));
        assert!(message.contains("expected: 1"));
        assert!(message.contains("actual: 0"));

        let panic = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            binding_query_error(missing_imported_template(
                address,
                InterfaceSemanticRecordKind::DeclarationTemplate,
            ))
        }))
        .expect_err("compiler invariant must panic");

        let message = bray_testing::panic_payload_text(panic.as_ref());

        assert!(message.contains("ImportedTemplate"));

        let records = compilation
            .imported_semantics(ImportedSemanticRecordKey::new(address.interface(), address.symbol(), kind))
            .expect("fixture `imported_semantics` call must succeed");

        let panic = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            binding_query_error(invalid_imported_record_set(
                address,
                InterfaceSemanticRecordKind::GenericDeclaration,
                records.value(),
            ))
        }))
        .expect_err("compiler invariant must panic");

        let message = bray_testing::panic_payload_text(panic.as_ref());

        assert!(message.contains("ImportedRecordKindMismatch"));
        assert!(message.contains("CallableSignature"));
        assert!(message.contains("GenericDeclaration"));
    }
}
