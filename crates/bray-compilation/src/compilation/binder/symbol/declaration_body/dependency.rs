use crate::compilation::binder::BindingQueryResult;
use bray_binder::{BindingQueryContext, SymbolQueryProvider};
use bray_symbols::{
    DeclarationDirectivesQuery, DependencyContractTemplateId, DependencyRequirement, DependencyRequirementKind,
    DependencySubject, DependencySubjectRoot, DirectiveKind, StaticInstanceTemplateQuery, StaticStorageDuration,
    StaticSymbolId, SymbolQueryRequest,
};

use crate::compilation::binder::CompilationBindingContext;

pub(in crate::compilation) fn extend_dependency_contract_with_statics(
    context: &CompilationBindingContext<'_>,
    contract: DependencyContractTemplateId,
    dependencies: &[StaticSymbolId],
) -> BindingQueryResult<DependencyContractTemplateId> {
    if dependencies.is_empty() {
        return Ok(contract);
    }

    let template = context.semantic_values().dependency_contract_template_data(contract);

    let mut requirements = template.requirements().to_vec();

    for dependency in dependencies {
        requirements.push(DependencyRequirement::direct(
            DependencySubject::root(static_dependency_root(context, *dependency)?),
            DependencyRequirementKind::StorageAlive,
        ));
    }

    Ok(context
        .semantic_values()
        .intern_dependency_contract_template(template.with_requirements(requirements))
        .unwrap_or_else(|error| {
            panic!("extend_dependency_contract_with_statics must satisfy its checked construction contract: {error:?}")
        }))
}

pub(in crate::compilation) fn static_dependency_root(
    context: &CompilationBindingContext<'_>,
    id: bray_symbols::StaticSymbolId,
) -> BindingQueryResult<DependencySubjectRoot> {
    if context.imported_semantic_address(id.into())?.is_some() {
        let template = context.resolve_symbol_query(SymbolQueryRequest::<StaticInstanceTemplateQuery>::new(id))?;

        return Ok(match template.value().duration() {
            StaticStorageDuration::Product => DependencySubjectRoot::ProductStatic(id),
            StaticStorageDuration::ExactThread => DependencySubjectRoot::ExactThreadStatic(id),
        });
    }

    let directives = context.resolve_symbol_query(SymbolQueryRequest::<DeclarationDirectivesQuery>::new(id.into()))?;

    Ok(
        if directives
            .value()
            .directives()
            .iter()
            .any(|directive| directive.kind() == DirectiveKind::ThreadLocal)
        {
            DependencySubjectRoot::ExactThreadStatic(id)
        } else {
            DependencySubjectRoot::ProductStatic(id)
        },
    )
}
