use bray_ir::MirOperand;

use super::solved::BodyTerms;
use crate::body::dataflow::BodyLocation;
use crate::body::escapes::EntryPaths;
use crate::body::loans::{LoanAnalysis, LoanId};

impl BodyTerms<'_> {
    /// Returns every loan that code may find at a location, starting from an operand or from what lies outside the body.
    ///
    /// What the body stored outside counts for an operand too, because a value without a loan may lead there. When there
    /// are `paths`, only what is held on them counts.
    pub(in crate::body) fn may_reach(
        &self,
        location: BodyLocation,
        from: Option<&MirOperand>,
        paths: Option<&EntryPaths>,
    ) -> Vec<LoanId> {
        let (unit, facts, body) = (self.analysis.unit, self.analysis.facts, self.analysis.body);

        let analysis = LoanAnalysis::new(unit, facts, &body.loans);
        let held = paths.map_or(&body.held, |paths| &paths.held);
        let mut found = Vec::new();

        held.replay(&analysis, unit, facts.block(location), |at, state| {
            if at != location {
                return;
            }

            let mut reached = state.stored_outside().clone();

            if let Some(from) = from {
                reached.union_with(&analysis.operand(state, from));
                reached.union_with(&analysis.reached_through_operand(state, from));
            }

            state.close_over_referents(&body.loans, &mut reached);

            found = reached.iter().collect();
        });

        found
    }
}
