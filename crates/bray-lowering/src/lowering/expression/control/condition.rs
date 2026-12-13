use bray_bound_tree::{
    BoundBlockId, BoundExpression, BoundExpressionId, BoundOperator, BoundStructuredExpression,
    BoundStructuredExpressionKind,
};
use bray_ir::{MirBlockId, MirBlockKind, MirEdge, MirImmediateValue, MirOperand, MirTerminatorKind};
use bray_symbols::ConstantValueKind;

use super::super::super::LoweringError;
use super::super::super::block::LoweredExpression;
use super::super::super::lowerer::Lowerer;

impl Lowerer<'_> {
    /// Lowers one entry of a clause. What comes after it runs only where the entry holds.
    ///
    /// The clause of a lambda or a callable type also binds the guards of the `when` groups around it. They hold where
    /// the callable starts and are units of their own, so the clause doesn't evaluate them.
    pub(in crate::lowering) fn lower_clause_entry(
        &mut self,
        id: BoundExpressionId,
        current: MirBlockId,
    ) -> Result<LoweredExpression, LoweringError> {
        let source = self.expression_source(id);

        let entry = self.input.unit().view().expression(id).expect("a clause has its entries");

        let clause = self.input.unit().key().source().syntax();

        if !clause.range().contains_range(entry.origin().source_anchor().syntax().range()) {
            return Ok(LoweredExpression::continuing(current, None, source));
        }

        if let BoundExpression::Structured(entry) = entry {
            match entry.kind() {
                BoundStructuredExpressionKind::Assertion => {
                    return self.lower_clause_entry(entry.operands()[0], current);
                }
                // Ordinary proofs don't use what only trust establishes.
                BoundStructuredExpressionKind::TrustBoundary => return self.lower_expression(id, current),
                _ => {}
            }
        }

        let scope = self.begin_condition_scope(id);

        let [holds, fails] = [
            self.builder
                .push_block(Self::retained_source(&source), MirBlockKind::Ordinary)?,
            self.builder
                .push_block(Self::retained_source(&source), MirBlockKind::Ordinary)?,
        ];

        let decided = self.lower_condition(id, current, holds, fails)?;

        self.finish_unreachable_blocks(&[fails], &source)?;

        let completed = match scope {
            Some(scope) if decided => self.finish_scope(scope.into(), holds, &source, id.into())?,
            _ => holds,
        };

        if scope.is_some() {
            self.active_scopes.pop();
        }

        if !decided {
            self.finish_unreachable_blocks(&[holds], &source)?;

            return Ok(LoweredExpression::terminated(source));
        }

        Ok(LoweredExpression::continuing(completed, None, source))
    }

    pub(super) fn lower_condition(
        &mut self,
        id: BoundExpressionId,
        current: MirBlockId,
        matched: MirBlockId,
        unmatched: MirBlockId,
    ) -> Result<bool, LoweringError> {
        let expression = self
            .input
            .unit()
            .view()
            .expression(id)
            .unwrap_or_else(|| panic!("lowering contract violation: MissingBoundNode {value:?}", value = id));

        if let BoundExpression::Structured(condition) = expression
            && condition.kind() == BoundStructuredExpressionKind::Condition
        {
            let [operand] = condition.operands() else {
                panic!("lowering contract violation: UnsupportedExpression {value:?}", value = id);
            };

            return self.lower_condition(*operand, current, matched, unmatched);
        }

        if let BoundExpression::Unary(unary) = expression
            && unary.operator() == BoundOperator::LogicalNot
        {
            let [operand] = unary.operands() else {
                panic!("checked logical negation {id:?} has one operand");
            };

            return self.lower_condition(*operand, current, unmatched, matched);
        }

        if let BoundExpression::Binary(binary) = expression
            && matches!(binary.operator(), BoundOperator::LogicalAnd | BoundOperator::LogicalOr)
        {
            let [left, right] = binary.operands() else {
                panic!("lowering contract violation: UnsupportedExpression {value:?}", value = id);
            };

            let (left, right) = (*left, *right);

            let source = self.expression_source(id);

            let next = self
                .builder
                .push_block(Self::retained_source(&source), MirBlockKind::Ordinary)?;

            let (left_matched, left_unmatched) = if binary.operator() == BoundOperator::LogicalAnd {
                (next, unmatched)
            } else {
                (matched, next)
            };

            if !self.lower_condition(left, current, left_matched, left_unmatched)? {
                self.finish_unreachable_blocks(&[next], &source)?;

                return Ok(false);
            }

            if self.builder.is_reachable(current, next) {
                self.lower_condition(right, next, matched, unmatched)?;
            } else {
                self.finish_unreachable_blocks(&[next], &source)?;
            }

            return Ok(self.builder.is_reachable(current, matched) || self.builder.is_reachable(current, unmatched));
        }

        if let BoundExpression::Structured(test) = expression
            && test.kind() == BoundStructuredExpressionKind::PatternBinding
        {
            return self.lower_pattern_condition(id, test, current, matched, unmatched);
        }

        if let BoundExpression::Structured(test) = expression
            && test.kind() == BoundStructuredExpressionKind::PatternTest
        {
            return self.lower_scoped_pattern_condition(id, test, current, matched, unmatched);
        }

        let condition = self.lower_expression(id, current)?;

        let Some(current) = condition.block else {
            return Ok(false);
        };

        let Some(value) = condition.value else {
            panic!("lowering contract violation: MissingOperationResult {value:?}", value = id);
        };

        let terminator = match self.known_condition(&value) {
            Some(true) => MirTerminatorKind::Goto(MirEdge::new(matched, [])),
            Some(false) => MirTerminatorKind::Goto(MirEdge::new(unmatched, [])),
            None => MirTerminatorKind::Branch {
                condition: value,
                then_edge: MirEdge::new(matched, []),
                else_edge: MirEdge::new(unmatched, []),
            },
        };

        self.builder.set_terminator(current, condition.source, terminator);

        Ok(true)
    }

    pub(super) fn begin_condition_scope(&mut self, id: BoundExpressionId) -> Option<BoundBlockId> {
        let Some(BoundExpression::Structured(test)) = self.input.unit().view().expression(id) else {
            return None;
        };

        if test.kind() != BoundStructuredExpressionKind::Condition {
            return None;
        }

        let [scope] = test.blocks() else {
            panic!("lowering contract violation: UnsupportedExpression {value:?}", value = id);
        };

        let scope = *scope;

        self.active_scopes.push(scope.into());

        Some(scope)
    }

    fn lower_pattern_condition(
        &mut self,
        id: BoundExpressionId,
        test: &BoundStructuredExpression,
        current: MirBlockId,
        matched: MirBlockId,
        unmatched: MirBlockId,
    ) -> Result<bool, LoweringError> {
        let ([subject_id], [pattern]) = (test.operands(), test.patterns()) else {
            panic!("lowering contract violation: UnsupportedExpression {value:?}", value = id);
        };

        let subject = self.lower_expression(*subject_id, current)?;
        let subject = self.materialize_match_subject(*subject_id, subject)?;

        let Some(current) = subject.block else {
            return Ok(false);
        };

        let Some(value) = subject.value else {
            panic!(
                "lowering contract violation: MissingOperationResult {value:?}",
                value = *subject_id
            );
        };

        self.lower_pattern_branch(*pattern, value, current, matched, unmatched)?;

        Ok(true)
    }

    pub(super) fn finish_unreachable_blocks(
        &mut self,
        blocks: &[MirBlockId],
        source: &bray_ir::MirSourceAnchor,
    ) -> Result<(), LoweringError> {
        for block in blocks {
            self.builder
                .set_terminator(*block, Self::retained_source(source), MirTerminatorKind::Unreachable);
        }

        Ok(())
    }

    pub(super) fn lower_pattern_test(
        &mut self,
        id: BoundExpressionId,
        expression: &BoundStructuredExpression,
        current: MirBlockId,
    ) -> Result<LoweredExpression, LoweringError> {
        let source = self.source(expression.origin());

        let matched = self
            .builder
            .push_block(Self::retained_source(&source), MirBlockKind::Ordinary)?;

        let unmatched = self
            .builder
            .push_block(Self::retained_source(&source), MirBlockKind::Ordinary)?;

        if !self.lower_scoped_pattern_condition(id, expression, current, matched, unmatched)? {
            self.finish_unreachable_blocks(&[matched, unmatched], &source)?;

            return Ok(LoweredExpression::terminated(source));
        }

        let (join, result, ty) = self.push_result_join(id, expression.origin())?;

        for (block, value) in [(matched, true), (unmatched, false)] {
            let value = Self::immediate_operand(ty, MirImmediateValue::Boolean(value));

            self.builder.set_terminator(
                block,
                Self::retained_source(&source),
                MirTerminatorKind::Goto(MirEdge::new(join, [value])),
            );
        }

        Ok(LoweredExpression::continuing(join, Some(MirOperand::Value(result)), source))
    }

    /// Branches on a pattern test whose bindings end with the test.
    fn lower_scoped_pattern_condition(
        &mut self,
        id: BoundExpressionId,
        test: &BoundStructuredExpression,
        current: MirBlockId,
        matched: MirBlockId,
        unmatched: MirBlockId,
    ) -> Result<bool, LoweringError> {
        let source = self.source(test.origin());

        let [scope] = test.blocks() else {
            panic!("lowering contract violation: UnsupportedExpression {value:?}", value = id);
        };

        let depth = self.active_scopes.len();

        self.active_scopes.push((*scope).into());

        let holds = self
            .builder
            .push_block(Self::retained_source(&source), MirBlockKind::Ordinary)?;

        let fails = self
            .builder
            .push_block(Self::retained_source(&source), MirBlockKind::Ordinary)?;

        let completes = self.lower_pattern_condition(id, test, current, holds, fails)?;

        for (block, target) in [(holds, matched), (fails, unmatched)] {
            if completes {
                self.finish_exit_to_block(block, &source, depth, target, None, id.into())?;
            } else {
                self.finish_unreachable_blocks(&[block], &source)?;
            }
        }

        self.active_scopes.pop();

        Ok(completes)
    }

    pub(super) fn known_condition(&self, operand: &MirOperand) -> Option<bool> {
        let MirOperand::Constant { value, .. } = operand else {
            return None;
        };

        let data = self.input.semantic_values().constant_value_data(*value);

        match data.kind() {
            ConstantValueKind::Boolean(value) => Some(*value),
            _ => None,
        }
    }
}
