use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::sync::{Arc, Mutex};

use bray_binder::BindingQueryContext;
use bray_codegen::{
    CodegenInstanceKey, CodegenLinkage, CodegenNativeEntryMapping, CodegenOptions, CodegenTarget,
    demanded_runtime_references_for_mir, mapped_symbol_runtime_roles,
};
use bray_diagnostics::{Diagnostic, DiagnosticArg, DiagnosticBag, DiagnosticKind, SeverityKind};
use bray_native_artifact::{NativeArtifactIndex, NativeUnitKind, NativeUnitLocation, NativeUnitResolver};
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
    pub(super) resolver: NativeUnitResolver,
    /// The same units together with those of a runtime, for each runtime that a product selected.
    with_runtime: Mutex<Vec<Arc<NativeUnitResolver>>>,
    artifacts: Vec<(PackageArtifactInput, PackageImplementationArtifact)>,
}

/// Symbols through which one reachable definition takes part in native linking.
struct ProductSymbol {
    name: BinarySymbolName,
    linkage: CodegenLinkage,
    native_entry: Option<CodegenNativeEntryMapping>,
    /// Whether the definition turns a panic into an outcome that native code can handle.
    native_outcome_boundary: bool,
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

        for instance in graph.instances() {
            let key = instance.key();

            demands.extend(
                demanded_runtime_references_for_mir(instance.mir())
                    .into_iter()
                    .map(|reference| NativeDemand::runtime_role(key.clone(), reference.role())),
            );
        }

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
                mapped_symbol_runtime_roles(
                    symbol.native_entry.as_ref().map(CodegenNativeEntryMapping::kind),
                    symbol.native_outcome_boundary,
                )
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

            let name = BinarySymbolName::try_new(
                contract
                    .symbol
                    .identity()
                    .name()
                    .expect("checked native static must have a named symbol"),
            )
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
        options: bray_codegen::CodegenOptions,
        runtime: Option<&bray_runtime_interface::RuntimeArtifactPlan>,
        allow_bitcode: bool,
        target: &CodegenTarget,
    ) -> Result<(BTreeSet<NativeDemand>, bray_native_artifact::NativeUnitSelection), NativeProductPlanningError> {
        let libraries = self.native_libraries(options, allow_bitcode)?;

        let native_target = bray_target::NativeTarget::for_identity(target.identity())
            .expect("native unit selection requires a supported native target");

        let provided = RuntimeAbiRole::ALL
            .into_iter()
            .filter(|_| runtime.is_none())
            .filter_map(|role| role.native_symbol())
            .chain([bray_codegen::LINKED_PRODUCT_HOST_SYMBOL])
            .map(|symbol| {
                (
                    bray_symbols::NativeSymbolIdentity::Name(
                        bray_base::NonEmptySharedStr::try_new(native_target.object_symbol_name(symbol).as_ref())
                            .expect("runtime symbol must be nonempty"),
                    ),
                    bray_symbols::NativeSymbolBinding::Strong,
                )
            })
            .chain(symbols.definitions.iter().map(|(name, &binding)| {
                (
                    bray_symbols::NativeSymbolIdentity::Name(
                        bray_base::NonEmptySharedStr::try_new(native_target.object_symbol_name(name.as_str()).as_ref())
                            .expect("mapped native definition must be nonempty"),
                    ),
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

        Ok(ProductSymbol {
            name,
            linkage,
            native_entry,
            native_outcome_boundary,
            static_definition,
        })
    }

    pub(super) fn native_libraries(
        &self,
        options: CodegenOptions,
        bitcode: bool,
    ) -> Result<Arc<NativeLibraries>, NativeProductPlanningError> {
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
            .flat_map(|(ordinal, dependency)| {
                let interface = bray_symbols::ImportedInterfaceId::try_from_index(ordinal)
                    .expect("loaded dependency must have an interface identity");

                dependency
                    .implementation_input()
                    .into_iter()
                    .chain(dependency.native_implementations())
                    .map(move |input| (input, Some(interface)))
            })
            .chain(self.native_implementation_inputs().iter().map(|input| (input, None)))
            .collect::<Vec<_>>();

        self.record_codegen_configuration();

        let key = (options, bitcode);

        if let Some(cached) = self
            .state
            .native_libraries
            .lock()
            .expect("native library cache mutex poisoned")
            .get(&key)
        {
            return Ok(Arc::clone(cached));
        }

        let configuration = self.package_implementation_configuration(None).map_err(FactQueryError::from)?;

        let expected = self
            .state
            .codegen
            .as_ref()
            .map(|backend| backend.selected().toolchain_revision())
            .filter(|_| bitcode);

        let mut packages: BTreeMap<
            _,
            (
                NativeUnitKind,
                PackageArtifactInput,
                PackageImplementationArtifact,
                NativeArtifactIndex,
            ),
        > = BTreeMap::new();

        let mut seen = BTreeSet::new();

        for (input, interface) in inputs {
            if !seen.insert((input.path(), interface)) {
                continue;
            }

            let artifact = if let Some(interface) = interface.filter(|interface| {
                self.dependency_interface_input(*interface)
                    .expect("enumerated dependency must exist")
                    .implementation_input()
                    == Some(input)
            }) {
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

                // Unattached native inputs can include variants of any loaded semantic package.
                // Foreign-only packages have no semantic interface to bind against.
                let interface = interface.or_else(|| {
                    dependencies
                        .iter()
                        .position(|dependency| dependency.package() == artifact.identity().interface().package())
                        .map(|ordinal| {
                            bray_symbols::ImportedInterfaceId::try_from_index(ordinal)
                                .expect("loaded dependency must have an interface identity")
                        })
                });

                if let Some(interface) = interface {
                    let loaded = self
                        .loaded_dependency_interface_with_cancellation(interface, &self.state.cancellation)?
                        .expect("native dependency must have a loaded semantic interface");

                    let (Some(validated), Some(surface)) = (loaded.validated(), loaded.surface()) else {
                        return Err(NativeProductPlanningError::Codegen(
                            crate::compilation::CodegenPreparationError::Diagnostics(
                                loaded.result().diagnostics().clone(),
                            ),
                        ));
                    };

                    artifact
                        .validate_interface(validated, surface)
                        .map_err(|error| package_diagnostic(input.path(), error.into_diagnostic()))?;
                }

                artifact
            };

            let Some((rank, index)) = artifact
                .native_representation(expected)
                .map_err(|error| native_package_error(input.path(), error))?
            else {
                continue;
            };

            let package = artifact.identity().interface().clone();

            if let Some((previous_rank, previous_input, previous_artifact, previous_index)) = packages.get(&package)
                && (artifact.identity() != previous_artifact.identity()
                    || index.producer() != previous_index.producer()
                    || rank == *previous_rank && index != *previous_index)
            {
                return Err(NativeProductPlanningError::ConflictingNativeArtifacts {
                    first: previous_input.path().to_owned(),
                    second: input.path().to_owned(),
                });
            }

            if packages.get(&package).is_none_or(|(previous, ..)| rank > *previous) {
                // The library cache owns the immutable input handle after request enumeration.
                packages.insert(package, (rank, input.clone(), artifact, index));
            }
        }

        let mut artifacts = Vec::new();
        let mut indexes = Vec::new();

        for (_, input, artifact, index) in packages.into_values() {
            artifacts.push((input, artifact));
            indexes.push(index);
        }

        let libraries = Arc::new(NativeLibraries {
            resolver: NativeUnitResolver::new(indexes),
            with_runtime: Mutex::new(Vec::new()),
            artifacts,
        });

        let mut cache = self.state.native_libraries.lock().expect("native library cache mutex poisoned");

        Ok(Arc::clone(cache.entry(key).or_insert(libraries)))
    }
}

impl NativeLibraries {
    pub(super) fn contains(&self, package: &bray_package_interface::PackageInterfaceIdentity) -> bool {
        self.artifacts
            .binary_search_by(|(_, artifact)| artifact.identity().interface().cmp(package))
            .is_ok()
    }

    /// Returns the resolver that also knows the units of a runtime. Its artifact follows those of the packages.
    fn resolver_with_runtime(&self, runtime: &NativeArtifactIndex) -> Arc<NativeUnitResolver> {
        let mut resolvers = self.with_runtime.lock().expect("runtime resolver mutex poisoned");

        if let Some(resolver) = resolvers.iter().find(|resolver| {
            let last = resolver.artifacts().last();

            last.is_some_and(|index| index.is_same_index(runtime))
        }) {
            return Arc::clone(resolver);
        }

        // Shared summaries retain the identity of every independent producer.
        let resolver = Arc::new(NativeUnitResolver::new(
            self.resolver.artifacts().iter().cloned().chain([runtime.clone()]),
        ));

        resolvers.push(Arc::clone(&resolver));

        resolver
    }

    pub(super) fn select(
        &self,
        demands: impl IntoIterator<Item = bray_symbols::NativeSymbolContract>,
        provided: impl IntoIterator<Item = (bray_symbols::NativeSymbolIdentity, bray_symbols::NativeSymbolBinding)>,
        static_demands: impl IntoIterator<Item = [u8; 32]>,
        runtime: Option<&bray_runtime_interface::RuntimeArtifactPlan>,
        native_links: &[bray_symbols::NativeLinkRequirement],
    ) -> Result<bray_native_artifact::NativeUnitSelection, NativeProductPlanningError> {
        let with_runtime = runtime.map(|runtime| self.resolver_with_runtime(runtime.native_index()));
        let resolver = with_runtime.as_deref().unwrap_or(&self.resolver);

        let demands = demands
            .into_iter()
            .chain(runtime.into_iter().flat_map(|runtime| runtime.native_demands().iter().cloned()));

        let provided = provided.into_iter().chain(runtime.into_iter().flat_map(|runtime| {
            super::link::runtime_platform_services(Some(runtime)).filter_map(|role| {
                let symbol = runtime.native_index().target().object_symbol_name(role.native_symbol());

                if runtime.native_index().units().iter().any(|unit| match unit.summary() {
                    bray_native_artifact::NativeUnitSummary::Exact { definitions, .. } => definitions
                        .iter()
                        .any(|definition| definition.symbol().identity().name() == Some(symbol.as_ref())),
                    bray_native_artifact::NativeUnitSummary::LazyArchive { provided, .. } => {
                        provided.iter().any(|identity| identity.name() == Some(symbol.as_ref()))
                    }
                    bray_native_artifact::NativeUnitSummary::Opaque { .. } => false,
                }) {
                    return None;
                }

                // The selected foreign archive supplies this declared ABI override. Its opaque
                // summary cannot index it, so prevent weak fallbacks from satisfying the reference.
                Some((
                    bray_symbols::NativeSymbolIdentity::Name(
                        bray_base::NonEmptySharedStr::try_new(symbol.as_ref())
                            .expect("runtime platform catalog must publish nonempty native names"),
                    ),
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
            .filter(|(_, (_, artifact))| {
                artifact.identity().interface().package().as_str()
                    == bray_standard_library::COMPILER_SUPPORT_PACKAGE_IDENTITY
            })
            .flat_map(|(artifact, _)| {
                resolver.artifacts()[artifact]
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
        self.artifacts[location.artifact].0.path()
    }

    pub(super) fn package(&self, location: NativeUnitLocation) -> &PackageIdentity {
        self.artifacts[location.artifact].1.identity().interface().package()
    }

    pub(super) fn unit(&self, location: NativeUnitLocation) -> &bray_native_artifact::NativeUnit {
        let index = &self.resolver.artifacts()[location.artifact];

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
                        reference.identity().name().is_some_and(|actual| {
                            actual == self.resolver.artifacts()[location.artifact].target().object_symbol_name(name)
                        })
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
                        .1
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
        let (input, artifact) = &self.artifacts[location.artifact];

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
