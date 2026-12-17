use bray_bound_tree::BoundExpressionId;

use crate::CheckerRequestContext;

use super::build::ControlFlowGraphBuilder;
use super::id::AnalysisBlockId;
use super::model::AnalysisExitKind;

impl<C: CheckerRequestContext + ?Sized> ControlFlowGraphBuilder<'_, C> {
    pub(super) fn push_result(
        &mut self,
        block: AnalysisBlockId,
        expression: BoundExpressionId,
        phase: super::model::AnalysisResultPhase,
    ) {
        if self.view().node_is_recovered(expression.into()) == Some(false) {
            self.storage
                .push_operation(block, super::model::AnalysisOperationKind::Result { expression, phase });
        } else {
            self.push_recovery(block, expression.into());
        }
    }

    pub(super) fn build_expression(
        &mut self,
        id: BoundExpressionId,
        current: AnalysisBlockId,
    ) -> Option<Option<AnalysisBlockId>> {
        let result_region = self
            .view()
            .expression(id)
            .is_some_and(bray_bound_tree::BoundExpression::has_result_region);

        let loop_header = matches!(self.view().expression(id),
            Some(bray_bound_tree::BoundExpression::Structured(operation))
                if matches!(operation.kind(),
                    bray_bound_tree::BoundStructuredExpressionKind::While
                        | bray_bound_tree::BoundStructuredExpressionKind::Loop)
        );

        if result_region && !loop_header {
            self.push_result(current, id, super::model::AnalysisResultPhase::Begin);
        }

        let scope = self
            .view()
            .expression(id)
            .and_then(|expression| bray_bound_tree::StorageScope::for_iteration(id, expression));

        if let Some(scope) = scope {
            self.scopes.push(scope);
        }

        let completion = self.build_expression_inner(id, current);

        let completion = completion.map(|completion| {
            completion.map(|current| {
                scope.map_or(current, |scope| {
                    let value = self.checked_storage().and_then(|storage| storage.value_slot(id));

                    self.push_scope_exit(current, scope, id.into(), value)
                })
            })
        });

        if let Some(scope) = scope {
            assert_eq!(self.scopes.pop(), Some(scope), "iteration cleanup scopes remain nested");
        }

        let completion = completion?;

        let Some(current) = completion else {
            return Some(None);
        };

        if result_region {
            self.push_result(current, id, super::model::AnalysisResultPhase::Completion);
        }

        if let Some(ty) = self
            .completion_semantics
            .and_then(|expressions| expressions.types().expression(id))
            .map(|entry| entry.ty())
            && let Some(bray_compiler_known::RepresentationRole::Never) =
                crate::representation::type_representation(self.request(), ty)
        {
            self.push_exit(current, AnalysisExitKind::Divergence, id.into());

            return Some(None);
        }

        Some(Some(current))
    }
}
