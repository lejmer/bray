use bray_bound_tree::{StorageDischarge, StorageProjection, StorageReferencePath};
use bray_symbols::{DependencyMutationKind, DependencyStorageEffect, DependencySubject};

use super::super::core::StorageFlowCollector;
use crate::CheckerRequestContext;
use crate::analysis::storage_flow::memory::{Effect, MutationTarget, State, Target};

impl<C: CheckerRequestContext + ?Sized> StorageFlowCollector<'_, C> {
    pub(in crate::analysis::storage_flow::check::analysis) fn resolve_effects(
        &self,
        memory: &State,
        storage: &bray_bound_tree::BoundCallStorage,
        selection: (
            &[DependencyStorageEffect],
            Option<&crate::ExecutionCallEvidence>,
            Option<(bray_bound_tree::BoundExecutionSite, &Target)>,
        ),
        mut input_regions: impl FnMut() -> Option<(std::sync::Arc<[Target]>, std::sync::Arc<[Target]>)>,
        mut resolve: impl FnMut(&DependencySubject, Option<&StorageReferencePath>, bool) -> Option<Vec<MutationTarget>>,
        mut carried: impl FnMut(
            &DependencySubject,
            &StorageReferencePath,
            bray_symbols::TypeId,
            bool,
        ) -> Option<Vec<Effect>>,
    ) -> Vec<Effect> {
        self.resolve_effect_routes(memory, storage, selection, &mut input_regions, &mut resolve, &mut carried)
    }

    fn resolve_effect_routes(
        &self,
        memory: &State,
        storage: &bray_bound_tree::BoundCallStorage,
        (effects, entry, staged): (
            &[DependencyStorageEffect],
            Option<&crate::ExecutionCallEvidence>,
            Option<(bray_bound_tree::BoundExecutionSite, &Target)>,
        ),
        input_regions: &mut impl FnMut() -> Option<(std::sync::Arc<[Target]>, std::sync::Arc<[Target]>)>,
        resolve: &mut impl FnMut(&DependencySubject, Option<&StorageReferencePath>, bool) -> Option<Vec<MutationTarget>>,
        carried: &mut impl FnMut(
            &DependencySubject,
            &StorageReferencePath,
            bray_symbols::TypeId,
            bool,
        ) -> Option<Vec<Effect>>,
    ) -> Vec<Effect> {
        let mut resolved = Vec::new();

        for effect in effects {
            let (effect, discharged) = effect.retirement_parts();

            let (subject, indirect, continues, kind, access_type, addressed) = match effect {
                DependencyStorageEffect::OrderedRetirement { .. } => {
                    unreachable!("retirement has one stated discharge prefix")
                }
                DependencyStorageEffect::Invocation(invocation) => {
                    let call = self.rebind_invocation(
                        memory,
                        storage,
                        (entry, staged),
                        invocation,
                        input_regions,
                        resolve,
                        carried,
                    );

                    match (input_regions(), call) {
                        (Some((raw, borrowed)), Some(call)) => {
                            resolved.push(Effect::Invocation { call: std::sync::Arc::new(call), raw, borrowed });
                        }
                        (regions, _) => {
                            resolved.push(Effect::Unknown);
                            resolved.extend(input_escapes(regions));
                        }
                    }

                    continue;
                }
                DependencyStorageEffect::Escape
                | DependencyStorageEffect::UnboundedMutation { kind: DependencyMutationKind::Escape, .. } => {
                    resolved.extend(input_escapes(input_regions()));

                    continue;
                }
                DependencyStorageEffect::UnboundedMutation { kind, access_type, ambient } => {
                    resolved.push(Effect::unbounded(*kind, *access_type, *ambient));
                    continue;
                }
                DependencyStorageEffect::Ambient => {
                    resolved.push(Effect::Ambient);
                    continue;
                }
                DependencyStorageEffect::Unknown => {
                    resolved.push(Effect::Unknown);
                    continue;
                }
                DependencyStorageEffect::Atomic => {
                    resolved.push(Effect::Atomic);
                    continue;
                }
                DependencyStorageEffect::Direct { addressed, subject, kind, access_type } => {
                    (subject, false, false, *kind, *access_type, *addressed)
                }
                DependencyStorageEffect::Indirect {
                    addressed,
                    reads,
                    reference,
                    projections,
                    kind,
                    access_type,
                } => (
                    reference,
                    true,
                    !projections.is_empty() || !reads.is_empty(),
                    *kind,
                    *access_type,
                    *addressed,
                ),
            };

            let path = storage.subject(subject).map(|(_, path)| path);
            let static_subject = subject.subject_root().is_static();

            if let DependencyMutationKind::DisposeCaptured { ty, include_inline } = kind
                && !static_subject
                && !indirect
                && entry.is_some()
            {
                if let Some(effects) = path.and_then(|path| carried(subject, path, ty, include_inline)) {
                    resolved.extend(effects);
                } else {
                    resolved.push(Effect::unbounded(kind, access_type, false));
                }

                continue;
            }

            let static_backing = static_subject
                && !addressed
                && !indirect
                && subject.projections().contains(&bray_symbols::DependencyProjection::OwnedTarget)
                && !subject
                    .projections()
                    .contains(&bray_symbols::DependencyProjection::AddressTarget);

            let values = self.request.semantic_values();

            let finish_route = |targets, continuation: Option<&StorageReferencePath>| {
                if let Some(continuation) = continuation {
                    memory.follow_effect_path(values, targets, continuation)
                } else {
                    Some(targets)
                }
            };

            let mut resolve_subject =
                |path: Option<&StorageReferencePath>, indirect, continuation: Option<&StorageReferencePath>| {
                    if subject.subject_root() == bray_symbols::DependencySubjectRoot::Result
                        && let Some((site, result)) = staged
                    {
                        return memory.staged_effect_targets(site, values, result, (path?, continuation), indirect);
                    }

                    let targets = resolve(subject, path, indirect)
                        .or_else(|| static_backing.then(|| self.static_effect_targets(subject, true)).flatten())?;

                    finish_route(targets, continuation)
                };

            let targets = (|| {
                let continuation = if continues {
                    Some(self.effect_continuation(storage, effect, entry)?)
                } else {
                    None
                };

                let continuation = continuation.as_deref();

                if static_subject
                    && !matches!(subject.subject_root(), bray_symbols::DependencySubjectRoot::StaticInstance(..))
                {
                    finish_route(
                        self.static_route_targets(memory, subject, static_backing, indirect)?,
                        continuation,
                    )
                } else {
                    resolve_subject(path, indirect, continuation)
                }
            })();

            let Some(targets) = targets else {
                resolved.extend(unresolved_route_effects(path, kind, access_type, &mut resolve_subject));

                continue;
            };

            if let DependencyMutationKind::DisposeCaptured { ty, include_inline } = kind {
                resolved.extend(targets.into_iter().filter_map(|target| match target.address {
                    Some(address) => memory.capture_cleanup(&address, ty, include_inline),
                    None => Some(memory.bounded_cleanup(&[target.footprint], ty, include_inline)),
                }));

                continue;
            }

            let duties = discharged
                .iter()
                .filter_map(|duty| {
                    let reached = self.resolve_effect_routes(
                        memory,
                        storage,
                        (std::slice::from_ref(duty), entry, staged),
                        input_regions,
                        resolve,
                        carried,
                    );

                    let [effect] = reached.as_slice() else {
                        return None;
                    };

                    let (cell, DependencyMutationKind::Discharge(ty)) = effect.cell_change()? else {
                        return None;
                    };

                    // A discharged cell is a proof fact. Alternative targets contribute only bounds.
                    Some(StorageDischarge { cell: cell.clone(), ty })
                })
                .collect::<Vec<_>>();

            push_target_effects(&mut resolved, memory, targets, (kind, access_type, addressed), &duties, staged);
        }

        resolved.sort_unstable();
        resolved.dedup();

        resolved
    }

    /// The route of an effect below its subject. Each element selected by an input binds to the element that the
    /// entry argument evaluates to, or to any element.
    fn effect_continuation<'storage>(
        &self,
        storage: &'storage bray_bound_tree::BoundCallStorage,
        effect: &DependencyStorageEffect,
        entry: Option<&crate::ExecutionCallEvidence>,
    ) -> Option<std::borrow::Cow<'storage, StorageReferencePath>> {
        Some(storage.effect_path(effect)?.bind_selectors(|projection| {
            let StorageProjection::ElementFromInput(ordinal) = projection else {
                return projection;
            };

            let value = entry.and_then(|entry| entry.arguments.get(&crate::ValueName::argument(ordinal)));

            value
                .and_then(|value| self.evaluated_element(value))
                .unwrap_or(StorageProjection::AnyElement)
        }))
    }

    /// The targets of a static subject. An indirect effect reaches the targets that each address refers to.
    fn static_route_targets(
        &self,
        memory: &State,
        subject: &DependencySubject,
        static_backing: bool,
        indirect: bool,
    ) -> Option<Vec<MutationTarget>> {
        let targets = self.static_effect_targets(subject, static_backing)?;

        if !indirect {
            return Some(targets);
        }

        targets.into_iter().try_fold(Vec::new(), |mut reached, target| {
            reached.extend(
                crate::analysis::storage_flow::memory::Source::Value(target.address?).mutation_targets(memory)?,
            );

            Some(reached)
        })
    }

    /// Expresses a pending invocation over this body's entry values. It remains pending
    /// only when every input route reaches an entry referent.
    #[expect(
        clippy::too_many_arguments,
        reason = "rebinding resolves routes with the invocation's own effect resolvers"
    )]
    fn rebind_invocation(
        &self,
        memory: &State,
        storage: &bray_bound_tree::BoundCallStorage,
        (entry, staged): (
            Option<&crate::ExecutionCallEvidence>,
            Option<(bray_bound_tree::BoundExecutionSite, &Target)>,
        ),
        invocation: &bray_symbols::DependencyEffectInvocation,
        input_regions: &mut impl FnMut() -> Option<(std::sync::Arc<[Target]>, std::sync::Arc<[Target]>)>,
        resolve: &mut impl FnMut(&DependencySubject, Option<&StorageReferencePath>, bool) -> Option<Vec<MutationTarget>>,
        carried: &mut impl FnMut(
            &DependencySubject,
            &StorageReferencePath,
            bray_symbols::TypeId,
            bool,
        ) -> Option<Vec<Effect>>,
    ) -> Option<DependencyStorageEffect> {
        let mut inputs = Vec::with_capacity(invocation.inputs.len());

        for (root, routes) in invocation.inputs.iter() {
            let mut rebound = Vec::new();

            for route in routes.iter() {
                let reached = self.resolve_effect_routes(
                    memory,
                    storage,
                    (std::slice::from_ref(route), entry, staged),
                    input_regions,
                    resolve,
                    carried,
                );

                for effect in reached {
                    let Effect::Mutation { address, footprint, .. } = &effect else {
                        return None;
                    };

                    let portable = self.portable_target_effect(
                        footprint,
                        address.as_ref() == Some(footprint),
                        DependencyMutationKind::Write,
                        None,
                    )?;

                    // Local storage can carry references to entry storage beyond any route.
                    let DependencyStorageEffect::Indirect { .. } = portable else {
                        return None;
                    };

                    rebound.push(portable);
                }
            }

            inputs.push((root.clone(), bray_base::sorted_unique_shared_slice(rebound)));
        }

        Some(DependencyStorageEffect::Invocation(std::sync::Arc::new(
            bray_symbols::DependencyEffectInvocation {
                callable: invocation.callable,
                requirement: invocation.requirement,
                inputs: inputs.into(),
            },
        )))
    }
}

/// The effects of a routed effect whose targets do not resolve. An escape still reaches the targets below an
/// admitted raw address on its route.
fn unresolved_route_effects(
    path: Option<&StorageReferencePath>,
    kind: DependencyMutationKind,
    access_type: Option<bray_symbols::TypeId>,
    mut resolve_subject: impl FnMut(
        Option<&StorageReferencePath>,
        bool,
        Option<&StorageReferencePath>,
    ) -> Option<Vec<MutationTarget>>,
) -> Vec<Effect> {
    if kind == DependencyMutationKind::Escape
        && let Some(path) = path
        && let Some((step, index, _, _)) = path
            .reads()
            .find(|(_, _, _, kind)| *kind == bray_symbols::DependencyReferenceKind::Address)
        && let Some(reached) = resolve_subject(Some(&path.prefix(index + 1, step + 1)), false, None)
    {
        // Unknown contents below an admitted raw address can publish
        // addresses carried by that region. The outer loan is no new root.
        return reached
            .into_iter()
            .map(|target| Effect::bounded(target.footprint, kind, access_type))
            .collect();
    }

    match kind {
        // An unresolved carried address can reach outside its known
        // subject; absence of a route does not establish no escape.
        DependencyMutationKind::Escape => vec![Effect::Escape(None)],
        DependencyMutationKind::Atomic => vec![Effect::Atomic],
        _ => vec![Effect::unbounded(kind, access_type, false)],
    }
}

/// Push the effect of a routed effect on each resolved target. A target of an effect that does not address it is
/// bounded. An exact retirement carries the discharges that complete before it.
fn push_target_effects(
    resolved: &mut Vec<Effect>,
    memory: &State,
    targets: Vec<MutationTarget>,
    (kind, access_type, addressed): (DependencyMutationKind, Option<bray_symbols::TypeId>, bool),
    duties: &[StorageDischarge],
    staged: Option<(bray_bound_tree::BoundExecutionSite, &Target)>,
) {
    for target in targets {
        let target = if addressed {
            target
        } else {
            bray_bound_tree::StorageMutationTarget::bounded(target.footprint)
        };

        let effects = Effect::through(target, kind, access_type);

        let effects = if kind == DependencyMutationKind::Retire
            && let Effect::Mutation { address: Some(address), .. } = &effects
        {
            // A nested retirement runs after the caller's already completed
            // exact moves. Carry that reached prestate with the retirement;
            // the unordered effect envelope cannot establish this order.
            let prefix = duties
                .iter()
                .cloned()
                .chain(memory.retirement_discharges(address, staged.map(|(site, _)| site)))
                .collect::<Vec<_>>();

            effects.with_retirement_discharges(prefix)
        } else {
            effects
        };

        resolved.push(effects);
    }
}

/// Publication of every admitted input region by an opaque callee.
fn input_escapes(regions: Option<(std::sync::Arc<[Target]>, std::sync::Arc<[Target]>)>) -> Vec<Effect> {
    let Some((raw, borrowed)) = regions else {
        return vec![Effect::Escape(None)];
    };

    let raw = (!raw.is_empty()).then_some(Effect::Escape(Some(raw)));
    let borrowed = (!borrowed.is_empty()).then_some(Effect::BorrowedReach(borrowed));

    raw.into_iter().chain(borrowed).collect()
}
