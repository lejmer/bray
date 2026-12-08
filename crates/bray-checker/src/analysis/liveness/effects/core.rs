use std::collections::{BTreeMap, BTreeSet};

use bray_bound_tree::{AnyBoundNodeId, BoundDependencySubject};

use crate::analysis::model::{AnalysisCallPhase, AnalysisOperation, AnalysisOperationKind, AnalysisResultPhase};
use crate::dependency::ValueInputs;

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub(in crate::analysis::liveness) struct OperationEffect {
    pub(in crate::analysis::liveness) uses: BTreeSet<BoundDependencySubject>,
    pub(in crate::analysis::liveness) definitions: BTreeSet<BoundDependencySubject>,
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub(crate) struct OperationEffects {
    pub(super) boundary_uses: BTreeMap<
        (
            bray_bound_tree::BoundExecutionSite,
            bray_bound_tree::StorageValueConsumptionPhase,
        ),
        BTreeSet<BoundDependencySubject>,
    >,
    pub(super) by_occurrence: BTreeMap<bray_bound_tree::BoundExecutionSite, OperationEffect>,
    pub(super) transfers: BTreeMap<crate::analysis::id::AnalysisOperationId, OperationEffect>,
    pub(super) operation_result_definitions:
        BTreeMap<bray_bound_tree::BoundExecutionSite, BTreeSet<BoundDependencySubject>>,
    pub(super) private_results: BTreeMap<bray_bound_tree::BoundExecutionSite, BoundDependencySubject>,
    pub(in crate::analysis::liveness) universe: BTreeSet<BoundDependencySubject>,
    pub(in crate::analysis::liveness) owner_dependencies:
        BTreeMap<bray_bound_tree::BoundExecutionSite, BTreeSet<BoundDependencySubject>>,
    pub(super) exit_dependencies: BTreeMap<AnyBoundNodeId, BTreeSet<BoundDependencySubject>>,
    pub(super) value_requirements:
        BTreeMap<bray_bound_tree::BoundExecutionSite, BTreeSet<bray_bound_tree::BoundDependencyRequirement>>,
    pub(super) value_inputs: ValueInputs,
    pub(in crate::analysis::liveness) recovered_nodes: BTreeSet<AnyBoundNodeId>,
}

impl OperationEffects {
    pub(crate) fn value_inputs(&self) -> &ValueInputs {
        &self.value_inputs
    }

    pub(in crate::analysis) fn retained_by(
        &self,
        occurrence: bray_bound_tree::BoundExecutionSite,
    ) -> impl Iterator<Item = BoundDependencySubject> + '_ {
        self.owner_dependencies.get(&occurrence).into_iter().flatten().copied()
    }

    pub(in crate::analysis::liveness) fn effect(&self, node: AnyBoundNodeId) -> Option<&OperationEffect> {
        self.by_occurrence.get(&node.into())
    }

    pub(in crate::analysis::liveness) fn operation_effect(
        &self,
        operation: &AnalysisOperation,
    ) -> Option<OperationEffectView<'_>> {
        use crate::analysis::model::AnalysisSuspensionKind;

        let kind = operation.kind();
        let occurrence = kind.occurrence();
        let private_result = self.private_results.get(&occurrence);

        let phase = match kind {
            AnalysisOperationKind::ScopedResult(_) | AnalysisOperationKind::AssignmentInstall(_) => {
                return self.transfers.get(&operation.id()).map(|effect| OperationEffectView {
                    effect,
                    boundary_uses: None,
                    phase: None,
                    result_definitions: None,
                    private_result: None,
                    result_phase: None,
                    recovered: false,
                });
            }
            AnalysisOperationKind::Result { phase: AnalysisResultPhase::Begin, .. } if private_result.is_none() => {
                return None;
            }
            AnalysisOperationKind::ScopeExit { .. }
            | AnalysisOperationKind::Suspension { kind: AnalysisSuspensionKind::ScopedCall, .. } => {
                // Scope cleanup is resolved by storage flow. A scoped suspension sits
                // between its separate call attempt and completion and has no new transfer.
                return None;
            }
            AnalysisOperationKind::Suspension {
                kind: AnalysisSuspensionKind::Await | AnalysisSuspensionKind::Yield,
                ..
            } => Some(AnalysisCallPhase::Attempt),
            AnalysisOperationKind::Call { phase, .. } => Some(phase),
            AnalysisOperationKind::Result { phase: AnalysisResultPhase::Production, .. } => {
                Some(AnalysisCallPhase::Attempt)
            }
            AnalysisOperationKind::Result {
                phase: AnalysisResultPhase::Begin | AnalysisResultPhase::Completion,
                ..
            } => Some(AnalysisCallPhase::Completion),
            AnalysisOperationKind::Bound(_)
            | AnalysisOperationKind::PatternObservation(_)
            | AnalysisOperationKind::Recovery(_) => None,
        };

        // The index is sparse: literals and operations without storage uses have no entry.
        let effect = self.by_occurrence.get(&occurrence)?;
        let result_definitions = self.operation_result_definitions.get(&occurrence);

        let boundary_uses = kind
            .value_consumption_phase()
            .and_then(|phase| self.boundary_uses.get(&(occurrence, phase)));

        let result_phase = match kind {
            AnalysisOperationKind::Result { phase, .. } => Some(phase),
            _ => None,
        };

        Some(OperationEffectView {
            effect,
            boundary_uses,
            phase,
            result_definitions,
            private_result,
            result_phase,
            recovered: self.recovered_nodes.contains(&kind.node()),
        })
    }

    pub(in crate::analysis::liveness) fn operation_requires_conservative_liveness(
        operation: &AnalysisOperation,
    ) -> bool {
        matches!(operation.kind(), AnalysisOperationKind::Recovery(_))
    }

    pub(in crate::analysis::liveness) fn retained_at_exit(
        &self,
        scope: bray_bound_tree::StorageScope,
        exit: AnyBoundNodeId,
        preserves_exit_value: bool,
    ) -> impl Iterator<Item = BoundDependencySubject> + '_ {
        let abandoned = match scope {
            bray_bound_tree::StorageScope::AbandonedTransfer { transfer, value } => Some((transfer, value)),
            _ => None,
        };

        // An exit abandons the value it transfers, which its exit dependencies already
        // describe. A propagation exit transfers its error, not the operation's normal
        // result. Only an enclosing result region abandons its own accumulated value.
        let region = abandoned.map(|(transfer, _)| transfer).filter(|transfer| *transfer != exit);

        (preserves_exit_value || abandoned.is_some())
            .then(|| self.exit_dependencies.get(&exit))
            .flatten()
            .into_iter()
            .flatten()
            .copied()
            .chain(abandoned.map(|(_, value)| BoundDependencySubject::Storage(value)))
            .chain(region.into_iter().flat_map(|transfer| self.retained_by(transfer.into())))
    }

    pub(in crate::analysis::liveness) fn failed_invocation_subjects(
        &self,
        invocation: bray_bound_tree::BoundExecutionSite,
        consumption: Option<bray_bound_tree::StorageValueConsumptionPhase>,
    ) -> impl Iterator<Item = &BoundDependencySubject> {
        let effects = self.by_occurrence.get(&invocation);
        let results = self.operation_result_definitions.get(&invocation);
        let boundary = consumption.and_then(|phase| self.boundary_uses.get(&(invocation, phase)));

        effects
            .into_iter()
            .flat_map(|effect| effect.uses.iter().chain(&effect.definitions))
            .chain(boundary.into_iter().flatten())
            .filter(move |subject| results.is_none_or(|results| !results.contains(subject)))
    }
}

#[derive(Clone, Copy)]
pub(in crate::analysis::liveness) struct OperationEffectView<'a> {
    effect: &'a OperationEffect,
    boundary_uses: Option<&'a BTreeSet<BoundDependencySubject>>,
    phase: Option<AnalysisCallPhase>,
    result_definitions: Option<&'a BTreeSet<BoundDependencySubject>>,
    private_result: Option<&'a BoundDependencySubject>,
    result_phase: Option<AnalysisResultPhase>,
    recovered: bool,
}

impl<'a> OperationEffectView<'a> {
    pub(in crate::analysis::liveness) fn uses(self) -> impl Iterator<Item = &'a BoundDependencySubject> + Clone + 'a {
        // Defining an identity establishes its birth, even when the same operation consumes it.
        self.effect
            .uses
            .iter()
            .filter(move |subject| {
                self.phase != Some(AnalysisCallPhase::Completion)
                    && (self.recovered || !self.effect.definitions.contains(subject))
            })
            .chain(self.boundary_uses.into_iter().flatten())
            .chain(
                self.private_result
                    .filter(|_| self.result_phase == Some(AnalysisResultPhase::Completion)),
            )
    }

    pub(in crate::analysis::liveness) fn definitions(
        self,
    ) -> impl Iterator<Item = &'a BoundDependencySubject> + Clone + 'a {
        self.effect.definitions.iter().filter(move |subject| {
            // Beginning a region ends backward demand for its old slot incarnation.
            // Completion observes the existing result, which was initialized on a producer edge.
            match self.result_phase {
                Some(AnalysisResultPhase::Begin) => return self.private_result == Some(*subject),
                Some(AnalysisResultPhase::Completion) if self.private_result == Some(*subject) => return false,
                _ => {}
            }

            let is_result = self.result_definitions.is_some_and(|definitions| definitions.contains(subject));

            match self.phase {
                Some(AnalysisCallPhase::Input) => !is_result,
                Some(AnalysisCallPhase::Attempt) => false,
                Some(AnalysisCallPhase::Completion) => is_result,
                None => true,
            }
        })
    }

    fn lifetime_subjects(self) -> impl Iterator<Item = &'a BoundDependencySubject> + Clone + 'a {
        self.effect
            .uses
            .iter()
            .chain(&self.effect.definitions)
            .chain(self.boundary_uses.into_iter().flatten())
            .filter(|subject| {
                matches!(
                    subject,
                    BoundDependencySubject::Storage(_) | BoundDependencySubject::BorrowCapability(_)
                )
            })
    }

    pub(in crate::analysis::liveness) fn retirement_subjects(
        self,
    ) -> impl Iterator<Item = &'a BoundDependencySubject> + Clone + 'a {
        self.lifetime_subjects().filter(move |_| {
            self.result_phase != Some(AnalysisResultPhase::Begin)
                && !matches!(self.phase, Some(AnalysisCallPhase::Input | AnalysisCallPhase::Attempt))
        })
    }

    pub(in crate::analysis::liveness) fn defines(self, subject: &BoundDependencySubject) -> bool {
        self.definitions().any(|definition| definition == subject)
    }
}
