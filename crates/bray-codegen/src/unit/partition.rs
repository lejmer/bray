use std::collections::{BTreeMap, BTreeSet};
use std::hash::{Hash, Hasher};
use std::sync::Arc;

use bray_base::StableDigestHasher;

use super::group::unit_groups;
use super::model::UnitMember;
use super::placement::unit_placements;
use super::{
    CodegenDefinitionVisibility, CodegenInstance, CodegenInstanceDependencyKind, CodegenInstanceKey,
    CodegenPartitionCompatibility, CodegenPartitionPolicy, CodegenReachability, CodegenUnit, CodegenUnitBuildError,
    CodegenWork,
};
use crate::CodegenLinkage;

/// Partitions a closed reachable graph using deterministic dependency and MIR structure.
pub fn partition_codegen_units(
    policy: CodegenPartitionPolicy,
    reachability: &CodegenReachability,
    compatibility: impl Fn(&CodegenInstance) -> Option<CodegenPartitionCompatibility>,
    mir_content_identity: impl Fn(&bray_ir::MirUnit) -> [u8; 32],
) -> Result<Arc<[CodegenUnit]>, CodegenPartitionError> {
    let graph = PartitionGraph::try_new(policy, reachability, compatibility)?;

    let mut groups = unit_groups(&graph)
        .into_values()
        .map(|members| PartitionGroup::new(&graph, members))
        .collect::<Vec<_>>();

    groups.sort_unstable_by(|left, right| {
        left.target
            .cmp(right.target)
            .then_with(|| left.dependencies.cmp(&right.dependencies))
            .then_with(|| left.anchor.cmp(&right.anchor))
            .then_with(|| {
                graph.instances[left.members[0]]
                    .key()
                    .cmp(graph.instances[right.members[0]].key())
            })
    });

    let memberships = pack_groups(policy, groups);

    unit_placements(&graph, &memberships)
        .into_iter()
        .map(|members| {
            CodegenUnit::try_from_partition(
                policy,
                members.into_iter().map(|(member, placement)| UnitMember {
                    // The unit owns its payloads after the reachability graph is released.
                    instance: graph.instances[member].clone(),
                    compatibility: graph.classes[member].clone(),
                    placement,
                }),
                true,
                &mir_content_identity,
            )
            .map_err(CodegenPartitionError::InvalidUnit)
        })
        .collect()
}

/// Packs ordered groups into units and returns the definitions of each unit.
fn pack_groups(policy: CodegenPartitionPolicy, groups: Vec<PartitionGroup<'_>>) -> Vec<Vec<usize>> {
    let mut units = Vec::new();
    let mut current: Option<PartitionGroup<'_>> = None;

    for group in groups {
        let previous = current.take_if(|unit| {
            unit.target != group.target
                || unit.dependencies != group.dependencies
                || group.independent_publication
                || unit.work.saturating_add(group.work) > policy.upper_bound()
        });

        units.extend(previous.map(|unit| unit.members));

        if group.independent_publication || group.work > policy.upper_bound() {
            units.push(group.members);
            continue;
        }

        let ends_unit = is_content_boundary(policy, group.anchor, group.work);

        let unit = match current.take() {
            Some(mut unit) => {
                unit.members.extend(group.members);
                unit.work = unit.work.saturating_add(group.work);

                unit
            }
            None => group,
        };

        if ends_unit && unit.work >= policy.lower_bound() {
            units.push(unit.members);
        } else {
            current = Some(unit);
        }
    }

    units.extend(current.map(|unit| unit.members));

    units
}

/// The definitions of a product and how they depend on each other, addressed by their position.
pub(super) struct PartitionGraph<'a> {
    pub(super) policy: CodegenPartitionPolicy,
    pub(super) instances: &'a [CodegenInstance],
    pub(super) classes: Vec<CodegenPartitionCompatibility>,
    pub(super) work: Vec<CodegenWork>,
    /// The definitions that each definition refers to. References outside the product are absent.
    pub(super) dependencies: Vec<Vec<(CodegenInstanceDependencyKind, usize)>>,
    /// The definitions that something other than another definition needs.
    pub(super) roots: BTreeSet<usize>,
}

impl<'a> PartitionGraph<'a> {
    pub(super) fn try_new(
        policy: CodegenPartitionPolicy,
        reachability: &'a CodegenReachability,
        compatibility: impl Fn(&CodegenInstance) -> Option<CodegenPartitionCompatibility>,
    ) -> Result<Self, CodegenPartitionError> {
        let instances = reachability.instances();

        let classes = instances
            .iter()
            .map(|instance| {
                compatibility(instance).ok_or_else(|| {
                    // The error retains the omitted identity beyond the reachability borrow.
                    CodegenPartitionError::MissingCompatibility(instance.key().clone())
                })
            })
            .collect::<Result<_, _>>()?;

        let indices: BTreeMap<_, _> = instances
            .iter()
            .enumerate()
            .map(|(index, instance)| (instance.key(), index))
            .collect();

        Ok(Self {
            policy,
            instances,
            classes,
            work: instances.iter().map(|instance| policy.estimate(instance)).collect(),
            dependencies: instances
                .iter()
                .map(|instance| {
                    instance
                        .dependencies()
                        .iter()
                        .filter_map(|dependency| Some((dependency.kind(), *indices.get(dependency.instance())?)))
                        .collect()
                })
                .collect(),
            roots: reachability
                .roots()
                .iter()
                .filter_map(|root| indices.get(root).copied())
                .collect(),
        })
    }

    /// Whether a definition has to be in the unit of the definition that depends on it.
    ///
    /// No declaration in another unit can stand for a private definition or a directly awaited frame. A started task
    /// is different, because its frame helpers can be imported.
    pub(super) fn needs_same_unit(&self, kind: CodegenInstanceDependencyKind, target: usize) -> bool {
        kind == CodegenInstanceDependencyKind::DirectAwaitedFrame
            || self.classes[target].visibility() == CodegenDefinitionVisibility::Unit
    }

    /// Whether a library publishes a definition in a unit of its own.
    ///
    /// Overridable definitions and optional native references can make bitcode summaries opaque. Their unit must not
    /// hide unrelated exports.
    pub(super) fn publishes_alone(&self, definition: usize) -> bool {
        let class = &self.classes[definition];

        self.policy.identity() == CodegenPartitionPolicy::NATIVE_LIBRARY_PUBLICATION.identity()
            && (class.native_selection_boundary()
                || matches!(class.linkage(), CodegenLinkage::Weak | CodegenLinkage::Fallback)
                || class.linkage() == CodegenLinkage::LinkOnce
                    && self.instances[definition].key().target().machine().object_format()
                        != bray_target::ObjectFormat::Coff)
    }
}

fn is_content_boundary(policy: CodegenPartitionPolicy, anchor: [u8; 32], group_work: CodegenWork) -> bool {
    // Partition ordering consumes the digest prefix. Use a disjoint suffix so the
    // cut marker remains independent of an insertion's sorted position.
    let marker = u64::from_le_bytes([
        anchor[24], anchor[25], anchor[26], anchor[27], anchor[28], anchor[29], anchor[30], anchor[31],
    ]);

    marker % policy.target_work().units() < group_work.units().min(policy.target_work().units())
}

struct PartitionGroup<'a> {
    target: &'a bray_ir::MirTargetContract,
    members: Vec<usize>,
    work: CodegenWork,
    anchor: [u8; 32],
    independent_publication: bool,
    dependencies: PublicationDependencies<'a>,
}

impl<'a> PartitionGroup<'a> {
    fn new(graph: &PartitionGraph<'a>, members: Vec<usize>) -> Self {
        let first = *members.first().expect("required groups must be nonempty");
        let mut work = CodegenWork::new(0);
        let mut hasher = StableDigestHasher::new();

        hasher.write(b"bray.codegen-partition-group");
        graph.policy.hash(&mut hasher);

        for &member in &members {
            // Stable semantic identities order groups independently of body edits
            // and per-definition package, source, linkage or visibility metadata.
            graph.instances[member].key().hash(&mut hasher);
            work = work.saturating_add(graph.work[member]);
        }

        // A library unit must not introduce another member's unrelated semantic
        // dependency closure. Independent leaves and callers with the same providers
        // can still share bounded publication work. Product batching has closed demand.
        let dependencies = if graph.policy.identity() == CodegenPartitionPolicy::NATIVE_LIBRARY_PUBLICATION.identity() {
            let instances: Vec<_> = members.iter().map(|&member| &graph.instances[member]).collect();
            let owned = instances.iter().map(|instance| instance.key()).collect::<BTreeSet<_>>();

            PublicationDependencies {
                instances: instances
                    .iter()
                    .flat_map(|instance| instance.dependencies())
                    .map(|dependency| dependency.instance())
                    .filter(|key| !owned.contains(key))
                    .collect(),
                statics: members
                    .iter()
                    .map(|&member| graph.classes[member].native_storage_dependencies_identity())
                    .filter(|identity| *identity != [0; 32])
                    .collect(),
                runtime: instances
                    .iter()
                    .flat_map(|instance| crate::demanded_runtime_references_for_mir(instance.mir()))
                    .collect(),
            }
        } else {
            PublicationDependencies::default()
        };

        Self {
            target: graph.instances[first].key().target(),
            independent_publication: members.iter().any(|&member| graph.publishes_alone(member)),
            members,
            work,
            anchor: hasher.finalize(),
            dependencies,
        }
    }
}

// All directly named providers must match before library publication combines
// definitions. Foreign callable keys remain present even when resolved externally.
#[derive(Default, Eq, Ord, PartialEq, PartialOrd)]
struct PublicationDependencies<'a> {
    instances: BTreeSet<&'a CodegenInstanceKey>,
    statics: BTreeSet<[u8; 32]>,
    runtime: BTreeSet<bray_ir::MirRuntimeReference>,
}

/// A deterministic partitioning contract violation.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub enum CodegenPartitionError {
    /// The caller omitted package, linkage, or visibility identity for one definition.
    MissingCompatibility(CodegenInstanceKey),
    /// The partitioner produced an invalid generated unit.
    InvalidUnit(CodegenUnitBuildError),
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;
    use std::sync::Arc;

    use bray_ir::MirTargetContract;
    use bray_runtime_interface::RuntimeAbiVersion;
    use bray_symbols::PackageIdentity;
    use bray_testing::{
        test_mir_content_identity, test_mir_target, test_mir_unit, test_mir_unit_for_target,
        test_mir_unit_with_declaration, test_mir_unit_with_declaration_for_target,
    };

    use super::partition_codegen_units;
    use crate::{
        CodegenDefinitionVisibility, CodegenInstance, CodegenInstanceDependency, CodegenInstanceKey, CodegenLinkage,
        CodegenOversizedUnitReason, CodegenPartitionCompatibility, CodegenPartitionPolicy, CodegenReachabilityBuilder,
        CodegenWork,
    };

    #[test]
    fn partition_membership_is_stable_for_reversed_root_order() {
        let first = CodegenInstance::non_generic(test_mir_unit(4));
        let second = CodegenInstance::non_generic(test_mir_unit_with_declaration(8, 1));

        let forward = partitions(CodegenPartitionPolicy::NATIVE_BALANCED, [first.clone(), second.clone()], |_| {
            compatibility(1, CodegenLinkage::Internal)
        });

        let reversed = partitions(CodegenPartitionPolicy::NATIVE_BALANCED, [second, first], |_| {
            compatibility(1, CodegenLinkage::Internal)
        });

        assert_eq!(forward, reversed);
        assert_eq!(forward.len(), 1);
    }

    #[test]
    fn optional_content_cuts_wait_for_the_lower_bound() {
        let instances = (0..16).map(partition_test_instance).collect::<Vec<_>>();

        let units = partitions(locality_policy(), instances, |_| compatibility(1, CodegenLinkage::Internal));

        assert!(
            units
                .iter()
                .take(units.len().saturating_sub(1))
                .all(|unit| unit.estimated_work() >= locality_policy().lower_bound()),
            "only the final remainder may be below the lower bound: {units:?}",
        );
    }

    #[test]
    fn unrelated_additions_preserve_distant_unit_membership() {
        let instances: Vec<_> = (0..1024).map(partition_test_instance).collect();
        let added = partition_test_instance(10_000);

        let baseline = partitions(locality_policy(), instances.iter().cloned(), |_| {
            compatibility(1, CodegenLinkage::Internal)
        });

        let updated = partitions(locality_policy(), instances.into_iter().chain([added.clone()]), |_| {
            compatibility(1, CodegenLinkage::Internal)
        });

        let baseline_memberships: Vec<_> = baseline.iter().map(|unit| unit.key().instances().to_vec()).collect();

        let updated_memberships: Vec<_> = updated
            .iter()
            .map(|unit| {
                unit.key()
                    .instances()
                    .iter()
                    .filter(|instance| *instance != added.key())
                    .cloned()
                    .collect::<Vec<_>>()
            })
            .collect();

        let unchanged = baseline_memberships
            .iter()
            .filter(|membership| updated_memberships.contains(membership))
            .count();

        assert!(
            unchanged.saturating_mul(2) >= baseline_memberships.len(),
            "{unchanged} of {} memberships were unchanged",
            baseline_memberships.len(),
        );
    }

    #[test]
    fn library_publication_packs_independent_groups_and_keeps_required_frames() {
        let first_mir = test_mir_unit(4);
        let second_mir = test_mir_unit_with_declaration(8, 1);
        let second_key = CodegenInstanceKey::non_generic(&second_mir);

        let first = CodegenInstance::try_new(
            CodegenInstanceKey::non_generic(&first_mir),
            first_mir,
            [CodegenInstanceDependency::new(
                crate::CodegenInstanceDependencyKind::DirectAwaitedFrame,
                second_key,
            )],
        )
        .unwrap_or_else(|error| panic!("first instance must validate: {error:?}"));

        let second = CodegenInstance::non_generic(second_mir);
        let independent = CodegenInstance::non_generic(test_mir_unit_with_declaration(12, 2));

        let units = partitions(
            CodegenPartitionPolicy::NATIVE_LIBRARY_PUBLICATION,
            [first, second, independent],
            |_| compatibility(1, CodegenLinkage::Internal),
        );

        assert_eq!(units.len(), 1);
        assert_eq!(units[0].instances().len(), 3);
        assert!(units[0].estimated_work() <= CodegenPartitionPolicy::NATIVE_LIBRARY_PUBLICATION.upper_bound());
    }

    #[test]
    fn direct_awaited_frames_and_definition_cycles_are_co_located() {
        let first_mir = test_mir_unit(4);
        let second_mir = test_mir_unit_with_declaration(8, 1);
        let first_key = CodegenInstanceKey::non_generic(&first_mir);
        let second_key = CodegenInstanceKey::non_generic(&second_mir);

        let first = CodegenInstance::try_new(
            first_key.clone(),
            first_mir,
            [CodegenInstanceDependency::new(
                crate::CodegenInstanceDependencyKind::DirectAwaitedFrame,
                second_key.clone(),
            )],
        )
        .unwrap_or_else(|error| panic!("first instance must validate: {error:?}"));

        let second =
            CodegenInstance::try_new(second_key, second_mir, [CodegenInstanceDependency::definition(first_key)])
                .unwrap_or_else(|error| panic!("second instance must validate: {error:?}"));

        let units = partitions(tiny_policy(), [first, second], |_| compatibility(1, CodegenLinkage::Internal));

        assert_eq!(units.len(), 1);
        assert_eq!(units[0].instances().len(), 2);
    }

    #[test]
    fn required_groups_retain_per_definition_compatibility() {
        let first_mir = test_mir_unit(4);
        let second_mir = test_mir_unit_with_declaration(8, 1);
        let second_key = CodegenInstanceKey::non_generic(&second_mir);

        let first = CodegenInstance::try_new(
            CodegenInstanceKey::non_generic(&first_mir),
            first_mir,
            [CodegenInstanceDependency::new(
                crate::CodegenInstanceDependencyKind::DirectAwaitedFrame,
                second_key,
            )],
        )
        .unwrap_or_else(|error| panic!("first instance must validate: {error:?}"));

        let second = CodegenInstance::non_generic(second_mir);
        let graph = graph([first, second]);

        let units = partition_codegen_units(
            tiny_policy(),
            &graph,
            |instance| {
                let package = if instance.mir().unit().raw() == 4 {
                    1
                } else {
                    2
                };

                Some(compatibility(package, CodegenLinkage::Internal))
            },
            test_mir_content_identity,
        )
        .unwrap_or_else(|error| panic!("required group must partition: {error:?}"));

        assert_eq!(units.len(), 1);

        let first = &units[0].instances()[0];
        let second = &units[0].instances()[1];

        assert_ne!(units[0].compatibility(first.key()), units[0].compatibility(second.key()));
    }

    #[test]
    fn independent_definitions_share_units_without_losing_symbol_metadata() {
        let first = CodegenInstance::non_generic(test_mir_unit(4));
        let second = CodegenInstance::non_generic(test_mir_unit_with_declaration(8, 1));
        let first_class = compatibility(1, CodegenLinkage::Internal);

        let second_class = CodegenPartitionCompatibility::new(
            compatibility(2, CodegenLinkage::Export).package().clone(),
            [2; 32],
            CodegenLinkage::Export,
            CodegenDefinitionVisibility::Public,
        );

        let units = partitions(
            CodegenPartitionPolicy::NATIVE_BALANCED,
            [first.clone(), second.clone()],
            |instance| {
                // Each recipe owns immutable metadata independently of the test's classes.
                if instance.key() == first.key() {
                    first_class.clone()
                } else {
                    second_class.clone()
                }
            },
        );

        assert_eq!(units.len(), 1);
        assert_eq!(units[0].compatibility(first.key()), Some(&first_class));
        assert_eq!(units[0].compatibility(second.key()), Some(&second_class));
    }

    #[test]
    fn library_publication_is_bounded_without_singletons_or_one_mega_unit() {
        let units = partitions(
            CodegenPartitionPolicy::NATIVE_LIBRARY_PUBLICATION,
            (0..256).map(partition_test_instance),
            |instance| compatibility(u64::from(instance.mir().unit().raw() % 4), CodegenLinkage::Export),
        );

        assert!(units.len() > 1 && units.len() < 64, "bounded publication: {units:?}");

        assert_eq!(units.iter().map(|unit| unit.instances().len()).sum::<usize>(), 256);

        assert!(units.iter().all(|unit| {
            unit.estimated_work() <= CodegenPartitionPolicy::NATIVE_LIBRARY_PUBLICATION.upper_bound()
                && unit.oversized().is_none()
        }));
    }

    #[test]
    fn library_publication_does_not_mix_unrelated_dependency_closures() {
        let instances = (0..4).map(partition_test_instance).collect::<Vec<_>>();
        let provider = instances[0].key().clone();
        let other_provider = instances[1].key().clone();

        let callers = (4..20).map(|index| {
            let instance = partition_test_instance(index);

            CodegenInstance::try_new(
                instance.key().clone(),
                instance.mir().clone(),
                [CodegenInstanceDependency::definition(if index < 12 {
                    provider.clone()
                } else {
                    other_provider.clone()
                })],
            )
            .unwrap_or_else(|error| panic!("test caller must validate: {error:?}"))
        });

        let units = partitions(
            CodegenPartitionPolicy::NATIVE_LIBRARY_PUBLICATION,
            instances.into_iter().chain(callers),
            |_| compatibility(1, CodegenLinkage::Export),
        );

        assert!(units.iter().any(|unit| unit.instances().len() > 1));

        for unit in units.iter() {
            let dependencies = unit
                .instances()
                .iter()
                .map(|instance| {
                    instance
                        .dependencies()
                        .iter()
                        .map(|dependency| dependency.instance())
                        .collect::<Vec<_>>()
                })
                .collect::<BTreeSet<_>>();

            assert_eq!(dependencies.len(), 1);
        }
    }

    #[test]
    fn runtime_provider_dependencies_bound_publication_but_not_required_groups() {
        let instances = (0..16)
            .map(|index| {
                let bound = bray_testing::test_bound_unit_with_declaration(index, index);
                let source = bray_ir::MirSourceAnchor::from(bound.key().source());

                let mut builder = bray_ir::MirUnitBuilder::for_bound(
                    bray_mir_construction::MirConstructionCapability::obtain(),
                    bound.identity(),
                    bray_ir::MirUnitKind::Synchronous,
                    test_mir_target(),
                );

                let block = builder
                    .push_block(source.clone(), bray_ir::MirBlockKind::Ordinary)
                    .expect("fixture block must fit its identity space");

                let ty = bray_testing::test_mir_type();

                let runtime = bray_ir::MirRuntimeReference::new(
                    if index % 2 == 0 {
                        bray_runtime_interface::RuntimeAbiRole::OutgoingAdmission
                    } else {
                        bray_runtime_interface::RuntimeAbiRole::OutgoingDischarge
                    },
                    RuntimeAbiVersion::new(1, 0),
                );

                let operation = if index % 2 == 0 {
                    bray_ir::MirOperationKind::AdmitOutgoing {
                        owner: bray_ir::MirOutgoingOwner::Value(ty),
                        runtime,
                    }
                } else {
                    bray_ir::MirOperationKind::DischargeOutgoing {
                        owner: bray_ir::MirOutgoingOwner::Value(ty),
                        runtime,
                    }
                };

                builder
                    .push_operation(block, source.clone(), operation, None)
                    .expect("fixture operation must fit its identity space");

                builder.set_terminator(block, source, bray_ir::MirTerminatorKind::Return { value: None });

                CodegenInstance::non_generic(builder.finish(block))
            })
            .collect::<Vec<_>>();

        let units = partitions(
            CodegenPartitionPolicy::NATIVE_LIBRARY_PUBLICATION,
            instances.iter().cloned(),
            |_| compatibility(1, CodegenLinkage::Export),
        );

        assert!(units.iter().any(|unit| unit.instances().len() > 1));

        assert!(units.iter().all(|unit| crate::demanded_runtime_references(unit).len() == 1));

        let cycle = (0..2).map(|index| {
            CodegenInstance::try_new(
                instances[index].key().clone(),
                instances[index].mir().clone(),
                [CodegenInstanceDependency::definition(
                    instances[1 - index].key().clone(),
                )],
            )
            .expect("fixture codegen instance must be valid")
        });

        let units = partitions(CodegenPartitionPolicy::NATIVE_LIBRARY_PUBLICATION, cycle, |_| {
            compatibility(1, CodegenLinkage::Export)
        });

        assert_eq!(units.len(), 1);
        assert_eq!(crate::demanded_runtime_references(&units[0]).len(), 2);
    }

    #[test]
    fn native_selection_boundaries_do_not_hide_unrelated_library_exports() {
        for linkage in [
            CodegenLinkage::Weak,
            CodegenLinkage::Fallback,
            CodegenLinkage::LinkOnce,
        ] {
            let instances = (0..32).map(partition_test_instance).collect::<Vec<_>>();
            let selected = instances[0].key().clone();

            let units = partitions(CodegenPartitionPolicy::NATIVE_LIBRARY_PUBLICATION, instances, |instance| {
                compatibility(
                    1,
                    if instance.key() == &selected {
                        linkage
                    } else {
                        CodegenLinkage::Export
                    },
                )
            });

            let boundary = units
                .iter()
                .find(|unit| unit.instances().iter().any(|instance| instance.key() == &selected))
                .unwrap_or_else(|| panic!("native selection boundary must publish"));

            assert_eq!(boundary.instances().len(), 1);
            assert!(units.iter().any(|unit| unit.instances().len() > 1));
        }

        let instances = (0..32).map(partition_test_instance).collect::<Vec<_>>();
        let selected = instances[0].key().clone();

        let units = partitions(CodegenPartitionPolicy::NATIVE_LIBRARY_PUBLICATION, instances, |instance| {
            let class = compatibility(1, CodegenLinkage::Export);

            if instance.key() == &selected {
                class.with_native_selection_boundary()
            } else {
                class
            }
        });

        let boundary = units
            .iter()
            .find(|unit| unit.instances().iter().any(|instance| instance.key() == &selected))
            .unwrap_or_else(|| panic!("native selection boundary must publish"));

        assert_eq!(boundary.instances().len(), 1);
        assert!(units.iter().any(|unit| unit.instances().len() > 1));

        let target = MirTargetContract::new(
            bray_target::NativeTarget::X86_64WindowsMsvc.profile(),
            RuntimeAbiVersion::new(1, 0),
        );

        let units = partitions(
            CodegenPartitionPolicy::NATIVE_LIBRARY_PUBLICATION,
            [
                CodegenInstance::non_generic(test_mir_unit_for_target(4, target.clone())),
                CodegenInstance::non_generic(test_mir_unit_with_declaration_for_target(8, 1, target)),
            ],
            |_| compatibility(1, CodegenLinkage::LinkOnce),
        );

        assert_eq!(units.len(), 1, "COFF link-once definitions have exact COMDAT selection");

        let units = partitions(
            CodegenPartitionPolicy::NATIVE_BALANCED,
            [
                CodegenInstance::non_generic(test_mir_unit(4)),
                CodegenInstance::non_generic(test_mir_unit_with_declaration(8, 1)),
            ],
            |_| compatibility(1, CodegenLinkage::Fallback),
        );

        assert_eq!(units.len(), 1, "product batching does not impose library extraction boundaries");
    }

    #[test]
    fn metadata_changes_preserve_unrelated_partition_membership() {
        let instances = (0..256).map(partition_test_instance).collect::<Vec<_>>();

        let baseline = partitions(locality_policy(), instances.iter().cloned(), |_| {
            compatibility(1, CodegenLinkage::Internal)
        });

        let updated = partitions(locality_policy(), instances, |instance| {
            if instance.mir().unit().raw() == 128 {
                compatibility(2, CodegenLinkage::Export)
            } else {
                compatibility(1, CodegenLinkage::Internal)
            }
        });

        assert_eq!(
            baseline.iter().map(|unit| unit.key().instances()).collect::<Vec<_>>(),
            updated.iter().map(|unit| unit.key().instances()).collect::<Vec<_>>(),
        );

        assert_eq!(
            baseline.iter().filter(|unit| updated.contains(unit)).count(),
            baseline.len() - 1
        );
    }

    #[test]
    fn independent_started_tasks_can_use_external_frame_helpers() {
        let first_mir = test_mir_unit(4);
        let second_mir = test_mir_unit_with_declaration(8, 1);
        let second_key = CodegenInstanceKey::non_generic(&second_mir);

        let first = CodegenInstance::try_new(
            CodegenInstanceKey::non_generic(&first_mir),
            first_mir,
            [CodegenInstanceDependency::new(
                crate::CodegenInstanceDependencyKind::StartedTask,
                second_key.clone(),
            )],
        )
        .unwrap_or_else(|error| panic!("started task must validate: {error:?}"));

        let units = partitions(tiny_policy(), [first, CodegenInstance::non_generic(second_mir)], |_| {
            compatibility(1, CodegenLinkage::Internal)
        });

        assert_eq!(units.len(), 2);

        assert!(units.iter().any(|unit| unit.external_instances().contains(&second_key)));
    }

    #[test]
    fn started_task_dependency_cycles_remain_indivisible() {
        let first_mir = test_mir_unit(4);
        let second_mir = test_mir_unit_with_declaration(8, 1);
        let first_key = CodegenInstanceKey::non_generic(&first_mir);
        let second_key = CodegenInstanceKey::non_generic(&second_mir);

        let first = CodegenInstance::try_new(
            first_key.clone(),
            first_mir,
            [CodegenInstanceDependency::new(
                crate::CodegenInstanceDependencyKind::StartedTask,
                second_key.clone(),
            )],
        )
        .unwrap_or_else(|error| panic!("started task must validate: {error:?}"));

        let second =
            CodegenInstance::try_new(second_key, second_mir, [CodegenInstanceDependency::definition(first_key)])
                .unwrap_or_else(|error| panic!("cycle must validate: {error:?}"));

        let units = partitions(tiny_policy(), [first, second], |_| compatibility(1, CodegenLinkage::Internal));

        assert_eq!(units.len(), 1);

        assert_eq!(
            units[0].oversized().map(|oversized| oversized.reason()),
            Some(CodegenOversizedUnitReason::IndivisibleDependencyGroup)
        );
    }

    #[test]
    fn unit_visible_definitions_are_co_located_with_every_caller() {
        let private_mir = test_mir_unit_with_declaration(12, 2);
        let private_key = CodegenInstanceKey::non_generic(&private_mir);

        let callers = [test_mir_unit(4), test_mir_unit_with_declaration(8, 1)].map(|mir| {
            CodegenInstance::try_new(
                CodegenInstanceKey::non_generic(&mir),
                mir,
                [CodegenInstanceDependency::definition(private_key.clone())],
            )
            .unwrap_or_else(|error| panic!("private call must validate: {error:?}"))
        });

        let units = partitions(
            tiny_policy(),
            callers.into_iter().chain([CodegenInstance::non_generic(private_mir)]),
            |instance| {
                if instance.key() == &private_key {
                    CodegenPartitionCompatibility::new(
                        compatibility(2, CodegenLinkage::Private).package().clone(),
                        [2; 32],
                        CodegenLinkage::Private,
                        CodegenDefinitionVisibility::Unit,
                    )
                } else {
                    compatibility(1, CodegenLinkage::Export)
                }
            },
        );

        assert_eq!(units.len(), 1);
        assert_eq!(units[0].instances().len(), 3);
        assert!(units[0].external_instances().is_empty());

        assert_eq!(
            units[0].oversized().map(|oversized| oversized.reason()),
            Some(CodegenOversizedUnitReason::IndivisibleDependencyGroup)
        );
    }

    #[test]
    fn resolved_external_dependencies_do_not_enter_required_groups() {
        let mir = test_mir_unit(4);
        let key = CodegenInstanceKey::non_generic(&mir);
        let external = CodegenInstanceKey::non_generic(&test_mir_unit_with_declaration(8, 1));

        let instance =
            CodegenInstance::try_new(key.clone(), mir, [CodegenInstanceDependency::definition(external.clone())])
                .unwrap_or_else(|error| panic!("test instance must validate: {error:?}"));

        let mut builder = CodegenReachabilityBuilder::try_new([key])
            .unwrap_or_else(|error| panic!("test roots must validate: {error:?}"));

        let _ = builder.take_frontier();

        builder
            .push_instance(instance)
            .unwrap_or_else(|error| panic!("test instance must publish: {error:?}"));

        assert_eq!(builder.take_frontier().as_ref(), std::slice::from_ref(&external));

        builder
            .push_external(external.clone())
            .unwrap_or_else(|error| panic!("external dependency must resolve: {error:?}"));

        let graph = builder
            .finish()
            .unwrap_or_else(|error| panic!("test graph must close: {error:?}"));

        let units = partition_codegen_units(
            CodegenPartitionPolicy::NATIVE_BALANCED,
            &graph,
            |_| Some(compatibility(1, CodegenLinkage::Internal)),
            test_mir_content_identity,
        )
        .unwrap_or_else(|error| panic!("external dependency must partition: {error:?}"));

        assert_eq!(units.len(), 1);

        assert_eq!(units[0].external_instances(), std::slice::from_ref(&external));
    }

    #[test]
    fn target_identity_is_a_partition_boundary() {
        let first_target = test_mir_target();

        let second_target = MirTargetContract::new(first_target.profile().clone(), RuntimeAbiVersion::new(2, 0));

        let first = CodegenInstance::non_generic(test_mir_unit_for_target(4, first_target));
        let second = CodegenInstance::non_generic(test_mir_unit_for_target(8, second_target));

        let units = partitions(CodegenPartitionPolicy::NATIVE_BALANCED, [first, second], |_| {
            compatibility(1, CodegenLinkage::Internal)
        });

        assert_eq!(units.len(), 2);
        assert_ne!(units[0].target(), units[1].target());
    }

    #[test]
    fn indivisible_groups_publish_oversized_work_metadata() {
        let first_mir = test_mir_unit(4);
        let second_mir = test_mir_unit_with_declaration(8, 1);
        let first_key = CodegenInstanceKey::non_generic(&first_mir);
        let second_key = CodegenInstanceKey::non_generic(&second_mir);

        let first = CodegenInstance::try_new(
            first_key.clone(),
            first_mir,
            [CodegenInstanceDependency::definition(second_key.clone())],
        )
        .unwrap_or_else(|error| panic!("first instance must validate: {error:?}"));

        let second =
            CodegenInstance::try_new(second_key, second_mir, [CodegenInstanceDependency::definition(first_key)])
                .unwrap_or_else(|error| panic!("second instance must validate: {error:?}"));

        let units = partitions(tiny_policy(), [first, second], |_| compatibility(1, CodegenLinkage::Internal));

        let oversized = units[0]
            .oversized()
            .unwrap_or_else(|| panic!("the dependency cycle must exceed the tiny bound"));

        assert_eq!(oversized.work(), units[0].estimated_work());
        assert_eq!(oversized.upper_bound(), tiny_policy().upper_bound());

        assert_eq!(oversized.reason(), CodegenOversizedUnitReason::IndivisibleDependencyGroup);
    }

    #[test]
    fn oversized_single_definitions_publish_an_exact_reason() {
        let units = partitions(singleton_policy(), [partition_test_instance(1)], |_| {
            compatibility(1, CodegenLinkage::Internal)
        });

        let oversized = units[0]
            .oversized()
            .unwrap_or_else(|| panic!("the single definition must exceed the tiny bound"));

        assert_eq!(oversized.reason(), CodegenOversizedUnitReason::IndivisibleDefinition);
    }

    fn partitions(
        policy: CodegenPartitionPolicy,
        instances: impl IntoIterator<Item = CodegenInstance>,
        compatibility: impl Fn(&CodegenInstance) -> CodegenPartitionCompatibility,
    ) -> Arc<[crate::CodegenUnit]> {
        let graph = graph(instances);

        partition_codegen_units(
            policy,
            &graph,
            |instance| Some(compatibility(instance)),
            test_mir_content_identity,
        )
        .unwrap_or_else(|error| panic!("test partitions must validate: {error:?}"))
    }

    fn graph(instances: impl IntoIterator<Item = CodegenInstance>) -> crate::CodegenReachability {
        let instances: Vec<_> = instances.into_iter().collect();

        let mut builder = CodegenReachabilityBuilder::try_new(instances.iter().map(|instance| instance.key().clone()))
            .unwrap_or_else(|error| panic!("test roots must validate: {error:?}"));

        let _ = builder.take_frontier();

        for instance in instances {
            if let Err(error) = builder.push_instance(instance) {
                panic!("test instance must publish: {error:?}");
            }
        }

        builder
            .finish()
            .unwrap_or_else(|error| panic!("test graph must close: {error:?}"))
    }

    fn compatibility(package: u64, linkage: CodegenLinkage) -> CodegenPartitionCompatibility {
        let package = PackageIdentity::try_new(format!("test.package{package}"))
            .unwrap_or_else(|| panic!("test package identity must be valid"));

        CodegenPartitionCompatibility::new(package, [0; 32], linkage, CodegenDefinitionVisibility::Product)
    }

    fn tiny_policy() -> CodegenPartitionPolicy {
        CodegenPartitionPolicy::try_new(7, 1, 1, CodegenWork::new(1), CodegenWork::new(16), CodegenWork::new(32))
            .unwrap_or_else(|error| panic!("test policy must validate: {error:?}"))
    }

    fn locality_policy() -> CodegenPartitionPolicy {
        CodegenPartitionPolicy::try_new(8, 1, 1, CodegenWork::new(128), CodegenWork::new(256), CodegenWork::new(512))
            .unwrap_or_else(|error| panic!("locality policy must validate: {error:?}"))
    }

    fn singleton_policy() -> CodegenPartitionPolicy {
        CodegenPartitionPolicy::try_new(9, 1, 1, CodegenWork::new(1), CodegenWork::new(8), CodegenWork::new(16))
            .unwrap_or_else(|error| panic!("singleton policy must validate: {error:?}"))
    }

    fn partition_test_instance(ordinal: u32) -> CodegenInstance {
        CodegenInstance::non_generic(test_mir_unit_with_declaration(ordinal.saturating_add(1), ordinal))
    }
}
