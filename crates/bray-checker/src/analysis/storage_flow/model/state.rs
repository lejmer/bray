use super::StorageFlowInput;
use bray_bound_tree::{BorrowCapabilityId, BoundExpressionId, StorageIdentityId, StoragePlan};
use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet, btree_map::Entry};
use std::sync::Arc;

use crate::analysis::outcomes::{CleanupProgress, OutcomeState};
use bray_bound_tree::{ReportDependencies, StorageInitialization};

/// The effects performed on the paths to a state, each with the path guard that holds wherever it happened.
pub(in crate::analysis::storage_flow) type EffectPrefix =
    bray_bound_tree::PathGuarded<bray_symbols::DependencyStorageEffect>;

pub(in crate::analysis) type ReachedInputWrites =
    BTreeMap<bray_symbols::DependencySubject, bray_bound_tree::StorageObservedTarget>;

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub(in crate::analysis) struct StorageFlowState {
    pub(in crate::analysis::storage_flow) reachable: bool,
    pub(in crate::analysis::storage_flow) execution: Option<crate::analysis::guarantee::ExecutionState>,
    pub(in crate::analysis::storage_flow) refinements: crate::analysis::refinement::RefinementSet,
    pub(in crate::analysis) initialization: StorageInitialization,
    pub(in crate::analysis::storage_flow) observed_pattern_bindings: BTreeSet<StorageIdentityId>,
    pub(in crate::analysis::storage_flow) active_borrows: BTreeSet<BorrowCapabilityId>,
    pub(in crate::analysis::storage_flow) definitely_active_borrows: BTreeSet<BorrowCapabilityId>,
    // Committed writes into entry referents along every path to this state.
    pub(in crate::analysis::storage_flow) written_inputs: ReachedInputWrites,
    // Committed writes into entry referents along some paths to this state but not every path. The exit facts can
    // still describe the value on each path.
    pub(in crate::analysis::storage_flow) partial_writes: ReachedInputWrites,
    pub(in crate::analysis::storage_flow) effect_prefix: EffectPrefix,
    // Admitted inputs shared by both successors before applying the normal outcome.
    pub(in crate::analysis::storage_flow) failure_entry: Option<AdmittedFailure>,
    pub(in crate::analysis::storage_flow) cleanup: Option<CleanupProgress>,
    pub(in crate::analysis::storage_flow) result_dependencies: crate::dependency::ResultState,
    pub(in crate::analysis::storage_flow) memory: crate::analysis::storage_flow::memory::State,
    reports: BTreeMap<Option<BoundExpressionId>, RetainedReports>,
    pub(in crate::analysis) recovered: bool,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(in crate::analysis::storage_flow) struct AdmittedFailure {
    pub(in crate::analysis::storage_flow) occurrence: bray_bound_tree::BoundExecutionSite,
    pub(in crate::analysis::storage_flow) state: Arc<StorageFlowState>,
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
struct RetainedReports {
    dependencies: Arc<ReportDependencies>,
    pending: bool,
}

impl OutcomeState for StorageFlowState {
    fn cleanup_progress(&self) -> Option<&CleanupProgress> {
        self.cleanup.as_ref()
    }
}

impl RetainedReports {
    fn merge(&mut self, incoming: &Self, path: Option<u32>) -> bool {
        let changed = self.dependencies.merge(&incoming.dependencies, path);

        let pending = self.pending;

        self.pending |= incoming.pending;

        changed || self.pending != pending
    }

    /// Edits the requirements' guards, copying the shared dependencies only when the edit changes them.
    fn edit_guards(
        &mut self,
        edit: impl FnOnce(&mut bray_bound_tree::PathGuarded<bray_symbols::DependencyRequirement>) -> bool,
    ) -> bool {
        let mut requirements = self.dependencies.requirements.clone();

        let changed = edit(&mut requirements);

        if changed {
            Arc::make_mut(&mut self.dependencies).requirements = requirements;
        }

        changed
    }
}

fn record_written_input(
    writes: &mut ReachedInputWrites,
    subject: bray_symbols::DependencySubject,
    target: bray_bound_tree::StorageObservedTarget,
) {
    if let Some((existing_subject, existing_target)) =
        writes.iter().find(|(existing_subject, _)| existing_subject.contains(&subject))
    {
        if existing_subject == &subject {
            assert_eq!(
                existing_target, &target,
                "one formal input write retains one reached typed target"
            );
        }

        return;
    }

    writes.retain(|existing_subject, _| !subject.contains(existing_subject));
    writes.insert(subject, target);
}

impl StorageFlowState {
    pub(in crate::analysis::storage_flow) fn record_written_input(
        &mut self,
        subject: bray_symbols::DependencySubject,
        target: bray_bound_tree::StorageObservedTarget,
    ) {
        record_written_input(&mut self.written_inputs, subject, target);
    }

    pub(in crate::analysis) fn absent_paths(
        &self,
        root: Option<StorageIdentityId>,
    ) -> impl Iterator<Item = &bray_bound_tree::StoragePath> + Clone {
        self.initialization.absent(root).chain(self.memory.no_payload_paths(root))
    }

    pub(in crate::analysis::storage_flow) fn has_absent_path(&self, path: &bray_bound_tree::StoragePath) -> bool {
        self.initialization.is_absent(path) || self.memory.has_no_payload(path)
    }

    /// Whether this slot or one of its enclosing slots is currently absent.
    pub(in crate::analysis::storage_flow) fn is_path_absent(&self, path: &bray_bound_tree::StoragePath) -> bool {
        self.has_absent_path(path)
            || (0..path.projections.len()).rev().any(|length| {
                self.has_absent_path(&bray_bound_tree::StoragePath {
                    root: path.root,
                    projections: path.projections[..length].into(),
                })
            })
    }

    pub(in crate::analysis::storage_flow) fn no_payload_paths(
        &self,
        root: StorageIdentityId,
    ) -> impl Iterator<Item = &bray_bound_tree::StoragePath> + Clone {
        self.initialization
            .no_payload(Some(root))
            .chain(self.memory.no_payload_paths(Some(root)))
    }

    pub(in crate::analysis::storage_flow) fn failure_at(
        &self,
        occurrence: bray_bound_tree::BoundExecutionSite,
    ) -> Option<&AdmittedFailure> {
        self.failure_entry.as_ref().filter(|entry| entry.occurrence == occurrence)
    }

    pub(in crate::analysis::storage_flow) fn retain_reports(
        &mut self,
        boundary: Option<BoundExpressionId>,
        dependencies: Arc<ReportDependencies>,
        pending: bool,
    ) {
        self.merge_retained_reports(boundary, Cow::Owned(RetainedReports { dependencies, pending }));
    }

    fn merge_retained_reports(
        &mut self,
        boundary: Option<BoundExpressionId>,
        reports: Cow<'_, RetainedReports>,
    ) -> bool {
        match self.reports.entry(boundary) {
            Entry::Vacant(entry) => {
                entry.insert(reports.into_owned());

                true
            }
            Entry::Occupied(mut entry) => entry.get_mut().merge(&reports, None),
        }
    }

    /// The dependencies of the reports retained at this exit, each with the path guard where a report retains it.
    pub(in crate::analysis::storage_flow) fn completed_report(
        &self,
    ) -> Option<bray_bound_tree::PathGuarded<bray_symbols::DependencyRequirement>> {
        if self.reports.is_empty() {
            return None;
        }

        let mut requirements = bray_bound_tree::PathGuarded::default();

        for report in self.reports.values() {
            requirements.include(&report.dependencies.requirements);
        }

        Some(requirements)
    }

    pub(in crate::analysis::storage_flow) fn pending_report_boundaries(
        &self,
    ) -> impl Iterator<Item = Option<BoundExpressionId>> + '_ {
        self.reports
            .iter()
            .filter_map(|(boundary, reports)| reports.pending.then_some(*boundary))
    }

    pub(in crate::analysis::storage_flow) fn end_storage_lifetime(
        &mut self,
        identity: StorageIdentityId,
        storage: &StoragePlan,
        input: &StorageFlowInput,
    ) {
        let slot = bray_bound_tree::StorageTarget::storage(bray_bound_tree::StoragePath::root(identity));

        if bray_bound_tree::storage_identity_transfers_at_unit_exit(storage, identity)
            || self.retained_report_value_requires(bray_bound_tree::BoundDependencySubject::Storage(identity))
            || self.recovered
            || self.active_borrows.iter().any(|borrow| {
                if self.memory.borrow_address(*borrow).is_some_and(|address| {
                    !address.is_unknown() && !address.is_displaced() && !address.targets.is_empty()
                }) {
                    self.memory.borrow_relationship(*borrow, std::iter::once(&slot), true)
                        != bray_bound_tree::StorageRelationship::Disjoint
                } else {
                    storage
                        .borrow_capability(*borrow)
                        .is_some_and(|borrow| storage.root_identity(borrow.access()) == Some(identity))
                }
            })
        {
            return;
        }

        if let Some(execution) = &mut self.execution {
            execution.end_storage_lifetime(identity);
        }

        self.forget_storage(identity, storage, input);
    }

    fn retain_unheld_borrows(
        &self,
        ended: &mut BTreeSet<BorrowCapabilityId>,
        storage: &StoragePlan,
        input: &StorageFlowInput,
        future_accesses: Option<&[bray_bound_tree::StorageAccessId]>,
    ) {
        use bray_bound_tree::BoundDependencySubject::BorrowCapability;

        let loans =
            self.memory.surviving_value_loans(
                |path| {
                    self.value_is_live(path)
                        && future_accesses.is_none_or(|accesses| {
                            input.cleanup_requirements.get(path.root).is_some_and(|requirement| {
                                requirement.transfers() || Self::owns_cleanup(input, path.root)
                            }) || accesses.iter().any(|access| {
                                storage.relationship_to_path(*access, path)
                                    != bray_bound_tree::StorageRelationship::Disjoint
                            })
                        })
                },
                |path| Self::owns_cleanup(input, path.root),
            );

        let reports = self
            .reachable_reports(|_| true)
            .flat_map(|report| report.subjects.iter().copied())
            .filter_map(|subject| match subject {
                BorrowCapability(borrow) => Some(borrow),
                _ => None,
            });

        for loan in loans.chain(reports) {
            ended.remove(&loan);

            if ended.is_empty() {
                break;
            }
        }
    }

    pub(in crate::analysis::storage_flow) fn reachable_reports<'state>(
        &'state self,
        owner_remains: impl Fn(StorageIdentityId) -> bool + 'state,
    ) -> impl Iterator<Item = &'state ReportDependencies> + 'state {
        let carried = self.memory.carried_reports(move |target| {
            target
                .storage_path()
                .is_none_or(|path| self.value_is_live(path) && owner_remains(path.root))
        });

        self.reports.values().map(|report| report.dependencies.as_ref()).chain(carried)
    }

    pub(super) fn retained_report_value_requires(&self, subject: bray_bound_tree::BoundDependencySubject) -> bool {
        self.reachable_reports(|_| true)
            .any(|report| report.subjects.contains(&subject))
    }

    pub(in crate::analysis::storage_flow) fn retained_dependencies<'a>(
        &'a self,
        input: &'a StorageFlowInput,
    ) -> impl Iterator<Item = bray_bound_tree::BoundDependencySubject> + 'a {
        self.initialization
            .live()
            .filter(|owner| !self.initialization.is_fully_moved(*owner) && Self::owns_cleanup(input, *owner))
            .map(bray_bound_tree::BoundDependencySubject::Storage)
            .chain(self.carried_cleanup_subjects(input))
            .chain(
                self.reachable_reports(|_| true)
                    .flat_map(|report| report.subjects.iter().copied()),
            )
    }

    fn carried_cleanup_subjects<'a>(
        &'a self,
        input: &'a StorageFlowInput,
    ) -> impl Iterator<Item = bray_bound_tree::BoundDependencySubject> + 'a {
        self.memory
            .carried_value_subjects(move |path| self.value_is_live(path) && Self::owns_cleanup(input, path.root))
    }

    fn value_is_live(&self, path: &bray_bound_tree::StoragePath) -> bool {
        self.initialization.is_live(path.root)
            && !self.initialization.is_fully_moved(path.root)
            && !self.is_path_absent(path)
    }

    /// A committed replacement ends displaced loans whose support has no surviving owner.
    pub(in crate::analysis::storage_flow) fn release_displaced_loans(
        &mut self,
        mut displaced: BTreeSet<BorrowCapabilityId>,
        storage: &StoragePlan,
        input: &StorageFlowInput,
    ) {
        if displaced.is_empty() || !self.reachable || self.recovered {
            return;
        }

        displaced.retain(|loan| {
            self.active_borrows.contains(loan)
                && storage
                    .borrow_capability(*loan)
                    .is_some_and(|borrow| borrow.entry_binding().is_none())
        });

        if displaced.is_empty() {
            return;
        }

        self.end_borrows(displaced, storage, input, None);
    }

    pub(in crate::analysis::storage_flow) fn transfer_report_boundary(
        &mut self,
        boundary: BoundExpressionId,
        parent: Option<BoundExpressionId>,
        caught: bool,
    ) -> Option<Arc<ReportDependencies>> {
        let report = self.reports.remove(&Some(boundary))?;

        if caught {
            Some(report.dependencies)
        } else {
            self.merge_retained_reports(parent, Cow::Owned(report));

            None
        }
    }

    fn owns_cleanup(input: &StorageFlowInput, owner: StorageIdentityId) -> bool {
        input.cleanup_requirements.get(owner).is_some_and(|requirement| {
            !requirement.transfers()
                && matches!(
                    requirement.cleanup(),
                    bray_bound_tree::AsyncStorageCleanupRequirement::Cleanup(_)
                )
        })
    }

    pub(in crate::analysis::storage_flow) fn end_borrows(
        &mut self,
        mut ended: BTreeSet<BorrowCapabilityId>,
        storage: &StoragePlan,
        input: &StorageFlowInput,
        future_accesses: Option<&[bray_bound_tree::StorageAccessId]>,
    ) {
        if ended.is_empty() {
            return;
        }

        self.retain_unheld_borrows(&mut ended, storage, input, future_accesses);

        if ended.is_empty() {
            return;
        }

        let mut supported = BTreeSet::new();

        for &borrow in self.active_borrows.difference(&ended) {
            if let Some(reached) = self.memory.borrow_ancestors(borrow) {
                supported.extend(reached.iter().copied().filter(|ancestor| ended.contains(ancestor)));
            } else if let Some(chain) =
                super::super::memory::borrow_chain_from(storage, Some(&self.memory), Some(borrow))
            {
                supported.extend(chain.into_iter().filter(|ancestor| ended.contains(ancestor)));
            }
        }

        ended.retain(|borrow| !supported.contains(borrow));

        if ended.is_empty() {
            return;
        }

        self.memory.end_borrows(&ended);
        self.active_borrows.retain(|borrow| !ended.contains(borrow));

        self.definitely_active_borrows.retain(|borrow| !ended.contains(borrow));
    }

    pub(in crate::analysis::storage_flow) fn invalidate_observed_absence(
        &mut self,
        invalidation: &bray_bound_tree::StorageInvalidation,
        discriminants: &BTreeMap<StorageIdentityId, BTreeSet<bray_bound_tree::StoragePath>>,
    ) {
        self.initialization.invalidate_payloads(|payload| {
            let Some((_, parent)) = payload.projections.split_last() else {
                return invalidation.invalidates_path(payload);
            };

            let descriptor = bray_bound_tree::StoragePath { root: payload.root, projections: parent.into() };

            let observed = discriminants
                .get(&descriptor.root)
                .is_some_and(|paths| paths.contains(&descriptor));

            invalidation.invalidates_discriminant(&descriptor, observed)
        });
    }

    pub(in crate::analysis::storage_flow) fn entry(
        values: &bray_symbols::SemanticValueStore,
        storage: &StoragePlan,
        input: &StorageFlowInput,
    ) -> Self {
        let initialized = storage
            .identity_entries()
            .filter_map(|(id, identity)| {
                (identity.is_initialized_at_entry() && !input.unused_entry_storage.contains(&id)).then_some(id)
            })
            .collect::<BTreeSet<_>>();

        let active_borrows = storage
            .borrow_capability_entries()
            .filter_map(|(id, capability)| capability.entry_binding().is_some().then_some(id))
            .collect::<BTreeSet<_>>();

        let mut memory = crate::analysis::storage_flow::memory::State::for_storage(
            storage,
            &input.cleanup_requirements,
            &input.footprint.complete_reference_types,
        );

        for capability in &active_borrows {
            let borrow = storage.borrow_capability(*capability).expect("entry capability is planned");

            if let Some(path) = storage.logical_path(borrow.access()) {
                let ty = storage
                    .access(borrow.access())
                    .expect("entry borrow has a planned target")
                    .reached_type();

                memory.begin_entry_borrow(*capability, path.clone(), ty);
            }
        }

        input.initialize_entry_references(values, &mut memory, &initialized);

        Self {
            reachable: true,
            execution: None,
            refinements: Default::default(),
            initialization: StorageInitialization::created(initialized),
            observed_pattern_bindings: BTreeSet::new(),
            definitely_active_borrows: active_borrows.clone(),
            active_borrows,
            memory,
            written_inputs: BTreeMap::new(),
            partial_writes: BTreeMap::new(),
            effect_prefix: EffectPrefix::default(),
            failure_entry: None,
            cleanup: None,
            result_dependencies: Default::default(),
            reports: BTreeMap::new(),
            recovered: false,
        }
    }

    pub(in crate::analysis::storage_flow) fn merge<'join>(
        &mut self,
        incoming: &Self,
        join: impl Into<crate::analysis::guarantee::ExecutionJoin<'join>>,
    ) -> bool {
        if !incoming.reachable {
            return false;
        }

        if !self.reachable {
            // Each block owns its task-local state after propagation.
            *self = incoming.clone();

            return true;
        }

        let join = join.into();

        let latest = self.join_paths().max(incoming.join_paths());

        // The execution join can rename the target's earlier path names. Its effects and reports name them too.
        let shift = match (&self.execution, &incoming.execution, join) {
            (Some(target), Some(incoming), crate::analysis::guarantee::ExecutionJoin::Block(block)) => {
                crate::analysis::guarantee::join_shift(target, incoming.join_paths(), Some(block))
            }
            _ => None,
        };

        if let Some((first, by)) = shift {
            self.effect_prefix.shift_join_paths(first, by);

            for reports in self.reports.values_mut() {
                reports.edit_guards(|requirements| requirements.shift_join_paths(first, by));
            }

            self.memory
                .edit_report_guards(first - 1, |requirements| requirements.shift_join_paths(first, by));
        }

        let execution_changed =
            crate::analysis::guarantee::merge_execution(&mut self.execution, &incoming.execution, join);

        let paths = self.join_paths();

        let failure_changed = if let Some(branch) = &incoming.failure_entry {
            if let Some(previous) = &mut self.failure_entry {
                assert_eq!(
                    branch.occurrence, previous.occurrence,
                    "merged attempts retain their admitted invocation"
                );

                !Arc::ptr_eq(&previous.state, &branch.state)
                    && Arc::make_mut(&mut previous.state).merge(&branch.state, join)
            } else {
                self.failure_entry = incoming.failure_entry.clone();

                true
            }
        } else {
            false
        };

        // The effects and retained reports of each side keep the condition of the path that the execution join
        // named.
        let path = (paths > latest).then_some(paths);

        let effects_changed =
            self.effect_prefix.join(&incoming.effect_prefix, path) | self.effect_prefix.retire_join_paths(paths);

        let writes_changed =
            if self.written_inputs == incoming.written_inputs && self.partial_writes == incoming.partial_writes {
                false
            } else {
                let mut writes = ReachedInputWrites::new();

                for (subject, target) in &self.written_inputs {
                    for (other_subject, other_target) in &incoming.written_inputs {
                        if subject.contains(other_subject) {
                            record_written_input(&mut writes, other_subject.clone(), other_target.clone());
                        } else if other_subject.contains(subject) {
                            record_written_input(&mut writes, subject.clone(), target.clone());
                        }
                    }
                }

                let mut partial = ReachedInputWrites::new();

                for (subject, target) in [
                    &self.written_inputs,
                    &self.partial_writes,
                    &incoming.written_inputs,
                ]
                .into_iter()
                .chain([&incoming.partial_writes])
                .flatten()
                {
                    record_written_input(&mut partial, subject.clone(), target.clone());
                }

                partial.retain(|subject, _| {
                    !writes
                        .keys()
                        .any(|written| written.contains(subject) || subject.contains(written))
                });

                let changed = self.written_inputs != writes || self.partial_writes != partial;

                self.written_inputs = writes;
                self.partial_writes = partial;

                changed
            };

        let dependencies_changed = self.result_dependencies.merge(&incoming.result_dependencies);

        let mut reports_changed = false;

        let boundaries = self
            .reports
            .keys()
            .chain(incoming.reports.keys())
            .copied()
            .collect::<BTreeSet<_>>();

        let absent = RetainedReports::default();

        for boundary in boundaries {
            let incoming = incoming.reports.get(&boundary).unwrap_or(&absent);
            let reports = self.reports.entry(boundary).or_default();

            reports_changed |= reports.merge(incoming, path)
                | reports.edit_guards(|requirements| requirements.retire_join_paths(paths));
        }

        let refinements_changed = self.refinements.intersect(&incoming.refinements);
        let observed_count = self.observed_pattern_bindings.len();
        let borrow_count = self.active_borrows.len();
        let definite_borrow_count = self.definitely_active_borrows.len();
        let was_recovered = self.recovered;

        self.observed_pattern_bindings
            .retain(|storage| incoming.observed_pattern_bindings.contains(storage));

        let memory_changed = self
            .memory
            .merge(&incoming.memory, &self.initialization, &incoming.initialization, path)
            | self
                .memory
                .edit_report_guards(paths, |requirements| requirements.retire_join_paths(paths));

        let initialization_changed = self.initialization.join(&incoming.initialization);

        self.active_borrows.extend(incoming.active_borrows.iter().copied());

        self.definitely_active_borrows
            .retain(|borrow| incoming.definitely_active_borrows.contains(borrow));

        self.recovered |= incoming.recovered;

        effects_changed
            || failure_changed
            || writes_changed
            || dependencies_changed
            || reports_changed
            || execution_changed
            || refinements_changed
            || initialization_changed
            || self.observed_pattern_bindings.len() != observed_count
            || self.active_borrows.len() != borrow_count
            || self.definitely_active_borrows.len() != definite_borrow_count
            || memory_changed
            || self.recovered != was_recovered
    }

    pub(in crate::analysis::storage_flow) const fn exit_writes(&self) -> crate::analysis::guarantee::ExitWrites<'_> {
        crate::analysis::guarantee::ExitWrites {
            every_path: &self.written_inputs,
            some_paths: &self.partial_writes,
        }
    }

    fn join_paths(&self) -> u32 {
        self.execution
            .as_ref()
            .map_or(0, crate::analysis::guarantee::ExecutionState::join_paths)
    }

    /// Loans carried by the value currently in one owner. A moved-out part carries its
    /// loans to its destination, so the source owner no longer holds them.
    pub(in crate::analysis::storage_flow) fn held_value_loans<'a>(
        &'a self,
        owner: &'a bray_bound_tree::StorageTarget,
    ) -> impl Iterator<Item = BorrowCapabilityId> + 'a {
        self.memory.value_loans(owner, |path| !self.is_path_absent(path))
    }

    pub(in crate::analysis::storage_flow) fn forget_storage(
        &mut self,
        identity: StorageIdentityId,
        storage: &StoragePlan,
        input: &StorageFlowInput,
    ) {
        let displaced = if self.active_borrows.is_empty() {
            BTreeSet::new()
        } else {
            let slot = bray_bound_tree::StorageTarget::storage(bray_bound_tree::StoragePath::root(identity));

            self.held_value_loans(&slot).collect()
        };

        self.initialization.remove(identity);
        self.observed_pattern_bindings.remove(&identity);
        self.memory.forget(identity);
        self.release_displaced_loans(displaced, storage, input);
    }

    pub(in crate::analysis::storage_flow) fn retain_live_storage(&mut self) {
        self.initialization.retain_live();

        self.observed_pattern_bindings
            .retain(|identity| self.initialization.is_live(*identity));

        self.memory.retain_live(&self.initialization);
    }
}
