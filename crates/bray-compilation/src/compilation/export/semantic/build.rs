use std::collections::{BTreeMap, BTreeSet};

use bray_binder::SymbolQueryProvider;
use bray_package_interface::{
    InterfaceConstantCallableBody, InterfaceConstantCode, InterfaceExecutableTemplate, InterfaceNativeBoundary,
    InterfaceSemantics, InterfaceSourceProvenance, InterfaceSymbolReference, PackageInterfaceSurface,
    commit_interface_semantic_fragments,
};
use bray_symbols::{
    AnySymbolId, CallableConstness, CallableDefinitionId, CallableSignatureQuery, ExternalSymbolKey,
    SymbolQueryRequest, diagnostic_external_symbol_identity,
};

use super::super::PackageInterfaceExportError;
use crate::compilation::Compilation;
use crate::fact::{BatchCompletionError, BatchWork, FactQueryError};

use super::context::SemanticExporter;
use super::defaults::target_dependencies;
use super::executable::{executable_templates, prepare_executable_outputs};
use super::fragment::SemanticFragment;
use super::implementation::implementation_semantics;

type ExportedSemantics = (
    InterfaceSemantics,
    Vec<InterfaceConstantCallableBody>,
    Vec<InterfaceExecutableTemplate>,
    Vec<InterfaceNativeBoundary>,
);

pub(in crate::compilation::export) fn build_semantics(
    compilation: &Compilation,
    graph: &bray_symbols::SymbolGraph,
    surface: &PackageInterfaceSurface,
    selected: &BTreeSet<AnySymbolId>,
    keys: &BTreeMap<AnySymbolId, ExternalSymbolKey>,
) -> Result<ExportedSemantics, PackageInterfaceExportError> {
    let values = compilation
        .semantic_value_store()
        .map_err(super::super::fact_query_export_error)?;

    let binder = compilation
        .binding_context(&compilation.state.cancellation)
        .map_err(super::super::fact_query_export_error)?;

    let mut export = SemanticExporter::new(compilation, graph, surface, keys, values);

    prepare_executable_outputs(compilation, graph, selected, &export)?;

    let mut fragments = resolve_fragments(compilation, graph, &binder, surface, selected, keys, values)?;

    let resolved_contracts = fragments
        .iter_mut()
        .filter_map(SemanticFragment::take_callable_contract)
        .collect::<BTreeMap<_, _>>();

    let committed_fragments = crate::profile::profile_operation(
        compilation.state.fact_runtime.profile(),
        bray_profile::ProfileOperation::InterfaceCommit,
        || {
            fragments
                .into_iter()
                .map(|fragment| fragment.commit(&mut export))
                .collect::<Result<Vec<_>, _>>()
        },
        crate::profile::result_outcome,
    )?;

    let (implementations, coherence) = implementation_semantics(&mut export, &binder, selected)?;

    let target_dependencies = target_dependencies(compilation, graph, selected, &mut export)?;

    let execution = compilation
        .export_execution_contracts(selected, &compilation.state.cancellation)
        .map_err(super::super::fact_query_export_error)?;

    if let Some(error) = super::super::error::source_diagnostic_export_error(execution.diagnostics()) {
        return Err(error);
    }

    let mut constant_callable_bodies = constant_callable_bodies(compilation, &binder, selected, &mut export)?;

    constant_callable_bodies.extend(super::code::lambda_bodies(compilation, graph, selected, &mut export)?);

    let (executable_templates, runtime_requirements) = executable_templates(compilation, graph, selected, &mut export)?;

    let native_boundaries = native_boundaries(compilation, selected, &export)?;

    let callable_contracts = super::execution::callable_contracts(
        compilation,
        &resolved_contracts,
        selected,
        execution.value(),
        &mut export,
    )?;

    constant_callable_bodies.extend(super::code::waiting_code_bodies(compilation, &mut export)?);

    let provenance = cleanup_provenance(compilation, selected, &export)?;

    let semantics = InterfaceSemantics::new()
        .with_contracts([], callable_contracts)
        .with_applications(
            export.substitutions,
            export.trait_applications,
            export.callable_instances,
            export.implementation_instances,
        )
        .with_values(export.types, export.constant_values, export.constant_terms)
        .with_implementations(implementations, coherence)
        .with_target_dependencies(target_dependencies, [])
        .with_runtime_requirements(runtime_requirements)
        .with_provenance(provenance);

    let semantics = crate::profile::profile_operation(
        compilation.state.fact_runtime.profile(),
        bray_profile::ProfileOperation::InterfaceCommit,
        || commit_interface_semantic_fragments(semantics, committed_fragments),
        crate::profile::result_outcome,
    )
    .map_err(super::super::error::commit_error)?;

    Ok((semantics, constant_callable_bodies, executable_templates, native_boundaries))
}

/// Returns where the package declares the bodies whose errors a cleanup report can show.
fn cleanup_provenance(
    compilation: &Compilation,
    selected: &BTreeSet<AnySymbolId>,
    export: &SemanticExporter<'_>,
) -> Result<Vec<InterfaceSourceProvenance>, PackageInterfaceExportError> {
    let mut provenance = Vec::new();

    for symbol in selected.iter().copied() {
        if !matches!(
            symbol,
            AnySymbolId::Finalizer(_) | AnySymbolId::ScopeExit(_) | AnySymbolId::TraitScopeExitFulfillment(_)
        ) {
            continue;
        }

        let location = compilation
            .source_declaration_location(symbol)
            .map_err(super::super::fact_query_export_error)?;

        if let Some((document, line)) = location {
            provenance.push(
                InterfaceSourceProvenance::try_new(export.symbol_reference(symbol)?, document, line)
                    .unwrap_or_else(|rule| panic!("a declaration has a source location: {rule:?}")),
            );
        }
    }

    provenance.sort();

    Ok(provenance)
}

fn constant_callable_bodies(
    compilation: &Compilation,
    binder: &crate::compilation::binder::CompilationBindingContext<'_>,
    selected: &BTreeSet<AnySymbolId>,
    export: &mut SemanticExporter<'_>,
) -> Result<Vec<InterfaceConstantCallableBody>, PackageInterfaceExportError> {
    let values = export.values;
    let mut bodies = Vec::new();

    for symbol in selected.iter().copied() {
        let Some(definition) = CallableDefinitionId::try_new(symbol) else {
            continue;
        };

        let Some(body) = compilation
            .callable_body_key(definition)
            .map_err(super::super::fact_query_export_error)?
        else {
            continue;
        };

        let signature = binder
            .resolve_symbol_query(SymbolQueryRequest::<CallableSignatureQuery>::new(definition.callable_symbol()))
            .map_err(super::super::binding_query_export_error)?;

        if signature.diagnostics().has_errors() {
            continue;
        }

        let constant = signature
            .value()
            .constness(values)
            .map_err(super::super::callable_signature_export_error)?
            == CallableConstness::Constant;

        if !constant {
            continue;
        }

        let checked = match compilation.constant_body_template(body, &compilation.state.cancellation) {
            Ok(checked) => checked,
            Err(cause) => {
                return Err(super::super::constant_callable_evaluation_export_error(
                    exported_declaration_identity(export, symbol)?,
                    cause,
                ));
            }
        };

        let Some(template) = checked.result().value() else {
            return Err(
                super::super::error::source_diagnostic_export_error(checked.result().diagnostics())
                    .expect("missing checked constant body retains its source diagnostics"),
            );
        };

        bodies.push(exported_code(export, symbol, InterfaceConstantCode::Body, &template.template)?);
    }

    Ok(bodies)
}

pub(super) fn exported_code(
    export: &mut SemanticExporter<'_>,
    symbol: AnySymbolId,
    code: InterfaceConstantCode,
    template: &bray_bound_tree::CheckedTemplate,
) -> Result<InterfaceConstantCallableBody, PackageInterfaceExportError> {
    let template = export.value(template)?;

    let InterfaceSymbolReference::Local(owner) = export.symbol_reference(symbol)? else {
        return Err(super::super::export_contract_error(
            super::super::PackageInterfaceExportContract::NonLocalConstantCallable,
        ));
    };

    Ok(InterfaceConstantCallableBody::new(owner, code, template))
}

pub(super) fn exported_declaration_identity(
    export: &SemanticExporter<'_>,
    symbol: AnySymbolId,
) -> Result<bray_diagnostics::DiagnosticInterfaceSymbolIdentity, PackageInterfaceExportError> {
    export
        .keys
        .get(&symbol)
        .map(diagnostic_external_symbol_identity)
        .ok_or_else(|| {
            super::super::export_contract_error(
                super::super::PackageInterfaceExportContract::MissingExportedDeclaration,
            )
        })
}

fn resolve_fragments(
    compilation: &Compilation,
    graph: &bray_symbols::SymbolGraph,
    binder: &crate::compilation::binder::CompilationBindingContext<'_>,
    surface: &PackageInterfaceSurface,
    selected: &BTreeSet<AnySymbolId>,
    keys: &BTreeMap<AnySymbolId, ExternalSymbolKey>,
    values: &bray_symbols::SemanticValueStore,
) -> Result<Vec<SemanticFragment>, PackageInterfaceExportError> {
    let fragments = compilation
        .state
        .fact_runtime
        .complete_batch(selected.iter().copied(), &compilation.state.cancellation, |symbol| {
            crate::profile::profile_operation(
                compilation.state.fact_runtime.profile(),
                bray_profile::ProfileOperation::InterfaceFragmentDiscovery,
                || {
                    SemanticFragment::build(compilation, graph, binder, surface, keys, values, *symbol)
                        .map(BatchWork::leaf)
                },
                crate::profile::result_outcome,
            )
        })
        .map_err(semantic_batch_error)?;

    let mut fragments = fragments.into_iter().map(|(_, fragment)| fragment).collect::<Vec<_>>();

    fragments.sort_unstable_by(|left, right| left.identity().cmp(right.identity()));

    if let Some(pair) = fragments.windows(2).find(|pair| pair[0].identity() == pair[1].identity()) {
        let first = pair[0].exact_diagnostic_identity(graph)?;
        let second = pair[1].exact_diagnostic_identity(graph)?;
        let first_span = pair[0].diagnostic_span(graph);
        let second_span = pair[1].diagnostic_span(graph);

        // The error owns the stable identity after the temporary fragment batch is released.
        panic!(
            "export ConflictingSemanticFragment contract failed: first={:?}, second={:?}, first_span={:?}, second_span={:?}, identity={:?}",
            first,
            second,
            first_span,
            second_span,
            pair[0].identity()
        );
    }

    Ok(fragments)
}

pub(super) fn semantic_batch_error<K>(
    error: BatchCompletionError<K, PackageInterfaceExportError>,
) -> PackageInterfaceExportError {
    match error {
        BatchCompletionError::Cancelled => PackageInterfaceExportError::Cancelled,
        BatchCompletionError::Evaluation { error, .. } => error,
        BatchCompletionError::Scheduler(FactQueryError::Cancelled) => PackageInterfaceExportError::Cancelled,
        BatchCompletionError::Scheduler(error) => super::super::fragment_coordination_export_error(error),
    }
}

fn native_boundaries(
    compilation: &Compilation,
    selected: &BTreeSet<AnySymbolId>,
    export: &SemanticExporter<'_>,
) -> Result<Vec<InterfaceNativeBoundary>, PackageInterfaceExportError> {
    let mut boundaries = Vec::new();

    for symbol in selected.iter().copied() {
        let (direction, kind, native_symbol, links) = match symbol {
            AnySymbolId::Function(function) => {
                let contract = compilation
                    .foreign_callable_contract(function)
                    .map_err(super::super::fact_query_export_error)?;

                if let Some(error) = super::super::error::source_diagnostic_export_error(contract.diagnostics()) {
                    return Err(error);
                }

                let Some(contract) = contract.value() else {
                    continue;
                };

                (
                    contract.direction(),
                    bray_package_interface::InterfaceNativeBoundaryKind::Callable,
                    contract.symbol().clone(),
                    contract.links().to_vec(),
                )
            }
            AnySymbolId::Static(declaration) => {
                let contract = compilation
                    .foreign_static_contract(declaration)
                    .map_err(super::super::fact_query_export_error)?;

                if let Some(error) = super::super::error::source_diagnostic_export_error(contract.diagnostics()) {
                    return Err(error);
                }

                let Some(contract) = contract.value() else {
                    continue;
                };

                let template = compilation
                    .static_instance_template(declaration)
                    .map_err(super::super::fact_query_export_error)?;

                (
                    contract.direction(),
                    bray_package_interface::InterfaceNativeBoundaryKind::Static {
                        duration: template.value().duration(),
                        mutable: contract.is_mutable(),
                    },
                    contract.symbol().clone(),
                    contract.links().to_vec(),
                )
            }
            _ => continue,
        };

        let InterfaceSymbolReference::Local(owner) = export.symbol_reference(symbol)? else {
            return Err(super::super::export_contract_error(
                super::super::PackageInterfaceExportContract::NonLocalNativeBoundary,
            ));
        };

        boundaries.push(InterfaceNativeBoundary::new(owner, direction, kind, native_symbol).with_links(links));
    }

    Ok(boundaries)
}

#[cfg(test)]
mod tests {
    use bray_symbols::AnySymbolId;

    use super::semantic_batch_error;
    use crate::compilation::PackageInterfaceExportError;
    use crate::fact::{BatchCompletionError, CompilationFactKey, FactCycle, FactQueryError};

    #[test]
    fn scheduler_failures_retain_their_cause() {
        let cycle = FactCycle::new([
            CompilationFactKey::SyntaxTree,
            CompilationFactKey::DeclarationTable,
            CompilationFactKey::SyntaxTree,
        ]);

        let error = semantic_batch_error(BatchCompletionError::<AnySymbolId, PackageInterfaceExportError>::Scheduler(
            FactQueryError::Cycle(cycle.clone()),
        ));

        assert_eq!(
            error,
            PackageInterfaceExportError::FragmentCoordination(FactQueryError::Cycle(cycle))
        );
    }
}
