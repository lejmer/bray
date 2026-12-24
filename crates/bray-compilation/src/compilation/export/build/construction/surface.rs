use std::collections::{BTreeMap, BTreeSet};

use bray_binder::{NameAccess, SymbolQueryProvider};
use bray_package_interface::{
    ExportLookupInput, ExportRelationshipInput, ExportSymbolInput, ExportSymbolReferenceInput, ExportedLookupKind,
    SymbolRelationshipKind,
};
use bray_symbols::{
    AnySymbolId, ExternalSymbolKey, MemberLookupResult, ModuleSurfaceQuery, ModuleSymbolId, SymbolKeyData, SymbolKind,
    SymbolOrdinal, SymbolOrigin, SymbolQueryRequest, SynthesizedSymbolKey, SynthesizedSymbolRole,
};
use bray_syntax::PathSyntax;

use super::super::super::PackageInterfaceExportError;
use crate::compilation::Compilation;
pub(in crate::compilation::export::build) struct ExportIdentitySurface {
    pub(in crate::compilation::export::build) symbols: Vec<ExportSymbolInput>,
    pub(in crate::compilation::export::build) relationships: Vec<ExportRelationshipInput>,
    pub(in crate::compilation::export::build) exports: Vec<ExportLookupInput>,
    pub(in crate::compilation::export::build) selected: BTreeSet<AnySymbolId>,
    pub(in crate::compilation::export::build) keys: BTreeMap<AnySymbolId, ExternalSymbolKey>,
}

pub(in crate::compilation) fn external_symbol_key(
    graph: &bray_symbols::SymbolGraph,
    package_identity: &bray_symbols::PackageIdentity,
    symbol: AnySymbolId,
) -> Result<ExternalSymbolKey, PackageInterfaceExportError> {
    let package = package_symbol(graph, package_identity)?;

    // External keys retain the Arc-backed package identity beyond this request.
    let mut keys = BTreeMap::from([(package, ExternalSymbolKey::package(package_identity.clone()))]);

    external_key(graph, symbol, &mut keys)
}

pub(in crate::compilation::export::build) fn build_identity_surface(
    compilation: &Compilation,
    graph: &bray_symbols::SymbolGraph,
    public_symbols: &[AnySymbolId],
    dependencies: &[bray_package_interface::InterfaceDependency],
) -> Result<ExportIdentitySurface, PackageInterfaceExportError> {
    // The exported surface retains the Arc-backed package identity independently.
    let package_key = ExternalSymbolKey::package(compilation.package_identity().clone());
    let package_symbol = package_symbol(graph, compilation.package_identity())?;
    let mut selected = BTreeSet::from_iter(public_symbols.iter().copied());

    selected.extend(
        graph
            .symbols()
            .filter(|symbol| graph.symbol_origin(*symbol) == Some(SymbolOrigin::Source)),
    );

    for symbol in public_symbols.iter().copied() {
        select_required_children(graph, symbol, &mut selected);
        select_owner_chain(graph, symbol, package_symbol, &mut selected)?;
    }

    selected.insert(package_symbol);

    for module in graph.modules().iter().filter(|module| module.origin() == SymbolOrigin::Source) {
        if module.is_recovered() {
            return Err(PackageInterfaceExportError::RecoveredPublicSymbol(SymbolKind::Module));
        }

        selected.insert(module.id().into());
    }

    loop {
        let previous_count = selected.len();

        for owner in selected.iter().copied().collect::<Vec<_>>() {
            select_required_children(graph, owner, &mut selected);
        }

        if selected.len() == previous_count {
            break;
        }
    }

    let mut keys = BTreeMap::new();

    keys.insert(package_symbol, package_key);

    for symbol in selected.iter().copied() {
        external_key(graph, symbol, &mut keys)?;
    }

    let symbols = selected
        .iter()
        .copied()
        .map(|symbol| export_symbol(graph, symbol, &keys))
        .collect::<Result<Vec<_>, _>>()?;

    let relationship_ordinals = exported_relationship_ordinals(graph, &selected);

    let mut relationships = selected
        .iter()
        .copied()
        .filter_map(|symbol| export_relationship(graph, symbol, &selected, &keys, &relationship_ordinals).transpose())
        .collect::<Result<Vec<_>, _>>()?;

    relationships.extend(source_overload_relationships(compilation, graph, &selected, &keys)?);

    let mut exports = direct_exports(graph, &selected, &keys)?;

    exports.extend(compilation.module_re_exports(&module_keys(graph, &keys)?, &keys, dependencies)?);

    Ok(ExportIdentitySurface { symbols, relationships, exports, selected, keys })
}

fn source_overload_relationships(
    compilation: &Compilation,
    graph: &bray_symbols::SymbolGraph,
    selected: &BTreeSet<AnySymbolId>,
    keys: &BTreeMap<AnySymbolId, ExternalSymbolKey>,
) -> Result<Vec<ExportRelationshipInput>, PackageInterfaceExportError> {
    let binding_context = compilation
        .binding_context(&compilation.state.cancellation)
        .map_err(super::super::super::fact_query_export_error)?;

    let overloads = graph
        .callable_overloads()
        .iter()
        .filter(|overload| overload.origin() == SymbolOrigin::Source)
        .map(|overload| (AnySymbolId::from(overload.id()), overload.arm_syntax()))
        .chain(
            graph
                .implementation_overloads()
                .iter()
                .filter(|overload| overload.origin() == SymbolOrigin::Source)
                .map(|overload| (AnySymbolId::from(overload.id()), overload.arm_syntax())),
        );

    let mut relationships = Vec::new();

    for (overload, arms) in overloads {
        if !selected.contains(&overload) {
            continue;
        }

        let owner = graph.containing_symbol(overload).unwrap_or_else(|| {
            panic!(
                "export IncompletePublicDeclarationSemantics contract failed: declaration={:?}",
                overload.kind()
            );
        });

        let owner_key = keys.get(&overload).cloned().unwrap_or_else(|| {
            panic!(
                "export IncompletePublicDeclarationSemantics contract failed: declaration={:?}",
                overload.kind()
            );
        });

        for (ordinal, anchor) in arms.iter().enumerate() {
            let path = anchor
                .find_descendant::<PathSyntax>(|anchor| compilation.syntax(anchor))
                .unwrap_or_else(|| {
                    let declaration = overload.kind();

                    panic!("exported overload arm must retain its path: kind={declaration:?}, ordinal={ordinal}");
                });

            let result = match owner {
                AnySymbolId::Module(module) => binding_context.bind_surface_path(module, &path, NameAccess::Local),
                owner => binding_context.bind_owner_surface_path(owner, &path, NameAccess::Local),
            }
            .map_err(super::super::super::binding_query_export_error)?;

            if let Some(error) = super::super::super::error::source_diagnostic_export_error(result.diagnostics()) {
                return Err(error);
            }

            let MemberLookupResult::Found(member) = result.value() else {
                return Err(super::super::super::export_contract_error(
                    super::super::super::PackageInterfaceExportContract::MissingOverloadArm,
                ));
            };

            if !selected.contains(member) {
                panic!(
                    "export IncompletePublicDeclarationSemantics contract failed: declaration={:?}",
                    member.kind(),
                );
            }

            let member_key = keys.get(member).cloned().unwrap_or_else(|| {
                panic!(
                    "export IncompletePublicDeclarationSemantics contract failed: declaration={:?}",
                    member.kind()
                );
            });

            let ordinal = u32::try_from(ordinal).map(SymbolOrdinal::new).map_err(|_| {
                PackageInterfaceExportError::InvalidCompilationCause(
                    super::super::super::PackageInterfaceInvalidCompilationCause::Capacity {
                        capacity: bray_diagnostics::DiagnosticInterfaceCapacity::OverloadArms,
                        actual: u128::try_from(ordinal).expect("symbol ordinals fit in u128"),
                    },
                )
            })?;

            // Each serialized overload-arm relationship owns its stable owner identity.
            relationships.push(ExportRelationshipInput::new(
                SymbolRelationshipKind::OverloadArm,
                owner_key.clone(),
                member_key,
                ordinal.raw(),
            ));
        }
    }

    Ok(relationships)
}

fn package_symbol(
    graph: &bray_symbols::SymbolGraph,
    package_identity: &bray_symbols::PackageIdentity,
) -> Result<AnySymbolId, PackageInterfaceExportError> {
    graph
        .packages()
        .iter()
        .find(|package| package.identity() == package_identity)
        .map(|package| AnySymbolId::from(package.id()))
        .ok_or_else(|| {
            super::super::super::export_contract_error(
                super::super::super::PackageInterfaceExportContract::MissingPackageSymbol,
            )
        })
}

fn select_required_children(
    graph: &bray_symbols::SymbolGraph,
    owner: AnySymbolId,
    selected: &mut BTreeSet<AnySymbolId>,
) {
    for child in graph.declaration_children(owner).iter().copied() {
        if matches!(
            child.kind(),
            SymbolKind::GenericTypeParameter
                | SymbolKind::GenericConstParameter
                | SymbolKind::ReceiverParameter
                | SymbolKind::CallableParameterDefaultProvider
                | SymbolKind::StructFieldDefaultProvider
                | SymbolKind::UnionPayloadDefaultProvider
        ) {
            selected.insert(child);
        }
    }

    selected.extend(
        graph
            .callable_parameter_default_providers()
            .iter()
            .filter(|provider| AnySymbolId::CallableParameter(provider.subject()) == owner)
            .map(|provider| AnySymbolId::CallableParameterDefaultProvider(provider.id())),
    );

    selected.extend(
        graph
            .struct_field_default_providers()
            .iter()
            .filter(|provider| AnySymbolId::StructField(provider.subject()) == owner)
            .map(|provider| AnySymbolId::StructFieldDefaultProvider(provider.id())),
    );

    selected.extend(
        graph
            .union_payload_default_providers()
            .iter()
            .filter(|provider| AnySymbolId::UnionPayloadField(provider.subject()) == owner)
            .map(|provider| AnySymbolId::UnionPayloadDefaultProvider(provider.id())),
    );
}

fn select_owner_chain(
    graph: &bray_symbols::SymbolGraph,
    mut symbol: AnySymbolId,
    package: AnySymbolId,
    selected: &mut BTreeSet<AnySymbolId>,
) -> Result<(), PackageInterfaceExportError> {
    while symbol != package {
        let owner = graph.containing_symbol(symbol).unwrap_or_else(|| {
            panic!(
                "export IncompletePublicDeclarationSemantics contract failed: declaration={:?}",
                symbol.kind()
            );
        });

        selected.insert(owner);
        symbol = owner;
    }

    Ok(())
}

fn external_key(
    graph: &bray_symbols::SymbolGraph,
    symbol: AnySymbolId,
    keys: &mut BTreeMap<AnySymbolId, ExternalSymbolKey>,
) -> Result<ExternalSymbolKey, PackageInterfaceExportError> {
    if let Some(key) = keys.get(&symbol) {
        return Ok(key.clone());
    }

    if graph.symbol_is_recovered(symbol) != Some(false) {
        return Err(PackageInterfaceExportError::RecoveredPublicSymbol(symbol.kind()));
    }

    let owner = graph
        .runtime_default_subject(symbol)
        .or_else(|| graph.containing_symbol(symbol))
        .unwrap_or_else(|| {
            panic!(
                "export IncompletePublicDeclarationSemantics contract failed: declaration={:?}",
                symbol.kind()
            );
        });

    let owner_key = external_key(graph, owner, keys)?;

    let key = match graph.symbol_key(symbol).map(|key| key.data()) {
        Some(SymbolKeyData::Module { path, .. }) => ExternalSymbolKey::module(owner_key.clone(), path.clone()),
        // An error about a use in another package names the parameter that the use leaves open.
        Some(SymbolKeyData::Synthesized(synthesized))
            if matches!(
                synthesized.role(),
                SynthesizedSymbolRole::InferredImplementationTypeParameter
                    | SynthesizedSymbolRole::InferredImplementationConstParameter
            ) =>
        {
            let name = graph
                .member_name(symbol)
                .expect("an inferred implementation parameter has a name");

            ExternalSymbolKey::named(owner_key, symbol.kind(), name.clone())
        }
        Some(SymbolKeyData::Synthesized(synthesized)) => Some(
            ExternalSymbolKey::synthesized(owner_key, synthesized.role(), external_synthesized_ordinal(synthesized))
                .unwrap_or_else(|error| {
                    panic!(
                        "export IncompletePublicDeclarationSemantics contract failed: declaration={:?}, cause={error:?}",
                        symbol.kind()
                    )
                }),
        ),
        Some(SymbolKeyData::SourceDeclaration { .. }) => external_declaration_key(graph, owner, owner_key, symbol),
        _ => None,
    }
    .unwrap_or_else(|| {
        panic!(
            "export IncompletePublicDeclarationSemantics contract failed: declaration={:?}",
            symbol.kind()
        );
    });

    keys.insert(symbol, key.clone());

    Ok(key)
}

fn external_synthesized_ordinal(key: &SynthesizedSymbolKey) -> Option<SymbolOrdinal> {
    match key.role() {
        SynthesizedSymbolRole::ReceiverParameter => None,
        SynthesizedSymbolRole::CallableParameterDefaultProvider
        | SynthesizedSymbolRole::StructFieldDefaultProvider
        | SynthesizedSymbolRole::UnionPayloadDefaultProvider => None,
        _ => key.ordinal(),
    }
}

fn external_declaration_key(
    graph: &bray_symbols::SymbolGraph,
    owner: AnySymbolId,
    owner_key: ExternalSymbolKey,
    symbol: AnySymbolId,
) -> Option<ExternalSymbolKey> {
    let is_generic_parameter = matches!(
        symbol.kind(),
        SymbolKind::GenericTypeParameter | SymbolKind::GenericConstParameter
    );

    // A refinement in another package can name the parameters of the trait that it refines.
    let use_ordinal = (is_generic_parameter && owner.kind() != SymbolKind::Trait)
        || matches!(
            symbol.kind(),
            SymbolKind::InherentImplementation
                | SymbolKind::UnnamedTraitImplementation
                | SymbolKind::CallableParameter
                | SymbolKind::PredicateParameter
                | SymbolKind::Finalizer
                | SymbolKind::Destructor
                | SymbolKind::ScopeEnter
                | SymbolKind::ScopeExit
                | SymbolKind::ImplementationOverload
        )
        || matches!(owner.kind(), SymbolKind::CallableOverload | SymbolKind::ImplementationOverload);

    if !use_ordinal && let Some(name) = graph.member_name(symbol) {
        return ExternalSymbolKey::named(owner_key, symbol.kind(), name.clone());
    }

    relationship_ordinal(graph, owner, symbol)
        .and_then(|ordinal| ExternalSymbolKey::ordinal(owner_key, symbol.kind(), ordinal))
}

fn relationship_ordinal(
    graph: &bray_symbols::SymbolGraph,
    owner: AnySymbolId,
    member: AnySymbolId,
) -> Option<SymbolOrdinal> {
    let kind = SymbolRelationshipKind::between(owner.kind(), member.kind())?;

    graph
        .declaration_children(owner)
        .iter()
        .copied()
        .filter(|child| SymbolRelationshipKind::between(owner.kind(), child.kind()) == Some(kind))
        .position(|child| child == member)
        .and_then(|ordinal| u32::try_from(ordinal).ok())
        .map(SymbolOrdinal::new)
}

fn export_symbol(
    graph: &bray_symbols::SymbolGraph,
    symbol: AnySymbolId,
    keys: &BTreeMap<AnySymbolId, ExternalSymbolKey>,
) -> Result<ExportSymbolInput, PackageInterfaceExportError> {
    let key = keys.get(&symbol).cloned().unwrap_or_else(|| {
        panic!(
            "export IncompletePublicDeclarationSemantics contract failed: declaration={:?}",
            symbol.kind()
        );
    });

    let containing_symbol = graph
        .runtime_default_subject(symbol)
        .or_else(|| graph.containing_symbol(symbol))
        .map(|owner| {
            keys.get(&owner).cloned().unwrap_or_else(|| {
                panic!(
                    "export IncompletePublicDeclarationSemantics contract failed: declaration={:?}",
                    owner.kind()
                );
            })
        });

    let visibility = graph
        .symbol_visibility(symbol)
        .unwrap_or(bray_symbols::MemberVisibility::Public);

    Ok(ExportSymbolInput::new(key, containing_symbol, visibility))
}

fn export_relationship(
    graph: &bray_symbols::SymbolGraph,
    member: AnySymbolId,
    selected: &BTreeSet<AnySymbolId>,
    keys: &BTreeMap<AnySymbolId, ExternalSymbolKey>,
    ordinals: &BTreeMap<(AnySymbolId, AnySymbolId), SymbolOrdinal>,
) -> Result<Option<ExportRelationshipInput>, PackageInterfaceExportError> {
    let Some(owner) = graph
        .runtime_default_subject(member)
        .or_else(|| graph.containing_symbol(member))
    else {
        return Ok(None);
    };

    if !selected.contains(&owner) {
        return Ok(None);
    }

    let Some(kind) = SymbolRelationshipKind::between(owner.kind(), member.kind()) else {
        return Ok(None);
    };

    let ordinal = ordinals
        .get(&(owner, member))
        .copied()
        .map(SymbolOrdinal::raw)
        .unwrap_or_else(|| {
            panic!(
                "export IncompletePublicDeclarationSemantics contract failed: declaration={:?}",
                member.kind()
            );
        });

    let owner_key = keys.get(&owner).cloned().unwrap_or_else(|| {
        panic!(
            "export IncompletePublicDeclarationSemantics contract failed: declaration={:?}",
            owner.kind()
        );
    });

    let member_key = keys.get(&member).cloned().unwrap_or_else(|| {
        panic!(
            "export IncompletePublicDeclarationSemantics contract failed: declaration={:?}",
            member.kind()
        );
    });

    let relationship = ExportRelationshipInput::new(kind, owner_key, member_key, ordinal);

    Ok(Some(with_field_properties(graph, member, relationship)))
}

fn exported_relationship_ordinals(
    graph: &bray_symbols::SymbolGraph,
    selected: &BTreeSet<AnySymbolId>,
) -> BTreeMap<(AnySymbolId, AnySymbolId), SymbolOrdinal> {
    let mut ordinals = BTreeMap::new();

    for owner in selected.iter().copied() {
        let mut next_ordinals = BTreeMap::<SymbolRelationshipKind, usize>::new();

        for child in graph.declaration_children(owner).iter().copied() {
            if !selected.contains(&child) {
                continue;
            }

            let Some(kind) = SymbolRelationshipKind::between(owner.kind(), child.kind()) else {
                continue;
            };

            let ordinal = next_ordinals.entry(kind).or_default();

            if let Ok(value) = u32::try_from(*ordinal) {
                ordinals.entry((owner, child)).or_insert(SymbolOrdinal::new(value));
            }

            *ordinal += 1;
        }
    }

    ordinals
}

fn with_field_properties(
    graph: &bray_symbols::SymbolGraph,
    symbol: AnySymbolId,
    relationship: ExportRelationshipInput,
) -> ExportRelationshipInput {
    match symbol {
        AnySymbolId::StructField(field) => {
            let Some(field) = graph.struct_field(field) else {
                return relationship;
            };

            if field.allows_mutation() {
                relationship.with_mutation()
            } else {
                relationship
            }
        }
        AnySymbolId::UnionPayloadField(field) => {
            let Some(field) = graph.union_payload_field(field) else {
                return relationship;
            };

            let relationship = relationship.with_position(field.position());

            if field.allows_mutation() {
                relationship.with_mutation()
            } else {
                relationship
            }
        }
        _ => relationship,
    }
}

fn direct_exports(
    graph: &bray_symbols::SymbolGraph,
    selected: &BTreeSet<AnySymbolId>,
    keys: &BTreeMap<AnySymbolId, ExternalSymbolKey>,
) -> Result<Vec<ExportLookupInput>, PackageInterfaceExportError> {
    selected
        .iter()
        .copied()
        .filter_map(|symbol| {
            let owner = graph.containing_symbol(symbol)?;

            if owner.kind() != SymbolKind::Module {
                return None;
            }

            let member = graph.member_entry(symbol)?;

            Some((owner, member.name().clone(), symbol, member.visibility()))
        })
        .map(|(owner, name, symbol, visibility)| {
            let owner = keys.get(&owner).cloned().unwrap_or_else(|| {
                panic!(
                    "export IncompletePublicDeclarationSemantics contract failed: declaration={:?}",
                    owner.kind()
                );
            });

            let target = keys.get(&symbol).cloned().unwrap_or_else(|| {
                panic!(
                    "export IncompletePublicDeclarationSemantics contract failed: declaration={:?}",
                    symbol.kind()
                );
            });

            Ok(ExportLookupInput::new(
                owner,
                name,
                ExportedLookupKind::Direct,
                ExportSymbolReferenceInput::Local(target),
                visibility,
            ))
        })
        .collect()
}

fn module_keys(
    graph: &bray_symbols::SymbolGraph,
    keys: &BTreeMap<AnySymbolId, ExternalSymbolKey>,
) -> Result<BTreeMap<ModuleSymbolId, ExternalSymbolKey>, PackageInterfaceExportError> {
    graph
        .modules()
        .iter()
        .filter(|module| module.origin() == SymbolOrigin::Source)
        .map(|module| {
            keys.get(&module.id().into())
                .cloned()
                .map(|key| (module.id(), key))
                .ok_or_else(|| {
                    let symbol = module.id();

                    panic!("source module must have its exported interface identity: {symbol:?}");
                })
        })
        .collect()
}

impl Compilation {
    fn module_re_exports(
        &self,
        module_keys: &BTreeMap<ModuleSymbolId, ExternalSymbolKey>,
        keys: &BTreeMap<AnySymbolId, ExternalSymbolKey>,
        dependencies: &[bray_package_interface::InterfaceDependency],
    ) -> Result<Vec<ExportLookupInput>, PackageInterfaceExportError> {
        let semantics = self
            .binding_context(&self.state.cancellation)
            .map_err(super::super::super::fact_query_export_error)?;

        let mut exports = Vec::new();

        for (module, owner_key) in module_keys {
            let surface = semantics
                .resolve_symbol_query(SymbolQueryRequest::<ModuleSurfaceQuery>::new(*module))
                .map_err(super::super::super::binding_query_export_error)?;

            if let Some(error) = super::super::super::error::source_diagnostic_export_error(surface.diagnostics()) {
                return Err(error);
            }

            // Frozen lookup edges retain shared declaration names and external identities.
            for edge in surface.value().re_exports() {
                let target = if let Some(key) = keys.get(&edge.target()) {
                    ExportSymbolReferenceInput::Local(key.clone())
                } else {
                    self.imported_re_export_target(&semantics, edge.target(), dependencies)?
                };

                exports.push(ExportLookupInput::new(
                    owner_key.clone(),
                    edge.name().clone(),
                    ExportedLookupKind::ReExport,
                    target,
                    edge.visibility(),
                ));
            }
        }

        Ok(exports)
    }

    fn imported_re_export_target(
        &self,
        semantics: &crate::compilation::binder::CompilationBindingContext<'_>,
        target: AnySymbolId,
        dependencies: &[bray_package_interface::InterfaceDependency],
    ) -> Result<ExportSymbolReferenceInput, PackageInterfaceExportError> {
        let imported = semantics
            .imported_symbols()
            .map_err(super::super::super::binding_query_export_error)?
            .expect("checked imported re-export has an imported symbol skeleton");

        let key = match imported.symbol_key(target).map(|key| key.data()) {
            Some(SymbolKeyData::External(key)) => key.clone(),
            Some(SymbolKeyData::Module { .. }) => {
                let AnySymbolId::Module(module) = target else {
                    panic!("checked module re-export has non-module target {target:?}");
                };

                let module = imported.module(module).expect("checked re-export module exists");

                let bray_symbols::ModuleOwnerId::Package(package) = module.owner() else {
                    panic!("checked imported module re-export has non-package owner");
                };

                let package = imported.package(package).expect("checked re-export package exists");

                ExternalSymbolKey::module(ExternalSymbolKey::package(package.identity().clone()), module.path().clone())
                    .expect("checked imported module has a valid external path")
            }
            actual => panic!("checked re-export {target:?} has no source or imported identity: {actual:?}"),
        };

        let dependency = dependencies
            .iter()
            .position(|dependency| dependency.package() == key.package_identity())
            .and_then(|index| u32::try_from(index).ok())
            .map(bray_package_interface::DependencyInterfaceId::new)
            .expect("checked imported re-export belongs to a loaded dependency");

        Ok(ExportSymbolReferenceInput::Dependency { dependency, key })
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use bray_package_interface::SymbolRelationshipKind;
    use bray_symbols::{AnySymbolId, SymbolOrdinal};

    use super::exported_relationship_ordinals;
    use crate::test_support::{compilation, source_function};

    #[test]
    fn exported_ordinals_remain_dense_after_filtering_relationship_groups() {
        let compilation = compilation(
            r#"
            module api;

            func first<T, U>(pos value: T, pos other: U) -> T
            {
                return value;
            }

            func omitted() {}

            struct Record {}

            func last(pos first: bool, pos omitted: bool, pos last: bool) {}
            "#,
        );

        let graph = crate::test_support::symbol_graph(&compilation);

        let first = AnySymbolId::from(source_function(&compilation, "first"));
        let omitted = AnySymbolId::from(source_function(&compilation, "omitted"));
        let last = AnySymbolId::from(source_function(&compilation, "last"));
        let mut selected = graph.symbols().collect::<BTreeSet<_>>();
        let parameters = graph.declaration_children(last);

        assert_eq!(parameters.len(), 3);
        selected.remove(&omitted);
        selected.remove(&parameters[1]);

        let ordinals = exported_relationship_ordinals(graph, &selected);

        for owner in selected.iter().copied() {
            for member in graph.declaration_children(owner).iter().copied() {
                let expected = SymbolRelationshipKind::between(owner.kind(), member.kind())
                    .filter(|_| selected.contains(&member))
                    .and_then(|kind| {
                        graph
                            .declaration_children(owner)
                            .iter()
                            .copied()
                            .filter(|child| selected.contains(child))
                            .filter(|child| SymbolRelationshipKind::between(owner.kind(), child.kind()) == Some(kind))
                            .position(|child| child == member)
                    })
                    .and_then(|ordinal| u32::try_from(ordinal).ok())
                    .map(SymbolOrdinal::new);

                assert_eq!(ordinals.get(&(owner, member)).copied(), expected);
            }
        }

        let module = graph
            .containing_symbol(first)
            .unwrap_or_else(|| panic!("test function must retain its module"));

        assert_eq!(ordinals.get(&(module, first)), Some(&SymbolOrdinal::new(0)));
        assert_eq!(ordinals.get(&(module, last)), Some(&SymbolOrdinal::new(2)));

        assert_eq!(ordinals.get(&(last, parameters[2])), Some(&SymbolOrdinal::new(1)));

        assert!(!ordinals.contains_key(&(module, omitted)));
    }
}
