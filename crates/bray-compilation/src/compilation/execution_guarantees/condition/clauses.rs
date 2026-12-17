use bray_bound_tree::BoundUnitKey;
use bray_checker::ExecutionCondition;
use bray_declarations::SyntaxAnchor;
use bray_diagnostics::DiagnosticResult;
use bray_source::SourceSpan;

use crate::compilation::Compilation;
use crate::fact::{CancellationToken, FactQueryError};

impl Compilation {
    pub(in super::super) fn execution_condition_inputs(
        &self,
        owner: &BoundUnitKey,
        anchors: &[SyntaxAnchor],
        cancellation: &CancellationToken,
    ) -> Result<DiagnosticResult<Vec<(ExecutionCondition, SourceSpan)>>, FactQueryError> {
        let (conditions, diagnostics) = self.predicate_condition_inputs(owner, anchors, cancellation)?.into_parts();

        Ok(DiagnosticResult::new(
            conditions
                .into_iter()
                .map(|(condition, _, source)| (condition, source))
                .collect(),
            diagnostics,
        ))
    }
}
