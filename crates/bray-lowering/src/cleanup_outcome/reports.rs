use super::model::CleanupOutcome;
use crate::continuation::forward_cleanup_edge;
use bray_ir::{
    MirBlockId, MirCapacityError, MirCleanupState, MirEdge, MirOperand, MirOperationKind, MirRuntimeReference,
    MirSourceAnchor, MirTerminatorKind, MirUnitBuilder,
};
use bray_runtime_interface::RuntimeAbiRole;

impl CleanupOutcome {
    /// Joins an explicitly propagated tail report through the same checked-call policy.
    pub(crate) fn retain_report(
        &self,
        builder: &mut MirUnitBuilder,
        block: MirBlockId,
        source: &MirSourceAnchor,
        completed: MirEdge,
        incoming: MirCleanupState,
        report: MirOperand,
    ) -> Result<(), MirCapacityError> {
        let slot = self.incoming_report(builder, source)?;

        self.store(builder, block, source, &slot, report)?;

        self.retain_failure(builder, block, source, completed, incoming)
    }

    /// Retains an unobserved child-run panic. It becomes the panic outcome of an ordinary exit and is attached to the
    /// report of a panicking one. No code receives it beneath a cancellation, so there it is reported at once.
    pub(crate) fn retain_child_panic(
        &self,
        builder: &mut MirUnitBuilder,
        block: MirBlockId,
        source: &MirSourceAnchor,
        completed: MirEdge,
        report: MirOperand,
    ) -> Result<(), MirCapacityError> {
        let slot = self.incoming_report(builder, source)?;

        self.store(builder, block, source, &slot, report)?;

        let kind = builder.block_kind(block);
        let reported = builder.push_block(source.clone(), kind)?;
        let retained = builder.push_block(source.clone(), kind)?;

        let (to_reported, reported_result) = forward_cleanup_edge(builder, source, reported, &completed)?;

        let (to_retained, retained_result) = forward_cleanup_edge(builder, source, retained, &completed)?;

        self.switch(builder, block, source, [(MirCleanupState::Cancelled, to_reported)], to_retained);

        builder.push_operation(
            reported,
            source.clone(),
            MirOperationKind::ReportPanic {
                report: slot,
                runtime: MirRuntimeReference::new(RuntimeAbiRole::ReportConsumer, self.runtime_abi),
            },
            None,
        )?;

        builder.set_terminator(reported, source.clone(), MirTerminatorKind::Goto(reported_result));

        self.retain_ranked(
            builder,
            retained,
            source,
            retained_result,
            MirCleanupState::Panicked,
            &[MirCleanupState::Panicked],
        )
    }

    pub(super) fn retain_failure(
        &self,
        builder: &mut MirUnitBuilder,
        block: MirBlockId,
        source: &MirSourceAnchor,
        completed: MirEdge,
        incoming: MirCleanupState,
    ) -> Result<(), MirCapacityError> {
        let stronger: &[MirCleanupState] = match incoming {
            MirCleanupState::Normal => {
                panic!("retaining a report requires a cancellation or panic outcome")
            }
            MirCleanupState::Cancelled => &[MirCleanupState::Panicked],
            MirCleanupState::Panicked => &[],
        };

        self.retain_ranked(builder, block, source, completed, incoming, stronger)
    }

    /// Moves the incoming report into a normal collection or suppresses it beneath
    /// the existing report. Preserved states keep their outcome, others become `incoming`.
    fn retain_ranked(
        &self,
        builder: &mut MirUnitBuilder,
        block: MirBlockId,
        source: &MirSourceAnchor,
        completed: MirEdge,
        incoming: MirCleanupState,
        preserved: &[MirCleanupState],
    ) -> Result<(), MirCapacityError> {
        let incoming_report = self.incoming_report(builder, source)?;
        let kind = builder.block_kind(block);
        let primary = builder.push_block(source.clone(), kind)?;
        let suppressed = builder.push_block(source.clone(), kind)?;
        let retained = builder.push_block(source.clone(), kind)?;

        let (to_primary, primary_result) = forward_cleanup_edge(builder, source, primary, &completed)?;

        let (to_suppressed, suppressed_result) = forward_cleanup_edge(builder, source, suppressed, &completed)?;

        let (to_retained, retained_result) = forward_cleanup_edge(builder, source, retained, &primary_result)?;

        // Normal collections may not have initialized their report yet, so the first
        // failure moves into it instead of reading it.
        self.switch(builder, block, source, [(MirCleanupState::Normal, to_primary)], to_suppressed);

        self.store(
            builder,
            primary,
            source,
            &self.report,
            MirOperand::Move(incoming_report.clone()),
        )?;

        builder.set_terminator(primary, source.clone(), MirTerminatorKind::Goto(to_retained));

        builder.push_operation(
            suppressed,
            source.clone(),
            MirOperationKind::SuppressReport {
                report: self.report.clone(),
                incident: incoming_report,
                runtime: MirRuntimeReference::new(RuntimeAbiRole::PanicReportSuppression, self.runtime_abi),
            },
            None,
        )?;

        builder.set_terminator(
            suppressed,
            source.clone(),
            MirTerminatorKind::Goto(MirEdge::new(retained, suppressed_result.arguments().iter().cloned())),
        );

        let (commit, completed) = if preserved.is_empty() {
            (retained, retained_result)
        } else {
            let commit = builder.push_block(source.clone(), kind)?;

            let (to_commit, commit_result) = forward_cleanup_edge(builder, source, commit, &retained_result)?;

            self.switch(
                builder,
                retained,
                source,
                preserved.iter().map(|state| (*state, retained_result.clone())),
                to_commit,
            );

            (commit, commit_result)
        };

        self.store_state(builder, commit, source, incoming)?;

        builder.set_terminator(commit, source.clone(), MirTerminatorKind::Goto(completed));

        Ok(())
    }
}
