use std::collections::BTreeMap;
use std::io;
use std::sync::Arc;

use bray_base::NonEmptySharedStr;
use bray_codegen::{
    BackendArtifactKind, BackendBitcodeOptimizationOutcome, CodegenFailure, CodegenSpecialization, CodegenSymbolKey,
    CodegenTarget, CodegenUnitKey,
};
use bray_emitter::{
    ArtifactKind, ArtifactRole, EmissionPlan, LinkStaging, LinkStagingError, ProductLinkInputs, StagedArtifact,
};
use bray_linker::{LinkInputMode, LinkInputProvenance, LinkInputSource, LinkInputSpec};
use bray_native_artifact::{
    NativeArtifactIndex, NativeContentDigest, NativeIndexError, NativeUnit, NativeUnitKind, NativeUnitSummary,
};
use bray_package_interface::{
    CURRENT_TEMPLATE_SCHEMA_REVISION, ImplementationExternalSymbolIdentity, InterfaceArtifact, InterfaceNativeBinding,
    InterfaceValidationLimits, PackageImplementationArtifact, PackageImplementationSpecializationKey,
    PackageInterfaceExportBundle,
};
use bray_symbols::{NativeSymbolIdentity, SymbolKeyData};
use bray_target::{NativeTarget, ObjectFormat};

use super::diagnostics::ProductEmissionErrorKind;
use crate::compilation::product::codegen::reuse::SelectedNativePayload;
use crate::compilation::{Compilation, NativeProductPlan};
use crate::fact::CancellationToken;

/// Most bitcode bytes that one merged library module holds.
///
/// Thin link-time optimization starts one pipeline and writes one cache entry for each module, which costs more than
/// optimizing a small module. A limit keeps large selections parallel and their unchanged parts cached.
const MERGED_BITCODE_LIMIT: usize = 256 * 1024;

/// Stages the selected package and runtime units and adds them to the product's link inputs.
pub(super) fn stage_native_link_inputs(
    compilation: &Compilation,
    plan: &EmissionPlan,
    native: &NativeProductPlan,
    inputs: ProductLinkInputs,
    staging: &LinkStaging,
    cancellation: &CancellationToken,
) -> Result<ProductLinkInputs, ProductEmissionErrorKind> {
    let target = NativeTarget::for_identity(native.target().identity())
        .expect("selected native product target must be supported");

    // A static library keeps its objects as members, and Apple's linkers reject an archive without a symbol table.
    let packs_objects =
        target.object_format() != ObjectFormat::MachO && plan.request().artifact(ArtifactKind::StaticLibrary).is_none();

    let mut seen = std::collections::BTreeSet::new();

    let selected = native
        .selected_native_units()
        .iter()
        .filter(|unit| seen.insert((&unit.package, unit.digest)))
        .collect::<Vec<_>>();

    let (bitcode, others) = selected
        .iter()
        .copied()
        .partition::<Vec<_>, _>(|unit| unit.kind == NativeUnitKind::Bitcode);

    let (packed, separate) = others
        .into_iter()
        .partition::<Vec<_>, _>(|unit| packs_objects && unit.kind == NativeUnitKind::Object);

    let groups = bitcode_groups(&bitcode, MERGED_BITCODE_LIMIT);

    let separate = groups
        .iter()
        .zip(merged_library_bitcode(compilation, native.target(), &groups, cancellation)?)
        .map(|(group, bytes)| (&group[0].package, NativeUnitKind::Bitcode, bytes))
        .chain(
            separate
                .into_iter()
                .map(|unit| (&unit.package, unit.kind, Arc::clone(&unit.bytes))),
        );

    let mut native_inputs = Vec::new();

    for (ordinal, (package, kind, bytes)) in separate.enumerate() {
        let path = staging
            .stage_imported_native_unit(ordinal, kind.into(), target, &bytes, cancellation)
            .map_err(product_staging_error)?;

        let input = LinkInputSpec::try_new(
            kind.into(),
            LinkInputSource::file(path),
            LinkInputProvenance::Package(package.clone()),
            LinkInputMode::Ordinary,
        )
        .map_err(|error| {
            ProductEmissionErrorKind::LinkPlan(bray_emitter::LinkPlanConstructionError::InvalidInput(error))
        })?;

        native_inputs.push(input);
    }

    let mut packages = BTreeMap::<_, Vec<_>>::new();

    for unit in packed {
        packages
            .entry(&unit.package)
            .or_default()
            .push((unit.digest, unit.bytes.as_ref()));
    }

    for (ordinal, (package, objects)) in packages.into_iter().enumerate() {
        let archive = staging
            .stage_object_archive(&format!("objects-{ordinal}"), target, objects, cancellation)
            .map_err(product_staging_error)?;

        native_inputs.push(LinkInputSpec::whole_archive(
            archive,
            LinkInputProvenance::Package(package.clone()),
        ));
    }

    native_inputs.extend(selected.iter().flat_map(|unit| unit.native_links.iter().cloned()));

    let runtime_objects = inputs
        .runtime()
        .into_iter()
        .filter(|_| packs_objects)
        .flat_map(|runtime| runtime.native_units())
        .filter(|unit| unit.kind() == NativeUnitKind::Object)
        .map(|unit| {
            let bytes = unit.payload().contents().expect("authentication must keep object bytes");

            (unit.digest(), bytes.as_ref())
        })
        .collect::<Vec<_>>();

    if runtime_objects.is_empty() {
        return Ok(inputs.with_additional_native_inputs(native_inputs));
    }

    let archive = staging
        .stage_object_archive(LinkStaging::RUNTIME_OBJECT_ARCHIVE, target, runtime_objects, cancellation)
        .map_err(product_staging_error)?;

    Ok(inputs
        .with_additional_native_inputs(native_inputs)
        .with_runtime_object_archive(archive))
}

/// Merges each group of library bitcode into one module.
fn merged_library_bitcode(
    compilation: &Compilation,
    target: &CodegenTarget,
    groups: &[Vec<&SelectedNativePayload>],
    cancellation: &CancellationToken,
) -> Result<Vec<Arc<[u8]>>, ProductEmissionErrorKind> {
    compilation
        .state
        .fact_runtime
        .map_indexed(groups.len(), |index| {
            let group = groups[index].as_slice();

            if let [unit] = group {
                return Ok(Arc::clone(&unit.bytes));
            }

            let codegen = compilation
                .state
                .codegen
                .as_ref()
                .expect("selected library bitcode requires a code generation backend");

            let units = group.iter().map(|unit| unit.bytes.as_ref()).collect::<Vec<_>>();

            match codegen
                .merge_bitcode(target, &units, cancellation)
                .map_err(ProductEmissionErrorKind::LibraryBitcode)?
            {
                BackendBitcodeOptimizationOutcome::Complete(merged) => merged.read_shared().map_err(|error| {
                    ProductEmissionErrorKind::LibraryBitcode(CodegenFailure::ArtifactRead {
                        artifact: BackendArtifactKind::BackendBitcode,
                        operation: error.operation(),
                        kind: error.source().map_or(io::ErrorKind::Other, io::Error::kind),
                    })
                }),
                BackendBitcodeOptimizationOutcome::Cancelled => Err(ProductEmissionErrorKind::Cancelled),
            }
        })
        .map_err(ProductEmissionErrorKind::Query)?
        .into_iter()
        .collect()
}

/// Splits the selected bitcode into groups of one package each and keeps the selection order within a package.
fn bitcode_groups<'units>(
    units: &[&'units SelectedNativePayload],
    limit: usize,
) -> Vec<Vec<&'units SelectedNativePayload>> {
    let mut groups = Vec::<Vec<&SelectedNativePayload>>::new();

    for &unit in units {
        let open = groups
            .iter_mut()
            .rev()
            .find(|group| group[0].package == unit.package)
            .filter(|group| group.iter().map(|unit| unit.bytes.len()).sum::<usize>() + unit.bytes.len() <= limit);

        match open {
            Some(group) => group.push(unit),
            None => groups.push(vec![unit]),
        }
    }

    groups
}

pub(super) fn product_staging_error(error: LinkStagingError) -> ProductEmissionErrorKind {
    if error == LinkStagingError::Cancelled {
        ProductEmissionErrorKind::Cancelled
    } else {
        ProductEmissionErrorKind::Staging(error)
    }
}

#[expect(
    clippy::too_many_arguments,
    reason = "native packaging joins emission and staging plans, contributions, interface bundle, and optional linking"
)]
pub(super) fn package_native_implementation(
    compilation: &Compilation,
    plan: &EmissionPlan,
    staging: &LinkStaging,
    native: &NativeProductPlan,
    contributions: &bray_emitter::BackendContributionSet,
    interface: &InterfaceArtifact,
    bundle: &PackageInterfaceExportBundle,
    linking: Option<(&bray_linker::Linker, &bray_emitter::ProductLinkInputs)>,
    cancellation: &CancellationToken,
) -> Result<Vec<(ArtifactKind, PackageImplementationArtifact)>, ProductEmissionErrorKind> {
    let target = NativeTarget::ALL
        .into_iter()
        .find(|target| target.as_str() == native.target().profile().identity().as_str())
        .expect("native product target must be one of the toolchain's supported targets");

    let mut units = Vec::new();
    let mut primary_members = Vec::new();
    let mut opaque_keys = Vec::new();
    let mut primary_is_opaque = false;
    let mut primary_has_bitcode = false;
    let mut payloads = Vec::new();
    let mut unit_digests = BTreeMap::new();

    let wants_bitcode = plan.request().artifact(ArtifactKind::PackageNativeImplementation).is_some();

    let mut bitcode_units = Vec::new();
    let mut bitcode_payloads = Vec::new();
    let mut bitcode_members = Vec::new();
    let mut bitcode_is_opaque = false;

    let contributions: BTreeMap<_, _> = contributions
        .contributions()
        .iter()
        .map(|contribution| (contribution.id(), contribution))
        .collect();

    let mut mappings_by_unit = BTreeMap::new();

    for mapping in native.mappings() {
        mappings_by_unit.entry(mapping.unit()).or_insert(mapping);
    }

    for staged in staging.inputs() {
        let result = native_contribution_unit(plan, staged, contributions[staged.artifact()], native.native_links())?;

        let Some((key, unit, bytes)) = result else {
            continue;
        };

        let mapping = mappings_by_unit.get(&key).expect("staged native unit must have mappings");

        let unit = unit.with_statics(
            native
                .native_statics()
                .iter()
                .filter(|entry| {
                    mapping
                        .static_storages()
                        .iter()
                        .any(|storage| storage.defines_storage() && storage.host_name() == entry.symbol())
                })
                .cloned(),
        );

        let digest = unit.digest();

        if wants_bitcode && unit.kind() == NativeUnitKind::Bitcode {
            bitcode_members.push(staged.clone());

            if matches!(unit.summary(), NativeUnitSummary::Opaque { .. }) {
                bitcode_is_opaque = true;
            } else {
                bitcode_units.push(unit.clone());
                bitcode_payloads.push((digest.bytes(), Arc::clone(&bytes)));
            }
        }

        if plan
            .artifact(staged.artifact())
            .expect("staged native artifact must be planned")
            .role()
            != ArtifactRole::LinkInput
        {
            continue;
        }

        primary_members.push(staged.clone());
        primary_has_bitcode |= unit.kind() == NativeUnitKind::Bitcode;

        if matches!(unit.summary(), NativeUnitSummary::Opaque { .. }) {
            primary_is_opaque = true;
            opaque_keys.push(key);
        } else {
            units.push(unit);
            payloads.push((digest.bytes(), bytes));
            unit_digests.insert(key, digest);
        }
    }

    // An opaque member can refer to any member in its producer. Preserve a lazy archive
    // of the complete representation so the native linker can finish that unknown closure.
    let primary_archive = primary_is_opaque
        .then(|| {
            package_opaque_archive(
                compilation,
                plan,
                staging,
                &primary_members,
                linking,
                cancellation,
                &contributions,
            )
        })
        .transpose()?
        .map(|(unit, bytes)| (unit.with_statics(native.native_statics().iter().cloned()), bytes));

    if let Some((unit, bytes)) = &primary_archive {
        unit_digests.extend(opaque_keys.into_iter().map(|key| (key, unit.digest())));
        payloads.push((unit.digest().bytes(), Arc::clone(bytes)));
        units.push(unit.clone());
    }

    let producer = crate::compilation::product::native_producer_identity(
        native.backend().identity(),
        native.options(),
        bundle.implementation_configuration(),
        target,
    );

    let index = NativeArtifactIndex::try_new(target, producer, units, [])
        .expect("compiler-produced native unit set must form a valid index");

    let index = if primary_has_bitcode {
        index.with_bitcode_toolchain(native.backend().identity().toolchain_revision())
    } else {
        index
    };

    let index_bytes = match index.encode() {
        Ok(bytes) => bytes,
        Err(NativeIndexError::SizeLimitExceeded) => {
            return Err(ProductEmissionErrorKind::NativeIndexSizeLimitExceeded);
        }
        Err(error) => panic!("compiler-produced native index must encode: {error:?}"),
    };

    let bindings = native_bindings(compilation, native, bundle, target, &index, &unit_digests)?;

    let artifact = PackageImplementationArtifact::try_from_export_bundle_with_native(
        interface,
        bundle,
        &index_bytes,
        &payloads,
        &bindings,
        InterfaceValidationLimits::default(),
    )
    .map_err(ProductEmissionErrorKind::from)?;

    artifact
        .native_artifact()
        .expect("compiler-produced native package must authenticate before publication");

    let mut artifacts = Vec::new();

    if wants_bitcode {
        if bitcode_is_opaque {
            let (unit, bytes) = match primary_archive.filter(|_| primary_members == bitcode_members) {
                Some(archive) => archive,
                None => package_opaque_archive(
                    compilation,
                    plan,
                    staging,
                    &bitcode_members,
                    linking,
                    cancellation,
                    &contributions,
                )?,
            };

            bitcode_payloads.push((unit.digest().bytes(), bytes));
            bitcode_units.push(unit.with_statics(native.native_statics().iter().cloned()));
        }

        let index = NativeArtifactIndex::try_new(target, producer, bitcode_units, [])
            .expect("compiler-produced bitcode variant must form a valid index")
            .with_bitcode_toolchain(native.backend().identity().toolchain_revision());

        let bytes = index.encode().map_err(|error| match error {
            NativeIndexError::SizeLimitExceeded => ProductEmissionErrorKind::NativeIndexSizeLimitExceeded,
            error => panic!("compiler-produced bitcode index must encode: {error:?}"),
        })?;

        let bitcode = artifact
            .try_native_only_artifact(&[(NativeUnitKind::Bitcode, &bytes)], &bitcode_payloads)
            .map_err(ProductEmissionErrorKind::from)?;

        artifacts.push((ArtifactKind::PackageNativeImplementation, bitcode));
    }

    if plan.request().artifact(ArtifactKind::PackageImplementation).is_some() {
        artifacts.push((ArtifactKind::PackageImplementation, artifact));
    }

    Ok(artifacts)
}

fn package_opaque_archive(
    compilation: &Compilation,
    plan: &EmissionPlan,
    staging: &LinkStaging,
    members: &[StagedArtifact],
    linking: Option<(&bray_linker::Linker, &bray_emitter::ProductLinkInputs)>,
    cancellation: &CancellationToken,
    contributions: &BTreeMap<&bray_emitter::ArtifactId, &bray_emitter::ArtifactContribution>,
) -> Result<(NativeUnit, Arc<[u8]>), ProductEmissionErrorKind> {
    let (linker, inputs) = linking.ok_or(ProductEmissionErrorKind::MissingLinker)?;

    let archive = bray_emitter::construct_package_archive_plan(plan, staging, members, inputs, linker)
        .map_err(ProductEmissionErrorKind::LinkPlan)?;

    let outcome = compilation
        .link_product_with_cancellation(linker, &archive, cancellation)
        .map_err(ProductEmissionErrorKind::Query)?;

    match outcome.status() {
        bray_linker::LinkStatus::Complete(_) => {}
        bray_linker::LinkStatus::Cancelled => return Err(ProductEmissionErrorKind::Cancelled),
        bray_linker::LinkStatus::Failed(_) => return Err(ProductEmissionErrorKind::Link(outcome.into_diagnostics())),
    }

    let path = archive.outputs()[0].destination().path();

    let bytes = std::fs::read(path)
        .map_err(|error| ProductEmissionErrorKind::NativeRead { path: path.to_path_buf(), kind: error.kind() })?;

    let digest = NativeContentDigest::new(
        bray_base::sha256_reader(bytes.as_slice()).expect("hashing archive memory cannot fail"),
    );

    let member_units = members
        .iter()
        .map(|member| {
            contributions[member.artifact()]
                .native_unit()
                .expect("compiler-produced archive member must have native obligations")
        })
        .collect::<Vec<_>>();

    let summary = NativeUnitSummary::opaque_archive(
        member_units.iter().flat_map(|unit| unit.summary().defined_symbols()).cloned(),
        member_units.iter().flat_map(|unit| unit.summary().references()).cloned(),
    );

    Ok((
        NativeUnit::new(
            digest,
            NativeUnitKind::OpaqueArchive,
            summary,
            member_units.iter().flat_map(|unit| unit.native_links().iter().cloned()),
        ),
        Arc::from(bytes),
    ))
}

fn exact_native_binding_symbol(
    definitions: &[bray_native_artifact::NativeDefinition],
    object_name: &str,
) -> Option<NonEmptySharedStr> {
    // NativeUnit canonicalization orders names lexically before ordinal identities.
    let position = definitions
        .partition_point(|definition| definition.symbol().identity().name().is_some_and(|name| name < object_name));

    let definition = definitions.get(position)?;

    let NativeSymbolIdentity::Name(name) = definition.symbol().identity() else {
        return None;
    };

    (name.as_str() == object_name).then(|| name.clone())
}

fn native_bindings(
    compilation: &Compilation,
    native: &NativeProductPlan,
    bundle: &PackageInterfaceExportBundle,
    target: NativeTarget,
    index: &NativeArtifactIndex,
    unit_digests: &BTreeMap<CodegenUnitKey, NativeContentDigest>,
) -> Result<Vec<InterfaceNativeBinding>, ProductEmissionErrorKind> {
    let graph = compilation.symbol_graph().map_err(ProductEmissionErrorKind::Query)?;

    let mut bindings = Vec::new();

    for mappings in native.mappings() {
        let Some(&digest) = unit_digests.get(mappings.unit()) else {
            continue;
        };

        let unit_position = index
            .units()
            .binary_search_by_key(&digest, NativeUnit::digest)
            .expect("indexed unit must be present for every native mapping");

        let unit = &index.units()[unit_position];

        for mapping in mappings.symbols() {
            if !mapping.defines_in(mappings.unit()) {
                continue;
            }

            let CodegenSymbolKey::Instance(instance) = mapping.key() else {
                continue;
            };

            if instance.specialization() != &CodegenSpecialization::NonGeneric
                || !instance.witnesses().is_empty()
                || instance.contextual_self_witness().is_some()
            {
                continue;
            }

            let bray_ir::MirUnitKey::Bound(bound) = instance.template() else {
                continue;
            };

            // Nested callables have native symbols but no independent interface declaration.
            // Binding them to their lexical owner would replace that declaration's implementation.
            if bound.kind() != bray_bound_tree::BoundUnitKind::CallableBody {
                continue;
            }

            let external = match bound.declared_owner().data() {
                SymbolKeyData::External(external) => {
                    // The binding key owns the external identity after this graph borrow ends.
                    external.clone()
                }
                SymbolKeyData::SourceDeclaration { .. } | SymbolKeyData::Synthesized(_) => {
                    let symbol = graph
                        .symbol_for_key(bound.declared_owner())
                        .expect("emitted source declaration must belong to the loaded symbol graph");

                    crate::compilation::export::external_symbol_key(graph, compilation.package_identity(), symbol)
                        .map_err(ProductEmissionErrorKind::PackageInterface)?
                }
                _ => continue,
            };

            let Some(owner) = bundle.surface().symbol_by_external_key(&external) else {
                continue;
            };

            let object_name = target.object_symbol_name(mapping.name().as_str());

            let symbol = match unit.summary() {
                NativeUnitSummary::Exact { definitions, .. } => {
                    exact_native_binding_symbol(definitions, object_name.as_ref())
                }
                NativeUnitSummary::Opaque { .. } | NativeUnitSummary::LazyArchive { .. } => {
                    NonEmptySharedStr::try_new(object_name.as_ref())
                }
            };

            let Some(symbol) = symbol else {
                continue;
            };

            // The binding key owns the configuration after the export bundle is released.
            let configuration = bundle.implementation_configuration().clone();

            let key = PackageImplementationSpecializationKey::new(
                ImplementationExternalSymbolIdentity::new(&external),
                [],
                [],
                configuration,
                CURRENT_TEMPLATE_SCHEMA_REVISION,
                bundle.surface().dependencies().iter().cloned(),
            );

            bindings.push(
                InterfaceNativeBinding::new(owner, key, *native.options(), digest.bytes(), symbol)
                    .with_lane_requirements(native.native_lane_requirements(instance).iter().copied()),
            );
        }
    }

    Ok(bindings)
}

type NativeContributionUnit = (CodegenUnitKey, NativeUnit, Arc<[u8]>);

fn native_contribution_unit(
    plan: &EmissionPlan,
    staged: &StagedArtifact,
    contribution: &bray_emitter::ArtifactContribution,
    native_links: &[bray_symbols::NativeLinkRequirement],
) -> Result<Option<NativeContributionUnit>, ProductEmissionErrorKind> {
    let planned = plan
        .artifact(staged.artifact())
        .expect("staged native input must belong to the immutable emission plan");

    let Some(artifact) = planned.producer().backend_artifact() else {
        return Ok(None);
    };

    if !matches!(
        artifact.kind(),
        BackendArtifactKind::RelocatableObject | BackendArtifactKind::BackendBitcode
    ) {
        return Ok(None);
    }

    let unit = contribution
        .native_unit()
        .expect("compiler-produced native contribution must carry final-byte obligations");

    let bytes = contribution
        .content()
        .read_shared()
        .map_err(|error| ProductEmissionErrorKind::NativeRead {
            path: staged.path().to_path_buf(),
            kind: error.source().map_or(io::ErrorKind::Other, io::Error::kind),
        })?;

    // The index retains shared summary arrays after the contribution set is released.
    let unit = NativeUnit::new(
        unit.digest(),
        unit.kind(),
        unit.summary().clone(),
        unit.native_links().iter().chain(native_links).cloned(),
    );

    Ok(Some((artifact.unit().clone(), unit, bytes)))
}

#[cfg(test)]
mod tests {
    use bray_base::NonEmptySharedStr;
    use bray_native_artifact::{
        NativeContentDigest, NativeDefinition, NativeDefinitionSelection, NativeUnit, NativeUnitKind, NativeUnitSummary,
    };
    use bray_symbols::{
        NativeSymbolBinding, NativeSymbolContract, NativeSymbolIdentity, NativeSymbolPresence, PackageIdentity,
    };

    use super::{bitcode_groups, exact_native_binding_symbol};
    use crate::compilation::product::codegen::reuse::SelectedNativePayload;

    #[test]
    fn bitcode_groups_keep_packages_apart_and_respect_the_limit() {
        let unit = |package: &str, name: u8, length: usize| SelectedNativePayload {
            package: PackageIdentity::try_new(package).expect("fixture package identity must be valid"),
            digest: NativeContentDigest::new([name; 32]),
            kind: NativeUnitKind::Bitcode,
            bytes: vec![name; length].into(),
            native_links: [].into(),
        };

        let units = [
            unit("std", 1, 6),
            unit("other", 2, 3),
            unit("std", 3, 4),
            unit("std", 4, 1),
            unit("other", 5, 3),
            unit("std", 6, 20),
            unit("std", 7, 1),
        ];

        let groups = bitcode_groups(&units.iter().collect::<Vec<_>>(), 10)
            .into_iter()
            .map(|group| group.into_iter().map(|unit| unit.bytes[0]).collect::<Vec<_>>())
            .collect::<Vec<_>>();

        // A unit above the limit stays alone, and a new group follows a full one.
        assert_eq!(groups, [vec![1, 3], vec![2, 5], vec![4], vec![6], vec![7]]);
    }

    #[test]
    fn anonymous_native_symbols_do_not_bind_the_enclosing_declaration() {
        use bray_codegen::CodeGenerator;

        use bray_package_interface::{
            InterfaceLanguageRevision, InterfaceProductIdentity, InterfaceProductKind, PackageInterfaceIdentity,
        };

        use std::sync::Arc;

        let backend = Arc::new(
            bray_codegen_llvm::LlvmCodeGenerator::try_new().expect("fixture llvm code generator must be valid"),
        );

        let registry = bray_codegen::CodeGeneratorRegistry::try_new([Arc::clone(&backend) as Arc<dyn CodeGenerator>])
            .expect("fixture code generator registry must be valid");

        let codegen = bray_codegen::CodegenConfiguration::try_new(registry, backend.identity().clone())
            .expect("fixture codegen configuration must be valid");

        let package = crate::test_support::package_identity();

        let identity = PackageInterfaceIdentity::try_new(
            package.clone(),
            crate::test_support::package_version(),
            InterfaceProductIdentity::try_new("library").expect("fixture interface product identity must be valid"),
            InterfaceProductKind::Library,
            "public",
        )
        .expect("fixture package interface identity must be valid");

        let source = r#"
            module app;
            func exported() -> i32 {
                let first = lambda() -> i32 { return 1; };
                let second = lambda(pos value: i32) -> i32 { return value; };
                return second(first());
            }
        "#;

        let compilation = crate::Compilation::load_with_codegen(
            crate::CompilationRequest::with_options(
                package.clone(),
                vec![crate::test_support::source_input(source, 0)],
                crate::CompilationOptions::new(
                    crate::WorkerBudget::serial(),
                    bray_symbols::ProductKind::Library,
                    crate::SelectedTarget::baseline(),
                ),
            )
            .with_package_interface_export(crate::PackageInterfaceExportRequest::new(
                identity,
                InterfaceLanguageRevision::new(0),
            )),
            codegen,
        )
        .expect("fixture compilation must load for code generation");

        let native = compilation
            .native_product_plan(
                bray_symbols::ProductIdentity::try_new(package, "library")
                    .expect("fixture product identity must be valid"),
                crate::BuildConfiguration::Development,
                None,
                [],
                None,
            )
            .expect("fixture product must reach native planning");

        let bundle = compilation
            .package_interface_export_bundle()
            .expect("fixture `package_interface_export_bundle` call must succeed")
            .as_ref()
            .expect("fixture optional value must be present");

        let target = bray_target::NativeTarget::for_identity(native.target().identity())
            .expect("fixture `bray_target::NativeTarget::for_identity` call must succeed");

        let mut digests = std::collections::BTreeMap::new();
        let mut units = Vec::new();
        let mut symbols = 0;

        for (ordinal, mappings) in native.mappings().iter().enumerate() {
            let mut bytes = [0; 32];

            bytes[..8].copy_from_slice(
                &u64::try_from(ordinal)
                    .expect("fixture value must fit the requested representation")
                    .to_le_bytes(),
            );

            let digest = NativeContentDigest::new(bytes);

            digests.insert(mappings.unit().clone(), digest);

            let definitions = mappings
                .symbols()
                .iter()
                .filter(|mapping| mapping.defines_in(mappings.unit()))
                .map(|mapping| {
                    symbols += 1;

                    definition(
                        target.object_symbol_name(mapping.name().as_str()).as_ref(),
                        None,
                        NativeDefinitionSelection::Ordinary,
                    )
                })
                .collect();

            units.push(NativeUnit::new(
                digest,
                NativeUnitKind::Object,
                NativeUnitSummary::Exact {
                    definitions,
                    references: [].into(),
                    roots: [].into(),
                },
                [],
            ));
        }

        assert!(symbols >= 3, "the native plan must retain both local callable definitions");

        let index =
            bray_native_artifact::NativeArtifactIndex::try_new(target, NativeContentDigest::new([255; 32]), units, [])
                .expect("fixture native artifact index must be valid");

        let bindings = super::native_bindings(&compilation, &native, bundle, target, &index, &digests)
            .expect("fixture `super::native_bindings` call must succeed");

        assert_eq!(bindings.len(), 1, "only the declared exported function has a package binding");
    }

    #[test]
    fn exact_binding_names_ignore_versions_and_selection_and_skip_ordinals() {
        let unit = exact_unit([
            NativeDefinition::new(
                NativeSymbolContract::new(
                    NativeSymbolIdentity::Ordinal(17),
                    None,
                    NativeSymbolBinding::Strong,
                    NativeSymbolPresence::Required,
                ),
                NativeDefinitionSelection::Ordinary,
            ),
            definition("zeta", None, NativeDefinitionSelection::Ordinary),
            definition("beta", Some("V2"), NativeDefinitionSelection::Ordinary),
            definition("alpha", None, NativeDefinitionSelection::Ordinary),
            definition("beta", Some("V1"), NativeDefinitionSelection::Fallback),
        ]);

        let NativeUnitSummary::Exact { definitions, .. } = unit.summary() else {
            panic!("test unit must have exact definitions");
        };

        for candidate in ["", "17", "aardvark", "alpha", "beta", "delta", "zeta", "zz"] {
            let expected = definitions.iter().find_map(|definition| {
                let name = definition.symbol().identity().name()?;

                (name == candidate).then(|| name.to_owned())
            });

            assert_eq!(
                exact_native_binding_symbol(definitions, candidate).map(|name| name.as_str().to_owned()),
                expected,
                "binding lookup must preserve name-only semantics for {candidate:?}",
            );
        }

        assert!(exact_native_binding_symbol(&[], "alpha").is_none());
    }

    #[test]
    fn exact_binding_names_cover_large_mandatory_units_without_copying_names() {
        let unit = exact_unit(
            (0..10_000)
                .rev()
                .map(|index| definition(&format!("entry_{index:05}"), None, NativeDefinitionSelection::Ordinary)),
        );

        let NativeUnitSummary::Exact { definitions, .. } = unit.summary() else {
            panic!("test unit must have exact definitions");
        };

        for definition in definitions.iter() {
            let expected = definition.symbol().identity().name().expect("test definition must have a name");

            let actual = exact_native_binding_symbol(definitions, expected)
                .expect("every named definition in the mandatory unit must resolve");

            assert_eq!(actual.as_str(), expected);
            assert_eq!(actual.as_str().as_ptr(), expected.as_ptr());
        }

        assert!(exact_native_binding_symbol(definitions, "entry_10000").is_none());
    }

    fn definition(name: &str, version: Option<&str>, selection: NativeDefinitionSelection) -> NativeDefinition {
        NativeDefinition::new(
            NativeSymbolContract::new(
                NativeSymbolIdentity::Name(shared_name(name)),
                version.map(shared_name),
                NativeSymbolBinding::Weak,
                NativeSymbolPresence::Required,
            ),
            selection,
        )
    }

    fn shared_name(name: &str) -> NonEmptySharedStr {
        NonEmptySharedStr::try_new(name).expect("test native name must be nonempty")
    }

    fn exact_unit(definitions: impl IntoIterator<Item = NativeDefinition>) -> NativeUnit {
        NativeUnit::new(
            NativeContentDigest::new([0; 32]),
            NativeUnitKind::Object,
            NativeUnitSummary::Exact {
                definitions: definitions.into_iter().collect(),
                references: [].into(),
                roots: [].into(),
            },
            [],
        )
    }
}
