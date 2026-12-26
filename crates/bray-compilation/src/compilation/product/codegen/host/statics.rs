use std::collections::{BTreeMap, BTreeSet};

use bray_codegen::{
    CodegenLinkage, CodegenMappings, CodegenProductHostMapping, CodegenProductHostStatic, CodegenTarget,
};
use bray_runtime_interface::{BinarySymbolName, ExecutableHostContract, RuntimeRoleImplementation};
use bray_symbols::{ProductIdentity, ProductKind};

use super::super::super::super::Compilation;
use super::super::error::NativeProductPlanningError;
use super::roles::requires_native_product_host;

impl Compilation {
    #[expect(
        clippy::too_many_arguments,
        reason = "product residency combines source and native storage with the selected host role implementations"
    )]
    pub(in super::super) fn codegen_product_host_mapping(
        &self,
        product: &ProductIdentity,
        mappings: &[CodegenMappings],
        entries: &[super::super::super::realization::ProductStaticHostEntry],
        native_statics: &[bray_native_artifact::NativeStatic],
        executable_host: Option<&ExecutableHostContract>,
        mut runtime_dependencies: BTreeMap<
            bray_runtime_abi::NativeStaticIdentity,
            Vec<bray_runtime_abi::NativeStaticIdentity>,
        >,
        records_start: bool,
        target: &CodegenTarget,
    ) -> Result<Option<CodegenProductHostMapping>, NativeProductPlanningError> {
        let foreign_entry = mappings.iter().flat_map(CodegenMappings::symbols).any(|symbol| {
            symbol.native_entry().is_some_and(|entry| {
                matches!(
                    entry.kind(),
                    bray_runtime_interface::NativeEntryKind::ForeignCallback
                        | bray_runtime_interface::NativeEntryKind::ThreadCallback
                )
            })
        });

        let publishes_value = mappings.iter().flat_map(CodegenMappings::symbols).any(|symbol| {
            let bray_codegen::CodegenSymbolKey::Runtime(runtime) = symbol.key() else {
                return false;
            };

            requires_native_product_host(runtime.role())
                && !executable_host
                    .and_then(|host| host.role_binding(runtime.role()))
                    .is_some_and(|binding| binding.implementation() == RuntimeRoleImplementation::CompilerLowering)
        });

        if entries.is_empty() && native_statics.is_empty() && !foreign_entry && !publishes_value && !records_start {
            return Ok(None);
        }

        let owner = mappings
            .iter()
            .find(|mapping| {
                mapping
                    .static_storages()
                    .iter()
                    .any(bray_codegen::CodegenStaticStorageMapping::defines_storage)
            })
            .or_else(|| mappings.first())
            .map(CodegenMappings::unit)
            .expect("product host entries require an emitted host or static unit");

        let mut realizations = BTreeMap::new();

        for mapping in mappings.iter().flat_map(CodegenMappings::static_storages) {
            if let Some(previous) = realizations.insert(mapping.instance(), mapping)
                && previous.symbol() != mapping.symbol()
            {
                panic!(
                    "static {:?} must have one emitted symbol, found {:?} and {:?}",
                    mapping.instance(),
                    previous.symbol(),
                    mapping.symbol()
                );
            }
        }

        let descriptor_symbol = BinarySymbolName::try_new(bray_codegen::LINKED_PRODUCT_HOST_SYMBOL)
            .expect("linked product descriptor symbol must be valid");

        let control_symbol = super::super::super::realization::generated_symbol_name(
            target,
            CodegenLinkage::LinkOnce,
            "product_host_control",
            product,
        )?;

        let identity = bray_runtime_abi::NativeProductIdentity::new(
            super::super::super::realization::generated_identity("product_host", product),
        );

        let mut statics = entries
            .iter()
            .enumerate()
            .map(|(order, entry)| {
                let mapping = realizations
                    .get(entry.key())
                    .expect("retained source static must have its emitted storage mapping");

                let host_symbol = BinarySymbolName::try_new(mapping.host_name())
                    .expect("emitted static host symbol must be a valid binary name");

                let identity = bray_runtime_abi::NativeStaticIdentity::new(
                    super::super::super::realization::generated_identity("static_host", entry.key()),
                );

                let dependencies = entry
                    .dependencies()
                    .iter()
                    .map(|dependency| static_dependency_identity(dependency, native_statics));

                let order = u64::try_from(order).expect("retained static ordinal must fit the native host ABI");

                CodegenProductHostStatic::new(host_symbol, identity, entry.key().duration(), order, dependencies)
            })
            .collect::<Vec<_>>();

        statics.extend(native_statics.iter().map(|entry| {
            CodegenProductHostStatic::new(
                BinarySymbolName::try_new(entry.symbol()).expect("validated native static symbol must be valid"),
                bray_runtime_abi::NativeStaticIdentity::new(entry.identity()),
                entry.duration(),
                0,
                entry
                    .dependencies()
                    .iter()
                    .copied()
                    .map(bray_runtime_abi::NativeStaticIdentity::new),
            )
        }));

        let key_inputs = entries
            .iter()
            .map(|entry| {
                (
                    bray_runtime_abi::NativeStaticIdentity::new(super::super::super::realization::generated_identity(
                        "static_host",
                        entry.key(),
                    )),
                    entry.order_key(),
                )
            })
            .chain(
                native_statics
                    .iter()
                    .map(|entry| (bray_runtime_abi::NativeStaticIdentity::new(entry.identity()), entry.order_key())),
            );

        let mut order_keys = BTreeMap::new();

        for (identity, key) in key_inputs {
            if let Some(previous) = order_keys.insert(identity, key)
                && previous != key
            {
                return Err(NativeProductPlanningError::NativeResolution(
                    bray_native_artifact::NativeResolutionError::ConflictingStatic(identity.bytes()),
                ));
            }
        }

        for entry in entries {
            let identity = bray_runtime_abi::NativeStaticIdentity::new(
                super::super::super::realization::generated_identity("static_host", entry.key()),
            );

            runtime_dependencies.entry(identity).or_default().extend(
                entry
                    .runtime_dependencies()
                    .iter()
                    .map(|provider| static_dependency_identity(provider, native_statics)),
            );
        }

        let statics = order_product_statics(statics, &order_keys, &runtime_dependencies)
            .map_err(NativeProductPlanningError::NativeResolution)?;

        let unattached = executable_host.is_some_and(|host| {
            host.requirements()
                .requires_role(bray_runtime_interface::RuntimeAbiRole::UnattachedStaticControl)
        });

        // The product mapping owns the Arc-backed unit identity after preparation returns.
        Ok(Some(
            CodegenProductHostMapping::try_new(owner.clone(), identity, descriptor_symbol, control_symbol, statics)
                .expect("ordered static host contributions must form a valid product mapping")
                .with_unattached_statics(unattached)
                .with_start_record(records_start),
        ))
    }
}

pub(in super::super) fn native_static_host_entries(
    kind: ProductKind,
    native_statics: &[bray_native_artifact::NativeStatic],
    source_statics: &[super::super::super::realization::ProductStaticHostEntry],
    runtime_dependencies: &BTreeMap<
        bray_runtime_abi::NativeStaticIdentity,
        Vec<bray_runtime_abi::NativeStaticIdentity>,
    >,
) -> Vec<bray_native_artifact::NativeStatic> {
    let contributions = native_statics
        .iter()
        .map(|entry| (entry.identity(), entry))
        .collect::<BTreeMap<_, _>>();

    let retained = bray_base::transitive_dependencies(
        native_statics
            .iter()
            .filter(|entry| kind == ProductKind::Library || entry.requires_host())
            .map(bray_native_artifact::NativeStatic::identity)
            .chain(
                source_statics
                    .iter()
                    .flat_map(|entry| entry.dependencies().iter().chain(entry.runtime_dependencies()))
                    .map(|key| static_dependency_identity(key, native_statics).bytes()),
            ),
        |identity| {
            contributions
                .get(identity)
                .into_iter()
                .flat_map(|entry| entry.dependencies())
                .copied()
                .chain(
                    runtime_dependencies
                        .get(&bray_runtime_abi::NativeStaticIdentity::new(*identity))
                        .into_iter()
                        .flatten()
                        .map(|identity| identity.bytes()),
                )
        },
    );

    native_statics
        .iter()
        .filter(|entry| retained.contains(&entry.identity()))
        .cloned()
        .collect()
}

fn static_dependency_identity(
    key: &bray_codegen::CodegenStaticInstanceKey,
    native_statics: &[bray_native_artifact::NativeStatic],
) -> bray_runtime_abi::NativeStaticIdentity {
    let identity = native_statics
        .iter()
        .find(|entry| entry.order_key() == key.order_key() && entry.duration() == key.duration())
        .map_or_else(
            || super::super::super::realization::generated_identity("static_host", key),
            bray_native_artifact::NativeStatic::identity,
        );

    bray_runtime_abi::NativeStaticIdentity::new(identity)
}

pub(in super::super) fn native_runtime_static_dependencies(
    selected: &bray_native_artifact::NativeUnitSelection,
    runtime: Option<&bray_runtime_interface::RuntimeArtifactPlan>,
    target: &CodegenTarget,
) -> BTreeMap<bray_runtime_abi::NativeStaticIdentity, Vec<bray_runtime_abi::NativeStaticIdentity>> {
    let providers = runtime
        .into_iter()
        .flat_map(|runtime| runtime.native_index().units())
        .flat_map(bray_native_artifact::NativeUnit::statics)
        .map(bray_native_artifact::NativeStatic::identity)
        .collect::<BTreeSet<_>>();

    let target = bray_target::NativeTarget::for_identity(target.identity())
        .expect("native static hosting requires a native target");

    selected
        .statics()
        .iter()
        // A trivial static has no lifecycle that can call these providers. Native
        // unit references may also belong to functions co-emitted with its data.
        .filter(|entry| entry.requires_host())
        .filter_map(|entry| {
            let symbol = super::super::link::required_native_symbol(&target, entry.symbol());

            let accesses = selected
                .static_accesses(&symbol)
                .expect("retained native static must publish its access summary");

            let dependencies = accesses
                .iter()
                .copied()
                .filter(|provider| *provider != entry.identity() && providers.contains(provider))
                .map(bray_runtime_abi::NativeStaticIdentity::new)
                .collect::<Vec<_>>();

            (!dependencies.is_empty())
                .then(|| (bray_runtime_abi::NativeStaticIdentity::new(entry.identity()), dependencies))
        })
        .collect()
}

fn order_product_statics(
    entries: Vec<CodegenProductHostStatic>,
    order_keys: &BTreeMap<bray_runtime_abi::NativeStaticIdentity, &[u8]>,
    runtime_dependencies: &BTreeMap<
        bray_runtime_abi::NativeStaticIdentity,
        Vec<bray_runtime_abi::NativeStaticIdentity>,
    >,
) -> Result<Vec<CodegenProductHostStatic>, bray_native_artifact::NativeResolutionError> {
    use bray_native_artifact::NativeResolutionError as Error;

    let mut unique = BTreeMap::<_, CodegenProductHostStatic>::new();
    let mut order_identities = BTreeMap::new();

    for entry in entries {
        if let Some(previous) = unique.get(&entry.identity())
            && (previous.host_symbol() != entry.host_symbol()
                || previous.duration() != entry.duration()
                || previous.dependencies() != entry.dependencies())
        {
            return Err(Error::ConflictingStatic(entry.identity().bytes()));
        }

        if let Some(previous) = order_identities.insert(order_keys[&entry.identity()], entry.identity())
            && previous != entry.identity()
        {
            return Err(Error::AmbiguousStaticOrder {
                first: previous.bytes(),
                second: entry.identity().bytes(),
            });
        }

        unique.insert(entry.identity(), entry);
    }

    for entry in unique.values() {
        for provider in entry
            .dependencies()
            .iter()
            .chain(runtime_dependencies.get(&entry.identity()).into_iter().flatten())
        {
            assert!(
                unique.contains_key(provider),
                "resolved static lifecycle provider {provider:?} must have a product host entry"
            );
        }
    }

    let dependencies = unique
        .iter()
        .map(|(identity, entry)| {
            (
                *identity,
                entry
                    .dependencies()
                    .iter()
                    .copied()
                    .chain(runtime_dependencies.get(identity).into_iter().flatten().copied())
                    .collect::<BTreeSet<_>>()
                    .into_iter()
                    .collect::<Vec<_>>(),
            )
        })
        .collect();

    let ordered = super::super::super::structural_order::dependency_order(&dependencies, order_keys)
        .map_err(|cycle| Error::StaticLifecycleCycle(cycle.into_iter().map(|identity| identity.bytes()).collect()))?;

    Ok(ordered
        .into_iter()
        .enumerate()
        .map(|(order, identity)| {
            let entry = unique.remove(&identity).expect("ordered static must have an entry");

            CodegenProductHostStatic::new(
                entry.host_symbol().clone(),
                entry.identity(),
                entry.duration(),
                u64::try_from(order).expect("static count must fit u64"),
                entry.dependencies().iter().copied(),
            )
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::order_product_statics;
    use bray_codegen::CodegenProductHostStatic;
    use bray_native_artifact::NativeResolutionError;
    use bray_runtime_abi::NativeStaticIdentity;
    use bray_runtime_interface::BinarySymbolName;
    use bray_symbols::StaticStorageDuration;
    use std::collections::BTreeMap;

    fn entry(id: u8, dependencies: &[u8]) -> CodegenProductHostStatic {
        CodegenProductHostStatic::new(
            BinarySymbolName::try_new(format!("static_{id}")).expect("fixture binary symbol name must be valid"),
            NativeStaticIdentity::new([id; 32]),
            StaticStorageDuration::Product,
            0,
            dependencies.iter().map(|id| NativeStaticIdentity::new([*id; 32])),
        )
    }

    #[test]
    fn native_hosts_keep_lifecycle_providers_without_hosting_unrelated_plain_storage() {
        let entry = |identity: u8, requires_host: bool, dependencies: Vec<[u8; 32]>| {
            bray_native_artifact::NativeStatic::new(
                bray_base::NonEmptySharedStr::try_new(format!("host_{identity}"))
                    .expect("fixture non empty shared str must be valid"),
                [identity; 32],
                vec![identity].into(),
                StaticStorageDuration::Product,
                dependencies,
                requires_host,
            )
        };

        let statics = [
            entry(1, true, vec![[2; 32]]),
            entry(2, false, vec![]),
            entry(3, false, vec![]),
        ];

        assert_eq!(
            super::native_static_host_entries(bray_symbols::ProductKind::Executable, &statics, &[], &BTreeMap::new()),
            statics[..2]
        );

        assert_eq!(
            super::native_static_host_entries(bray_symbols::ProductKind::Test, &statics, &[], &BTreeMap::new()),
            statics[..2]
        );

        assert_eq!(
            super::native_static_host_entries(bray_symbols::ProductKind::Library, &statics, &[], &BTreeMap::new()),
            statics
        );

        assert!(
            super::native_static_host_entries(
                bray_symbols::ProductKind::Executable,
                &statics[1..],
                &[],
                &BTreeMap::new(),
            )
            .is_empty()
        );
    }

    #[test]
    fn imported_cleanup_retains_and_orders_runtime_providers_without_changing_portable_records() {
        let consumer = bray_native_artifact::NativeStatic::new(
            bray_base::NonEmptySharedStr::try_new("consumer").expect("fixture non empty shared str must be valid"),
            [2; 32],
            vec![2].into(),
            StaticStorageDuration::Product,
            [],
            true,
        );

        let provider = bray_native_artifact::NativeStatic::new(
            bray_base::NonEmptySharedStr::try_new("provider").expect("fixture non empty shared str must be valid"),
            [1; 32],
            vec![1].into(),
            StaticStorageDuration::Product,
            [],
            false,
        );

        let first = NativeStaticIdentity::new([1; 32]);
        let second = NativeStaticIdentity::new([2; 32]);
        let dependencies = BTreeMap::from([(second, vec![first])]);
        let statics = [provider, consumer];

        let retained =
            super::native_static_host_entries(bray_symbols::ProductKind::Executable, &statics, &[], &dependencies);

        assert_eq!(retained, statics);

        let keys = BTreeMap::from([(first, b"a".as_slice()), (second, b"b".as_slice())]);

        let ordered = order_product_statics(vec![entry(1, &[]), entry(2, &[])], &keys, &dependencies)
            .expect("fixture `order_product_statics` call must succeed");

        assert_eq!(
            ordered.iter().map(CodegenProductHostStatic::identity).collect::<Vec<_>>(),
            [second, first]
        );

        assert!(ordered.iter().all(|entry| entry.dependencies().is_empty()));
    }

    #[test]
    #[should_panic(expected = "must have a product host entry")]
    fn product_host_requires_the_resolved_static_closure() {
        let first = NativeStaticIdentity::new([1; 32]);
        let keys = BTreeMap::from([(first, b"a".as_slice())]);
        let _ = order_product_statics(vec![entry(1, &[2])], &keys, &BTreeMap::new());
    }

    #[test]
    fn imported_lifecycle_dependencies_are_validated_before_ordering() {
        let first = NativeStaticIdentity::new([1; 32]);
        let second = NativeStaticIdentity::new([2; 32]);
        let keys = BTreeMap::from([(first, b"a".as_slice()), (second, b"b".as_slice())]);

        assert!(matches!(
            order_product_statics(vec![entry(1, &[2]), entry(2, &[1])], &keys, &BTreeMap::new()),
            Err(NativeResolutionError::StaticLifecycleCycle(_))
        ));

        assert!(matches!(
            order_product_statics(vec![entry(1, &[]), entry(1, &[2]), entry(2, &[])], &keys, &BTreeMap::new()),
            Err(NativeResolutionError::ConflictingStatic(_))
        ));

        let same_key = BTreeMap::from([(first, b"a".as_slice()), (second, b"a".as_slice())]);

        assert!(matches!(
            order_product_statics(vec![entry(1, &[]), entry(2, &[])], &same_key, &BTreeMap::new()),
            Err(NativeResolutionError::AmbiguousStaticOrder { .. })
        ));

        let ordered =
            order_product_statics(vec![entry(1, &[]), entry(1, &[]), entry(2, &[1])], &keys, &BTreeMap::new())
                .expect("fixture `order_product_statics` call must succeed");

        assert_eq!(
            ordered.iter().map(CodegenProductHostStatic::identity).collect::<Vec<_>>(),
            [second, first]
        );
    }
}
