use std::collections::BTreeSet;

use bray_bound_tree::{
    CheckedMemoryOperationKind as Operation, StorageAddressValue, StorageInvalidation,
    StorageObservationKind as Observation, StorageRelationship,
};
use bray_symbols::DependencyMutationKind as Mutation;

use super::core::{OperationAccesses, StorageFlowCollector};
use crate::CheckerRequestContext;
use crate::analysis::storage_flow::memory::{Effect, State, Target};
use crate::analysis::storage_flow::model::StorageFlowState;

pub(super) fn location_effects(
    address: Option<&StorageAddressValue>,
    mutation: Mutation,
    ty: Option<bray_symbols::TypeId>,
) -> impl Iterator<Item = Effect> + '_ {
    let exact = address.is_some_and(StorageAddressValue::is_exact);
    let regions = address.and_then(StorageAddressValue::regions);
    let unbounded = regions.is_none().then(|| Effect::unbounded(mutation, ty, false));

    regions
        .into_iter()
        .flatten()
        .map(move |target| {
            if exact {
                Effect::at(target, mutation, ty)
            } else {
                Effect::bounded(target, mutation, ty)
            }
        })
        .chain(unbounded)
}

impl<C: CheckerRequestContext + ?Sized> StorageFlowCollector<'_, C> {
    pub(super) fn capture_transfer_accesses(
        &self,
        state: &StorageFlowState,
        execution: &crate::analysis::guarantee::ExecutionState,
        kind: crate::analysis::model::AnalysisOperationKind,
    ) -> OperationAccesses {
        kind.storage_plans(self.storage)
            .filter(|plan| {
                plan.purpose().transfers_value()
                    && !self.storage.access_is_produced_at(plan.access(), kind.occurrence())
            })
            .map(|plan| {
                let access = self.operation_access(plan, self.storage.effective_purpose(plan));
                let reached = self.evaluated_access(&state.memory, execution, access);

                (plan, reached)
            })
            .collect()
    }

    pub(super) fn value_transfer_effects(
        &self,
        kind: crate::analysis::model::AnalysisOperationKind,
        accesses: &OperationAccesses,
    ) -> Vec<Effect> {
        let mut effects = Vec::new();

        for plan in kind.storage_plans(self.storage).filter(|plan| {
            self.storage.effective_purpose(*plan) == bray_bound_tree::StorageAccessPurpose::Move
                && !self.storage.access_is_produced_at(plan.access(), kind.occurrence())
        }) {
            let ty = self
                .storage
                .access(plan.access())
                .expect("a checked move retains its type")
                .reached_type();

            let targets = accesses.get(&plan).expect("input transfer retains its resolved access");

            effects.extend(location_effects(
                targets.as_ref().map(|targets| &targets.address),
                Mutation::Consume,
                Some(ty),
            ));
        }

        // Evaluated result handles retire after their destination is published.
        // They are separate from mutations of the source values used here.
        effects
    }

    /// `loans` are the loans that stayed active while the effects were performed.
    pub(super) fn preserve_storage_values(
        &mut self,
        (state, loans): (&StorageFlowState, &BTreeSet<bray_bound_tree::BorrowCapabilityId>),
        (occurrence, operation): (
            bray_bound_tree::BoundExecutionSite,
            Option<&bray_bound_tree::CheckedMemoryOperation>,
        ),
        effects: Option<&[Effect]>,
        invalidation: &mut StorageInvalidation,
    ) {
        if invalidation.observation_transition() == bray_bound_tree::StorageObservationTransition::Unchanged {
            return;
        }

        let memory = &state.memory;

        // Classify once per resolved effect. Keep its target and scope until the
        // observation decision, rather than reducing all transfers to a type set.
        let unknown = [Effect::Unknown];
        let transfers = self.effect_transfers(memory, operation, effects.unwrap_or(&unknown));

        let ambient = std::cell::OnceCell::new();

        let survives = |target: &Target,
                        observation: Observation,
                        owner: Option<bray_symbols::TypeId>,
                        borrow: Option<bray_symbols::BorrowKind>| {
            transfers.iter().all(|(effect, ty, raw)| {
                if effect.is_unlocated_deallocation() && !memory.unlocated_deallocation_may_reach(target) {
                    return true;
                }

                // A shared loan suspends every change to its reached storage, also
                // through raw pointers and foreign code. Only mutable observations
                // can still change: protected storage, such as an atomic, and state
                // the loan doesn't cover, such as a pointee behind a raw pointer field.
                if borrow == Some(bray_symbols::BorrowKind::Shared) && (!raw || observation != Observation::Mutable) {
                    return true;
                }

                if !self.transports_observation(observation, (effect, *ty, *raw), owner) {
                    return true;
                }

                let retained = match effect {
                    Effect::Mutation { footprint: reached, .. } => {
                        let writes_inside_payload = !raw
                            && observation == Observation::Discriminant
                            && reached.projections().len() > target.projections().len()
                            && target.contains_storage(reached);

                        writes_inside_payload
                            || memory.target_relationship(reached, target) == StorageRelationship::Disjoint
                    }
                    effect if effect.is_ambient() => ambient
                        .get_or_init(|| memory.ambient_regions(effects.unwrap_or(&unknown), Some(occurrence)))
                        .as_ref()
                        .is_some_and(|(regions, unknown)| {
                            (!*unknown || !memory.unknown_reference_may_reach(target))
                                && regions.iter().all(|reached| {
                                    memory.target_relationship(reached, target) == StorageRelationship::Disjoint
                                })
                                && match effect {
                                    Effect::CapturedCleanup { inline, .. } => inline.iter().all(|reached| {
                                        memory.target_relationship(reached, target) == StorageRelationship::Disjoint
                                    }),
                                    _ => true,
                                }
                        }),
                    _ => false,
                };

                retained
            })
        };

        match invalidation {
            StorageInvalidation::All { stable_values, stable_descriptors, .. }
            | StorageInvalidation::Observed { stable_values, stable_descriptors, .. } => {
                for observations in self.input.footprint.owned_observations.values() {
                    for (path, observation) in observations {
                        if !matches!(
                            observation,
                            Observation::Value
                                | Observation::InlineBits
                                | Observation::Discriminant
                                | Observation::Address
                        ) {
                            continue;
                        }

                        if survives(&Target::storage(path.clone()), *observation, None, None) {
                            observation.record_preservation(path.clone(), stable_descriptors, stable_values);
                        }
                    }
                }

                for (path, marker) in &self.input.footprint.empty_markers {
                    if !survives(&Target::storage(path.clone()), Observation::Marker(*marker), None, None) {
                        continue;
                    }

                    stable_values.insert(path.clone(), bray_bound_tree::StorageObservationKind::Value);
                }
            }
            StorageInvalidation::Unchanged => return,
        }

        let shared = |target: &Target, observation, ty| {
            survives(target, observation, Some(ty), Some(bray_symbols::BorrowKind::Shared))
        };

        let active = |target: &Target, observation, ty, shared| {
            survives(
                target,
                observation,
                Some(ty),
                Some(if shared {
                    bray_symbols::BorrowKind::Shared
                } else {
                    bray_symbols::BorrowKind::Mutable
                }),
            )
        };

        self.preserve_active_borrows(loans, memory, &active, invalidation);

        self.preserve_shared_views(
            memory,
            &shared,
            &|slot| survives(slot, Observation::Address, None, None),
            invalidation,
        );

        self.preserve_typed_pointees(memory, &survives, invalidation);
    }

    /// Each effect that can transfer stored values, with the type it transfers and whether it acts through a raw
    /// address. Escapes, borrowed reaches and atomic effects transfer nothing.
    fn effect_transfers<'effects>(
        &mut self,
        memory: &State,
        operation: Option<&bray_bound_tree::CheckedMemoryOperation>,
        effects: &'effects [Effect],
    ) -> Vec<(&'effects Effect, Option<bray_symbols::TypeId>, bool)> {
        let typed_transfer = operation.and_then(|operation| match operation.kind() {
            Operation::Read {
                pointee,
                kind: bray_bound_tree::MemoryReadKind::Move,
            }
            | Operation::VolatileRead {
                pointee,
                kind: bray_bound_tree::MemoryReadKind::Move,
                ..
            }
            | Operation::Write { pointee }
            | Operation::Copy { pointee, .. }
            | Operation::VolatileWrite { pointee, .. } => Some(*pointee),
            Operation::UninitMove { element }
            | Operation::UninitAssumeInitialized { element }
            | Operation::UninitWrite { element } => Some(*element),
            _ => None,
        });

        let raw_operation = operation.is_some_and(|operation| {
            matches!(
                operation.kind(),
                Operation::Read { .. }
                    | Operation::VolatileRead { .. }
                    | Operation::Write { .. }
                    | Operation::Copy { .. }
                    | Operation::VolatileWrite { .. }
            )
        });

        let mut transfers = Vec::new();

        for effect in effects {
            let raw = raw_operation
                || match effect {
                    Effect::Mutation { access_type: Some(ty), .. }
                    | Effect::UnboundedMutation { access_type: Some(ty), .. } => {
                        crate::representation::reference_kind(self.request, *ty)
                            == Some(bray_symbols::DependencyReferenceKind::Address)
                    }
                    _ => false,
                };

            let ty = match effect {
                Effect::Escape(_)
                | Effect::BorrowedReach(_)
                | Effect::Atomic
                | Effect::Mutation { kind: Mutation::Escape | Mutation::Atomic, .. }
                | Effect::UnboundedMutation { kind: Mutation::Escape | Mutation::Atomic, .. } => continue,
                Effect::Mutation { kind: Mutation::Replace(ty), .. }
                | Effect::UnboundedMutation { kind: Mutation::Replace(ty), .. } => Some(*ty),
                Effect::Mutation {
                    kind: Mutation::Write | Mutation::Consume | Mutation::Clear,
                    access_type: Some(ty),
                    ..
                }
                | Effect::UnboundedMutation {
                    kind: Mutation::Write | Mutation::Consume | Mutation::Clear,
                    access_type: Some(ty),
                    ..
                } if raw => crate::representation::reference_target_type(self.request, *ty),
                Effect::Mutation {
                    address: Some(target),
                    kind: Mutation::Write | Mutation::Consume | Mutation::Clear,
                    ..
                } => {
                    if let Some(ty) = typed_transfer {
                        Some(ty)
                    } else {
                        match memory.projected_type(self.request, target) {
                            Ok(ty) => ty,
                            Err(error) => {
                                self.fail_query(error);

                                None
                            }
                        }
                    }
                }
                _ => typed_transfer,
            };

            transfers.push((effect, ty, raw));
        }

        transfers
    }

    /// Whether a transfer can change an observation of storage owned by a value of type `owner`.
    fn transports_observation(
        &self,
        observation: Observation,
        (effect, ty, raw): (&Effect, Option<bray_symbols::TypeId>, bool),
        owner: Option<bray_symbols::TypeId>,
    ) -> bool {
        match observation {
            Observation::Marker(marker) => ty
                .and_then(|ty| self.input.footprint.inline_carriers(ty))
                .is_none_or(|markers| markers.contains(&marker)),
            Observation::Identity => !raw || self.transfers_owner(owner, ty),
            Observation::Value | Observation::InlineBits | Observation::Mutable => {
                // A typed move can retire only the nominal carriers it moves.
                // Scalar fields alone provide no such ownership bound. Writes
                // still change data through aliases of different nominal types.
                let moving = matches!(
                    effect,
                    Effect::Mutation { kind: Mutation::Consume, .. }
                        | Effect::UnboundedMutation { kind: Mutation::Consume, .. }
                );

                !moving || !raw || self.transfers_owner(owner, ty)
            }
            // Tags are actual stored data. A surviving marker or owner
            // identity alone cannot preserve an overwritten variant.
            Observation::Discriminant | Observation::Address => true,
            _ => false,
        }
    }

    /// Whether a transfer of type `ty` can move an inline carrier of `owner`. Unknown carriers can.
    fn transfers_owner(&self, owner: Option<bray_symbols::TypeId>, ty: Option<bray_symbols::TypeId>) -> bool {
        owner
            .and_then(|owner| self.input.footprint.inline_carriers(owner))
            .zip(ty.and_then(|ty| self.input.footprint.inline_carriers(ty)))
            .is_none_or(|(owner, transfer)| owner.is_empty() || !owner.is_disjoint(transfer))
    }

    /// Record the ordinary inline observations of typed storage that survive the transfers.
    fn preserve_typed_pointees(
        &self,
        memory: &State,
        survives: &impl Fn(&Target, Observation, Option<bray_symbols::TypeId>, Option<bray_symbols::BorrowKind>) -> bool,
        invalidation: &mut StorageInvalidation,
    ) {
        let pointees = match invalidation {
            StorageInvalidation::All { stable_pointees, .. }
            | StorageInvalidation::Observed { stable_pointees, .. } => stable_pointees,
            StorageInvalidation::Unchanged => unreachable!("physical preservation follows flow resolution"),
        };

        for (target, ty) in memory
            .typed_storage()
            .filter(|(target, _)| target.value_observation_path().is_none())
        {
            let mut observations = self
                .input
                .footprint
                .typed_observations(ty)
                .filter(|(path, kind)| {
                    kind.is_ordinary_inline() && survives(&target.project(path), *kind, Some(ty), None)
                })
                .map(|(path, kind)| (std::sync::Arc::<[bray_bound_tree::StorageProjection]>::from(path), kind))
                .peekable();

            if observations.peek().is_some() {
                pointees.entry((target.clone(), ty)).or_default().extend(observations);
            }
        }
    }
}
