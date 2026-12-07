use bray_ir::{MirHelperReference, MirSourceAnchor, MirSourceOrigin, MirUnitKey};
use bray_symbols::SymbolGraph;

use super::data::{InspectionMirSource, InspectionMirSynthesis, InspectionMirUnitKey, InspectionPredicateReference};
use super::text::{digest_text, generated_lifecycle_role};
use crate::inspection::{InspectionSources, InspectionSymbolIdentity, InspectionSyntaxAnchor};

pub(super) fn inspection_unit_key(
    key: &MirUnitKey,
    symbols: &SymbolGraph,
    sources: &InspectionSources<'_>,
) -> InspectionMirUnitKey {
    match key {
        MirUnitKey::CompilerProvidedCallable(definition) => InspectionMirUnitKey::CompilerProvidedCallable {
            callable: InspectionSymbolIdentity::from_symbol(symbols, definition.symbol()),
        },
        MirUnitKey::Bound(key) => {
            let owner = symbols
                .symbol_for_key(key.declared_owner())
                .expect("retained lowered/model/source.rs relationships must provide MissingSymbol");

            InspectionMirUnitKey::Bound {
                unit_kind: key.kind().as_str(),
                owner: InspectionSymbolIdentity::from_symbol(symbols, owner),
                source: InspectionSyntaxAnchor::from_anchor(sources, key.source().syntax()),
            }
        }
        MirUnitKey::ExecutableHost(product) => InspectionMirUnitKey::ExecutableHost {
            package: product.package().as_str().to_owned(),
            product: product.name().to_owned(),
        },
        MirUnitKey::Predicate(reference) => InspectionMirUnitKey::Predicate {
            reference: InspectionPredicateReference::from_reference(reference.reference(), symbols),
        },
        MirUnitKey::GeneratedLifecycle(key) => InspectionMirUnitKey::GeneratedLifecycle {
            role: generated_lifecycle_role(key.role()),
            type_identity: digest_text(key.type_identity()),
            execution: match key.execution() {
                bray_symbols::CallableExecution::Synchronous => "synchronous",
                bray_symbols::CallableExecution::Asynchronous => "asynchronous",
            },
        },
        MirUnitKey::ImportedExecutable(key) => InspectionMirUnitKey::ImportedExecutable {
            owner: InspectionSymbolIdentity::from_symbol(symbols, key.owner()),
            template: key.template().raw(),
        },
        MirUnitKey::ExternalCallable(definition) => InspectionMirUnitKey::ExternalCallable {
            callable: InspectionSymbolIdentity::from_symbol(symbols, definition.symbol()),
        },
        MirUnitKey::ExternalRuntimeDefault(provider) => InspectionMirUnitKey::ExternalRuntimeDefault {
            provider: InspectionSymbolIdentity::from_symbol(symbols, *provider),
        },
    }
}

pub(super) fn inspection_source_origin(
    source: &MirSourceOrigin,
    symbols: &SymbolGraph,
    sources: &InspectionSources<'_>,
) -> InspectionMirSource {
    match source {
        MirSourceOrigin::CompilerProvidedCallable(definition) => InspectionMirSource::CompilerProvidedCallable {
            callable: InspectionSymbolIdentity::from_symbol(symbols, definition.symbol()),
        },
        MirSourceOrigin::Source(source) => InspectionMirSource::Source {
            syntax: InspectionSyntaxAnchor::from_anchor(sources, source.syntax()),
            synthesis: None,
        },
        MirSourceOrigin::ExecutableHost(product) => InspectionMirSource::ExecutableHost {
            package: product.package().as_str().to_owned(),
            product: product.name().to_owned(),
        },
        MirSourceOrigin::GeneratedHelper(reference) => {
            InspectionMirSource::GeneratedLifecycle { role: lifecycle_helper_role(reference) }
        }
        MirSourceOrigin::ImportedExecutable(key) => InspectionMirSource::ImportedExecutable {
            owner: InspectionSymbolIdentity::from_symbol(symbols, key.owner()),
            template: key.template().raw(),
        },
    }
}

pub(super) fn inspection_source_anchor(
    source: &MirSourceAnchor,
    symbols: &SymbolGraph,
    sources: &InspectionSources<'_>,
) -> InspectionMirSource {
    match source {
        MirSourceAnchor::CompilerProvidedCallable(definition) => InspectionMirSource::CompilerProvidedCallable {
            callable: InspectionSymbolIdentity::from_symbol(symbols, definition.symbol()),
        },
        MirSourceAnchor::Source(origin) => InspectionMirSource::Source {
            syntax: InspectionSyntaxAnchor::from_anchor(sources, origin.source_anchor().syntax()),
            synthesis: origin.synthesized_origin().map(|synthesis| InspectionMirSynthesis {
                role: synthesis.role().as_str(),
                ordinal: synthesis.ordinal().raw(),
            }),
        },
        MirSourceAnchor::ExecutableHost(product) => InspectionMirSource::ExecutableHost {
            package: product.package().as_str().to_owned(),
            product: product.name().to_owned(),
        },
        MirSourceAnchor::GeneratedHelper(reference) => {
            InspectionMirSource::GeneratedLifecycle { role: lifecycle_helper_role(reference) }
        }
        MirSourceAnchor::ImportedExecutable(key) => InspectionMirSource::ImportedExecutable {
            owner: InspectionSymbolIdentity::from_symbol(symbols, key.owner()),
            template: key.template().raw(),
        },
        MirSourceAnchor::ImportedSource { owner, namespace, span, version } => InspectionMirSource::ImportedSource {
            owner: InspectionSymbolIdentity::from_symbol(symbols, owner.owner()),
            template: owner.template().raw(),
            namespace: *namespace,
            source: span.source_id().raw(),
            start: span.start().bytes(),
            end: span.end().bytes(),
            version: version.raw(),
        },
    }
}

fn lifecycle_helper_role(reference: &MirHelperReference) -> &'static str {
    if matches!(reference, MirHelperReference::Predicate(_)) {
        return "predicate";
    }

    let role = bray_ir::MirGeneratedLifecycleRole::from_reference(reference).unwrap_or_else(|| {
        panic!("generated helper source must identify a predicate or lifecycle helper: {reference:?}")
    });

    generated_lifecycle_role(role)
}
