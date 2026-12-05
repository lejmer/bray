use std::collections::BTreeSet;

use bray_binder::SymbolQueryProvider;
use bray_package_interface::{
    InterfaceCheckedTemplate, InterfaceDeclarationTemplate, InterfaceTargetPropertyDependency,
};
use bray_symbols::{
    AnySymbolId, GenericDeclarationTemplateQuery, GenericOwnerId, GenericParameterSymbolId,
    StaticStorageDuration, SymbolQueryRequest, TargetDependency, TargetPropertyDependency,
};
use bray_target::TargetPropertyKind;

use super::super::PackageInterfaceExportError;
use crate::compilation::Compilation;
use crate::compilation::binder::CompilationBindingContext;
use crate::compilation::source_graph::{
    source_declaration_module_parts, source_symbol_contribution_gate,
};

use super::context::SemanticExporter;
use super::declarations::ExportedDeclarations;
use super::templates::{incomplete};

/// Returns the target facts a callable's source output retained, when it was published.
fn published_result_targets(
    compilation: &Compilation,
    owner: AnySymbolId,
) -> Result<Option<bray_symbols::TargetInputs>, PackageInterfaceExportError> {
    let Some(key) = compilation
        .declared_unit_key(owner, bray_bound_tree::BoundUnitKind::CallableBody)
        .map_err(super::super::fact_query_export_error)?
    else {
        return Ok(None);
    };

    let output = compilation
        .published_source_output(&key, &compilation.state.cancellation)
        .map_err(super::super::fact_query_export_error)?;

    // Target inputs are Arc-backed, so the export shares the retained set.
    Ok(output.and_then(|output| output.result_targets.clone()))
}

pub(super) fn target_dependencies(
    compilation: &Compilation,
    graph: &bray_symbols::SymbolGraph,
    selected: &BTreeSet<AnySymbolId>,
    export: &mut SemanticExporter<'_>,
) -> Result<Vec<InterfaceTargetPropertyDependency>, PackageInterfaceExportError> {
    let source_graph = compilation
        .product_source_graph()
        .map_err(super::super::fact_query_export_error)?;

    let module_parts = source_declaration_module_parts(source_graph.declarations());
    let mut dependencies = Vec::new();

    for owner in selected.iter().copied() {
        if let Some(gate) =
            source_symbol_contribution_gate(source_graph, graph, &module_parts, owner)
        {
            for dependency in gate.dependencies() {
                dependencies.push(InterfaceTargetPropertyDependency::new(
                    export.symbol_reference(owner)?,
                    export.value(&TargetDependency::Property(*dependency))?,
                ));
            }
        }

        let targets = published_result_targets(compilation, owner)?
            .map_or_else(|| compilation.result_target_inputs(owner), Ok)
            .map_err(super::super::fact_query_export_error)?;

        for input in targets.as_slice() {
            dependencies.push(InterfaceTargetPropertyDependency::new(
                export.symbol_reference(owner)?,
                export.value(
                    &compilation
                        .target_dependency(*input)
                        .map_err(super::super::fact_query_export_error)?
                        .expect("the checking target answers the facts its results read"),
                )?,
            ));
        }

        let AnySymbolId::Static(declaration) = owner else {
            continue;
        };

        let template = compilation
            .static_instance_template(declaration)
            .map_err(super::super::fact_query_export_error)?;

        if template.diagnostics().has_errors()
            || template.value().duration() != StaticStorageDuration::ExactThread
        {
            continue;
        }

        let property = TargetPropertyKind::PlatformNativeThreads;

        let property_symbol = compilation
            .available_compiler_known_symbols()
            .provider()
            .target_property_symbol(property)
            .ok_or_else(|| {
                super::super::export_contract_error(
                    super::super::PackageInterfaceExportContract::MissingCompilerKnownTargetProperty,
                )
            })?;

        let value = compilation
            .target_property_value(property)
            .map_err(super::super::fact_query_export_error)?;

        dependencies.push(InterfaceTargetPropertyDependency::new(
            export.symbol_reference(owner)?,
            export.value(&TargetDependency::Property(TargetPropertyDependency::new(
                property_symbol,
                value,
            )))?,
        ));
    }

    dependencies.sort_unstable();
    dependencies.dedup();

    Ok(dependencies)
}

pub(super) fn generic_parameters(
    binder: &CompilationBindingContext<'_>,
    symbol: AnySymbolId,
) -> Result<Vec<GenericParameterSymbolId>, PackageInterfaceExportError> {
    let Some(owner) = GenericOwnerId::try_new(symbol) else {
        return Ok(Vec::new());
    };

    let generic = binder
        .resolve_symbol_query(SymbolQueryRequest::<GenericDeclarationTemplateQuery>::new(
            owner,
        ))
        .map_err(super::super::binding_query_export_error)?;

    if generic.diagnostics().has_errors() {
        return Err(incomplete(symbol));
    }

    Ok(generic.value().parameters().to_vec())
}

pub(super) fn push_declaration_template(
    export: &mut SemanticExporter<'_>,
    owner: AnySymbolId,
    ordinal: bray_symbols::SymbolOrdinal,
    template: InterfaceCheckedTemplate,
    semantics: &mut ExportedDeclarations,
) -> Result<(), PackageInterfaceExportError> {
    semantics.declaration_templates.push(InterfaceDeclarationTemplate::new(
        export.symbol_reference(owner)?,
        ordinal,
        template,
    ));

    Ok(())
}
