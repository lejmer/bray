use bray_bound_tree::{BoundBlockId, BoundExpressionId, BoundOperator, BoundStructuredExpressionKind};

use crate::CheckerRequestContext;

use super::super::build::ControlFlowGraphBuilder;
use super::super::id::AnalysisBlockId;
use super::super::model::{AnalysisEdgeKind, AnalysisExitKind, AnalysisRefinement};

impl<C> ControlFlowGraphBuilder<'_, C>
where
    C: CheckerRequestContext + ?Sized,
{
    pub(in crate::analysis) fn build_short_circuit(
        &mut self,
        id: BoundExpressionId,
        operands: &[BoundExpressionId],
        operator: BoundOperator,
        current: AnalysisBlockId,
    ) -> Option<Option<AnalysisBlockId>> {
        if operands.len() != 2 {
            self.push_recovery(current, id.into());

            return Some(Some(current));
        }

        if !matches!(operator, BoundOperator::LogicalAnd | BoundOperator::LogicalOr) {
            return Some(Some(current));
        }

        use super::super::model::AnalysisResultPhase;

        self.push_result(current, id, AnalysisResultPhase::Begin);

        let shortcut = operator == BoundOperator::LogicalOr;
        let right = self.push_block();
        let skipped = self.push_block();
        let join = self.push_block();

        self.build_value_branch(
            operands[0],
            current,
            (
                if shortcut {
                    skipped
                } else {
                    right
                },
                AnalysisEdgeKind::ConditionalTrue,
            ),
            (
                if shortcut {
                    right
                } else {
                    skipped
                },
                AnalysisEdgeKind::ConditionalFalse,
            ),
        )?;

        self.push_edge(
            skipped,
            join,
            AnalysisEdgeKind::Sequential,
            Some(AnalysisRefinement::Condition { expression: id, value: shortcut }),
        );

        if let Some(completed) = self.build_expression(operands[1], right)? {
            self.push_result(completed, id, AnalysisResultPhase::Production);
            self.push_edge(completed, join, AnalysisEdgeKind::Sequential, None);
        }

        self.push_result(join, id, AnalysisResultPhase::Completion);

        Some(Some(join))
    }

    pub(super) fn build_assertion(
        &mut self,
        id: BoundExpressionId,
        operands: &[BoundExpressionId],
        current: AnalysisBlockId,
    ) -> Option<Option<AnalysisBlockId>> {
        let Some(condition) = operands.first().copied() else {
            self.push_recovery(current, id.into());

            return Some(Some(current));
        };

        self.push_bound(current, id.into());

        if self.request().is_contract_assertion(id) {
            return Some(Some(self.build_operands(&operands[..1], current)?));
        }

        let success = self.push_block();
        let failure = self.push_block();

        self.build_condition(
            condition,
            current,
            (success, AnalysisEdgeKind::ConditionalTrue),
            (failure, AnalysisEdgeKind::ConditionalFalse),
        )?;

        let failure = self.build_operands(operands.get(1..).unwrap_or_default(), failure)?;

        self.push_exit(failure, AnalysisExitKind::Panic, id.into());

        Some(Some(success))
    }

    pub(super) fn build_trust_boundary(
        &mut self,
        id: BoundExpressionId,
        operands: &[BoundExpressionId],
        blocks: &[BoundBlockId],
        current: AnalysisBlockId,
    ) -> Option<Option<AnalysisBlockId>> {
        let entry = self.push_block();

        self.push_edge(
            current,
            entry,
            AnalysisEdgeKind::Sequential,
            Some(AnalysisRefinement::TrustBoundary(id)),
        );

        let mut current = self.build_operands(operands, entry)?;

        for block in blocks {
            let Some(completion) = self.build_block(*block, current)? else {
                return Some(None);
            };

            current = completion;
        }

        self.push_bound(current, id.into());

        Some(Some(current))
    }

    pub(super) fn build_boolean_fold(
        &mut self,
        id: BoundExpressionId,
        operands: &[BoundExpressionId],
        current: AnalysisBlockId,
    ) -> Option<Option<AnalysisBlockId>> {
        let current = self.build_operands(operands, current)?;

        let (header, item, exhausted) = self.build_iteration_entry(id, current);

        let completion = self.push_block();

        let all = matches!(self.view().expression(id),
            Some(bray_bound_tree::BoundExpression::Structured(operation))
                if operation.kind() == BoundStructuredExpressionKind::BooleanAllFold);

        let selected = self.has_complete_iteration(id);

        let next = bray_bound_tree::BoundExecutionSite::Next(id);

        self.push_edge(
            item,
            header,
            AnalysisEdgeKind::LoopBack,
            selected.then_some(AnalysisRefinement::InvocationBoolean(next, all)),
        );

        self.push_edge(
            item,
            completion,
            AnalysisEdgeKind::ConditionalFalse,
            selected.then_some(AnalysisRefinement::InvocationBoolean(next, !all)),
        );

        self.push_edge(exhausted, completion, AnalysisEdgeKind::Sequential, None);

        Some(Some(completion))
    }
}
