use bray_bound_tree::{BoundExecutionSite, StorageValueDestination, StorageValueInput};
use bray_symbols::CapturedValueTemplate as Value;

use super::super::super::state::ExecutionState;
use super::super::model::ExecutionFlowDomain;
use super::failures::ResolveWrite;
use crate::CheckerRequestContext;

impl<C: CheckerRequestContext + ?Sized> ExecutionFlowDomain<'_, '_, C> {
    pub(in crate::analysis) fn invocation_value_transitions(
        &self,
        state: &ExecutionState,
        invocation: BoundExecutionSite,
        bindings: &[bray_symbols::CapturedValueOutcome],
        resolve: &ResolveWrite<'_>,
    ) -> Vec<bray_bound_tree::StorageValueTransition> {
        let selection = invocation
            .expression()
            .and_then(|expression| self.semantics.selections().expression(expression));

        let storage = self.dependencies.calls().get(&invocation).map(|call| call.storage());

        self.entry_value_transitions(
            state.admitted_call(invocation),
            bindings,
            storage,
            |root| selection?.invocation_input_ordinal(invocation, root),
            resolve,
        )
    }

    pub(in crate::analysis::guarantee::flow) fn entry_value_transitions(
        &self,
        entry: Option<&crate::ExecutionCallEvidence>,
        bindings: &[bray_symbols::CapturedValueOutcome],
        storage: Option<&bray_bound_tree::BoundCallStorage>,
        ordinal: impl Fn(bray_symbols::DependencySubjectRoot) -> Option<bray_symbols::SymbolOrdinal>,
        resolve: &ResolveWrite<'_>,
    ) -> Vec<bray_bound_tree::StorageValueTransition> {
        bindings
            .iter()
            .enumerate()
            .map(|(index, outcome)| {
                let mut transition =
                    self.entry_value_transition(entry, outcome.guard, &outcome.bindings, storage, &ordinal, resolve);

                transition.source_row = Some(index);

                transition.outcome = transition
                    .outcome
                    .with_ownership(outcome.ownership.clone())
                    .with_carriers(self.bound_carriers(&outcome.carriers).iter().cloned());

                transition
            })
            .collect()
    }

    pub(super) fn entry_value_transition(
        &self,
        entry: Option<&crate::ExecutionCallEvidence>,
        guard: Option<bray_symbols::ConstantTermId>,
        bindings: &[(bray_symbols::DependencySubject, Value)],
        storage: Option<&bray_bound_tree::BoundCallStorage>,
        ordinal: &impl Fn(bray_symbols::DependencySubjectRoot) -> Option<bray_symbols::SymbolOrdinal>,
        resolve: &ResolveWrite<'_>,
    ) -> bray_bound_tree::StorageValueTransition {
        let mut writes = Vec::new();

        for (subject, template) in bindings {
            let value = self.storage_value_expression(template);

            if subject.subject_root() == bray_symbols::DependencySubjectRoot::Result {
                writes.push((subject, StorageValueDestination::Result, value, None, None));

                continue;
            }

            let Some(input) = ordinal(subject.subject_root()) else {
                continue;
            };

            let Some(descriptor) = entry.and_then(|entry| entry.argument_storage(input)) else {
                continue;
            };

            let Some((ty, path)) = storage.and_then(|storage| storage.mutable_write(subject)) else {
                continue;
            };

            let Some(targets) = resolve(descriptor, path) else {
                continue;
            };

            let first = path.steps().first().expect("a checked write follows its mutable descriptor");

            let projections = &path.projections()[..first.index()];

            let observed = projections
                .iter()
                .fold(descriptor.clone(), |value, field| value.project(*field));

            if let [target] = targets.as_slice()
                && let Some(address) = target.address.as_ref().filter(|target| target.is_exact())
                && let Some(expected) = observed.known_address()
            {
                let destination = StorageValueDestination::Current { target: address.clone(), ty, installed: false };

                let write = bray_bound_tree::StorageWriteInput {
                    input,
                    projections: projections.into(),
                    address: expected.clone(),
                };

                let exclusive = matches!(
                    first,
                    bray_bound_tree::StorageReferenceStep::ReadBorrow { mode: bray_symbols::BorrowKind::Mutable, .. }
                )
                .then_some(input);

                writes.push((subject, destination, value, Some(write), exclusive));

                continue;
            }

            writes.extend(targets.into_iter().map(|target| {
                (
                    subject,
                    StorageValueDestination::Region { target: target.footprint, via: subject.clone() },
                    value.clone(),
                    None,
                    None,
                )
            }));
        }

        // The exit describes writes in callee coordinates. Instantiation can make
        // independent formal destinations overlap, losing their exact final value.
        let conflicted = writes
            .iter()
            .enumerate()
            .filter_map(|(index, (_, destination, value, _, exclusive))| {
                let StorageValueDestination::Current { target, .. } = destination else {
                    return None;
                };

                writes
                    .iter()
                    .any(|(_, other, incoming, _, other_exclusive)| {
                        // Exclusive borrows admitted as different inputs never share storage.
                        if exclusive.zip(*other_exclusive).is_some_and(|(left, right)| left != right) {
                            return false;
                        }

                        let reached = match other {
                            StorageValueDestination::Result => return false,
                            StorageValueDestination::Current { target, .. }
                                if other != destination || incoming != value =>
                            {
                                target
                            }
                            StorageValueDestination::Current { .. } => return false,
                            StorageValueDestination::Region { target, .. } => target,
                        };

                        target.relationship_in_slots(reached, self.storage.identities())
                            != bray_bound_tree::StorageRelationship::Disjoint
                    })
                    .then_some(index)
            })
            .collect::<std::collections::BTreeSet<_>>();

        let mut write_inputs = Vec::new();

        let writes = writes
            .into_iter()
            .enumerate()
            .map(|(index, (subject, destination, value, input, _))| {
                let destination = match destination {
                    StorageValueDestination::Current { target, .. } if conflicted.contains(&index) => {
                        StorageValueDestination::Region { target, via: subject.clone() }
                    }
                    destination => {
                        // The bound destination and input retain the same immutable address paths.
                        write_inputs.extend(input);

                        destination
                    }
                };

                (destination, value)
            });

        let transition = bray_bound_tree::StorageValueTransition::new(guard, writes);

        transition.with_write_inputs(write_inputs)
    }

    pub(in crate::analysis::guarantee) fn bound_carriers(
        &self,
        carriers: &[bray_symbols::DependencyWitnessCarrier],
    ) -> std::sync::Arc<[bray_symbols::DependencyWitnessCarrier<bray_bound_tree::StorageProjection>]> {
        carriers
            .iter()
            .map(|carrier| {
                let path = crate::storage::storage_projections(self.request.semantic_values(), carrier.path())
                    .expect("checked result carrier retains its selected projections");

                carrier.remap(carrier.guarantee(), path)
            })
            .collect()
    }

    pub(in crate::analysis) fn storage_value_expression(
        &self,
        value: &Value,
    ) -> Value<StorageValueInput, bray_bound_tree::StorageProjection> {
        value
            .try_map(
                &mut |term| Ok::<_, ()>(StorageValueInput::Term(*term)),
                &mut |projection| {
                    crate::storage::storage_projections(self.request.semantic_values(), &[*projection])
                        .and_then(|values| values.into_iter().next())
                        .ok_or(())
                },
                &mut |root| Ok(root.clone()),
                &mut |callee| Ok(callee.clone()),
                &mut |variant| Ok(*variant),
            )
            .unwrap_or(Value::Unknown)
    }
}
