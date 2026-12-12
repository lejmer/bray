use super::model::CleanupOutcome;
use crate::continuation::{forward_cleanup_edge, forward_cleanup_result};
use bray_ir::{
    MirBlockId, MirCallReportEdge, MirCapacityError, MirCleanupState, MirEdge, MirOperand, MirOperationKind, MirPlace,
    MirRuntimeReference, MirSourceAnchor, MirTerminatorKind, MirUnitBuilder,
};
use bray_runtime_interface::RuntimeAbiRole;

/// The block in which a body completes, its copy of the result and the report that leaves with it.
pub(crate) type Completion = (MirBlockId, Option<MirOperand>, Option<MirOperand>);

impl CleanupOutcome {
    /// Forwards normal incidents to the collection that outlives this one.
    pub(crate) fn forward_incidents(
        &self,
        builder: &mut MirUnitBuilder,
        block: MirBlockId,
        source: &MirSourceAnchor,
        target: Option<&Self>,
        value: &mut Option<MirOperand>,
    ) -> Result<MirBlockId, MirCapacityError> {
        let incoming = value.take();

        let [(completed, returned), (transfer, transferred)] =
            self.split_incidents(builder, block, source, incoming)?;

        // Both blocks name the same operand when it wasn't handed to them.
        let from_transfer = MirEdge::new(completed, transferred.filter(|value| returned.as_ref() != Some(value)));

        *value = returned;

        match target {
            Some(target) => target.retain_report(
                builder,
                transfer,
                source,
                from_transfer,
                MirCleanupState::Incidents,
                self.report(),
            )?,
            None => {
                // The owning flow proves that this collection cannot forward incidents here.
                builder.set_terminator(transfer, source.clone(), MirTerminatorKind::Unreachable);
            }
        }

        Ok(completed)
    }

    /// Moves the incidents of this collection beneath the report of a failure that leaves with them.
    pub(crate) fn join_failure(
        &self,
        builder: &mut MirUnitBuilder,
        block: MirBlockId,
        source: &MirSourceAnchor,
        failure: &MirPlace,
    ) -> Result<MirBlockId, MirCapacityError> {
        let incidents = builder.push_block(source.clone(), builder.block_kind(block))?;
        let joined = builder.push_block(source.clone(), builder.block_kind(block))?;

        self.switch(
            builder,
            block,
            source,
            [(MirCleanupState::Incidents, MirEdge::new(incidents, []))],
            MirEdge::new(joined, []),
        );

        builder.push_operation(
            incidents,
            source.clone(),
            MirOperationKind::SuppressReport {
                report: failure.clone(),
                incident: self.report.clone(),
                runtime: MirRuntimeReference::new(RuntimeAbiRole::PanicReportSuppression, self.runtime_abi),
            },
            None,
        )?;

        builder.set_terminator(incidents, source.clone(), MirTerminatorKind::Goto(MirEdge::new(joined, [])));

        Ok(joined)
    }

    /// Returns the ways in which a body completes after `block` when its calls reported into `pending`.
    pub(crate) fn completions(
        pending: Option<&Self>,
        builder: &mut MirUnitBuilder,
        block: MirBlockId,
        source: &MirSourceAnchor,
        value: Option<MirOperand>,
    ) -> Result<Vec<Completion>, MirCapacityError> {
        let Some(pending) = pending else {
            return Ok(vec![(block, value, None)]);
        };

        let [silent, reporting] = pending.split_incidents(builder, block, source, value)?;

        Ok(vec![
            (silent.0, silent.1, None),
            (reporting.0, reporting.1, Some(pending.report())),
        ])
    }

    /// Separates a block whose collection holds no report from one whose collection holds incidents, each with its own
    /// copy of `value`.
    pub(crate) fn split_incidents(
        &self,
        builder: &mut MirUnitBuilder,
        block: MirBlockId,
        source: &MirSourceAnchor,
        value: Option<MirOperand>,
    ) -> Result<[(MirBlockId, Option<MirOperand>); 2], MirCapacityError> {
        let kind = builder.block_kind(block);
        let silent = builder.push_block(source.clone(), kind)?;
        let reporting = builder.push_block(source.clone(), kind)?;

        let [mut silent_value, mut reporting_value] = [value.clone(), value];

        // Both blocks start right here, so only a value that belongs to `block` has to be handed to them.
        let mut local = false;

        if let Some(value) = &silent_value {
            value.for_each_operand(|operand| local |= matches!(operand, MirOperand::Value(_)));
        }

        let mut forward = |target, value: &mut Option<MirOperand>| {
            if local {
                forward_cleanup_result(builder, source, target, value)
            } else {
                Ok(MirEdge::new(target, []))
            }
        };

        let to_silent = forward(silent, &mut silent_value)?;
        let to_reporting = forward(reporting, &mut reporting_value)?;

        self.switch(builder, block, source, [(MirCleanupState::Incidents, to_reporting)], to_silent);

        Ok([(silent, silent_value), (reporting, reporting_value)])
    }

    /// Creates the edge of a completed call that left a report. The report joins this collection before control
    /// continues along `completed`.
    pub(crate) fn report_edge(
        &self,
        builder: &mut MirUnitBuilder,
        source: &MirSourceAnchor,
        completed: &MirEdge,
    ) -> Result<MirCallReportEdge, MirCapacityError> {
        let reported = builder.push_block(source.clone(), builder.block_kind(completed.target()))?;

        let (incoming, outgoing) = forward_cleanup_edge(builder, source, reported, completed)?;

        self.retain_failure(builder, reported, source, outgoing, MirCleanupState::Incidents)?;

        Ok(MirCallReportEdge::new(incoming, self.incoming_report(builder, source)?))
    }

    /// Checks only for a report after an invocation that can neither panic nor be cancelled.
    pub(crate) fn check_completed_report(
        &self,
        builder: &mut MirUnitBuilder,
        block: MirBlockId,
        source: &MirSourceAnchor,
        value: &mut Option<MirOperand>,
    ) -> Result<MirBlockId, MirCapacityError> {
        let target = builder.push_block(source.clone(), builder.block_kind(block))?;
        let completed = forward_cleanup_result(builder, source, target, value)?;
        let reported = self.report_edge(builder, source, &completed)?;

        builder.set_terminator(
            block,
            source.clone(),
            MirTerminatorKind::CheckCallReport { completed, reported },
        );

        Ok(target)
    }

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

    /// Retains an unobserved child-run panic. It becomes the panic outcome of an
    /// ordinary exit and a suppressed report beneath a cancellation or panic.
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

        self.retain_ranked(
            builder,
            block,
            source,
            completed,
            MirCleanupState::Panicked,
            &[MirCleanupState::Cancelled, MirCleanupState::Panicked],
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
                panic!("retaining a report requires an incident, cancellation or panic outcome")
            }
            MirCleanupState::Incidents => &[MirCleanupState::Cancelled, MirCleanupState::Panicked],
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
