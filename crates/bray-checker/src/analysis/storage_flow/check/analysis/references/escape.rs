use std::collections::{BTreeMap, BTreeSet};

use bray_symbols::{BorrowKind, DependencyReferenceKind};

use crate::analysis::storage_flow::memory::Effect;
use bray_symbols::DependencyMutationKind;

use super::super::core::StorageFlowCollector;
use crate::CheckerRequestContext;
use crate::analysis::storage_flow::memory::Target;
use crate::analysis::storage_flow::model::{EffectPrefix, StorageFlowState};
use bray_bound_tree::BoundExecutionSite;

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
enum ReferenceAccess {
    Borrow,
    Address,
}

/// Actual regions reachable from one evaluated value, retaining whether each
/// descriptor is a language borrow or a publishable raw address.
#[derive(Clone, Debug, Default)]
pub(in crate::analysis::storage_flow::check::analysis) struct ReachedReferenceRegions {
    regions: Vec<Target>,
    borrowed: BTreeSet<Target>,
}

impl ReachedReferenceRegions {
    pub(in crate::analysis::storage_flow::check::analysis) fn new(
        regions: impl IntoIterator<Item = (Target, DependencyReferenceKind)>,
    ) -> Self {
        Self::with_borrow_kinds(regions.into_iter().map(|(target, kind)| (target, kind, None)))
    }

    pub(in crate::analysis::storage_flow::check::analysis) fn with_borrow_kinds(
        regions: impl IntoIterator<Item = (Target, DependencyReferenceKind, Option<BorrowKind>)>,
    ) -> Self {
        let mut classified = BTreeMap::new();

        for (target, kind, _) in regions {
            let access = match kind {
                DependencyReferenceKind::Address => ReferenceAccess::Address,
                DependencyReferenceKind::Borrow => ReferenceAccess::Borrow,
            };

            classified
                .entry(target)
                .and_modify(|current| {
                    if access > *current {
                        *current = access;
                    }
                })
                .or_insert(access);
        }

        let borrowed = classified
            .iter()
            .filter_map(|(target, access)| (*access != ReferenceAccess::Address).then_some(target.clone()))
            .collect();

        Self {
            regions: classified.into_keys().collect(),
            borrowed,
        }
    }

    pub(in crate::analysis::storage_flow::check::analysis) fn borrowed(
        regions: impl IntoIterator<Item = Target>,
    ) -> Self {
        Self::new(regions.into_iter().map(|target| (target, DependencyReferenceKind::Borrow)))
    }

    pub(in crate::analysis::storage_flow::check::analysis) fn regions(&self) -> &[Target] {
        &self.regions
    }

    pub(in crate::analysis::storage_flow::check::analysis) fn classified(
        &self,
    ) -> impl Iterator<Item = (Target, DependencyReferenceKind)> + '_ {
        self.regions.iter().cloned().map(|target| {
            let kind = if self.borrowed.contains(&target) {
                DependencyReferenceKind::Borrow
            } else {
                DependencyReferenceKind::Address
            };

            (target, kind)
        })
    }
}

impl std::ops::Deref for ReachedReferenceRegions {
    type Target = [Target];

    fn deref(&self) -> &Self::Target {
        self.regions()
    }
}

#[derive(Debug, Default)]
pub(in crate::analysis::storage_flow::check::analysis) struct ResolvedEscapes {
    pub(in crate::analysis::storage_flow::check::analysis) reached: BTreeSet<Target>,
    pub(in crate::analysis::storage_flow::check::analysis) published: BTreeSet<Target>,
    pub(in crate::analysis::storage_flow::check::analysis) borrowed: BTreeSet<Target>,
}

impl<C: CheckerRequestContext + ?Sized> StorageFlowCollector<'_, C> {
    pub(in crate::analysis::storage_flow::check::analysis) fn operation_escapes(
        &mut self,
        state: &StorageFlowState,
        execution: &crate::analysis::guarantee::ExecutionState,
        operation: crate::analysis::model::AnalysisOperationKind,
        (assignment, assignment_effects): (Option<&ReachedReferenceRegions>, Option<&[Effect]>),
        (inputs, call_effects): (Option<&ReachedReferenceRegions>, Option<&[Effect]>),
        scheduled: bool,
    ) -> (ResolvedEscapes, EffectPrefix) {
        let mut prefix = EffectPrefix::default();

        let mut escaped = assignment
            .map(|roots| self.address_escapes(state, execution, operation, assignment_effects, roots, &mut prefix))
            .unwrap_or_default();

        if let Some(roots) = inputs {
            let mut concurrent = EffectPrefix::default();

            let call_prefix = if scheduled {
                &mut concurrent
            } else {
                &mut prefix
            };

            let incoming = self.address_escapes(state, execution, operation, call_effects, roots, call_prefix);

            escaped.reached.extend(incoming.reached);
            escaped.published.extend(incoming.published);
        }

        (escaped, prefix)
    }

    pub(in crate::analysis::storage_flow::check::analysis) fn address_escapes(
        &mut self,
        state: &StorageFlowState,
        execution: &crate::analysis::guarantee::ExecutionState,
        operation: crate::analysis::model::AnalysisOperationKind,
        effects: Option<&[crate::analysis::storage_flow::memory::Effect]>,
        roots: &ReachedReferenceRegions,
        prefix: &mut EffectPrefix,
    ) -> ResolvedEscapes {
        let occurrence = operation.occurrence();

        let memory = matches!(occurrence, BoundExecutionSite::Node(_))
            .then(|| occurrence.expression().and_then(|expression| self.memory.operation(expression)))
            .flatten();

        if memory.is_some_and(|operation| {
            matches!(
                operation.kind(),
                bray_bound_tree::CheckedMemoryOperationKind::RawDeallocate
                    | bray_bound_tree::CheckedMemoryOperationKind::Deallocate
                    | bray_bound_tree::CheckedMemoryOperationKind::RawBufferSetInitializedCount
                    | bray_bound_tree::CheckedMemoryOperationKind::RawBufferPop { .. }
            )
        }) {
            // These compiler-owned operations retire backing, extract an element,
            // or update its live prefix without publishing an input address.
            return ResolvedEscapes::default();
        }

        let exposed_integer = memory.is_some_and(|operation| {
            matches!(
                operation.kind(),
                bray_bound_tree::CheckedMemoryOperationKind::ExposeAddress { .. }
            )
        });

        if memory.is_some_and(|operation| match operation.kind() {
            bray_bound_tree::CheckedMemoryOperationKind::Copy { pointee, .. } => {
                self.input.footprint.complete_reference_types.get(pointee) == Some(&true)
            }
            bray_bound_tree::CheckedMemoryOperationKind::ByteBufferFill => true,
            _ => false,
        }) {
            // Storing reference-free data publishes neither the source nor the
            // destination pointer. Its destination mutation is modeled separately.
            return ResolvedEscapes::default();
        }

        if memory.is_some_and(|operation| {
            matches!(
                operation.kind(),
                bray_bound_tree::CheckedMemoryOperationKind::RawBufferRelocate { .. }
                    | bray_bound_tree::CheckedMemoryOperationKind::RawBufferReplace { .. }
                    | bray_bound_tree::CheckedMemoryOperationKind::RawBufferRelease { .. }
            )
        }) {
            // The owning primitive supplies the stored payload's exact escape roots.
            return self.escape_effects(
                &state.memory,
                effects,
                &ReachedReferenceRegions::default(),
                false,
                (occurrence, Some(prefix)),
            );
        }

        let direct_write = memory.is_some()
            || self
                .storage
                .occurrence_plans(operation.occurrence())
                .any(|plan| plan.purpose() == bray_bound_tree::StorageAccessPurpose::Assignment);

        let may_store = direct_write
            && effects.is_none_or(|effects| effects.iter().any(|effect| state.memory.may_retain_address(effect)));

        if let Some(operation) = memory
            && matches!(
                operation.kind(),
                bray_bound_tree::CheckedMemoryOperationKind::Write { .. }
                    | bray_bound_tree::CheckedMemoryOperationKind::VolatileWrite { .. }
                    | bray_bound_tree::CheckedMemoryOperationKind::UninitWrite { .. }
                    | bray_bound_tree::CheckedMemoryOperationKind::RawBufferPush { .. }
            )
        {
            // Dereferencing the destination does not publish its address. Only
            // references contained in the stored value can escape through this write.
            let value = operation.arguments()[1];
            let capture = self.captured_memory_operand(execution, operation, value);

            let stored = ReachedReferenceRegions::new(capture.into_iter().flat_map(|capture| {
                capture.carried_reference_regions().chain(
                    capture
                        .carried_sources()
                        .cloned()
                        .map(|target| (target, bray_symbols::DependencyReferenceKind::Address)),
                )
            }));

            self.escape_effects(&state.memory, Some(&[]), &stored, may_store, (occurrence, Some(prefix)))
        } else {
            self.escape_effects(
                &state.memory,
                effects,
                roots,
                exposed_integer || may_store,
                (occurrence, Some(prefix)),
            )
        }
    }

    pub(in crate::analysis::storage_flow::check::analysis) fn escape_effects(
        &mut self,
        memory: &crate::analysis::storage_flow::memory::State,
        effects: Option<&[crate::analysis::storage_flow::memory::Effect]>,
        roots: &ReachedReferenceRegions,
        retain_inputs: bool,
        (occurrence, mut prefix): (BoundExecutionSite, Option<&mut EffectPrefix>),
    ) -> ResolvedEscapes {
        // A pending invocation publishes its own input escapes once its member is selected.
        let regions = |pending: bool| {
            let selected = effects
                .into_iter()
                .flatten()
                .filter(move |effect| pending || !matches!(effect, Effect::Invocation { .. }));

            let all_inputs = retain_inputs
                || effects.is_none()
                || selected.clone().any(|effect| {
                    matches!(effect, Effect::Escape(_) | Effect::BorrowedReach(_) | Effect::Invocation { .. })
                });

            let targets = selected
                .clone()
                .flat_map(Effect::escape_regions)
                .cloned()
                .map(|target| (target, bray_symbols::DependencyReferenceKind::Address))
                .chain(roots.classified().filter(move |_| all_inputs))
                .chain(
                    selected
                        .clone()
                        .flat_map(|effect| Effect::borrowed_reach_regions(std::slice::from_ref(effect)))
                        .cloned()
                        .map(|target| (target, bray_symbols::DependencyReferenceKind::Borrow)),
                );

            // Cleanup can publish references stored in the disposed value. Its own
            // receiver address remains governed by the terminal receiver contract.
            let cleanup_references = selected.flat_map(|effect| {
                match effect {
                    Effect::Mutation { footprint: target, kind, .. } if kind.cleanup_type().is_some() => Some(
                        matches!(kind, DependencyMutationKind::Cleanup(_))
                            .then_some((target.clone(), bray_symbols::DependencyReferenceKind::Address))
                            .into_iter()
                            .chain(memory.contained_reference_regions(target)),
                    ),
                    _ => None,
                }
                .into_iter()
                .flatten()
            });

            ReachedReferenceRegions::new(
                targets.chain(cleanup_references).chain(
                    Effect::captured_cleanup_reference_regions(effects.unwrap_or_default())
                        .map(|(target, kind)| (target.clone(), kind)),
                ),
            )
        };

        let published = regions(false);

        // A possible alias inside this body is not an unconditional raw-address
        // publication. Retain both safe-borrow operands and published raw operands
        // so callers resolve the effect using their actual storage.
        let borrowed = published
            .classified()
            .filter_map(|(target, kind)| (kind == bray_symbols::DependencyReferenceKind::Borrow).then_some(target));

        let portable = memory
            .escape_roots(published.classified(), Some(occurrence))
            .into_iter()
            .chain(borrowed)
            .collect::<std::collections::BTreeSet<_>>();

        let roots = regions(true);

        for target in portable {
            self.record_target_effect(
                memory,
                &target,
                false,
                DependencyMutationKind::Escape,
                None,
                &[],
                prefix.as_deref_mut(),
            );
        }

        let (reached, published, borrowed) = memory.escaped_regions(roots.classified(), Some(occurrence));

        ResolvedEscapes { reached, published, borrowed }
    }
}
