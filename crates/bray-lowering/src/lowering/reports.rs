use bray_ir::{MirBlockId, MirSourceAnchor};

use crate::cleanup_outcome::{CleanupFailure, CleanupOutcome};
use crate::lowering::{LoweringError, lowerer::Lowerer};

impl Lowerer<'_> {
    /// Starts the collection of a cleanup with the failure that caused it.
    pub(in crate::lowering) fn seed_failure(
        &mut self,
        outcome: &CleanupOutcome,
        block: MirBlockId,
        source: &MirSourceAnchor,
        failure: CleanupFailure,
    ) -> Result<MirBlockId, LoweringError> {
        match failure {
            CleanupFailure::Panic(report) => outcome.initialize_panic(&mut self.builder, block, source, report)?,
            CleanupFailure::Cancellation(report) => {
                outcome.initialize_cancellation(&mut self.builder, block, source, report)?
            }
        }

        Ok(block)
    }
}
