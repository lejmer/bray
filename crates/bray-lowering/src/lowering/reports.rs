use bray_bound_tree::AnyBoundNodeId;
use bray_ir::{MirBlockId, MirOperand, MirPlace, MirSourceAnchor};

use crate::cleanup_outcome::{CleanupFailure, CleanupOutcome, Completion};
use crate::lowering::cleanup::CleanupDestination;
use crate::lowering::{LoweringError, lowerer::Lowerer};

impl Lowerer<'_> {
    /// Returns the collection that keeps the reports of completed calls until the body or the enclosing catch ends.
    pub(in crate::lowering) fn report_collection(&self) -> &CleanupOutcome {
        self.catch_targets
            .last()
            .map(|catch| &catch.reports)
            .or(self.pending_reports.as_ref())
            .expect("a body creates its report collection before its first call")
    }

    pub(super) fn allocate_pending_reports(
        &mut self,
        block: MirBlockId,
        source: &MirSourceAnchor,
    ) -> Result<CleanupOutcome, LoweringError> {
        let outcome = self.allocate_cleanup_outcome(source)?;

        outcome.reset(&mut self.builder, block, source)?;

        Ok(outcome)
    }

    /// Returns the ways in which the body completes after `block`.
    pub(super) fn completions(
        &mut self,
        block: MirBlockId,
        source: &MirSourceAnchor,
        value: Option<MirOperand>,
    ) -> Result<Vec<Completion>, LoweringError> {
        let pending = self.pending_reports.as_ref().filter(|_| self.completion_cleanup.is_none());

        CleanupOutcome::completions(pending, &mut self.builder, block, source, value).map_err(Into::into)
    }

    pub(super) fn forward_cleanup_incidents(
        &mut self,
        block: MirBlockId,
        source: &MirSourceAnchor,
        outcome: &CleanupOutcome,
        value: &mut Option<MirOperand>,
    ) -> Result<MirBlockId, LoweringError> {
        // The collection shares its storage paths while the blocks that fill it are built.
        let target = self.completion_cleanup.is_none().then(|| self.report_collection().clone());

        outcome
            .forward_incidents(&mut self.builder, block, source, target.as_ref(), value)
            .map_err(Into::into)
    }

    pub(in crate::lowering) fn set_ordinary_destination(
        &mut self,
        block: MirBlockId,
        source: &MirSourceAnchor,
        destination: CleanupDestination,
        mut value: Option<MirOperand>,
        scope_depth: usize,
        exit: AnyBoundNodeId,
    ) -> Result<(), LoweringError> {
        let start = if self.completion_cleanup.is_some() || matches!(exit, AnyBoundNodeId::Block(_)) {
            self.catch_targets.len()
        } else if let CleanupDestination::Goto(target) = destination
            && let Some(index) = self.catch_targets.iter().position(|catch| catch.success == target)
        {
            index + 1
        } else {
            self.catch_targets
                .iter()
                .position(|catch| catch.scope_depth >= scope_depth)
                .unwrap_or(self.catch_targets.len())
        };

        let target = if start == 0 {
            self.pending_reports.as_ref()
        } else {
            Some(&self.catch_targets[start - 1].reports)
        };

        let mut block = block;

        for catch in &self.catch_targets[start..] {
            block = catch
                .reports
                .forward_incidents(&mut self.builder, block, source, target, &mut value)?;
        }

        self.set_destination(block, source, destination, value)
    }

    fn pending_failure_target(&self, destination: CleanupDestination, panicking: bool) -> Option<usize> {
        match destination {
            CleanupDestination::Goto(target) if panicking => {
                self.catch_targets.iter().position(|catch| catch.block == target)
            }
            CleanupDestination::Goto(_)
            | CleanupDestination::Return
            | CleanupDestination::PropagatePanic
            | CleanupDestination::PropagateCancellation => None,
        }
    }

    /// Moves the incidents of every collection that a failure leaves behind beneath the report of that failure.
    pub(in crate::lowering) fn join_pending_failure(
        &mut self,
        mut block: MirBlockId,
        source: &MirSourceAnchor,
        failure: &MirPlace,
        destination: CleanupDestination,
        panicking: bool,
    ) -> Result<MirBlockId, LoweringError> {
        if self.completion_cleanup.is_some() {
            return Ok(block);
        }

        let target = self.pending_failure_target(destination, panicking);
        let body = self.pending_reports.as_ref().filter(|_| target.is_none());

        let catches = self.catch_targets[target.unwrap_or(0)..].iter().map(|catch| &catch.reports);

        for reports in body.into_iter().chain(catches) {
            block = reports.join_failure(&mut self.builder, block, source, failure)?;
        }

        Ok(block)
    }

    /// Starts the collection of a cleanup with the failure that caused it.
    pub(in crate::lowering) fn seed_pending_failure(
        &mut self,
        outcome: &CleanupOutcome,
        block: MirBlockId,
        source: &MirSourceAnchor,
        failure: CleanupFailure,
        destination: CleanupDestination,
    ) -> Result<MirBlockId, LoweringError> {
        let panicking = matches!(failure, CleanupFailure::Panic(_));

        // The report of the failure moves into its slot first, so that incidents join it there.
        match failure {
            CleanupFailure::Panic(report) => outcome.initialize_panic(&mut self.builder, block, source, report)?,
            CleanupFailure::Cancellation(report) => {
                outcome.initialize_cancellation(&mut self.builder, block, source, report)?
            }
        }

        self.join_pending_failure(block, source, outcome.report_place(), destination, panicking)
    }
}
