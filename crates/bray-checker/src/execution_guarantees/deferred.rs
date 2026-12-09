use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use super::{ExecutionCallEvidence, ExecutionCondition, ExecutionObservationKind, ExecutionProof};
use crate::{ExecutionConditionKind as Kind, ValueName, ValueOrigin};
use bray_bound_tree::StorageDeferredProducer;

type Selection = BTreeSet<(ExecutionCondition, bool)>;

#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub(crate) enum FrameReportOwner {
    Boundary(bray_bound_tree::CallReportOutput),
    Payload(bray_symbols::DependencySubject),
}

/// An invocation's captured environment and selection facts, retained by its actual frame value.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct ExecutionDeferredInvocation<Entry = Arc<ExecutionCallEvidence>> {
    /// Selected callable and witnesses. Its operand positions describe the captured environment.
    pub(crate) callee: Option<Arc<bray_symbols::CapturedCallable>>,
    /// The operation's already resolved storage transition, captured once at formation.
    pub(crate) transition: Option<Arc<bray_bound_tree::StorageDeferredTransition>>,
    pub(crate) entry: Entry,
    /// Result dependencies bound when this frame captures its evaluated inputs.
    pub(crate) completed: Option<Arc<BTreeSet<bray_symbols::DependencyRequirement>>>,
    pub(crate) reports: BTreeMap<FrameReportOwner, crate::dependency::ReportCandidates>,
    pub(crate) selection: BTreeSet<(ExecutionCondition, bool)>,
}

impl<Entry> ExecutionDeferredInvocation<Entry> {
    pub(crate) fn has_receiver(&self) -> bool {
        self.callee.as_ref().is_some_and(|callee| callee.receiver.is_some())
    }
}

/// Feasible latent producers carried directly by one future or task value.
#[derive(Clone, Debug, Default, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct ExecutionDeferredValue {
    pub(crate) producers: BTreeMap<StorageDeferredProducer, ExecutionDeferredInvocation>,
    pub(crate) unknown: Option<ExecutionDeferredInvocation<()>>,
}

impl ExecutionDeferredValue {
    /// Retains captured inputs and their evidence under the reached frame owner.
    pub(crate) fn rebase_inputs(self: &Arc<Self>, holder: ValueName, proof: Option<&ExecutionProof<'_>>) -> Arc<Self> {
        let holder = Arc::new(holder);
        let mut updated = Arc::clone(self);

        for (source, producer) in &self.producers {
            if let Some(entry) = rebased_frame_entry(&producer.entry, &holder, proof) {
                Arc::make_mut(&mut updated)
                    .producers
                    .get_mut(source)
                    .expect("rebasing retains the actual frame producer")
                    .entry = Arc::new(entry);
            }
        }

        updated
    }

    pub(crate) fn retiring_storage(
        self: &Arc<Self>,
        retirements: &[(bray_bound_tree::StorageTarget, bray_bound_tree::StorageValueRetirement)],
    ) -> Arc<Self> {
        let mut updated = Arc::clone(self);

        for (source, producer) in &self.producers {
            if let Some(transition) = producer
                .transition
                .as_ref()
                .and_then(|transition| transition.retired(retirements))
            {
                Arc::make_mut(&mut updated)
                    .producers
                    .get_mut(source)
                    .expect("retirement keeps every frame producer")
                    .transition = Some(Arc::new(transition));
            }
        }

        if let Some(transition) = self
            .unknown
            .as_ref()
            .and_then(|producer| producer.transition.as_ref())
            .and_then(|transition| transition.retired(retirements))
        {
            Arc::make_mut(&mut updated)
                .unknown
                .as_mut()
                .expect("retirement keeps the opaque producer")
                .transition = Some(Arc::new(transition));
        }

        updated
    }

    pub(crate) fn conditions(&self) -> impl Iterator<Item = &ExecutionCondition> {
        self.producers
            .values()
            .flat_map(|producer| {
                producer
                    .entry
                    .conditions()
                    .chain(producer.selection.iter().map(|(condition, _)| condition))
            })
            .chain(
                self.unknown
                    .iter()
                    .flat_map(|unknown| unknown.selection.iter().map(|(condition, _)| condition)),
            )
    }

    pub(super) fn rebind_input_conditions(
        self: &Arc<Self>,
        rename: &impl Fn(&ExecutionCondition) -> ExecutionCondition,
        rename_owner: &impl Fn(&ExecutionCondition) -> ExecutionCondition,
    ) -> Arc<Self> {
        let mut updated = Arc::clone(self);

        for (source, producer) in &self.producers {
            if let Some(entry) = producer.entry.joined_conditions(rename, rename_owner) {
                Arc::make_mut(&mut updated)
                    .producers
                    .get_mut(source)
                    .expect("substitution retains the captured frame producer")
                    .entry = Arc::new(entry);
            }
        }

        updated
    }

    pub(crate) fn try_map_conditions<E>(
        &self,
        mut map: impl FnMut(&ExecutionCondition) -> Result<ExecutionCondition, E>,
    ) -> Result<Self, E> {
        let mut mapped = self.clone();

        for (key, original) in &self.producers {
            let producer = mapped.producers.get_mut(key).expect("mapping retains every frame alternative");

            producer.entry = Arc::new(original.entry.try_map_conditions(&mut map)?);

            producer.selection = original
                .selection
                .iter()
                .map(|(condition, holds)| Ok((map(condition)?, *holds)))
                .collect::<Result<_, E>>()?;
        }

        if let Some(original) = &self.unknown {
            let unknown = mapped.unknown.as_mut().expect("mapping retains the opaque alternative");

            unknown.selection = original
                .selection
                .iter()
                .map(|(condition, holds)| Ok((map(condition)?, *holds)))
                .collect::<Result<_, E>>()?;
        }

        Ok(mapped)
    }
}

fn rebased_frame_entry(
    entry: &ExecutionCallEvidence,
    holder: &Arc<ValueName>,
    proof: Option<&ExecutionProof<'_>>,
) -> Option<ExecutionCallEvidence> {
    let mut sources = entry.input_sources.clone();
    let mut nested_copies = BTreeMap::new();
    let owners = frame_input_identities(entry, holder, &mut nested_copies, &mut sources, proof.is_some());
    let copies = frame_input_copies(entry, holder, &mut sources, proof.is_some());

    let values = owners
        .iter()
        .chain(&nested_copies)
        .chain(&copies)
        .map(|(old, reached)| (old.clone(), reached.clone()))
        .collect();

    let substitution = super::ExecutionSubstitution::frame_inputs(&values, &owners);
    let mut rebased = entry.joined_values(&substitution)?;

    rebased.input_sources = sources;

    if let Some(proof) = proof
        && !copies.is_empty()
    {
        // Import only premises about the immutable data being detached here.
        // An already retained input keeps the facts in its own capture.
        let captured = |value: &ExecutionCondition| value.selector_name().is_some() && copies.contains_key(value);

        for (condition, holds) in proof.ordinary_premises() {
            if !condition.contains_trusted()
                && condition.observes_only(captured)
                && condition.observations().any(&captured)
            {
                substitution.value(condition).assume(*holds, &mut rebased.assumptions);
            }
        }
    }

    Some(rebased)
}

type InputSources = BTreeMap<ValueName, BTreeSet<ExecutionCondition>>;

fn frame_input_identities(
    entry: &ExecutionCallEvidence,
    holder: &Arc<ValueName>,
    copies: &mut BTreeMap<ExecutionCondition, ExecutionCondition>,
    sources: &mut InputSources,
    reached: bool,
) -> BTreeMap<ExecutionCondition, ExecutionCondition> {
    let mut owners = BTreeMap::new();
    let mut scopes = vec![(entry, Arc::clone(holder))];
    let mut visited = std::collections::HashSet::new();

    while let Some((scope, holder)) = scopes.pop() {
        if !visited.insert((std::ptr::from_ref(scope), Arc::clone(&holder))) {
            continue;
        }

        bind_frame_input_scope(scope, &holder, &mut owners, &mut scopes, sources);

        if !std::ptr::eq(scope, entry) {
            copies.extend(frame_input_copies(scope, &holder, sources, reached));
        }
    }

    owners
}

fn bind_frame_input_scope<'a>(
    entry: &'a ExecutionCallEvidence,
    holder: &Arc<ValueName>,
    owners: &mut BTreeMap<ExecutionCondition, ExecutionCondition>,
    scopes: &mut Vec<(&'a ExecutionCallEvidence, Arc<ValueName>)>,
    sources: &mut InputSources,
) {
    let mut bind_owner = |source, reached| {
        owners
            .entry(source)
            .and_modify(|prior| {
                if *prior != reached {
                    *prior = ExecutionCondition::unknown();
                }
            })
            .or_insert(reached);
    };

    for (argument, value) in entry.positional_arguments() {
        let Some((observation, _)) = value.storage_contents() else {
            continue;
        };

        if frame_input_root(observation).is_none()
            && !matches!(observation.kind(), Kind::PostState(_, _) | Kind::Expression(_) | Kind::Joined(_, _))
        {
            continue;
        }

        let input = frame_input(entry, holder, argument, observation, sources);

        // A captured copy no longer observes the staging slot for the next invocation.
        bind_owner(observation.clone(), ExecutionCondition::new(Kind::Input(input)));
    }

    for argument in entry.owned_inputs.iter().copied() {
        let Some(value) = entry.arguments.get(&ValueName::argument(argument)) else {
            continue;
        };

        let mut pending = vec![value];
        let mut visited = std::collections::HashSet::new();

        while let Some(value) = pending.pop() {
            if !visited.insert(std::ptr::from_ref(value.kind())) {
                continue;
            }

            let ownership = value.ownership_identity();

            if matches!(ownership, Some((ExecutionObservationKind::Reference, _))) {
                continue;
            }

            if let Kind::DeferredValue { value, .. } = value.kind() {
                pending.push(value);
            } else {
                pending.extend(value.owned_components());
            }

            let Some((ExecutionObservationKind::Owned, owner)) = ownership else {
                continue;
            };

            let Some((root, path)) = owner.observation_path() else {
                continue;
            };

            let captured =
                frame_input_root(&root).is_some() || matches!(root.kind(), Kind::Expression(_) | Kind::Joined(_, _));

            let input = frame_input(entry, holder, argument, if captured { &root } else { owner }, sources);

            if let Kind::DeferredValue { frame, .. } = value.kind() {
                let nested = Arc::new(path.into_iter().fold(input.clone(), ValueName::component));

                scopes.extend(
                    frame
                        .producers
                        .values()
                        .map(|producer| (producer.entry.as_ref(), Arc::clone(&nested))),
                );
            }

            if captured {
                bind_owner(root, ExecutionCondition::new(Kind::Input(input)));
            }
        }
    }
}

fn frame_input_copies(
    entry: &ExecutionCallEvidence,
    holder: &Arc<ValueName>,
    sources: &mut InputSources,
    reached: bool,
) -> BTreeMap<ExecutionCondition, ExecutionCondition> {
    let mut copies = BTreeMap::new();

    for (argument, value) in entry.positional_arguments().filter(|(_, value)| !value.is_reference()) {
        for observed in value.computed_value().observations() {
            let Kind::ScalarValue(origin) = observed.kind() else {
                continue;
            };

            if frame_input_root(origin).is_none() && !(reached && origin.selector_name().is_some()) {
                continue;
            }

            let input = frame_input(entry, holder, argument, origin, sources);

            // Rebind the datum itself. It can already sit inside a scalar observation.
            copies.entry(observed.clone()).or_insert_with(|| {
                ExecutionCondition::new(Kind::ScalarValue(Arc::new(ExecutionCondition::new(Kind::Input(input)))))
            });
        }
    }

    copies
}

/// Names argument `argument` of the frame in `holder`, which captured `value`, and records the caller's values that
/// it can hold.
fn frame_input(
    entry: &ExecutionCallEvidence,
    holder: &Arc<ValueName>,
    argument: bray_symbols::SymbolOrdinal,
    value: &ExecutionCondition,
    sources: &mut InputSources,
) -> ValueName {
    let input = ValueName {
        root: ValueOrigin::FrameInput {
            holder: Arc::clone(holder),
            argument,
            ty: entry.types.type_of(value),
        },
        projections: Arc::new([]),
    };

    let held = match frame_input_root(value) {
        Some(root) => sources.get(&root).cloned().unwrap_or_default(),
        None => [value.clone()].into(),
    };

    sources.entry(input.clone()).or_default().extend(held);

    input
}

/// The frame input that `value` is part of.
fn frame_input_root(value: &ExecutionCondition) -> Option<ValueName> {
    match value.kind() {
        Kind::Input(ValueName {
            root: root @ ValueOrigin::FrameInput { .. },
            ..
        }) => Some(root.clone().into()),
        _ => None,
    }
}

impl ExecutionCallEvidence {
    /// The caller's values that the frame input that `value` is part of can hold.
    pub(crate) fn frame_input_sources(&self, value: &ExecutionCondition) -> impl Iterator<Item = &ExecutionCondition> {
        frame_input_root(value)
            .and_then(|root| self.input_sources.get(&root))
            .into_iter()
            .flatten()
    }

    /// Names each frame input that can hold only one of the caller's values after that value.
    pub(crate) fn named_after_sources(&self, value: &ExecutionCondition) -> ExecutionCondition {
        let values = self
            .input_sources
            .iter()
            .filter_map(|(input, sources)| {
                let mut sources = sources.iter();
                let source = sources.next().filter(|_| sources.next().is_none())?;

                Some((ExecutionCondition::new(Kind::Input(input.clone())), source.clone()))
            })
            .collect();

        super::ExecutionSubstitution::new(&values, &BTreeMap::new()).value(value)
    }
}

impl ExecutionDeferredValue {
    pub(crate) fn effects(
        &self,
        proof: &super::ExecutionProof<'_>,
    ) -> Option<bray_symbols::DependencyEffectOutcomes<bray_bound_tree::StorageEffect>> {
        use bray_bound_tree::StorageEffectRow;

        if self.unknown_possible(proof) {
            return None;
        }

        let mut effects = bray_symbols::DependencyEffectOutcomes::new([]);

        for producer in self
            .producers
            .values()
            .filter(|producer| deferred_possible(&producer.selection, proof))
        {
            let transfer = producer.transition.as_ref()?;
            let resolved = transfer.effects.as_ref()?;

            let normal_rows = transfer
                .effect_rows
                .iter()
                .flat_map(|rows| rows.range(StorageEffectRow::Normal(0)..=StorageEffectRow::Normal(usize::MAX)))
                .map(|(row, effects)| {
                    let StorageEffectRow::Normal(index) = row else {
                        unreachable!("normal effect range retains only normal rows");
                    };

                    (*index, effects)
                });

            if normal_rows.clone().any(|(index, _)| !producer.entry.outputs.is_admitted(index)) {
                let selected = normal_rows
                    .filter(|(index, _)| producer.entry.outputs.is_admitted(*index))
                    .flat_map(|(_, effects)| effects.iter().cloned());

                effects.merge(&resolved.clone().with_normal(selected));
            } else {
                effects.merge(resolved);
            }
        }

        Some(effects)
    }

    /// Reads the performed prefix from its activated body, preserving an opaque kind envelope.
    pub(crate) fn failure_effects(
        &self,
        proof: &super::ExecutionProof<'_>,
        kind: bray_symbols::DependencyFailureKind,
        row: Option<usize>,
    ) -> Option<Vec<bray_bound_tree::StorageEffect>> {
        if self.unknown_possible(proof) {
            return None;
        }

        let mut effects = BTreeSet::new();

        for producer in self
            .producers
            .values()
            .filter(|producer| deferred_possible(&producer.selection, proof))
        {
            let transfer = producer.transition.as_ref()?;

            if let Some(failures) = producer.entry.failure_rows.as_deref() {
                let feasible = failures.iter().filter(|failure| {
                    failure.covers(kind)
                        && row.is_none_or(|row| row == failure.index)
                        && failure.guard.as_ref().is_none_or(|guard| proof.can_assume(guard, true))
                });

                let resolved = feasible
                    .map(|failure| {
                        let prefix = transfer
                            .effect_rows
                            .as_ref()?
                            .get(&bray_bound_tree::StorageEffectRow::Abnormal(kind, failure.index))?;

                        effects.extend(prefix.iter().cloned());

                        Some(())
                    })
                    .collect::<Option<()>>();

                if resolved.is_some() {
                    continue;
                }
            }

            effects.extend(transfer.effects.as_ref()?.failure(kind).iter().cloned());
        }

        Some(effects.into_iter().collect())
    }

    pub(crate) fn cell_changes(
        &self,
        proof: &super::ExecutionProof<'_>,
        failure: Option<(bray_symbols::DependencyFailureKind, Option<usize>)>,
    ) -> Option<Arc<[bray_bound_tree::StorageEffect]>> {
        use bray_bound_tree::StorageEffectRow;

        if self.unknown_possible(proof) {
            return None;
        }

        let mut possible = Vec::new();

        for producer in self
            .producers
            .values()
            .filter(|producer| deferred_possible(&producer.selection, proof))
        {
            let rows = producer.transition.as_ref()?.effect_rows.as_ref()?;

            if let Some((kind, selected)) = failure {
                let failures = producer.entry.failure_rows.as_deref()?;

                possible.extend(
                    failures
                        .iter()
                        .filter(|row| {
                            row.covers(kind)
                                && selected.is_none_or(|selected| row.index == selected)
                                && row.guard.as_ref().is_none_or(|guard| proof.can_assume(guard, true))
                        })
                        .map(|row| rows.get(&StorageEffectRow::AbnormalCells(kind, row.index))),
                );
            } else {
                let start = possible.len();

                possible.extend(
                    rows.range(StorageEffectRow::Normal(0)..=StorageEffectRow::Normal(usize::MAX))
                        .filter_map(|(row, _)| {
                            let StorageEffectRow::Normal(index) = *row else {
                                unreachable!("normal effect range retains only normal rows");
                            };

                            producer
                                .entry
                                .outputs
                                .is_admitted(index)
                                .then(|| rows.get(&StorageEffectRow::NormalCells(index)))
                        }),
                );

                if possible.len() == start {
                    return None;
                }
            }
        }

        bray_symbols::common_cell_changes(possible.into_iter())
    }

    pub(crate) fn cleanup_effects(
        &self,
        discard_result: bool,
        proof: &super::ExecutionProof<'_>,
    ) -> Option<Vec<bray_bound_tree::StorageEffect>> {
        if self.unknown_possible(proof) {
            return None;
        }

        let mut effects = BTreeSet::new();

        for producer in self
            .producers
            .values()
            .filter(|producer| deferred_possible(&producer.selection, proof))
        {
            let retained = producer.transition.as_ref()?;

            effects.extend(retained.captured_cleanup.as_ref()?.iter().cloned());

            if discard_result {
                effects.extend(retained.result_cleanup.as_ref()?.iter().cloned());
            }
        }

        Some(effects.into_iter().collect())
    }
}

impl<Entry> ExecutionDeferredInvocation<Entry> {
    pub(crate) fn merge_capture(&mut self, incoming: &Self) -> bool {
        assert_eq!(
            self.callee, incoming.callee,
            "one selected deferred producer retains its exact callable and witness choices"
        );

        let before = self.selection.len();

        self.selection.retain(|fact| incoming.selection.contains(fact));

        let mut changed = before != self.selection.len();

        changed |=
            bray_bound_tree::StorageDeferredTransition::merge_alternative(&mut self.transition, &incoming.transition);

        match (&mut self.completed, &incoming.completed) {
            (Some(previous), Some(incoming)) if !incoming.is_subset(previous) => {
                Arc::make_mut(previous).extend(incoming.iter().cloned());
                changed = true;
            }
            (Some(_), None) => {
                self.completed = None;
                changed = true;
            }
            _ => {}
        }

        for (output, incoming) in &incoming.reports {
            if let Some(reports) = self.reports.get_mut(output) {
                changed |= reports.merge(incoming);
            } else {
                self.reports.insert(output.clone(), incoming.clone());
                changed = true;
            }
        }

        changed
    }
}

impl ExecutionDeferredValue {
    pub(crate) fn merge(&mut self, incoming: &Self, cache: &super::ExecutionProofCache) -> bool {
        let mut changed = false;

        for (source, candidate) in &incoming.producers {
            if let Some(previous) = self.producers.get_mut(source) {
                if previous != candidate {
                    if previous.entry != candidate.entry {
                        changed |= Arc::make_mut(&mut previous.entry).intersect_guarded(
                            &candidate.entry,
                            cache,
                            Some([&previous.selection, &candidate.selection]),
                        );
                    }

                    changed |= previous.merge_capture(candidate);
                }
            } else {
                // Producers share captured evidence while each flow branch owns its selection facts.
                self.producers.insert(source.clone(), candidate.clone());
                changed = true;
            }
        }

        if let Some(incoming) = &incoming.unknown {
            if let Some(previous) = &mut self.unknown {
                changed |= previous.merge_capture(incoming);
            } else {
                self.unknown = Some(incoming.clone());
                changed = true;
            }
        }

        changed
    }
}

pub(crate) fn deferred_selection<'a>(facts: impl IntoIterator<Item = &'a (ExecutionCondition, bool)>) -> Selection {
    facts
        .into_iter()
        .filter(|(condition, _)| !condition.contains_trusted() && !condition.observes_live(None))
        .cloned()
        .collect()
}

pub(crate) fn deferred_possible(guard: &Selection, proof: &crate::execution_guarantees::ExecutionProof<'_>) -> bool {
    !guard.iter().any(|(condition, holds)| proof.decide(condition) == Some(!holds))
}

impl ExecutionDeferredValue {
    pub(crate) fn unknown(facts: &Selection) -> Self {
        Self {
            unknown: Some(ExecutionDeferredInvocation {
                callee: None,
                transition: None,
                entry: (),
                selection: deferred_selection(facts),
                completed: None,
                reports: BTreeMap::new(),
            }),
            ..Self::default()
        }
    }

    /// Retains the incoming branch's ordinary selection on the actual frame alternatives.
    pub(crate) fn constrain_selection(&mut self, facts: &Selection) {
        let facts = deferred_selection(facts);

        for guard in self
            .producers
            .values_mut()
            .map(|candidate| &mut candidate.selection)
            .chain(self.unknown.iter_mut().map(|candidate| &mut candidate.selection))
        {
            guard.extend(facts.iter().cloned());
        }
    }

    pub(crate) fn unknown_possible(&self, proof: &crate::execution_guarantees::ExecutionProof<'_>) -> bool {
        self.unknown
            .as_ref()
            .is_some_and(|candidate| deferred_possible(&candidate.selection, proof))
    }

    /// Forgets every fact that names a join path after `last`.
    pub(crate) fn retire_join_paths(self: &Arc<Self>, last: u32) -> Arc<Self> {
        let mut updated = self.retire_selection(|condition| condition.last_join_path() > last);

        let retired = updated
            .producers
            .values()
            .map(|producer| {
                let mut entry = Arc::clone(&producer.entry);

                entry.retire_join_paths(last);

                entry
            })
            .collect::<Vec<_>>();

        if updated
            .producers
            .values()
            .zip(&retired)
            .any(|(producer, entry)| !Arc::ptr_eq(&producer.entry, entry))
        {
            for (producer, entry) in Arc::make_mut(&mut updated).producers.values_mut().zip(retired) {
                producer.entry = entry;
            }
        }

        updated
    }

    pub(crate) fn retire_selection(self: &Arc<Self>, stale: impl Fn(&ExecutionCondition) -> bool) -> Arc<Self> {
        let affected = self
            .unknown
            .iter()
            .map(|candidate| &candidate.selection)
            .chain(self.producers.values().map(|candidate| &candidate.selection))
            .flatten()
            .any(|(condition, _)| stale(condition));

        if !affected {
            return Arc::clone(self);
        }

        let mut updated = self.as_ref().clone();

        for guard in updated
            .unknown
            .iter_mut()
            .map(|candidate| &mut candidate.selection)
            .chain(updated.producers.values_mut().map(|candidate| &mut candidate.selection))
        {
            guard.retain(|(condition, _)| !stale(condition));
        }

        Arc::new(updated)
    }

    /// Expires the reused evaluation in the actual frame's private admissions.
    pub(crate) fn retire_evaluation(
        self: &Arc<Self>,
        mutation: bray_bound_tree::StorageMutation,
        stale: &impl Fn(&ExecutionCondition) -> bool,
    ) -> Arc<Self> {
        let mut updated = self.retire_selection(stale);

        if updated
            .producers
            .values()
            .any(|producer| producer.entry.observes_retiring_evaluation(stale))
        {
            let frame = Arc::make_mut(&mut updated);

            for producer in frame
                .producers
                .values_mut()
                .filter(|producer| producer.entry.observes_retiring_evaluation(stale))
            {
                Arc::make_mut(&mut producer.entry).retire_evaluation(mutation, stale);
            }
        }

        updated
    }
}
