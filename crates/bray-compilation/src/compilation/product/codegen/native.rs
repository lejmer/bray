use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::sync::{Arc, Mutex};

use bray_binder::BindingQueryContext;
use bray_codegen::{
    CodegenInstanceKey, CodegenLinkage, CodegenNativeEntryMapping, CodegenTarget, demanded_runtime_references_for_mir,
    mapped_symbol_runtime_roles,
};
use bray_diagnostics::{Diagnostic, DiagnosticArg, DiagnosticBag, DiagnosticKind, SeverityKind};
use bray_native_artifact::{NativeArtifactIndex, NativeUnitLocation, NativeUnitResolver};
use bray_package_interface::{PackageArtifactInput, PackageImplementationArtifact, PackageNativeArtifactError};
use bray_runtime_interface::{BinarySymbolName, PlatformServiceRole, RuntimeAbiRole};
use bray_symbols::{PackageIdentity, ProductIdentity};

use super::super::super::{CodegenPreparationError, Compilation};
use super::super::specialization::ConcreteCodegenReachability;
use super::NativeDemand;
use super::error::NativeProductPlanningError;
use super::reuse::SelectedNativePayload;
use crate::fact::{CancellationToken, FactQueryError};

/// Selected compatible representations of the actual native dependency set.
#[derive(Debug)]
pub(in crate::compilation) struct NativeLibraries {
    artifacts: Vec<NativeLibrary>,
    /// One resolver for each runtime that a product selected, and one for products without a runtime.
    resolvers: Mutex<Vec<Arc<NativeUnitResolver>>>,
}

/// A package that publishes native code.
#[derive(Debug)]
struct NativeLibrary {
    input: PackageArtifactInput,
    artifact: PackageImplementationArtifact,
    index: NativeArtifactIndex,
}

/// Symbols through which one reachable definition takes part in native linking.
struct ProductSymbol {
    name: BinarySymbolName,
    linkage: CodegenLinkage,
    native_entry: Option<CodegenNativeEntryMapping>,
    /// The runtime roles that the definition needs.
    runtime_roles: BTreeSet<RuntimeAbiRole>,
    static_definition: Option<(BinarySymbolName, bray_symbols::NativeSymbolBinding)>,
}

/// What the reachable code of a product asks of native linking, before native units are selected for it.
pub(super) struct ProductNativeSymbols {
    demands: BTreeSet<NativeDemand>,
    required: Vec<bray_symbols::NativeSymbolContract>,
    definitions: BTreeMap<BinarySymbolName, bray_symbols::NativeSymbolBinding>,
    links: Vec<bray_symbols::NativeLinkRequirement>,
}

impl Compilation {
    pub(super) fn native_product_link_requirements(
        &self,
        reachability: Option<&ConcreteCodegenReachability>,
        cancellation: &CancellationToken,
    ) -> Result<Vec<(bray_symbols::NativeLinkRequirement, bray_linker::LinkInputProvenance)>, NativeProductPlanningError>
    {
        let mut links = self
            .native_link_inputs()
            .iter()
            .cloned()
            .map(|link| (link, bray_linker::LinkInputProvenance::HostConfiguration))
            .collect::<Vec<_>>();

        let Some(reachability) = reachability else {
            return Ok(links);
        };

        let mut seen = links.iter().map(|(link, _)| link.clone()).collect::<BTreeSet<_>>();

        let graph = reachability.graph();

        let symbols = graph
            .external_instances()
            .iter()
            .filter_map(|key| match key.template() {
                bray_ir::MirUnitKey::ExternalCallable(definition) => Some(definition.symbol()),
                _ => None,
            })
            .chain(graph.instances().iter().flat_map(|instance| {
                instance.mir().storages().iter().filter_map(|storage| match storage.kind() {
                    bray_ir::MirStorageKind::NativeStatic(reference) => Some(reference.template().declaration().into()),
                    _ => None,
                })
            }))
            .collect::<BTreeSet<_>>();

        for symbol in symbols {
            let Some(boundary) = self.imported_native_boundary_with_cancellation(symbol, cancellation)? else {
                continue;
            };

            if boundary.direction() != bray_symbols::ForeignCallableDirection::Import || boundary.links().is_empty() {
                continue;
            }

            let binding_context = self.binding_context(cancellation)?;

            let key = binding_context
                .symbol_key(symbol)
                .map_err(crate::compilation::binder::binding_query_error)?
                .expect("imported native declaration must retain its symbol key");

            let package = key
                .package_identity()
                .expect("imported native declaration must retain its package identity");

            for link in boundary.links() {
                if seen.insert(link.clone()) {
                    links.push((link.clone(), bray_linker::LinkInputProvenance::Package(package.clone())));
                }
            }
        }

        Ok(links)
    }

    pub(super) fn product_native_symbols(
        &self,
        product: &ProductIdentity,
        reachability: &ConcreteCodegenReachability,
        options: bray_codegen::CodegenOptions,
        platform_overrides: &BTreeSet<PlatformServiceRole>,
        target: &CodegenTarget,
        cancellation: &CancellationToken,
    ) -> Result<ProductNativeSymbols, NativeProductPlanningError> {
        let graph = reachability.graph();

        let mut demands = options
            .runtime_observations()
            .runtime_roles()
            .iter()
            .copied()
            .map(NativeDemand::native_runtime_role)
            .collect::<BTreeSet<_>>();

        let roots = graph.roots().iter().cloned().collect::<BTreeSet<_>>();

        let native_target = bray_target::NativeTarget::for_identity(target.identity())
            .expect("native demand planning requires a supported native target");

        let mut native_roots = Vec::new();
        let mut definitions = BTreeMap::new();

        let keys = graph
            .instances()
            .iter()
            .map(bray_codegen::CodegenInstance::key)
            .chain(graph.external_instances())
            .collect::<Vec<_>>();

        let symbols = self
            .state
            .fact_runtime
            .map_indexed(keys.len(), |index| {
                self.product_symbol(
                    product,
                    keys[index],
                    platform_overrides,
                    target,
                    &roots,
                    reachability,
                    cancellation,
                )
            })?
            .into_iter()
            .collect::<Result<Vec<_>, _>>()?;

        for (key, symbol) in keys.into_iter().zip(symbols) {
            demands.extend(
                symbol
                    .runtime_roles
                    .into_iter()
                    .map(|role| NativeDemand::runtime_role(key.clone(), role)),
            );

            if symbol.linkage == CodegenLinkage::Import {
                native_roots.push(super::link::required_native_symbol(&native_target, symbol.name.as_str()));
            } else if let Some(binding) = super::link::product_symbol_binding(symbol.linkage) {
                super::link::insert_product_definition(&mut definitions, symbol.name, binding);
            }

            if let Some(entry) = symbol.native_entry {
                if entry.linkage() == CodegenLinkage::Import {
                    native_roots.push(super::link::required_native_symbol(&native_target, entry.name().as_str()));
                } else {
                    super::link::insert_product_definition(
                        &mut definitions,
                        entry.name().clone(),
                        super::link::product_symbol_binding(entry.linkage())
                            .expect("emitted callback must have definition linkage"),
                    );
                }
            }

            if let Some((storage, binding)) = symbol.static_definition {
                let host =
                    BinarySymbolName::try_new(bray_codegen::CodegenStaticStorageMapping::host_name_for(&storage))
                        .expect("generated static host name must be valid");

                super::link::insert_product_definition(&mut definitions, storage, binding);

                super::link::insert_product_definition(
                    &mut definitions,
                    host,
                    bray_symbols::NativeSymbolBinding::Strong,
                );
            }
        }

        for reference in graph
            .instances()
            .iter()
            .flat_map(|instance| instance.mir().storages())
            .filter_map(|storage| match storage.kind() {
                bray_ir::MirStorageKind::NativeStatic(reference) => Some(reference),
                _ => None,
            })
        {
            let contract = self.native_static_contract(reference, cancellation)?;

            let name = BinarySymbolName::try_new(contract.symbol.object_name())
                .expect("checked native static must have a valid symbol name");

            match contract.direction {
                bray_symbols::ForeignCallableDirection::Import => {
                    if contract.symbol.presence() == bray_symbols::NativeSymbolPresence::Required {
                        native_roots.push(super::link::required_native_symbol(&native_target, name.as_str()));
                    }
                }
                bray_symbols::ForeignCallableDirection::Export => {
                    super::link::insert_product_definition(&mut definitions, name, contract.symbol.binding());
                }
            }
        }

        let links = self
            .native_product_link_requirements(Some(reachability), cancellation)?
            .into_iter()
            .map(|(link, _)| link)
            .collect();

        Ok(ProductNativeSymbols {
            demands,
            required: native_roots,
            definitions,
            links,
        })
    }

    /// Selects the native units that a product needs, and returns every demand that they and its code have.
    pub(super) fn select_product_native_units(
        &self,
        symbols: &ProductNativeSymbols,
        _options: bray_codegen::CodegenOptions,
        runtime: Option<&bray_runtime_interface::RuntimeArtifactPlan>,
        target: &CodegenTarget,
    ) -> Result<(BTreeSet<NativeDemand>, bray_native_artifact::NativeUnitSelection), NativeProductPlanningError> {
        let libraries = self.native_libraries()?;

        let native_target = bray_target::NativeTarget::for_identity(target.identity())
            .expect("native unit selection requires a supported native target");

        let provided = RuntimeAbiRole::ALL
            .into_iter()
            .filter(|_| runtime.is_none())
            .filter_map(|role| role.native_symbol())
            .chain([bray_codegen::LINKED_PRODUCT_HOST_SYMBOL])
            .map(|symbol| {
                (
                    bray_base::NonEmptySharedStr::try_new(native_target.object_symbol_name(symbol).as_ref())
                        .expect("runtime symbol must be nonempty"),
                    bray_symbols::NativeSymbolBinding::Strong,
                )
            })
            .chain(symbols.definitions.iter().map(|(name, &binding)| {
                (
                    bray_base::NonEmptySharedStr::try_new(native_target.object_symbol_name(name.as_str()).as_ref())
                        .expect("mapped native definition must be nonempty"),
                    binding,
                )
            }));

        let selected = libraries.select(symbols.required.iter().cloned(), provided, [], runtime, &symbols.links)?;

        // The next round of host preparation starts from the same demands of the code.
        let mut demands = symbols.demands.clone();

        demands.extend(
            libraries
                .runtime_roles(&selected)
                .into_iter()
                .map(NativeDemand::native_runtime_role),
        );

        Ok((demands, selected))
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "a definition's symbol depends on the product's roots, reachability and platform service overrides on its target"
    )]
    fn product_symbol(
        &self,
        product: &ProductIdentity,
        key: &CodegenInstanceKey,
        platform_overrides: &BTreeSet<PlatformServiceRole>,
        target: &CodegenTarget,
        roots: &BTreeSet<CodegenInstanceKey>,
        reachability: &ConcreteCodegenReachability,
        cancellation: &CancellationToken,
    ) -> Result<ProductSymbol, CodegenPreparationError> {
        let instance = reachability.graph().instance(key);

        let realization = reachability
            .instance(key)
            .expect("reachable callable must have a concrete realization");

        let (name, linkage, native_entry) = match instance {
            Some(instance) => self.codegen_emitted_symbol_boundary(
                product,
                instance,
                platform_overrides,
                target,
                roots,
                reachability,
                cancellation,
            )?,
            None => match reachability.selected_native(key) {
                Some(selected) => self.codegen_selected_native_boundary(selected, realization, cancellation)?,
                None => self.codegen_callable_symbol_boundary(
                    product,
                    target,
                    realization,
                    self.codegen_native_boundary(realization, platform_overrides, cancellation)?,
                    CodegenLinkage::Import,
                    cancellation,
                )?,
            },
        };

        let signature = self.codegen_instance_signature(realization, cancellation)?;

        let native_outcome_boundary = instance.is_some_and(|instance| {
            signature.abi() != bray_symbols::CallableAbi::Bray
                || instance.protected_frame_identity().is_some()
                || (matches!(instance.key().template(), bray_ir::MirUnitKey::GeneratedLifecycle(_))
                    && !signature.has_panic_report_context())
        });

        let static_definition = match instance {
            Some(_) => self.codegen_static_definition(realization, target, cancellation)?,
            None => None,
        };

        let runtime_roles = instance
            .into_iter()
            .flat_map(|instance| demanded_runtime_references_for_mir(instance.mir()))
            .map(|reference| reference.role())
            .chain(mapped_symbol_runtime_roles(
                native_entry.as_ref().map(CodegenNativeEntryMapping::kind),
                native_outcome_boundary,
            ))
            .collect();

        Ok(ProductSymbol {
            name,
            linkage,
            native_entry,
            runtime_roles,
            static_definition,
        })
    }

    /// Reads the native units of the dependencies and indexes them, both alone and together with those of a runtime.
    ///
    /// Planning needs them for every product and they don't depend on its code, so a caller can prepare them early. It
    /// first plans without the runtime when only the selected units can tell that the product needs one.
    pub fn prepare_native_libraries(&self, runtime: Option<&bray_runtime_interface::RuntimeArtifact>) {
        // rust-style: allow(discarded-failure-cause, reason = "planning meets the same failure again and reports it")
        let Ok(libraries) = self.native_libraries() else {
            return;
        };

        libraries.resolver(None);

        if let Some(runtime) = runtime {
            libraries.resolver(Some(runtime.native_index().index()));
        }
    }

    pub(super) fn native_libraries(&self) -> Result<Arc<NativeLibraries>, NativeProductPlanningError> {
        let dependencies = self.dependency_interfaces();

        for ordinal in 0..dependencies.len() {
            self.record_dependency_implementation(
                bray_symbols::ImportedInterfaceId::try_from_index(ordinal)
                    .expect("loaded dependency must have an interface identity"),
            );
        }

        let inputs = dependencies
            .iter()
            .enumerate()
            .filter_map(|(ordinal, dependency)| {
                let interface = bray_symbols::ImportedInterfaceId::try_from_index(ordinal)
                    .expect("loaded dependency must have an interface identity");

                dependency.implementation_input().map(|input| (input, Some(interface)))
            })
            .chain(self.native_dependency_inputs().iter().map(|input| (input, None)))
            .collect::<Vec<_>>();

        if let Some(cached) = self
            .state
            .native_libraries
            .lock()
            .expect("native library cache mutex poisoned")
            .as_ref()
        {
            return Ok(Arc::clone(cached));
        }

        let configuration = self.package_implementation_configuration(None).map_err(FactQueryError::from)?;

        let mut packages = BTreeMap::<_, NativeLibrary>::new();

        for (input, interface) in inputs {
            let artifact = if let Some(interface) = interface {
                let loaded = self
                    .loaded_dependency_implementation_with_cancellation(interface, &self.state.cancellation)?
                    .expect("enumerated dependency must have an implementation query");

                let Some(artifact) = loaded.value() else {
                    return Err(NativeProductPlanningError::Codegen(
                        crate::compilation::CodegenPreparationError::Diagnostics(loaded.diagnostics().clone()),
                    ));
                };

                // Package artifacts share their immutable bytes and decoded payload caches.
                artifact
                    .as_ref()
                    .map_err(|error| package_diagnostic(input.path(), error.clone().into_diagnostic()))?
                    .as_ref()
                    .clone()
            } else {
                let artifact = input
                    .load_implementation()
                    .map_err(|error| package_diagnostic(input.path(), error.into_diagnostic()))?;

                artifact
                    .validate_configuration(&configuration)
                    .map_err(|error| package_diagnostic(input.path(), error.into_diagnostic()))?;

                artifact
            };

            let Some(index) = artifact
                .native_artifact()
                .map_err(|error| native_package_error(input.path(), error))?
            else {
                continue;
            };

            let package = artifact.identity().interface().clone();

            // The library cache owns the immutable input handle after request enumeration.
            if let Some(first) = packages.insert(package, NativeLibrary { input: input.clone(), artifact, index }) {
                return Err(NativeProductPlanningError::ConflictingNativeArtifacts {
                    first: first.input.path().to_owned(),
                    second: input.path().to_owned(),
                });
            }
        }

        let libraries = Arc::new(NativeLibraries {
            artifacts: packages.into_values().collect(),
            resolvers: Mutex::new(Vec::new()),
        });

        let mut cache = self.state.native_libraries.lock().expect("native library cache mutex poisoned");

        Ok(Arc::clone(cache.get_or_insert(libraries)))
    }
}

impl NativeLibraries {
    pub(super) fn contains(&self, package: &bray_package_interface::PackageInterfaceIdentity) -> bool {
        self.artifacts
            .binary_search_by(|library| library.artifact.identity().interface().cmp(package))
            .is_ok()
    }

    /// Returns how many packages publish native code. The runtime follows them in a selection.
    pub(super) fn len(&self) -> usize {
        self.artifacts.len()
    }

    /// Returns the resolver over the units of the packages and of the runtime that the product selected, if any.
    fn resolver(&self, runtime: Option<&NativeArtifactIndex>) -> Arc<NativeUnitResolver> {
        let mut resolvers = self.resolvers.lock().expect("native resolver mutex poisoned");

        if let Some(resolver) =
            resolvers
                .iter()
                .find(|resolver| match (resolver.artifacts().get(self.artifacts.len()), runtime) {
                    (Some(existing), Some(runtime)) => existing.is_same_index(runtime),
                    (None, None) => true,
                    _ => false,
                })
        {
            return Arc::clone(resolver);
        }

        // Shared summaries retain the identity of every independent producer.
        let resolver = Arc::new(NativeUnitResolver::new(
            self.artifacts.iter().map(|library| &library.index).chain(runtime).cloned(),
        ));

        resolvers.push(Arc::clone(&resolver));

        resolver
    }

    pub(super) fn select(
        &self,
        demands: impl IntoIterator<Item = bray_symbols::NativeSymbolContract>,
        provided: impl IntoIterator<Item = (bray_base::NonEmptySharedStr, bray_symbols::NativeSymbolBinding)>,
        static_demands: impl IntoIterator<Item = [u8; 32]>,
        runtime: Option<&bray_runtime_interface::RuntimeArtifactPlan>,
        native_links: &[bray_symbols::NativeLinkRequirement],
    ) -> Result<bray_native_artifact::NativeUnitSelection, NativeProductPlanningError> {
        let resolver = self.resolver(runtime.map(bray_runtime_interface::RuntimeArtifactPlan::native_index));

        // The product provides the statics that no artifact publishes.
        let static_demands = static_demands
            .into_iter()
            .filter(|identity| resolver.static_entry(identity).is_some());

        let demands = demands
            .into_iter()
            .chain(runtime.into_iter().flat_map(|runtime| runtime.native_demands().iter().cloned()));

        let provided = provided.into_iter().chain(runtime.into_iter().flat_map(|runtime| {
            super::link::runtime_platform_services(Some(runtime)).filter_map(|role| {
                let symbol = runtime.native_index().target().object_symbol_name(role.native_symbol());

                if runtime.native_index().units().iter().any(|unit| match unit.summary() {
                    bray_native_artifact::NativeUnitSummary::Exact { definitions, .. } => definitions
                        .iter()
                        .any(|definition| definition.symbol().name().as_str() == symbol.as_ref()),
                    bray_native_artifact::NativeUnitSummary::LazyArchive { provided, .. } => {
                        provided.iter().any(|name| name.as_str() == symbol.as_ref())
                    }
                    bray_native_artifact::NativeUnitSummary::Opaque { .. } => false,
                }) {
                    return None;
                }

                // The selected foreign archive supplies this declared ABI override. Its opaque
                // summary cannot index it, so prevent weak fallbacks from satisfying the reference.
                Some((
                    bray_base::NonEmptySharedStr::try_new(symbol.as_ref())
                        .expect("runtime platform catalog must publish nonempty native names"),
                    bray_symbols::NativeSymbolBinding::Strong,
                ))
            })
        }));

        // Code generation can call compiler builtins that no unit summary names. The linker
        // extracts only the builtins that the generated code actually calls.
        let seeds = self
            .artifacts
            .iter()
            .enumerate()
            .filter(|(_, library)| {
                library.artifact.identity().interface().package().as_str()
                    == bray_standard_library::COMPILER_SUPPORT_PACKAGE_IDENTITY
            })
            .flat_map(|(artifact, library)| {
                library
                    .index
                    .units()
                    .iter()
                    .map(move |unit| bray_native_artifact::NativeUnitLocation { artifact, digest: unit.digest() })
            })
            .collect::<Vec<_>>();

        resolver
            .select_with_provided(demands, provided, seeds, static_demands, native_links)
            .map_err(NativeProductPlanningError::NativeResolution)
    }

    pub(super) fn path(&self, location: NativeUnitLocation) -> &Path {
        self.artifacts[location.artifact].input.path()
    }

    pub(super) fn package(&self, location: NativeUnitLocation) -> &PackageIdentity {
        self.artifacts[location.artifact].artifact.identity().interface().package()
    }

    pub(super) fn unit(&self, location: NativeUnitLocation) -> &bray_native_artifact::NativeUnit {
        let index = &self.artifacts[location.artifact].index;

        &index.units()[index
            .units()
            .binary_search_by_key(&location.digest, |unit| unit.digest())
            .expect("selected unit must belong to its artifact")]
    }

    pub(super) fn runtime_roles(
        &self,
        selection: &bray_native_artifact::NativeUnitSelection,
    ) -> BTreeSet<bray_runtime_interface::RuntimeAbiRole> {
        let mut roles = BTreeSet::new();

        for &location in selection.units().iter().filter(|unit| unit.artifact < self.artifacts.len()) {
            for reference in self.unit(location).summary().references() {
                roles.extend(bray_runtime_interface::RuntimeAbiRole::ALL.into_iter().filter(|role| {
                    role.native_symbol().is_some_and(|name| {
                        let target = self.artifacts[location.artifact].index.target();

                        reference.name().as_str() == target.object_symbol_name(name)
                    })
                }));
            }

            if matches!(
                self.unit(location).summary(),
                bray_native_artifact::NativeUnitSummary::Opaque { .. }
                    | bray_native_artifact::NativeUnitSummary::LazyArchive { .. }
            ) {
                roles.extend(
                    self.artifacts[location.artifact]
                        .artifact
                        .identity()
                        .runtime_requirements()
                        .iter()
                        .flat_map(|requirements| requirements.roles())
                        .copied(),
                );
            }
        }

        roles
    }

    pub(super) fn payload(
        &self,
        location: NativeUnitLocation,
    ) -> Result<SelectedNativePayload, NativeProductPlanningError> {
        let NativeLibrary { input, artifact, .. } = &self.artifacts[location.artifact];

        let unit = self.unit(location);

        let bytes = artifact
            .native_unit_bytes(location.digest.bytes())
            .map_err(|error| native_package_error(input.path(), error))?
            .expect("validated native index must name an embedded payload");

        let package = self.package(location).clone();

        let native_links = unit
            .native_links()
            .iter()
            .map(|link| {
                super::link::native_link_input(link, bray_linker::LinkInputProvenance::Package(package.clone()))
            })
            .collect::<Result<Vec<_>, _>>()?;

        Ok(SelectedNativePayload {
            package,
            digest: location.digest,
            kind: unit.kind(),
            bytes,
            native_links: native_links.into(),
        })
    }
}

pub(super) fn native_package_error(path: &Path, error: PackageNativeArtifactError) -> NativeProductPlanningError {
    package_diagnostic(
        path,
        Diagnostic::new(DiagnosticKind::InterfaceValidationFailed, SeverityKind::Error)
            .with_arg(DiagnosticArg::interface_validation_failure(error.into_diagnostic_failure())),
    )
}

/// A selected runtime unit is authenticated when the product demands it.
pub(super) fn runtime_payload_error(error: &bray_runtime_interface::RuntimePayloadError) -> NativeProductPlanningError {
    NativeProductPlanningError::Codegen(crate::compilation::CodegenPreparationError::Diagnostics(
        DiagnosticBag::single(
            Diagnostic::new(DiagnosticKind::RuntimeArtifactMetadataInvalid, SeverityKind::Error)
                .with_note(bray_diagnostics::DiagnosticNote::new(
                    bray_diagnostics::DiagnosticNoteKind::RuntimeArtifactMustBeUsable,
                ))
                .with_arg(DiagnosticArg::artifact_path(&error.path))
                .with_arg(DiagnosticArg::runtime_artifact_problem(
                    bray_diagnostics::DiagnosticRuntimeArtifactProblem::InvalidNativeArtifact(
                        crate::diagnostic_native_artifact_cause(&error.source),
                    ),
                )),
        ),
    ))
}

fn package_diagnostic(path: &Path, diagnostic: Diagnostic) -> NativeProductPlanningError {
    NativeProductPlanningError::Codegen(crate::compilation::CodegenPreparationError::Diagnostics(
        DiagnosticBag::single(
            diagnostic
                .with_arg(DiagnosticArg::file_path(path))
                .with_arg(DiagnosticArg::artifact_path(path)),
        ),
    ))
}
