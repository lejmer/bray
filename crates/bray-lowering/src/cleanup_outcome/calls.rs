use super::model::CleanupOutcome;
use crate::continuation::check_call_outcome;
use bray_ir::{
    MirBlockId, MirCapacityError, MirCleanupState, MirEdge, MirOperand, MirOperationKind,
    MirSourceAnchor, MirTerminatorKind, MirUnitBuilder,
};

impl CleanupOutcome {
    /// Adds incident continuations after the block's last fallible cleanup operation.
    pub(crate) fn check(
        &self,
        builder: &mut MirUnitBuilder,
        block: MirBlockId,
        source: &MirSourceAnchor,
        reports: bool,
    ) -> Result<MirBlockId, MirCapacityError> {
        if builder.borrow_cleanup_collection(block, &self.collection()) {
            let continuation = builder.push_block(source.clone(), builder.block_kind(block))?;

            builder.set_terminator(
                block,
                source.clone(),
                MirTerminatorKind::Goto(MirEdge::new(continuation, [])),
            );

            return Ok(continuation);
        }

        // Cleanup runtimes can complete with incidents even without a panic or
        // cancellation. Own that report just as for their failing outcomes.
        let (completed, _, continuation) =
            self.check_completion(builder, block, source, None, reports)?;

        builder.set_terminator(
            completed,
            source.clone(),
            MirTerminatorKind::Goto(MirEdge::new(continuation, [])),
        );

        Ok(continuation)
    }

    /// Retains failures from inactive capture cleanup without propagating its expected cancellation.
    pub(crate) fn check_abandonment(
        &self,
        builder: &mut MirUnitBuilder,
        block: MirBlockId,
        source: &MirSourceAnchor,
    ) -> Result<MirBlockId, MirCapacityError> {
        let incoming_report = self.incoming_report(builder, source)?;
        let kind = builder.block_kind(block);
        let panicked = builder.push_block(source.clone(), kind)?;
        let continuation = builder.push_block(source.clone(), kind)?;

        // Abandoned child retirement moves non-panic reports into the existing
        // run incident chain before delivering its empty cancellation outcome.
        let (completed, _) = check_call_outcome(
            builder,
            block,
            source,
            panicked,
            continuation,
            incoming_report.clone(),
            None,
            None,
        )?;

        builder.set_terminator(
            completed,
            source.clone(),
            MirTerminatorKind::Goto(MirEdge::new(continuation, [])),
        );

        self.retain_failure(
            builder,
            panicked,
            source,
            MirEdge::new(continuation, []),
            MirCleanupState::Panicked,
        )?;

        Ok(continuation)
    }

    /// Returns the successful result path and the continuation shared with retained incidents.
    pub(crate) fn check_completion(
        &self,
        builder: &mut MirUnitBuilder,
        block: MirBlockId,
        source: &MirSourceAnchor,
        value: Option<MirOperand>,
        reports: bool,
    ) -> Result<(MirBlockId, Option<MirOperand>, MirBlockId), MirCapacityError> {
        let incoming_report = self.incoming_report(builder, source)?;
        let kind = builder.block_kind(block);
        let panicked = builder.push_block(source.clone(), kind)?;
        let cancelled = builder.push_block(source.clone(), kind)?;
        let continuation = builder.push_block(source.clone(), kind)?;

        // A checked invocation that excludes current-run cancellation never takes that route.
        let cancels = !matches!(
            builder.last_operation(block).map(bray_ir::MirOperation::kind),
            Some(MirOperationKind::Call(call)) if !call.may_enter_current_run_cancellation()
        );

        let (completed, mut value) = check_call_outcome(
            builder,
            block,
            source,
            panicked,
            cancelled,
            incoming_report.clone(),
            reports.then(|| incoming_report.clone()),
            value,
        )?;

        let completed = if reports {
            self.retain_completed_report(builder, completed, source, &mut value)?
        } else {
            completed
        };

        if cancels {
            self.retain_failure(
                builder,
                cancelled,
                source,
                MirEdge::new(continuation, []),
                MirCleanupState::Cancelled,
            )?;
        } else {
            builder.set_terminator(cancelled, source.clone(), MirTerminatorKind::Unreachable);
        }

        self.retain_failure(
            builder,
            panicked,
            source,
            MirEdge::new(continuation, []),
            MirCleanupState::Panicked,
        )?;

        Ok((completed, value, continuation))
    }
}
