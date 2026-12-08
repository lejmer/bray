use std::borrow::Cow;
use std::collections::BTreeSet;

use bray_bound_tree::{
    AnyBoundNodeId, BorrowCapabilityId, BoundDependencySubject, StorageAccessPurpose, StorageIdentity,
};

use crate::CheckerRequestContext;

use crate::analysis::model::{AnalysisCallPhase, AnalysisOperationKind};
use crate::analysis::storage_flow::model::StorageFlowState;

use super::collector::StorageFlowCollector;

impl<'analysis, C> StorageFlowCollector<'analysis, C>
where
    C: CheckerRequestContext + ?Sized,
{
    pub(super) fn end_assignment_operator_inputs(&self, state: &mut StorageFlowState, kind: AnalysisOperationKind) {
        if self
            .storage
            .node_plans(kind.node())
            .any(|plan| plan.purpose() == StorageAccessPurpose::Assignment)
        {
            // The operator has published retained outputs. End its input loans
            // before the assignment installs the result.
            let installing = self.installing_borrows(state, kind);

            self.end_last_use_borrows(state, kind.occurrence(), &installing);
        }
    }

    /// An assignment that installs a private operator result shares its occurrence with
    /// the earlier operations. Loans that authorize its destination stay active until
    /// the installation writes through them.
    fn installing_borrows(&self, state: &StorageFlowState, kind: AnalysisOperationKind) -> Vec<BorrowCapabilityId> {
        let AnyBoundNodeId::Expression(expression) = kind.node() else {
            return Vec::new();
        };

        if matches!(kind, AnalysisOperationKind::AssignmentInstall(_))
            || self.storage.invocation_result(expression.into()).is_none()
        {
            return Vec::new();
        }

        let Some(destination) = self
            .storage
            .node_plans(kind.node())
            .find(|plan| plan.purpose() == StorageAccessPurpose::Assignment)
        else {
            return Vec::new();
        };

        let purpose = self.storage.effective_purpose(destination);
        let access = self.operation_access(destination, purpose);

        let reached = self
            .assignment_destination(&state.memory, expression, access)
            .map(Cow::into_owned);

        let authority = self.authorizing_borrow(state, destination, purpose, reached.as_ref()).flatten();

        crate::analysis::storage_flow::memory::borrow_chain_from(self.storage, Some(&state.memory), authority)
            .unwrap_or_default()
    }

    pub(super) fn end_operation_uses(&self, state: &mut StorageFlowState, kind: AnalysisOperationKind) {
        if let AnalysisOperationKind::AssignmentInstall(expression) = kind {
            let slot = self
                .storage
                .invocation_result(expression.into())
                .and_then(|access| self.storage.root_identity(access))
                .expect("assignment takes its private operator result");

            state.forget_storage(slot, self.storage, self.input);
        }

        if !matches!(
            kind,
            AnalysisOperationKind::Call {
                phase: AnalysisCallPhase::Input | AnalysisCallPhase::Attempt,
                ..
            } | AnalysisOperationKind::Suspension {
                kind: crate::analysis::model::AnalysisSuspensionKind::Await,
                ..
            }
        ) {
            let installing = self.installing_borrows(state, kind);

            self.end_last_use_borrows(state, kind.occurrence(), &installing);

            let operator_completion =
                matches!(kind, AnalysisOperationKind::Call { phase: AnalysisCallPhase::Completion, .. })
                    && kind.occurrence().expression().is_some_and(|expression| {
                        matches!(
                            self.request.view().expression(expression),
                            Some(bray_bound_tree::BoundExpression::Assignment(_))
                        )
                    });

            if !operator_completion {
                self.end_last_use_storage(state, kind.occurrence());
            }
        }
    }

    pub(in crate::analysis::storage_flow) fn retire_consumed_value_slots(
        &self,
        state: &mut StorageFlowState,
        occurrence: bray_bound_tree::BoundExecutionSite,
        phase: Option<bray_bound_tree::StorageValueConsumptionPhase>,
    ) {
        let Some(phase) = phase else {
            return;
        };

        for path in self.storage.value_retirements(occurrence, phase) {
            let ty = self
                .storage
                .storage_type(path.root)
                .expect("consumed evaluated slot has its checked type");

            let origin = self
                .storage
                .identity(path.root)
                .and_then(|identity| match identity {
                    StorageIdentity::ScopedCapability { expression, .. } => Some(expression),
                    _ => identity
                        .definition_occurrence()
                        .and_then(bray_bound_tree::BoundExecutionSite::expression),
                })
                .expect("evaluated slot consumption retains its producing expression");

            // Destination transfer has captured the payload. Retire only this output handle.
            // The reached allocation belongs to the destination and remains initialized.
            state.initialization.record_move(path.clone(), origin, ty, true);
            state.memory.clear(path);
        }
    }

    fn end_last_use_storage(&self, state: &mut StorageFlowState, operation: bray_bound_tree::BoundExecutionSite) {
        if state.recovered {
            return;
        }

        for identity in self.input.storage_last_uses(operation) {
            state.end_storage_lifetime(*identity, self.storage, self.input);
        }
    }

    fn end_last_use_borrows(
        &self,
        state: &mut StorageFlowState,
        operation: bray_bound_tree::BoundExecutionSite,
        installing: &[BorrowCapabilityId],
    ) {
        if state.active_borrows.is_empty() {
            return;
        }

        let moved_borrows = state
            .initialization
            .moves(None)
            .filter_map(|(access, _)| self.storage.access(access.access_id(self.storage)?)?.root().borrow_capability())
            .collect::<BTreeSet<_>>();

        let ended = state
            .active_borrows
            .iter()
            .copied()
            .filter(|borrow| {
                let Some(capability) = self.storage.borrow_capability(*borrow) else {
                    return false;
                };

                if installing.contains(borrow) {
                    return false;
                }

                let subject = BoundDependencySubject::BorrowCapability(*borrow);

                let retained_for_suspension = self.input.suspension_borrows.contains(borrow);

                let completed_retaining_suspension = self.liveness.is_live_across_suspension(operation, subject);

                let reaches_last_use = self.liveness.is_last_use(operation, subject);

                capability.entry_binding().is_none()
                    && ((moved_borrows.contains(borrow)
                        && !self.liveness.is_owner_retained(subject)
                        && (!retained_for_suspension || completed_retaining_suspension))
                        || reaches_last_use)
            })
            .collect::<BTreeSet<_>>();

        state.end_borrows(ended, self.storage, self.input, Some(self.input.future_accesses(operation)));
    }

    pub(super) fn end_scope(
        &self,
        state: &mut StorageFlowState,
        block: bray_bound_tree::StorageScope,
        exit: AnyBoundNodeId,
    ) {
        let retiring = match &block {
            bray_bound_tree::StorageScope::AbandonedTransfer { value, .. } => {
                state.result_dependencies.abandon_transfer(self.storage, *value);

                std::slice::from_ref(value)
            }
            _ => self.execution.disposal.requirements.retiring_storage(block),
        };

        state.memory.end_storage(retiring);

        for identity in retiring {
            state.initialization.remove(*identity);
        }

        state.retain_live_storage();

        let ended = state
            .active_borrows
            .iter()
            .copied()
            .filter(|borrow| {
                !self.borrow_is_entry(*borrow)
                    && !self.liveness.is_live_across_scope(
                        block,
                        exit,
                        BoundDependencySubject::BorrowCapability(*borrow),
                    )
            })
            .collect();

        state.end_borrows(ended, self.storage, self.input, None);
    }

    fn borrow_is_entry(&self, borrow: BorrowCapabilityId) -> bool {
        self.storage
            .borrow_capability(borrow)
            .is_some_and(|capability| capability.entry_binding().is_some())
    }
}
