use bray_bound_tree::{BoundBlockId, BoundExpressionId, BoundPatternId};
use bray_declarations::SyntaxAnchor;

use crate::CheckerRequestContext;

use super::super::build::{CatchContext, ControlFlowGraphBuilder, LoopContext};
use super::super::id::AnalysisBlockId;
use super::super::model::{AnalysisEdgeKind, AnalysisExitKind, AnalysisRefinement};

impl<C> ControlFlowGraphBuilder<'_, C>
where
    C: CheckerRequestContext + ?Sized,
{
    pub(super) fn has_complete_iteration(&self, id: BoundExpressionId) -> bool {
        self.view().node_is_recovered(id.into()) == Some(false)
            && self.selections().is_some_and(|selections| {
                matches!(
                    selections.expression(id),
                    Some(bray_bound_tree::SemanticSelection::Iteration(_))
                )
            })
    }

    pub(super) fn build_iteration_entry(
        &mut self,
        id: BoundExpressionId,
        current: AnalysisBlockId,
    ) -> (AnalysisBlockId, AnalysisBlockId, AnalysisBlockId) {
        let selected = self.has_complete_iteration(id);

        let current = if selected {
            self.push_protocol_invocation(bray_bound_tree::BoundExecutionSite::Iterate(id), current)
        } else {
            // Untyped control flow owns loop topology without selected protocol calls.
            if self.selections().is_some() {
                self.push_recovery(current, id.into());
            }

            current
        };

        let header = self.storage.push_loop_header(id);
        let item = self.push_block();
        let exhausted = self.push_block();

        self.push_edge(current, header, AnalysisEdgeKind::LoopEntry, None);

        let next = bray_bound_tree::BoundExecutionSite::Next(id);

        let advanced = if selected {
            self.push_protocol_invocation(next, header)
        } else {
            header
        };

        self.push_edge(
            advanced,
            item,
            AnalysisEdgeKind::ConditionalTrue,
            selected.then_some(AnalysisRefinement::InvocationPresence(next, true)),
        );

        self.push_edge(
            advanced,
            exhausted,
            AnalysisEdgeKind::ConditionalFalse,
            selected.then_some(AnalysisRefinement::InvocationPresence(next, false)),
        );

        (header, item, exhausted)
    }

    pub(super) fn build_catch(
        &mut self,
        id: BoundExpressionId,
        operands: &[BoundExpressionId],
        blocks: &[BoundBlockId],
        current: AnalysisBlockId,
    ) -> Option<Option<AnalysisBlockId>> {
        let join = self.push_block();

        self.catches.push(CatchContext {
            expression: id,
            target: join,
            scope_depth: self.scope_depth(),
        });

        let parent = self.storage.replace_report_boundary(Some(id));
        let entry = self.push_block();

        self.push_edge(current, entry, AnalysisEdgeKind::Sequential, None);

        let mut completion = self.build_operands(operands, entry)?;

        for block in blocks {
            completion = self.build_block(*block, completion)?.unwrap_or_else(|| self.push_block());
        }

        self.catches.pop();
        self.storage.replace_report_boundary(parent);

        self.push_edge(
            completion,
            join,
            AnalysisEdgeKind::Sequential,
            Some(AnalysisRefinement::CaughtResult {
                expression: id,
                outcome: super::super::model::AnalysisCaughtResult::Completed(operands.last().copied()),
            }),
        );

        Some(Some(join))
    }

    pub(in crate::analysis) fn build_for(
        &mut self,
        id: BoundExpressionId,
        expression: &bray_bound_tree::BoundForExpression,
        current: AnalysisBlockId,
    ) -> Option<Option<AnalysisBlockId>> {
        let current = self.build_expression(expression.source(), current)?;
        let current = current.unwrap_or_else(|| self.push_block());

        self.build_iteration(
            id,
            expression.pattern(),
            expression.body(),
            expression.else_body(),
            expression.origin().source_anchor().syntax(),
            current,
        )
    }

    pub(in crate::analysis) fn build_match(
        &mut self,
        id: BoundExpressionId,
        expression: &bray_bound_tree::BoundMatchExpression,
        current: AnalysisBlockId,
    ) -> Option<Option<AnalysisBlockId>> {
        let current = self.build_expression(expression.subject(), current)?;
        let current = current.unwrap_or_else(|| self.push_block());

        let join = self.push_block();
        let mut candidate = current;

        for arm in expression.arms() {
            let arm_entry = self.push_block();
            let next_candidate = self.push_block();

            let refinement = AnalysisRefinement::PatternOutcome {
                subject: expression.subject(),
                pattern: arm.pattern(),
                value: true,
            };

            self.push_edge(candidate, arm_entry, AnalysisEdgeKind::MatchArm, Some(refinement));

            self.push_edge(
                candidate,
                next_candidate,
                AnalysisEdgeKind::MatchNoMatch,
                Some(AnalysisRefinement::PatternOutcome {
                    subject: expression.subject(),
                    pattern: arm.pattern(),
                    value: false,
                }),
            );

            let body_entry = match arm.guard() {
                Some(guard) => {
                    self.build_pattern_observations(arm.pattern(), arm_entry)?;

                    let body_entry = self.push_block();

                    self.build_condition(
                        guard,
                        arm_entry,
                        (body_entry, AnalysisEdgeKind::ConditionalTrue),
                        (next_candidate, AnalysisEdgeKind::ConditionalFalse),
                    )?;

                    body_entry
                }
                None => arm_entry,
            };

            let body_entry = self
                .build_pattern(arm.pattern(), body_entry)?
                .unwrap_or_else(|| self.push_block());

            if let Some(completion) = self.build_result_branch(id, arm.body(), body_entry, join, self.scope_depth())? {
                self.push_edge(completion, join, AnalysisEdgeKind::Sequential, None);
            }

            candidate = next_candidate;
        }

        let exhaustive = self
            .patterns
            .and_then(|patterns| patterns.match_coverage(id))
            .is_some_and(|coverage| coverage.is_exhaustive() && !coverage.is_recovered());

        if !exhaustive {
            self.push_edge(candidate, join, AnalysisEdgeKind::MatchNoMatch, None);
        }

        Some(Some(join))
    }

    pub(super) fn build_while(
        &mut self,
        id: BoundExpressionId,
        condition: &[BoundExpressionId],
        body: BoundBlockId,
        else_body: Option<BoundBlockId>,
        target: SyntaxAnchor,
        current: AnalysisBlockId,
    ) -> Option<Option<AnalysisBlockId>> {
        let header = self.storage.push_loop_header(id);
        let body_entry = self.push_block();
        let exhausted = self.push_block();
        let join = self.push_block();

        self.push_edge(current, header, AnalysisEdgeKind::Sequential, None);

        let condition = condition.first().copied()?;

        self.push_result(header, id, super::super::model::AnalysisResultPhase::Begin);

        let depth = self.scope_depth();
        let scope = self.begin_condition_scope(condition, header);

        self.build_condition(
            condition,
            header,
            (body_entry, AnalysisEdgeKind::LoopEntry),
            (exhausted, AnalysisEdgeKind::ConditionalFalse),
        )?;

        self.loops.push(LoopContext {
            target,
            continue_target: Some(header),
            completion: join,
            scope_depth: depth,
        });

        if let Some(body_exit) = self.build_block(body, body_entry)? {
            let body_exit = scope.map_or(body_exit, |scope| {
                self.push_scope_exit(body_exit, scope.into(), body.into(), None)
            });

            self.push_edge(body_exit, header, AnalysisEdgeKind::LoopBack, None);
        }

        let exhausted = if let Some(scope) = scope {
            self.scopes.pop();

            self.push_scope_exit(exhausted, scope.into(), condition.into(), None)
        } else {
            exhausted
        };

        if let Some(context) = self.loops.last_mut() {
            context.continue_target = None;
        }

        match else_body {
            Some(else_body) => {
                if let Some(else_exit) = self.build_block(else_body, exhausted)? {
                    self.push_edge(else_exit, join, AnalysisEdgeKind::Sequential, None);
                }
            }
            None => self.push_edge(exhausted, join, AnalysisEdgeKind::Sequential, None),
        }

        self.loops.pop();

        Some(Some(join))
    }

    pub(super) fn build_unconditional_loop(
        &mut self,
        id: BoundExpressionId,
        body: BoundBlockId,
        target: SyntaxAnchor,
        current: AnalysisBlockId,
    ) -> Option<Option<AnalysisBlockId>> {
        let header = self.storage.push_loop_header(id);
        let body_entry = self.push_block();
        let join = self.push_block();

        self.push_edge(current, header, AnalysisEdgeKind::Sequential, None);
        self.push_result(header, id, super::super::model::AnalysisResultPhase::Begin);
        self.push_edge(header, body_entry, AnalysisEdgeKind::LoopEntry, None);
        self.push_exit(header, AnalysisExitKind::Divergence, id.into());

        self.loops.push(LoopContext {
            target,
            continue_target: Some(header),
            completion: join,
            scope_depth: self.scope_depth(),
        });

        if let Some(body_exit) = self.build_block(body, body_entry)? {
            self.push_edge(body_exit, header, AnalysisEdgeKind::LoopBack, None);
        }

        self.loops.pop();

        Some(Some(join))
    }

    pub(in crate::analysis) fn build_iteration(
        &mut self,
        id: BoundExpressionId,
        pattern: BoundPatternId,
        body: BoundBlockId,
        else_body: Option<BoundBlockId>,
        target: SyntaxAnchor,
        current: AnalysisBlockId,
    ) -> Option<Option<AnalysisBlockId>> {
        let (header, item, exhausted) = self.build_iteration_entry(id, current);

        let join = self.push_block();

        self.loops.push(LoopContext {
            target,
            continue_target: Some(header),
            completion: join,
            scope_depth: self.scope_depth(),
        });

        let item = self.build_pattern(pattern, item)?.unwrap_or_else(|| self.push_block());

        if let Some(body_exit) = self.build_block(body, item)? {
            self.push_edge(body_exit, header, AnalysisEdgeKind::LoopBack, None);
        }

        if let Some(context) = self.loops.last_mut() {
            context.continue_target = None;
        }

        match else_body {
            Some(else_body) => {
                if let Some(else_exit) = self.build_block(else_body, exhausted)? {
                    self.push_edge(else_exit, join, AnalysisEdgeKind::Sequential, None);
                }
            }
            None => self.push_edge(exhausted, join, AnalysisEdgeKind::Sequential, None),
        }

        self.loops.pop();

        Some(Some(join))
    }
}
