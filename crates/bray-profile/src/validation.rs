use std::collections::BTreeSet;

use crate::{
    COMPILATION_PROFILE_SCHEMA_REVISION, CompilationProfileReport, ProfileMetricKind, ProfileOperation,
    ProfileQueryKind, ProfileText,
};

/// Structural reason a compiler profile report cannot be analyzed safely.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CompilationProfileDescriptorKind {
    /// Compiler operation descriptor.
    Operation,
    /// Demand-driven query descriptor.
    Query,
    /// Compilation metric descriptor.
    Metric,
}

/// Structural reason a compiler profile report cannot be analyzed safely.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum CompilationProfileValidationError {
    /// The report uses a schema revision unsupported by this toolchain.
    SchemaRevision {
        expected: u32,
        actual: u32,
    },
    /// A descriptor catalog contains a duplicate numeric identity.
    DuplicateDescriptor {
        kind: CompilationProfileDescriptorKind,
        id: u16,
    },
    /// Sparse observations contain a duplicate descriptor reference.
    DuplicateObservation {
        kind: CompilationProfileDescriptorKind,
        id: u16,
    },
    /// An observation or event references an undeclared descriptor.
    UnknownDescriptor {
        kind: CompilationProfileDescriptorKind,
        id: u16,
    },
    /// A descriptor uses a name that this toolchain does not define.
    UnknownDescriptorName {
        kind: CompilationProfileDescriptorKind,
        id: u16,
        name: ProfileText,
    },
    /// A descriptor names a kind this toolchain defines under another numeric identity.
    MismatchedDescriptorIdentity {
        kind: CompilationProfileDescriptorKind,
        id: u16,
        name: ProfileText,
        expected: u16,
    },
    /// A selected runtime artifact has no stable identity.
    InvalidRuntimeArtifactIdentity {
        index: usize,
    },
    /// Selected runtime artifacts are duplicated or not in canonical identity order.
    NonCanonicalRuntimeArtifacts {
        first: ProfileText,
        second: ProfileText,
    },
    /// One selected runtime role has no stable identity.
    InvalidRuntimeRole {
        index: usize,
    },
    /// Selected runtime roles are duplicated or not in canonical identity order.
    NonCanonicalRuntimeRoles {
        first: ProfileText,
        second: ProfileText,
    },
    /// One native callback entry has no stable symbol identity.
    InvalidNativeCallbackEntry {
        index: usize,
    },
    /// Native callback entries are duplicated or not in canonical symbol order.
    NonCanonicalNativeCallbackEntries {
        first: ProfileText,
        second: ProfileText,
    },
    /// Scheduler aggregates contradict the configured worker budget or ready-work counts.
    InvalidSchedulerStatistics,
    /// Query aggregates contradict their request, evaluation, or distribution counts.
    InvalidQueryStatistics {
        id: u16,
    },
    /// Native reachability, unit, or selected-artifact inventory is internally inconsistent.
    InvalidNativeCodegenInventory,
}

impl CompilationProfileReport {
    /// Validates schema compatibility and descriptor references.
    pub fn validate(&self) -> Result<(), CompilationProfileValidationError> {
        if self.schema_revision != COMPILATION_PROFILE_SCHEMA_REVISION {
            return Err(CompilationProfileValidationError::SchemaRevision {
                expected: COMPILATION_PROFILE_SCHEMA_REVISION,
                actual: self.schema_revision,
            });
        }

        validate_unique(
            self.descriptors.operations.iter().map(|entry| entry.id),
            CompilationProfileDescriptorKind::Operation,
        )?;

        validate_unique(
            self.descriptors.queries.iter().map(|entry| entry.id),
            CompilationProfileDescriptorKind::Query,
        )?;

        validate_unique(
            self.descriptors.metrics.iter().map(|entry| entry.id),
            CompilationProfileDescriptorKind::Metric,
        )?;

        validate_names(
            self.descriptors.operations.iter().map(|entry| (entry.id, entry.name.as_str())),
            CompilationProfileDescriptorKind::Operation,
            |name| ProfileOperation::from_name(name).map(ProfileOperation::id),
        )?;

        validate_names(
            self.descriptors.queries.iter().map(|entry| (entry.id, entry.name.as_str())),
            CompilationProfileDescriptorKind::Query,
            |name| ProfileQueryKind::from_name(name).map(ProfileQueryKind::id),
        )?;

        validate_names(
            self.descriptors.metrics.iter().map(|entry| (entry.id, entry.name.as_str())),
            CompilationProfileDescriptorKind::Metric,
            |name| ProfileMetricKind::from_name(name).map(ProfileMetricKind::id),
        )?;

        validate_observations(
            self.operations.iter().map(|entry| entry.id),
            self.descriptors.operations.iter().map(|entry| entry.id),
            CompilationProfileDescriptorKind::Operation,
        )?;

        if !valid_scheduler_statistics(self) {
            return Err(CompilationProfileValidationError::InvalidSchedulerStatistics);
        }

        if let Some(query) = self.queries.iter().find(|query| !valid_query_statistics(query)) {
            return Err(CompilationProfileValidationError::InvalidQueryStatistics { id: query.id });
        }

        validate_observations(
            self.queries.iter().map(|entry| entry.id),
            self.descriptors.queries.iter().map(|entry| entry.id),
            CompilationProfileDescriptorKind::Query,
        )?;

        validate_observations(
            self.metrics.iter().map(|entry| entry.id),
            self.descriptors.metrics.iter().map(|entry| entry.id),
            CompilationProfileDescriptorKind::Metric,
        )?;

        if let Some(index) = self
            .runtime_artifacts
            .iter()
            .position(|artifact| artifact.identity.as_str().trim().is_empty())
        {
            return Err(CompilationProfileValidationError::InvalidRuntimeArtifactIdentity { index });
        }

        if let Some(entries) = self
            .runtime_artifacts
            .windows(2)
            .find(|entries| entries[0].identity >= entries[1].identity)
        {
            return Err(CompilationProfileValidationError::NonCanonicalRuntimeArtifacts {
                first: entries[0].identity.clone(),
                second: entries[1].identity.clone(),
            });
        }

        validate_runtime_roles(&self.runtime_roles)?;
        validate_native_callback_entries(&self.native_callback_entries)?;

        if self
            .native_codegen
            .as_ref()
            .is_some_and(|inventory| !valid_native_codegen_inventory(inventory))
        {
            return Err(CompilationProfileValidationError::InvalidNativeCodegenInventory);
        }

        for event in &self.events {
            if self.operation_descriptor(event.operation_id).is_none() {
                return Err(CompilationProfileValidationError::UnknownDescriptor {
                    kind: CompilationProfileDescriptorKind::Operation,
                    id: event.operation_id,
                });
            }

            if let Some(id) = event.query_id
                && self.query_descriptor(id).is_none()
            {
                return Err(CompilationProfileValidationError::UnknownDescriptor {
                    kind: CompilationProfileDescriptorKind::Query,
                    id,
                });
            }
        }

        Ok(())
    }
}

fn valid_native_codegen_inventory(inventory: &crate::CompilationProfileNativeCodegen) -> bool {
    let instance_count = inventory.instances.len();

    if inventory.instances.iter().enumerate().any(|(index, instance)| {
        usize::try_from(instance.id) != Ok(index)
            || instance.symbol.as_ref().is_some_and(|symbol| symbol.trim().is_empty())
            || instance.external
                != (instance.pre_optimization_blocks == 0
                    && instance.pre_optimization_operations == 0
                    && instance.post_optimization_blocks == 0
                    && instance.post_optimization_operations == 0)
            || !valid_inclusion_path(inventory, instance.id, &instance.inclusion_path)
    }) {
        return false;
    }

    if inventory.demands.windows(2).any(|entries| {
        (&entries[0].predecessor, &entries[0].target, &entries[0].kind)
            >= (&entries[1].predecessor, &entries[1].target, &entries[1].kind)
    }) || inventory.demands.iter().any(|demand| {
        usize::try_from(demand.target).map_or(true, |id| id >= instance_count)
            || demand.predecessor.is_some_and(|predecessor| {
                usize::try_from(predecessor).map_or(true, |id| id >= instance_count || inventory.instances[id].external)
            })
    }) {
        return false;
    }

    if inventory.runtime_demands.windows(2).any(|entries| {
        (&entries[0].predecessor, &entries[0].role, &entries[0].provider)
            >= (&entries[1].predecessor, &entries[1].role, &entries[1].provider)
    }) || inventory.runtime_demands.iter().any(|demand| {
        demand
            .predecessor
            .is_some_and(|predecessor| usize::try_from(predecessor).map_or(true, |id| id >= instance_count))
            || demand.role.trim().is_empty()
            || demand.provider.trim().is_empty()
    }) {
        return false;
    }

    let demand_edges = inventory
        .demands
        .iter()
        .filter_map(|demand| demand.predecessor.map(|predecessor| (predecessor, demand.target)))
        .collect::<BTreeSet<_>>();

    let dependency_edges = inventory
        .dependencies
        .iter()
        .map(|dependency| (dependency.source, dependency.target))
        .collect::<BTreeSet<_>>();

    if demand_edges != dependency_edges {
        return false;
    }

    if inventory.dependencies.windows(2).any(|entries| {
        (&entries[0].source, &entries[0].target, &entries[0].kind)
            >= (&entries[1].source, &entries[1].target, &entries[1].kind)
    }) || inventory.dependencies.iter().any(|dependency| {
        dependency.kind.trim().is_empty()
            || usize::try_from(dependency.source).map_or(true, |id| id >= instance_count)
            || usize::try_from(dependency.target).map_or(true, |id| id >= instance_count)
            || inventory
                .instances
                .get(usize::try_from(dependency.source).unwrap_or(usize::MAX))
                .is_some_and(|instance| instance.external)
    }) {
        return false;
    }

    let mut unit_membership = vec![false; instance_count];

    for (index, unit) in inventory.units.iter().enumerate() {
        if usize::try_from(unit.id) != Ok(index)
            || unit.work == 0
            || !valid_canonical_strings(&unit.packages)
            || !valid_canonical_strings(&unit.linkages)
            || !valid_canonical_strings(&unit.visibilities)
            || unit.instances.windows(2).any(|ids| ids[0] >= ids[1])
            || !valid_unit_copies(inventory, unit)
            || !unit
                .instances
                .contains(&demand_path_target(inventory, &unit.inclusion_path).unwrap_or(u32::MAX))
        {
            return false;
        }

        for &id in &unit.instances {
            let Ok(id) = usize::try_from(id) else {
                return false;
            };

            let Some(instance) = inventory.instances.get(id) else {
                return false;
            };

            if instance.external || std::mem::replace(&mut unit_membership[id], true) {
                return false;
            }
        }
    }

    if inventory
        .instances
        .iter()
        .zip(unit_membership)
        .any(|(instance, in_unit)| instance.external == in_unit)
    {
        return false;
    }

    if inventory
        .library_artifacts
        .windows(2)
        .any(|entries| entries[0].path >= entries[1].path)
    {
        return false;
    }

    inventory
        .library_artifacts
        .iter()
        .all(|artifact| !artifact.path.trim().is_empty() && (artifact.modules == 0) == (artifact.bytes == 0))
}

fn valid_unit_copies(
    inventory: &crate::CompilationProfileNativeCodegen,
    unit: &crate::CompilationProfileCodegenUnit,
) -> bool {
    unit.copies.windows(2).all(|ids| ids[0] < ids[1])
        && unit.copies.iter().all(|&id| {
            !unit.instances.contains(&id)
                && usize::try_from(id)
                    .ok()
                    .and_then(|id| inventory.instances.get(id))
                    .is_some_and(|instance| !instance.external)
        })
}

fn valid_inclusion_path(inventory: &crate::CompilationProfileNativeCodegen, target: u32, path: &[u32]) -> bool {
    demand_path_target(inventory, path) == Some(target)
}

fn demand_path_target(inventory: &crate::CompilationProfileNativeCodegen, path: &[u32]) -> Option<u32> {
    let first = inventory.demands.get(usize::try_from(*path.first()?).ok()?)?;

    if first.predecessor.is_some() {
        return None;
    }

    let mut target = first.target;

    for &index in &path[1..] {
        let demand = inventory.demands.get(usize::try_from(index).ok()?)?;

        if demand.predecessor != Some(target) {
            return None;
        }

        target = demand.target;
    }

    Some(target)
}

fn valid_canonical_strings(entries: &[String]) -> bool {
    entries.iter().all(|entry| !entry.trim().is_empty()) && entries.windows(2).all(|entries| entries[0] < entries[1])
}

fn validate_runtime_roles(roles: &[ProfileText]) -> Result<(), CompilationProfileValidationError> {
    validate_canonical_strings(
        roles,
        |index| CompilationProfileValidationError::InvalidRuntimeRole { index },
        |first, second| CompilationProfileValidationError::NonCanonicalRuntimeRoles { first, second },
    )
}

fn validate_native_callback_entries(entries: &[ProfileText]) -> Result<(), CompilationProfileValidationError> {
    validate_canonical_strings(
        entries,
        |index| CompilationProfileValidationError::InvalidNativeCallbackEntry { index },
        |first, second| CompilationProfileValidationError::NonCanonicalNativeCallbackEntries { first, second },
    )
}

fn validate_canonical_strings(
    entries: &[ProfileText],
    invalid: impl FnOnce(usize) -> CompilationProfileValidationError,
    noncanonical: impl FnOnce(ProfileText, ProfileText) -> CompilationProfileValidationError,
) -> Result<(), CompilationProfileValidationError> {
    if let Some(index) = entries.iter().position(|entry| entry.as_str().trim().is_empty()) {
        return Err(invalid(index));
    }

    if let Some(entries) = entries.windows(2).find(|entries| entries[0] >= entries[1]) {
        return Err(noncanonical(entries[0].clone(), entries[1].clone()));
    }

    Ok(())
}

fn valid_scheduler_statistics(report: &CompilationProfileReport) -> bool {
    let scheduler = &report.scheduler;

    if scheduler.worker_budget == 0
        || scheduler.maximum_active_workers > scheduler.worker_budget
        || scheduler.maximum_ready_width > scheduler.ready_items
    {
        return false;
    }

    if scheduler.ready_waves == 0 && (scheduler.ready_items != 0 || scheduler.maximum_ready_width != 0) {
        return false;
    }

    let mut classes = BTreeSet::new();
    let mut waves = 0_u64;
    let mut ready_items = 0_u64;
    let mut maximum_ready_width = 0_u64;

    if scheduler
        .wave_classes
        .windows(2)
        .any(|classes| (classes[0].operation_id, classes[0].query_id) >= (classes[1].operation_id, classes[1].query_id))
    {
        return false;
    }

    for class in &scheduler.wave_classes {
        if !classes.insert((class.operation_id, class.query_id))
            || class.ready_items > class.planned_items
            || class.ready_width.samples != class.waves
            || class.active_workers.samples != class.waves
            || class.ready_width.maximum > class.planned_items
            || class.active_workers.maximum > scheduler.worker_budget
            || !valid_count_distribution(class.ready_width)
            || !valid_count_distribution(class.active_workers)
            || class.operation_id.is_some_and(|id| report.operation_descriptor(id).is_none())
            || class.query_id.is_some_and(|id| report.query_descriptor(id).is_none())
        {
            return false;
        }

        waves = waves.saturating_add(class.waves);
        ready_items = ready_items.saturating_add(class.ready_items);
        maximum_ready_width = maximum_ready_width.max(class.ready_width.maximum);
    }

    waves == scheduler.ready_waves
        && ready_items == scheduler.ready_items
        && maximum_ready_width == scheduler.maximum_ready_width
}

fn valid_count_distribution(distribution: crate::CompilationProfileCountDistribution) -> bool {
    if distribution.samples == 0 {
        return distribution == crate::CompilationProfileCountDistribution::default();
    }

    distribution.minimum <= distribution.maximum
        && distribution.minimum <= distribution.median_upper_bound
        && distribution.median_upper_bound <= distribution.p95_upper_bound
}

fn valid_query_statistics(query: &crate::CompilationProfileQueryStatistics) -> bool {
    if query.cache_hits.saturating_add(query.cache_misses) > query.requests
        || query.evaluations > query.cache_misses
        || query.evaluation_latency.samples != query.evaluations
        || query.published_values > query.evaluations
        || query.diagnostic_collections > query.published_values
        || query.diagnostic_copies > query.cloned_values
    {
        return false;
    }

    if query.diagnostic_collections == 0 && query.result_diagnostics > 0 {
        return false;
    }

    if query.diagnostic_copies == 0 && query.cloned_diagnostics > 0 {
        return false;
    }

    if query.cache_hits == 0 && (query.ready_value_nanoseconds > 0 || query.ready_value_maximum_nanoseconds > 0) {
        return false;
    }

    if query.ready_value_maximum_nanoseconds > query.ready_value_nanoseconds {
        return false;
    }

    if query.evaluations == 0 {
        return query.evaluation_nanoseconds == 0
            && query.evaluation_self_nanoseconds == 0
            && query.evaluation_latency == crate::CompilationProfileDurationDistribution::default();
    }

    query.evaluation_latency.minimum_nanoseconds <= query.evaluation_latency.maximum_nanoseconds
        && query.evaluation_latency.minimum_nanoseconds <= query.evaluation_latency.median_upper_bound_nanoseconds
        && query.evaluation_latency.median_upper_bound_nanoseconds
            <= query.evaluation_latency.p95_upper_bound_nanoseconds
        && query.evaluation_self_nanoseconds <= query.evaluation_nanoseconds
}

fn validate_unique(
    ids: impl IntoIterator<Item = u16>,
    kind: CompilationProfileDescriptorKind,
) -> Result<(), CompilationProfileValidationError> {
    let mut observed = BTreeSet::new();

    for id in ids {
        if !observed.insert(id) {
            return Err(CompilationProfileValidationError::DuplicateDescriptor { kind, id });
        }
    }

    Ok(())
}

/// Checks that every descriptor names a kind this toolchain defines, under that kind's schema identity.
fn validate_names<'report>(
    descriptors: impl IntoIterator<Item = (u16, &'report str)>,
    kind: CompilationProfileDescriptorKind,
    schema_id: fn(&str) -> Option<u16>,
) -> Result<(), CompilationProfileValidationError> {
    for (id, name) in descriptors {
        match schema_id(name) {
            None => {
                return Err(CompilationProfileValidationError::UnknownDescriptorName {
                    kind,
                    id,
                    name: ProfileText::recorded(name),
                });
            }
            Some(expected) if expected != id => {
                return Err(CompilationProfileValidationError::MismatchedDescriptorIdentity {
                    kind,
                    id,
                    name: ProfileText::recorded(name),
                    expected,
                });
            }
            Some(_) => {}
        }
    }

    Ok(())
}

fn validate_observations(
    observations: impl IntoIterator<Item = u16>,
    descriptors: impl IntoIterator<Item = u16>,
    kind: CompilationProfileDescriptorKind,
) -> Result<(), CompilationProfileValidationError> {
    let descriptors = descriptors.into_iter().collect::<BTreeSet<_>>();
    let mut observed = BTreeSet::new();

    for id in observations {
        if !observed.insert(id) {
            return Err(CompilationProfileValidationError::DuplicateObservation { kind, id });
        }

        if !descriptors.contains(&id) {
            return Err(CompilationProfileValidationError::UnknownDescriptor { kind, id });
        }
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{CompilationProfileDescriptorKind, CompilationProfileValidationError};
    use crate::{
        CompilationProfileCountDistribution, CompilationProfileSchedulingWaveStatistics, test_support::report,
    };

    #[test]
    fn validation_rejects_unknown_and_duplicate_observation_descriptors() {
        let mut unknown = report(1_000_000);

        unknown.operations[0].id = 99;

        assert_eq!(
            unknown.validate(),
            Err(CompilationProfileValidationError::UnknownDescriptor {
                kind: CompilationProfileDescriptorKind::Operation,
                id: 99,
            })
        );

        let mut duplicate = report(1_000_000);

        duplicate.operations.push(duplicate.operations[0].clone());

        assert_eq!(
            duplicate.validate(),
            Err(CompilationProfileValidationError::DuplicateObservation {
                kind: CompilationProfileDescriptorKind::Operation,
                id: duplicate.operations[0].id,
            })
        );
    }

    #[test]
    fn validation_rejects_descriptor_names_this_toolchain_does_not_define() {
        let mut unknown = report(1_000_000);

        unknown.descriptors.queries[0].name = "retired_query".to_owned();

        assert_eq!(
            unknown.validate(),
            Err(CompilationProfileValidationError::UnknownDescriptorName {
                kind: CompilationProfileDescriptorKind::Query,
                id: 1_071,
                name: crate::test_support::text("retired_query"),
            })
        );
    }

    #[test]
    fn validation_rejects_descriptor_names_under_another_identity() {
        let mut mismatched = report(1_000_000);

        mismatched.descriptors.queries[0].name = "check_diagnostics".to_owned();

        assert_eq!(
            mismatched.validate(),
            Err(CompilationProfileValidationError::MismatchedDescriptorIdentity {
                kind: CompilationProfileDescriptorKind::Query,
                id: 1_071,
                name: crate::test_support::text("check_diagnostics"),
                expected: 1_007,
            })
        );
    }

    #[test]
    fn validation_requires_canonical_runtime_artifact_identities() {
        let mut invalid = report(1_000_000);

        invalid.runtime_artifacts = vec![crate::CompilationProfileRuntimeArtifact {
            identity: crate::test_support::text(" "),
            bytes: Some(1),
        }];

        assert_eq!(
            invalid.validate(),
            Err(CompilationProfileValidationError::InvalidRuntimeArtifactIdentity { index: 0 })
        );

        let mut duplicate = report(1_000_000);

        duplicate.runtime_artifacts = vec![
            crate::CompilationProfileRuntimeArtifact {
                identity: crate::test_support::text("runtime.host"),
                bytes: Some(1),
            },
            crate::CompilationProfileRuntimeArtifact {
                identity: crate::test_support::text("runtime.host"),
                bytes: Some(1),
            },
        ];

        assert_eq!(
            duplicate.validate(),
            Err(CompilationProfileValidationError::NonCanonicalRuntimeArtifacts {
                first: crate::test_support::text("runtime.host"),
                second: crate::test_support::text("runtime.host"),
            })
        );
    }

    #[test]
    fn validation_requires_canonical_runtime_roles_and_callback_entries() {
        let mut invalid_role = report(1_000_000);

        invalid_role.runtime_roles = vec![crate::test_support::text(" ")];

        assert_eq!(
            invalid_role.validate(),
            Err(CompilationProfileValidationError::InvalidRuntimeRole { index: 0 })
        );

        let mut duplicate_role = report(1_000_000);

        duplicate_role.runtime_roles = vec![crate::test_support::text("panic_reporting"); 2];

        assert_eq!(
            duplicate_role.validate(),
            Err(CompilationProfileValidationError::NonCanonicalRuntimeRoles {
                first: crate::test_support::text("panic_reporting"),
                second: crate::test_support::text("panic_reporting"),
            })
        );

        let mut invalid_entry = report(1_000_000);

        invalid_entry.native_callback_entries = vec![crate::test_support::text("")];

        assert_eq!(
            invalid_entry.validate(),
            Err(CompilationProfileValidationError::InvalidNativeCallbackEntry { index: 0 })
        );

        let mut duplicate_entry = report(1_000_000);

        duplicate_entry.native_callback_entries = vec![crate::test_support::text("callback"); 2];

        assert_eq!(
            duplicate_entry.validate(),
            Err(CompilationProfileValidationError::NonCanonicalNativeCallbackEntries {
                first: crate::test_support::text("callback"),
                second: crate::test_support::text("callback"),
            })
        );
    }

    #[test]
    fn validation_reconciles_native_codegen_instances_and_units() {
        let inventory = crate::CompilationProfileNativeCodegen {
            instances: vec![
                crate::CompilationProfileCodegenInstance {
                    id: 0,
                    symbol: Some("main".to_owned()),
                    external: false,
                    inclusion_path: vec![0],
                    pre_optimization_blocks: 1,
                    pre_optimization_operations: 1,
                    post_optimization_blocks: 1,
                    post_optimization_operations: 1,
                },
                crate::CompilationProfileCodegenInstance {
                    id: 1,
                    symbol: Some("WriteFile".to_owned()),
                    external: true,
                    inclusion_path: vec![0, 1],
                    pre_optimization_blocks: 0,
                    pre_optimization_operations: 0,
                    post_optimization_blocks: 0,
                    post_optimization_operations: 0,
                },
            ],
            demands: vec![
                crate::CompilationProfileNativeDemand {
                    predecessor: None,
                    target: 0,
                    kind: crate::CompilationProfileNativeDemandKind::ExecutableEntry,
                },
                crate::CompilationProfileNativeDemand {
                    predecessor: Some(0),
                    target: 1,
                    kind: crate::CompilationProfileNativeDemandKind::NativeReference,
                },
            ],
            runtime_demands: vec![crate::CompilationProfileNativeRuntimeDemand {
                predecessor: Some(0),
                role: "panic_reporting".to_owned(),
                provider: "bray_panic_reporting".to_owned(),
            }],
            dependencies: vec![crate::CompilationProfileCodegenDependency {
                source: 0,
                target: 1,
                kind: "definition".to_owned(),
            }],
            units: vec![crate::CompilationProfileCodegenUnit {
                id: 0,
                work: 1,
                instances: vec![0],
                copies: Vec::new(),
                inclusion_path: vec![0],
                packages: vec!["example".to_owned()],
                linkages: vec!["export".to_owned()],
                visibilities: vec!["public".to_owned()],
            }],
            library_artifacts: vec![crate::CompilationProfileLibraryArtifact {
                path: "targets/test/std.bc".to_owned(),
                modules: 1,
                bytes: 1,
            }],
        };

        let mut valid = report(1_000_000);

        valid.native_codegen = Some(inventory.clone());

        assert_eq!(valid.validate(), Ok(()));

        let mut object = report(1_000_000);
        let mut object_inventory = inventory.clone();

        object_inventory.library_artifacts[0].path = "targets/test/native-object-index.json".to_owned();

        object_inventory.library_artifacts[0].modules = 0;
        object_inventory.library_artifacts[0].bytes = 0;
        object.native_codegen = Some(object_inventory);

        assert_eq!(object.validate(), Ok(()));

        // A library also offers the external functions that it declares.
        let mut library = report(1_000_000);
        let mut library_inventory = inventory.clone();

        library_inventory.demands.insert(
            1,
            crate::CompilationProfileNativeDemand {
                predecessor: None,
                target: 1,
                kind: crate::CompilationProfileNativeDemandKind::LibraryExport,
            },
        );

        library_inventory.instances[1].inclusion_path = vec![1];
        library.native_codegen = Some(library_inventory);

        assert_eq!(library.validate(), Ok(()));

        let mut invalid_bytes = report(1_000_000);
        let mut invalid_inventory = inventory.clone();

        invalid_inventory.library_artifacts[0].bytes = 0;
        invalid_bytes.native_codegen = Some(invalid_inventory);

        assert_eq!(
            invalid_bytes.validate(),
            Err(CompilationProfileValidationError::InvalidNativeCodegenInventory)
        );

        let mut copied_definition = report(1_000_000);
        let mut copying_inventory = inventory.clone();

        copying_inventory.units[0].copies = vec![0];
        copied_definition.native_codegen = Some(copying_inventory);

        assert_eq!(
            copied_definition.validate(),
            Err(CompilationProfileValidationError::InvalidNativeCodegenInventory)
        );

        let mut native_root = report(1_000_000);

        native_root.native_codegen = Some(inventory.clone());

        native_root
            .native_codegen
            .as_mut()
            .expect("fixture optional value must be present for mutation")
            .runtime_demands[0]
            .predecessor = None;

        assert!(native_root.validate().is_ok());

        let encoded = serde_json::to_vec(&native_root).expect("native root profile must serialize");

        let decoded: crate::CompilationProfileReport =
            serde_json::from_slice(&encoded).expect("native root profile must decode");

        assert_eq!(decoded.schema_revision, 1);
        assert_eq!(decoded, native_root);

        native_root
            .native_codegen
            .as_mut()
            .expect("fixture optional value must be present for mutation")
            .runtime_demands[0]
            .predecessor = Some(u32::MAX);

        assert_eq!(
            native_root.validate(),
            Err(CompilationProfileValidationError::InvalidNativeCodegenInventory)
        );

        let mut invalid_role_provider = report(1_000_000);

        invalid_role_provider.native_codegen = Some(inventory.clone());

        invalid_role_provider
            .native_codegen
            .as_mut()
            .expect("test inventory must exist")
            .runtime_demands[0]
            .provider
            .clear();

        assert_eq!(
            invalid_role_provider.validate(),
            Err(CompilationProfileValidationError::InvalidNativeCodegenInventory)
        );

        let mut fabricated_demand = report(1_000_000);

        fabricated_demand.native_codegen = Some(inventory.clone());

        fabricated_demand
            .native_codegen
            .as_mut()
            .expect("test inventory must exist")
            .demands
            .insert(
                1,
                crate::CompilationProfileNativeDemand {
                    predecessor: Some(0),
                    target: 0,
                    kind: crate::CompilationProfileNativeDemandKind::DirectCall,
                },
            );

        assert_eq!(
            fabricated_demand.validate(),
            Err(CompilationProfileValidationError::InvalidNativeCodegenInventory)
        );

        let mut unexplained_dependency = report(1_000_000);

        unexplained_dependency.native_codegen = Some(inventory.clone());

        unexplained_dependency
            .native_codegen
            .as_mut()
            .expect("test inventory must exist")
            .dependencies
            .insert(
                0,
                crate::CompilationProfileCodegenDependency {
                    source: 0,
                    target: 0,
                    kind: "definition".to_owned(),
                },
            );

        assert_eq!(
            unexplained_dependency.validate(),
            Err(CompilationProfileValidationError::InvalidNativeCodegenInventory)
        );

        let mut duplicate = report(1_000_000);

        duplicate.native_codegen = Some(inventory);

        duplicate.native_codegen.as_mut().expect("test inventory must exist").units[0]
            .instances
            .push(0);

        assert_eq!(
            duplicate.validate(),
            Err(CompilationProfileValidationError::InvalidNativeCodegenInventory)
        );
    }

    #[test]
    fn validation_rejects_inconsistent_scheduler_statistics() {
        let mut invalid = report(1_000_000);

        invalid.scheduler.maximum_active_workers = 2;

        assert_eq!(
            invalid.validate(),
            Err(CompilationProfileValidationError::InvalidSchedulerStatistics)
        );
    }

    #[test]
    fn validation_rejects_noncanonical_scheduling_wave_classes() {
        let mut invalid = report(1_000_000);

        let distribution = CompilationProfileCountDistribution {
            samples: 1,
            minimum: 1,
            median_upper_bound: 1,
            p95_upper_bound: 1,
            maximum: 1,
        };

        let class = CompilationProfileSchedulingWaveStatistics {
            operation_id: Some(1),
            query_id: Some(1_071),
            waves: 1,
            planned_items: 1,
            ready_items: 1,
            ready_width: distribution,
            active_workers: distribution,
        };

        invalid.scheduler.ready_waves = 2;
        invalid.scheduler.ready_items = 2;
        invalid.scheduler.maximum_ready_width = 1;
        invalid.scheduler.wave_classes = vec![class.clone(), class];

        assert_eq!(
            invalid.validate(),
            Err(CompilationProfileValidationError::InvalidSchedulerStatistics)
        );
    }

    #[test]
    fn validation_rejects_inconsistent_query_statistics() {
        let mut invalid = report(1_000_000);

        invalid.queries[0].evaluation_latency.samples = 2;

        assert_eq!(
            invalid.validate(),
            Err(CompilationProfileValidationError::InvalidQueryStatistics { id: invalid.queries[0].id })
        );
    }
}
