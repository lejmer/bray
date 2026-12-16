use std::collections::BTreeSet;

use bray_bound_tree::{CheckedMemoryOperationKind, StorageAccessPurpose, StoragePath, StorageRelationship};
use bray_diagnostics::{
    Diagnostic, DiagnosticKind, DiagnosticLabel, DiagnosticLabelKind, DiagnosticNote, DiagnosticNoteKind, SeverityKind,
};
use bray_symbols::{DependencyMutationKind, DependencyStorageEffect, TypeId};

use super::core::StorageFlowCollector;
use super::diagnostics::{DiagnosticArgument, DiagnosticSubject};
use crate::analysis::model::AnalysisOperationKind;
use crate::analysis::storage_flow::memory::{Effect, Target};
use crate::analysis::storage_flow::model::{StorageFlowInput, StorageFlowState};
use crate::{CheckerRequestContext, CheckerUnitView};

impl StorageFlowInput {
    pub(in crate::analysis::storage_flow) fn prepare_terminal_ownership<C: CheckerRequestContext + ?Sized>(
        &mut self,
        shapes: &mut crate::asynchronous::CleanupShapeResolver<'_, C>,
        request: CheckerUnitView<'_, C>,
        storage: &bray_bound_tree::StoragePlan,
        dependencies: &bray_bound_tree::CheckedDependencyContracts,
        memory: &bray_bound_tree::CheckedMemoryOperations,
    ) -> crate::CheckerQueryResult<(), C::UpstreamError> {
        self.terminal_receiver = storage.identity_entries().find_map(|(id, _)| {
            bray_bound_tree::storage_identity_is_destructor_receiver(request.unit(), storage, id)
                .then(|| StoragePath::root(id))
        });

        let Some(receiver) = &self.terminal_receiver else {
            return Ok(());
        };

        let ty = storage
            .storage_type(receiver.root)
            .expect("destructor receiver retains its checked type");

        // A lifetime dependency does not transfer its referent's graceful ownership.
        // Dependencies matter here when they support the receiver's own obligations.
        self.terminal_dependencies = shapes.resolve(ty)?.graceful;

        let mut types = storage
            .access_plans()
            .iter()
            .filter(|plan| plan.purpose() == StorageAccessPurpose::Assignment)
            .map(|plan| {
                storage
                    .access(plan.access())
                    .expect("assignment retains its access")
                    .reached_type()
            })
            .collect::<BTreeSet<_>>();

        for effect in dependencies
            .calls()
            .values()
            .flat_map(|call| call.effects().iter().chain(call.deferred_effects().into_iter().flatten()))
            .chain(
                dependencies
                    .lifecycle_dependencies()
                    .values()
                    .flat_map(|contract| contract.effects()),
            )
        {
            if let DependencyStorageEffect::Direct { kind: DependencyMutationKind::Replace(ty), .. }
            | DependencyStorageEffect::Indirect { kind: DependencyMutationKind::Replace(ty), .. }
            | DependencyStorageEffect::UnboundedMutation { kind: DependencyMutationKind::Replace(ty), .. } = effect
            {
                types.insert(*ty);
            }
        }

        for operation in memory.operations() {
            match *operation.kind() {
                CheckedMemoryOperationKind::Write { pointee }
                | CheckedMemoryOperationKind::VolatileWrite { pointee, .. }
                | CheckedMemoryOperationKind::Copy { pointee, .. } => {
                    types.insert(pointee);
                }
                CheckedMemoryOperationKind::UninitWrite { element } => {
                    types.insert(element);
                }
                _ => {}
            }
        }

        for ty in types {
            if shapes.resolve(ty)?.graceful {
                self.graceful_types.insert(ty);
            }
        }

        Ok(())
    }
}

impl<C: CheckerRequestContext + ?Sized> StorageFlowCollector<'_, C> {
    #[expect(
        clippy::too_many_arguments,
        reason = "terminal checking uses resolved destinations, effects and reachability"
    )]
    pub(super) fn check_terminal_operation(
        &mut self,
        state: &StorageFlowState,
        operation: AnalysisOperationKind,
        assignment: Option<&[Effect]>,
        mutation: Option<DependencyMutationKind>,
        effects: Option<&[Effect]>,
        roots: &[Target],
        escaped: &BTreeSet<Target>,
    ) {
        if !self.publish || state.recovered || self.input.terminal_receiver.is_none() {
            return;
        }

        if let Some(mutation) = mutation {
            if let Some(effects) = assignment {
                self.check_terminal_effects(state, operation, Some(effects), [], escaped);
            } else if matches!(mutation, DependencyMutationKind::Replace(ty) if self.input.graceful_types.contains(&ty))
            {
                // Without a physical destination, a lifetime anchor cannot prove that
                // installation is disjoint from the terminal receiver.
                self.report_terminal_operation(operation, None);
            }
        }

        if effects.is_some() || self.call_attempt(operation).is_some() {
            self.check_terminal_effects(state, operation, effects, roots.iter().cloned(), escaped);
        }
    }

    pub(super) fn check_terminal_effects(
        &mut self,
        state: &StorageFlowState,
        operation: AnalysisOperationKind,
        effects: Option<&[Effect]>,
        roots: impl IntoIterator<Item = Target>,
        escaped: &BTreeSet<Target>,
    ) {
        let Some(receiver) = self.input.terminal_receiver.as_ref().filter(|_| self.publish) else {
            return;
        };

        // Scalar writes and release/consumption cannot introduce typed graceful ownership.
        // Unknown writes and opaque cleanup still need a reachability proof.
        let relevant = effects.is_none_or(|effects| {
            effects.iter().any(|effect| match effect {
                Effect::Mutation { kind: DependencyMutationKind::Replace(ty), .. }
                | Effect::UnboundedMutation { kind: DependencyMutationKind::Replace(ty), .. } => {
                    self.input.graceful_types.contains(ty)
                }
                Effect::Mutation { kind, .. } | Effect::UnboundedMutation { kind, .. } => {
                    matches!(kind, DependencyMutationKind::Write | DependencyMutationKind::Escape)
                        || kind.cleanup_type().is_some()
                }
                Effect::Escape(_)
                | Effect::Unknown
                | Effect::Invocation { .. }
                | Effect::Ambient
                | Effect::CapturedCleanup { .. } => true,
                _ => false,
            })
        });

        if !relevant {
            return;
        }

        let memory = &state.memory;

        let (protected, unknown) = memory.transitive_regions([Target::storage(receiver.clone())], |_, slot| {
            self.input.terminal_dependencies
                && !state.initialization.is_fully_moved(receiver.root)
                && slot.observation_path().is_none_or(|path| {
                    !self
                        .input
                        .opaque_values
                        .get(&path)
                        .is_some_and(|kind| kind.is_immutable_inline())
                        && !state.is_path_absent(&path)
                })
        });

        let overlaps = |target: &Target| {
            unknown && memory.unknown_reference_may_reach(target)
                || protected
                    .iter()
                    .any(|part| memory.target_relationship(target, part) != StorageRelationship::Disjoint)
        };

        let unbounded_overlap = unknown || protected.iter().any(|part| memory.unknown_reference_may_reach(part));

        let introduced = effects.into_iter().flatten().find_map(|effect| match effect {
            Effect::Mutation {
                footprint: target,
                kind: DependencyMutationKind::Replace(ty),
                ..
            } if self.input.graceful_types.contains(ty) && overlaps(target) => Some(*ty),
            Effect::UnboundedMutation { kind: DependencyMutationKind::Replace(ty), .. }
                if self.input.graceful_types.contains(ty) && unbounded_overlap =>
            {
                Some(*ty)
            }
            _ => None,
        });

        let opaque = effects.is_none_or(|effects| {
            effects.iter().any(|effect| {
                matches!(
                    effect,
                    Effect::Unknown
                        | Effect::Invocation { .. }
                        | Effect::Ambient
                        | Effect::Escape(None)
                        | Effect::UnboundedMutation { .. }
                )
            })
        });

        let mut escaped_overlap = None;

        let unproved = effects.into_iter().flatten().any(|effect| {
            if let Effect::CapturedCleanup { ty, regions, inline, sources, complete, .. } = effect {
                // Open types retain the route used to bind their carried effects at specialization.
                // A capture with no such route still needs proof for its unknown reach.
                let portable = || !sources.is_empty() && inline.iter().all(|target| sources.contains(target)) && sources.iter().all(|source| {
                    self.portable_cleanup_source(source, *ty, inline.contains(source)).is_some()
                });

                let (reached, unknown_referents) = memory.transitive_regions(regions.iter().cloned(), |_, _| true);

                return reached.iter().chain(inline.iter()).chain(escaped).any(overlaps)
                    || (unknown_referents || !*complete && !portable()) && unbounded_overlap
                    || *escaped_overlap.get_or_insert_with(|| memory.escaped_storage_regions().any(|target| overlaps(&target)));
            }

            let roots = effect.escape_regions();

            (!roots.is_empty() && roots.iter().chain(escaped).any(overlaps))
                || matches!(effect, Effect::Mutation { footprint: target, kind: DependencyMutationKind::Write | DependencyMutationKind::Dispose(_) | DependencyMutationKind::Cleanup(_), .. } if overlaps(target))
        }) || opaque && {
            let inputs = effects.is_none_or(|effects| effects.iter().any(|effect|
                effect.may_reach_all_inputs() || matches!(effect, Effect::Escape(None))));

            let (reached, unknown_inputs) = memory.reachable_regions(
                roots.into_iter().filter(|_| inputs).chain(escaped.iter().cloned()),
            );

            unknown || reached.iter().any(overlaps)
                || unknown_inputs && protected.iter().any(|part| memory.unknown_reference_may_reach(part))
                || unbounded_overlap && effects.into_iter().flatten().any(|effect| matches!(effect, Effect::UnboundedMutation { .. }))
        };

        if introduced.is_some() || unproved {
            self.report_terminal_operation(operation, introduced);
        }
    }

    fn report_terminal_operation(&mut self, operation: AnalysisOperationKind, introduced: Option<TypeId>) {
        let origin = crate::diagnostic::bound_node_origin(self.request, operation.node())
            .expect("checked destructor operation retains its source");

        // An ownership introduction names the introduced type, so the kind and its argument come together.
        let (kind, argument, hint) = match introduced {
            Some(ty) => (
                DiagnosticKind::CheckingDestructorOwnershipIntroduction,
                Some(DiagnosticArgument::ActualType(ty)),
                DiagnosticNoteKind::StoreCleanupValueElsewhere,
            ),
            None => (
                DiagnosticKind::CheckingUnprovedDestructorEffects,
                None,
                DiagnosticNoteKind::LimitDestructorCallEffects,
            ),
        };

        let span = self.request.source(origin.source_anchor()).span();

        let diagnostic = Diagnostic::new(bray_diagnostics::DiagnosticId::new(0), kind, SeverityKind::Error)
            .with_primary_span(span)
            .with_label(DiagnosticLabel::primary(
                DiagnosticLabelKind::DestructorOwnershipOperation,
                span,
            ))
            .with_note(DiagnosticNote::new(hint));

        self.diagnostics.record_with_argument(
            DiagnosticSubject::Terminal(operation.occurrence()),
            diagnostic,
            argument,
        );
    }
}
