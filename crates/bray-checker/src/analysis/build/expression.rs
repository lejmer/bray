use bray_bound_tree::{
    BoundBlockId, BoundBlockItem, BoundControlTransferKind, BoundExpression, BoundExpressionId, BoundOperator,
    BoundPatternId, SemanticSelection,
};
use bray_compiler_known::ImplementationHook;
use bray_declarations::SyntaxAnchor;

use crate::{CheckerRequestContext, CheckerUnitRoot};

use super::super::id::AnalysisBlockId;
use super::super::model::{AnalysisEdgeKind, AnalysisExitKind, AnalysisOperationKind};

use super::builder::{ControlFlowGraphBuilder, ResultYieldContext};

impl<'view, C> ControlFlowGraphBuilder<'view, C>
where
    C: CheckerRequestContext + ?Sized,
{
    pub(super) fn build_callable_body(
        &mut self,
        root: bray_bound_tree::BoundCallableBodyId,
        block: AnalysisBlockId,
    ) -> Option<Option<AnalysisBlockId>> {
        if self.cancelled() {
            return None;
        }

        let Some(body) = self.view.callable_body(root) else {
            self.push_recovery(block, root.into());
            self.push_exit(block, AnalysisExitKind::Recovery, root.into());

            return Some(None);
        };

        self.push_bound(block, root.into());

        match body.kind() {
            bray_bound_tree::BoundCallableBodyKind::Block(body) => self.build_block(body, block),
            bray_bound_tree::BoundCallableBodyKind::Error(error) => match error.body() {
                Some(body) => self.build_block(body, block),
                None => {
                    self.push_exit(block, AnalysisExitKind::Recovery, root.into());

                    Some(None)
                }
            },
        }
    }

    pub(in crate::analysis) fn build_block(
        &mut self,
        id: BoundBlockId,
        mut current: AnalysisBlockId,
    ) -> Option<Option<AnalysisBlockId>> {
        if self.cancelled() {
            return None;
        }

        let Some(block) = self.view.block(id) else {
            self.push_recovery(current, id.into());

            return Some(Some(current));
        };

        self.push_bound(current, id.into());

        self.scopes.push(id.into());

        if self.scopes.len() == 1 {
            current = self.enter_callable_body(current);
        }

        let conjunctive = self.request().unit().key().kind() == bray_bound_tree::BoundUnitKind::ContractClause
            && self.request().root() == CheckerUnitRoot::ExpressionSequence(id);

        let rejected = conjunctive.then(|| self.push_block());
        let mut has_fallthrough = true;

        for item in block.items() {
            if let (Some(rejected), BoundBlockItem::Expression(expression)) = (rejected, item) {
                let next = self.push_block();

                self.build_condition(
                    *expression,
                    current,
                    (next, AnalysisEdgeKind::ConditionalTrue),
                    (rejected, AnalysisEdgeKind::ConditionalFalse),
                )?;

                current = next;
                continue;
            }

            current = match self.build_block_item(item, current)? {
                Some(next) => next,
                None => {
                    has_fallthrough = false;

                    self.push_block()
                }
            };
        }

        let Some(scope) = self.scopes.pop() else {
            panic!("checker scope stack lost the active lexical block");
        };

        if let Some(rejected) = rejected {
            let rejected = self.push_scope_exit(rejected, scope, id.into(), None);

            self.push_exit(rejected, AnalysisExitKind::NormalFallthrough, id.into());
        }

        Some(has_fallthrough.then(|| {
            self.push_scoped_fallthrough(current, scope);

            self.push_scope_exit(current, scope, id.into(), None)
        }))
    }

    fn build_block_item(&mut self, item: &BoundBlockItem, current: AnalysisBlockId) -> Option<Option<AnalysisBlockId>> {
        match item {
            BoundBlockItem::LocalBinding(binding) => {
                let current = self.build_expression(binding.initializer(), current)?;
                let current = current.unwrap_or_else(|| self.push_block());

                self.build_pattern(binding.pattern(), current)
            }
            BoundBlockItem::LocalConstant(constant) => self.build_expression(constant.initializer(), current),
            BoundBlockItem::Expression(expression) => self.build_expression(*expression, current),
        }
    }

    pub(in crate::analysis) fn build_expression_inner(
        &mut self,
        id: BoundExpressionId,
        current: AnalysisBlockId,
    ) -> Option<Option<AnalysisBlockId>> {
        if self.cancelled() {
            return None;
        }

        let Some(expression) = self.view.expression(id) else {
            self.push_recovery(current, id.into());

            return Some(Some(current));
        };

        if let Some(selection @ SemanticSelection::Operation(bray_bound_tree::SelectedOperation::Construction(_))) =
            self.selections().and_then(|selections| selections.expression(id))
            && selection.stages_inputs()
        {
            let current = self.build_selected_inputs(id, selection, current)?;

            return Some(Some(self.push_source_operation(id, current)));
        }

        match expression {
            BoundExpression::Block(expression) => self.build_block_expression(id, *expression, current),
            BoundExpression::Binary(expression)
                if matches!(expression.operator(), BoundOperator::LogicalAnd | BoundOperator::LogicalOr) =>
            {
                self.build_short_circuit(id, expression.operands(), expression.operator(), current)
            }
            BoundExpression::Structured(expression) => self.build_structured(id, expression, current),
            BoundExpression::Call(expression) => self.build_call(id, expression, current),
            BoundExpression::Await(expression) => self.build_await(id, *expression, current),
            BoundExpression::For(expression) => self.build_for(id, expression, current),
            BoundExpression::Match(expression) => self.build_match(id, expression, current),
            BoundExpression::Generator(expression) => {
                let current = self.build_expression(expression.source(), current)?;
                let current = current.unwrap_or_else(|| self.push_block());

                self.build_iteration(id, expression.pattern(), expression.body(), None, expression.region(), current)
            }
            BoundExpression::ControlTransfer(expression) => {
                let current = self.build_optional_operand(expression.operand(), current)?;

                Some(self.push_control_transfer(id, current, expression.kind(), expression.target()))
            }
            _ => self.build_sequential_expression(id, expression, current),
        }
    }

    fn build_block_expression(
        &mut self,
        id: BoundExpressionId,
        expression: bray_bound_tree::BoundBlockExpression,
        current: AnalysisBlockId,
    ) -> Option<Option<AnalysisBlockId>> {
        let completion = self.push_block();

        self.result_yields.push(ResultYieldContext {
            target: expression.origin().source_anchor().syntax(),
            completion,
            scope_depth: self.scope_depth(),
            destination: self.checked_storage.and_then(|storage| storage.value_slot(id)),
        });

        let block_completion = self.build_block(expression.block(), current);

        self.result_yields.pop();

        if let Some(block_completion) = block_completion? {
            self.push_edge(block_completion, completion, AnalysisEdgeKind::Sequential, None);
        }

        Some(Some(completion))
    }

    fn build_sequential_expression(
        &mut self,
        id: BoundExpressionId,
        expression: &BoundExpression,
        mut current: AnalysisBlockId,
    ) -> Option<Option<AnalysisBlockId>> {
        let view = self.view;
        let selections = self.selections();

        current = self.build_expressions(
            expression
                .child_expressions()
                .filter(|operand| !(selections.is_some() && view.is_compile_time_qualifier(*operand, selections))),
            current,
        )?;

        for pattern in expression.child_patterns() {
            current = self.build_pattern(pattern, current)?.unwrap_or_else(|| self.push_block());
        }

        for block in expression.child_blocks() {
            current = self.build_block(block, current)?.unwrap_or_else(|| self.push_block());
        }

        let selected_assignment = matches!(expression, BoundExpression::Assignment(_))
            && self.view.node_is_recovered(id.into()) == Some(false)
            && matches!(
                selections.and_then(|selections| selections.expression(id)),
                Some(SemanticSelection::Operation(
                    bray_bound_tree::SelectedOperation::CompoundAssignment(_)
                ))
            );

        let mut current = if selected_assignment {
            let called = self.push_invocation(id, current, self.source_operation_may_propagate_panic(id));

            self.storage
                .push_operation(called, AnalysisOperationKind::AssignmentInstall(id));

            called
        } else {
            self.push_source_operation(id, current)
        };

        if matches!(expression, BoundExpression::Assignment(_)) && !self.cleanup_free_operations.contains(&id) {
            // Old cleanup failure is observable only after the replacement is installed.
            let continuation = self.push_block();

            self.push_edge(current, continuation, AnalysisEdgeKind::Sequential, None);

            self.push_dependency_failures(current, bray_bound_tree::BoundExecutionSite::Cleanup(id.into()));

            current = continuation;
        }

        Some(Some(current))
    }

    pub(in crate::analysis) fn push_source_operation(
        &mut self,
        expression: BoundExpressionId,
        current: AnalysisBlockId,
    ) -> AnalysisBlockId {
        if self.view.expression(expression).is_some_and(BoundExpression::has_result_region) {
            self.push_bound(current, expression.into());

            return current;
        }

        if !self.source_operation_may_propagate_panic(expression) {
            self.push_bound(current, expression.into());

            return current;
        }

        self.push_invocation(expression, current, true)
    }

    fn source_operation_may_propagate_panic(&self, expression: BoundExpressionId) -> bool {
        if self.checked_storage.is_some_and(|storage| {
            bray_bound_tree::storage_expression_republishes_destructor_receiver(
                self.request.unit(),
                storage,
                expression,
            )
            .is_some()
        }) {
            return true;
        }

        match self.selections().and_then(|selections| selections.expression(expression)) {
            Some(SemanticSelection::Operation(operation)) => {
                if let bray_bound_tree::SelectedOperation::Construction(construction) = operation
                    && (self.request.unit().key().is_static_initializer()
                        || self.cleanup_free_operations.contains(&expression))
                    && !matches!(construction.target(), bray_bound_tree::ConstructionTarget::TypeForm { .. })
                    && construction
                        .inputs()
                        .iter()
                        .all(|input| matches!(input, bray_bound_tree::SelectedConstructionInput::Explicit { .. }))
                {
                    // Explicit inputs retain their own failures. Static formation admits
                    // the materialized owner separately from constant evaluation.
                    return false;
                }

                // Admitting an owner's cleanup capacity can fail before publication.
                self.admitting_operations.contains(&expression)
                    || operation.may_propagate_synchronous_panic(
                        self.request
                            .view()
                            .expression(expression)
                            .expect("checked operation retains its bound expression"),
                        self.request.unit().key().kind().uses_machine_arithmetic(),
                    )
            }
            Some(SemanticSelection::Iteration(selection)) => !matches!(
                self.request
                    .available_compiler_known_symbols()
                    .symbol_implementation(selection.iterate().definition().symbol()),
                Some(ImplementationHook::RangeSharedIterate | ImplementationHook::RangeMoveIterate)
            ),
            Some(
                SemanticSelection::Reference(_)
                | SemanticSelection::CallableReference(_)
                | SemanticSelection::StaticReference(_)
                | SemanticSelection::Call(_)
                | SemanticSelection::Predicate(_)
                | SemanticSelection::ScopedUse(_)
                | SemanticSelection::Propagation(_),
            )
            | None => false,
        }
    }

    pub(in crate::analysis) fn build_expressions(
        &mut self,
        expressions: impl IntoIterator<Item = BoundExpressionId>,
        mut current: AnalysisBlockId,
    ) -> Option<AnalysisBlockId> {
        for expression in expressions {
            current = self.build_expression(expression, current)?.unwrap_or_else(|| self.push_block());
        }

        Some(current)
    }

    pub(in crate::analysis) fn build_operands(
        &mut self,
        operands: &[BoundExpressionId],
        current: AnalysisBlockId,
    ) -> Option<AnalysisBlockId> {
        self.build_expressions(operands.iter().copied(), current)
    }

    pub(in crate::analysis) fn build_pattern_observations(
        &mut self,
        id: BoundPatternId,
        current: AnalysisBlockId,
    ) -> Option<()> {
        if self.cancelled() {
            return None;
        }

        let pattern = self.view.pattern(id)?;

        for child in pattern.children() {
            self.build_pattern_observations(*child, current)?;
        }

        self.storage
            .push_operation(current, super::super::model::AnalysisOperationKind::PatternObservation(id));

        Some(())
    }

    pub(in crate::analysis) fn build_pattern(
        &mut self,
        id: BoundPatternId,
        mut current: AnalysisBlockId,
    ) -> Option<Option<AnalysisBlockId>> {
        if self.cancelled() {
            return None;
        }

        let Some(pattern) = self.view.pattern(id) else {
            self.push_recovery(current, id.into());

            return Some(Some(current));
        };

        if pattern.kind() == bray_bound_tree::BoundPatternKind::Alternative {
            let join = self.push_block();

            for child in pattern.children() {
                let selected = self.push_block();

                self.push_edge(current, selected, AnalysisEdgeKind::MatchArm, None);

                if let Some(completion) = self.build_pattern(*child, selected)? {
                    self.push_edge(completion, join, AnalysisEdgeKind::Sequential, None);
                }
            }

            current = join;
        } else {
            for child in pattern.children() {
                current = self.build_pattern(*child, current)?.unwrap_or_else(|| self.push_block());
            }
        }

        self.push_bound(current, id.into());

        Some(Some(current))
    }

    fn build_optional_operand(
        &mut self,
        operand: Option<BoundExpressionId>,
        current: AnalysisBlockId,
    ) -> Option<AnalysisBlockId> {
        let Some(operand) = operand else {
            return Some(current);
        };

        self.build_expression(operand, current)
            .map(|completion| completion.unwrap_or_else(|| self.push_block()))
    }

    fn push_control_transfer(
        &mut self,
        id: BoundExpressionId,
        block: AnalysisBlockId,
        kind: BoundControlTransferKind,
        target: Option<SyntaxAnchor>,
    ) -> Option<AnalysisBlockId> {
        if kind == BoundControlTransferKind::Yield {
            return self.push_yield(id, block, target);
        }

        self.push_bound(block, id.into());

        let target_loop = match target {
            Some(target) => self.loops.iter().rev().find(|context| context.target == target),
            None => self.loops.last(),
        }
        .copied();

        match kind {
            BoundControlTransferKind::Yield => unreachable!("yield chooses its storage admission before committing"),
            BoundControlTransferKind::Return => {
                self.push_exit(block, AnalysisExitKind::Return, id.into());

                None
            }
            BoundControlTransferKind::Break => match target_loop {
                Some(context) => {
                    let value = self
                        .checked_storage
                        .and_then(|storage| storage.root_identity(storage.control_transfer_destination(id)?));

                    let block = self.resolve_scopes(block, context.scope_depth, id.into(), true, value);

                    self.push_edge(block, context.completion, AnalysisEdgeKind::LoopBreak, None);

                    None
                }
                None => {
                    self.push_exit(block, AnalysisExitKind::Recovery, id.into());

                    None
                }
            },
            BoundControlTransferKind::Continue => match target_loop {
                Some(context) => match context.continue_target {
                    Some(header) => {
                        let block = self.resolve_scopes(block, context.scope_depth, id.into(), true, None);

                        self.push_edge(block, header, AnalysisEdgeKind::LoopContinue, None);

                        None
                    }
                    None => {
                        self.push_exit(block, AnalysisExitKind::Recovery, id.into());

                        None
                    }
                },
                None => {
                    self.push_exit(block, AnalysisExitKind::Recovery, id.into());

                    None
                }
            },
        }
    }

    fn push_yield(
        &mut self,
        id: BoundExpressionId,
        block: AnalysisBlockId,
        target: Option<SyntaxAnchor>,
    ) -> Option<AnalysisBlockId> {
        if let Some(context) = target.and_then(|target| self.result_yield_target(target)) {
            self.push_bound(block, id.into());
            self.push_result_yield(block, id, context);

            return None;
        }

        let region = target.and_then(|target| {
            self.yield_regions
                .iter()
                .rev()
                .find_map(|(anchor, region)| (*anchor == target).then_some(*region))
        });

        let block = if let Some(region) = region
            && matches!(self.view.expression(region), Some(BoundExpression::Structured(expression))
                if expression.kind() == bray_bound_tree::BoundStructuredExpressionKind::GeneralGenerator)
        {
            // The rejected edge still owns the evaluated element.
            self.push_storage_admission(
                block,
                id.into(),
                Some(super::super::model::AnalysisRefinement::GeneratorStorageFailure(region)),
            )
        } else {
            block
        };

        self.push_bound(block, id.into());

        if let Some(region) = region {
            self.generator_yields.insert(id, region);

            let continuation = self.push_block();

            self.push_edge(block, continuation, AnalysisEdgeKind::Yield, None);

            Some(continuation)
        } else {
            self.push_exit(block, AnalysisExitKind::Yield, id.into());

            None
        }
    }

    pub(in crate::analysis) fn result_yield_target(&self, target: SyntaxAnchor) -> Option<ResultYieldContext> {
        self.result_yields
            .iter()
            .rev()
            .find(|context| context.target == target)
            .copied()
    }

    pub(in crate::analysis) fn push_result_yield(
        &mut self,
        block: AnalysisBlockId,
        expression: BoundExpressionId,
        context: ResultYieldContext,
    ) {
        let block = self.resolve_scopes(block, context.scope_depth, expression.into(), true, context.destination);

        self.push_edge(block, context.completion, AnalysisEdgeKind::Yield, None);
    }
}
