use bray_bound_tree::{StorageDischarge, StorageIdentity, StoragePath, StorageProjection};
use bray_symbols::{DependencyMutationKind, DependencyStorageEffect, DependencySubject, TypeData};

use super::super::core::StorageFlowCollector;
use crate::CheckerRequestContext;
use crate::analysis::storage_flow::memory::{Effect, Origin, Target};
use crate::analysis::storage_flow::model::{EffectPrefix, StorageFlowState};

impl<C: CheckerRequestContext + ?Sized> StorageFlowCollector<'_, C> {
    pub(in crate::analysis::storage_flow::check::analysis) fn record_resolved_effects(
        &mut self,
        memory: &crate::analysis::storage_flow::memory::State,
        effects: &[Effect],
        mut prefix: Option<&mut EffectPrefix>,
    ) {
        if !self.publish && prefix.is_none() {
            return;
        }

        for effect in effects {
            match effect {
                Effect::Escape(_)
                | Effect::BorrowedReach(_)
                | Effect::Mutation { kind: DependencyMutationKind::Escape, .. } => {}
                Effect::Mutation { address, footprint, discharged, kind, access_type } => {
                    let by_operand = address.as_ref() == Some(footprint);
                    let discharged = discharged.as_deref().unwrap_or_default();

                    let footprint_discharges = if by_operand {
                        discharged
                    } else {
                        &[]
                    };

                    self.record_target_effect(
                        memory,
                        footprint,
                        by_operand,
                        *kind,
                        *access_type,
                        footprint_discharges,
                        prefix.as_deref_mut(),
                    );

                    if let Some(operand) = address
                        && operand != footprint
                    {
                        self.record_target_effect(
                            memory,
                            operand,
                            true,
                            *kind,
                            *access_type,
                            discharged,
                            prefix.as_deref_mut(),
                        );
                    }
                }
                Effect::UnboundedMutation { kind, access_type, ambient } => {
                    self.record_effect(
                        DependencyStorageEffect::UnboundedMutation {
                            kind: *kind,
                            access_type: *access_type,
                            ambient: *ambient,
                        },
                        prefix.as_deref_mut(),
                    );
                }
                Effect::CapturedCleanup { ty, sources, inline, .. } => {
                    let mut complete = !sources.is_empty() && inline.iter().all(|target| sources.contains(target));

                    for source in sources.iter() {
                        if let Some(effect) = self.portable_cleanup_source(source, *ty, inline.contains(source)) {
                            self.record_effect(effect, prefix.as_deref_mut());
                        } else {
                            complete = false;
                        }
                    }

                    if !complete {
                        self.record_effect(
                            DependencyStorageEffect::UnboundedMutation {
                                kind: DependencyMutationKind::Cleanup(*ty),
                                access_type: Some(*ty),
                                ambient: false,
                            },
                            prefix.as_deref_mut(),
                        );
                    }
                }
                Effect::Ambient => self.record_effect(DependencyStorageEffect::Ambient, prefix.as_deref_mut()),
                Effect::Unknown => self.record_effect(DependencyStorageEffect::Unknown, prefix.as_deref_mut()),
                // Its input escapes remain pending with the selection, not published here.
                Effect::Invocation { call, .. } => self.record_effect((**call).clone(), prefix.as_deref_mut()),
                Effect::Atomic => self.record_effect(DependencyStorageEffect::Atomic, prefix.as_deref_mut()),
            }
        }
    }

    pub(in crate::analysis::storage_flow::check::analysis) fn portable_cleanup_source(
        &self,
        source: &Target,
        ty: bray_symbols::TypeId,
        include_inline: bool,
    ) -> Option<DependencyStorageEffect> {
        if source.previous {
            return None;
        }

        let kind = DependencyMutationKind::DisposeCaptured { ty, include_inline };
        let effect = self.portable_target_effect(source, false, kind, Some(ty))?;

        matches!(effect, DependencyStorageEffect::Direct { kind: reached, .. } | DependencyStorageEffect::Indirect { kind: reached, .. } if reached == kind)
            .then_some(effect)
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "effect publication keeps the actual operand and its performed discharge prefix together"
    )]
    pub(in crate::analysis::storage_flow::check::analysis) fn record_target_effect(
        &mut self,
        memory: &crate::analysis::storage_flow::memory::State,
        target: &Target,
        addressed: bool,
        kind: DependencyMutationKind,
        access_type: Option<bray_symbols::TypeId>,
        discharged: &[StorageDischarge],
        mut prefix: Option<&mut EffectPrefix>,
    ) {
        if !self.publish && prefix.is_none() {
            return;
        }

        if matches!(target.origin, Origin::Returned { .. }) && kind != DependencyMutationKind::Atomic {
            // Alias bounds retain the possible region, not the disposed value's layout.
            let kind = kind.region_kind().unlocated_kind();

            let (origins, unbounded) = memory.effect_origins(target);

            if unbounded && kind != DependencyMutationKind::Escape {
                // An independent alternative may reach external storage, without granting freshness.
                self.record_effect(
                    DependencyStorageEffect::UnboundedMutation { kind, access_type, ambient: true },
                    prefix.as_deref_mut(),
                );
            }

            // Preserve every possible input region and the actual ownership transition.
            for origin in origins {
                self.record_target_effect(memory, origin, false, kind, access_type, &[], prefix.as_deref_mut());
            }

            return;
        }

        if let Some(effect) = self.portable_target_effect(target, addressed, kind, access_type) {
            let effect = if effect.is_addressed_retirement() && !discharged.is_empty() {
                let duties = discharged
                    .iter()
                    .filter_map(|duty| {
                        self.portable_target_effect(&duty.cell, true, DependencyMutationKind::Discharge(duty.ty), None)
                    })
                    .filter(DependencyStorageEffect::is_addressed_discharge);

                effect.with_retirement_discharges(bray_base::sorted_unique_shared_slice(duties))
            } else {
                effect
            };

            self.record_effect(effect, prefix);
        }
    }

    pub(in crate::analysis::storage_flow::check::analysis) fn outcome_cell_changes(
        &self,
        state: &StorageFlowState,
    ) -> Option<std::sync::Arc<[DependencyStorageEffect]>> {
        let changes = state
            .memory
            .entry_cell_changes()
            .filter_map(|(target, kind)| {
                self.portable_target_effect(target, true, kind, None)
                    .filter(DependencyStorageEffect::is_cell_change)
            })
            .collect::<Vec<_>>();

        (!changes.is_empty()).then(|| bray_base::sorted_unique_shared_slice(changes))
    }

    pub(super) fn portable_target_effect(
        &self,
        target: &Target,
        addressed: bool,
        kind: DependencyMutationKind,
        access_type: Option<bray_symbols::TypeId>,
    ) -> Option<DependencyStorageEffect> {
        let effect = match &target.origin {
            Origin::Entry { reference, projections, layer, .. } => {
                let root = self.formal_root(reference.root)?;

                let source = crate::storage::dependency_projections(self.request, &reference.projections);

                // An unportable selector widens the reached region, never the identity
                // of the reference through which this operation obtained access.
                let suffix = projections
                    .iter()
                    .copied()
                    .map_while(|projection| {
                        if let StorageProjection::ElementFromInput(ordinal) = projection {
                            let term = self
                                .request
                                .semantic_values()
                                .intern_constant_term(bray_symbols::ConstantTermData::CallableArgument(ordinal))
                                .expect("an evaluated entry selector belongs to the semantic store");

                            return Some(bray_symbols::DependencyProjection::Element(term));
                        }

                        crate::storage::dependency_projection(self.request, projection)
                    })
                    .collect::<Vec<_>>();

                let kind = if suffix.len() == projections.len() {
                    kind
                } else {
                    kind.region_kind().unlocated_kind()
                };

                match source {
                    Some(source) => Some(DependencyStorageEffect::Indirect {
                        addressed: addressed && suffix.len() == projections.len(),
                        reads: vec![0; layer.checked_sub(1).expect("an entry referent has a positive layer")].into(),
                        reference: DependencySubject::new(root, source),
                        projections: suffix.into(),
                        kind,
                        access_type: None,
                    }),
                    _ => Some(DependencyStorageEffect::Unknown),
                }
            }
            Origin::Returned { .. } | Origin::BackingRegion => Some(DependencyStorageEffect::Unknown),
            Origin::Storage(path) => self.formal_effect(path, kind),
            Origin::Allocation { .. } => None,
            Origin::Static { root, projections, .. } => {
                // An unresolved selector widens within the same static identity.
                let suffix = projections
                    .iter()
                    .copied()
                    .map_while(|projection| crate::storage::dependency_projection(self.request, projection))
                    .collect::<Vec<_>>();

                let precise = suffix.len() == projections.len();

                Some(DependencyStorageEffect::Direct {
                    addressed: addressed && precise,
                    subject: DependencySubject::new(*root, suffix),
                    kind: if precise {
                        kind
                    } else {
                        kind.region_kind().unlocated_kind()
                    },
                    access_type: None,
                })
            }
        };

        let effect = effect.or_else(|| {
            kind.cleanup_type().map(|_| DependencyStorageEffect::UnboundedMutation {
                kind: kind.unlocated_kind(),
                access_type,
                ambient: !matches!(kind, DependencyMutationKind::DisposeCaptured { .. }),
            })
        });

        let mut effect = effect?;

        if let DependencyStorageEffect::Direct { access_type: original, .. }
        | DependencyStorageEffect::Indirect { access_type: original, .. } = &mut effect
        {
            *original = access_type;
        }

        let effect = if effect == DependencyStorageEffect::Unknown {
            DependencyStorageEffect::unresolved(kind, access_type)
        } else {
            effect
        };

        let effect = if !addressed
            || !target.is_exact()
            || matches!(
                effect,
                DependencyStorageEffect::Direct { addressed: false, .. }
                    | DependencyStorageEffect::Indirect { addressed: false, .. }
            ) {
            effect.into_region()
        } else {
            effect
        };

        Some(effect)
    }

    pub(super) fn record_effect(&mut self, effect: DependencyStorageEffect, prefix: Option<&mut EffectPrefix>) {
        if let Some(prefix) = prefix
            && !prefix.contains(&effect)
        {
            // The current prefix and published envelope share immutable effect paths.
            std::sync::Arc::make_mut(prefix).insert(effect.clone());
        }

        if self.publish {
            self.effects.insert(effect);
        }
    }

    fn formal_effect(&self, path: &StoragePath, kind: DependencyMutationKind) -> Option<DependencyStorageEffect> {
        let identity = self
            .storage
            .identity(path.root)
            .expect("flow mutation retains its planned root");

        let borrowed = self
            .storage
            .identity_type(path.root)
            .is_some_and(|ty| matches!(self.request.semantic_values().type_data(ty), TypeData::Borrow { .. }));

        if matches!(
            identity,
            StorageIdentity::Parameter(_)
                | StorageIdentity::Receiver(_)
                | StorageIdentity::AnonymousParameter(_)
                | StorageIdentity::ContractParameter(_)
        ) && identity.is_invocation_owned(self.storage.kind())
            && (!borrowed || path.projections.is_empty() && kind == DependencyMutationKind::Consume)
            && !matches!(
                kind,
                DependencyMutationKind::Dispose(_) | DependencyMutationKind::DisposeCaptured { .. }
            )
            && (kind != DependencyMutationKind::Escape || self.input.reference_free(self.storage, path).is_some())
            && !path.projections.contains(&StorageProjection::OwnedTarget)
        {
            // Writes to inline owned input storage stay in this invocation.
            // Escape summaries separately carry its reachable value contents.
            return None;
        }

        let root = match identity {
            StorageIdentity::Parameter(_)
            | StorageIdentity::Receiver(_)
            | StorageIdentity::AnonymousParameter(_)
            | StorageIdentity::ContractParameter(_) => self
                .formal_root(path.root)
                .expect("checked callable input retains its formal dependency subject"),
            StorageIdentity::Static(_) => self
                .formal_root(path.root)
                .expect("planned static storage retains its selected dependency root"),
            StorageIdentity::Error(_) | StorageIdentity::CustomIndexBorrow(_) | StorageIdentity::Alternative { .. } => {
                return Some(DependencyStorageEffect::Unknown);
            }
            // Resolved referent writes use physical targets. Initializing or retiring a local
            // reference slot does not mutate the storage reached by its contents.
            _ => return None,
        };

        let projections = crate::storage::dependency_projections(self.request, &path.projections);

        let Some(projections) = projections else {
            return Some(DependencyStorageEffect::Unknown);
        };

        Some(if borrowed {
            DependencyStorageEffect::Indirect {
                addressed: true,
                reads: [].into(),
                reference: DependencySubject::root(root),
                projections: projections.into(),
                kind,
                access_type: None,
            }
        } else {
            DependencyStorageEffect::Direct {
                addressed: true,
                subject: DependencySubject::new(root, projections),
                kind,
                access_type: None,
            }
        })
    }
}
