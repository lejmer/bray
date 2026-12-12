use bray_bound_tree::{
    BoundExpressionId, BoundForExpression, BoundStructuredExpression, BoundStructuredExpressionKind,
};
use bray_ir::{MirBlockId, MirBlockKind, MirEdge, MirImmediateValue, MirOperand, MirTerminatorKind};

use super::super::super::super::LoweringError;
use super::super::super::super::block::LoweredExpression;
use super::super::super::super::lowerer::{LoopTarget, Lowerer};

impl Lowerer<'_> {
    pub(in crate::lowering::expression) fn lower_for(
        &mut self,
        id: BoundExpressionId,
        expression: &BoundForExpression,
        current: MirBlockId,
    ) -> Result<LoweredExpression, LoweringError> {
        let Some(iteration) = self.begin_iteration(id, expression.source(), current)? else {
            return Ok(LoweredExpression::terminated(self.expression_source(id)));
        };

        let (join, result, result_type) = self.push_result_join(id, expression.origin())?;

        self.push_loop_target(
            expression.origin().source_anchor().syntax(),
            iteration.header,
            join,
            result_type,
        );

        let pattern_subject =
            self.pattern_place_operand(expression.pattern(), Self::retained_place(&iteration.element), iteration.item)?;

        let item = self.lower_pattern_bindings(expression.pattern(), pattern_subject, iteration.item)?;

        let body = self.lower_block(expression.body(), item)?;

        self.finish_edge(body, iteration.header)?;

        self.finish_iteration_else(
            expression.else_body(),
            iteration.exhausted,
            join,
            result_type,
            &iteration.source,
        )?;

        self.loop_targets.pop();

        Ok(LoweredExpression::continuing(
            join,
            Some(MirOperand::Value(result)),
            iteration.source,
        ))
    }

    pub(in super::super) fn lower_boolean_fold(
        &mut self,
        id: BoundExpressionId,
        expression: &BoundStructuredExpression,
        current: MirBlockId,
    ) -> Result<LoweredExpression, LoweringError> {
        if let Some(producer) = self.input.observed_generator_fold(id) {
            return self.lower_generator_fold(id, producer, expression, current);
        }

        let [source_expression] = expression.operands() else {
            panic!("lowering contract violation: UnsupportedExpression {value:?}", value = id);
        };

        let Some(iteration) = self.begin_iteration(id, *source_expression, current)? else {
            return Ok(LoweredExpression::terminated(self.expression_source(id)));
        };

        let join = self
            .builder
            .push_block(Self::retained_source(&iteration.source), MirBlockKind::Ordinary)?;

        let result_type = self.expression_type(id);

        let result = self
            .builder
            .push_block_parameter(join, Self::retained_source(&iteration.source), result_type)?;

        let (then_edge, else_edge) = match expression.kind() {
            BoundStructuredExpressionKind::BooleanAllFold => (
                MirEdge::new(iteration.header, []),
                MirEdge::new(join, [self.boolean_operand(result_type, false)]),
            ),
            BoundStructuredExpressionKind::BooleanAnyFold => (
                MirEdge::new(join, [self.boolean_operand(result_type, true)]),
                MirEdge::new(iteration.header, []),
            ),
            _ => panic!("lowering contract violation: UnsupportedExpression {value:?}", value = id),
        };

        self.builder.set_terminator(
            iteration.item,
            Self::retained_source(&iteration.source),
            MirTerminatorKind::Branch {
                condition: MirOperand::Copy(iteration.element),
                then_edge,
                else_edge,
            },
        );

        self.builder.set_terminator(
            iteration.exhausted,
            Self::retained_source(&iteration.source),
            MirTerminatorKind::Goto(MirEdge::new(
                join,
                [
                    self.boolean_operand(
                        result_type,
                        expression.kind() == BoundStructuredExpressionKind::BooleanAllFold,
                    ),
                ],
            )),
        );

        Ok(LoweredExpression::continuing(
            join,
            Some(MirOperand::Value(result)),
            iteration.source,
        ))
    }

    fn push_loop_target(
        &mut self,
        syntax: bray_declarations::SyntaxAnchor,
        continue_block: MirBlockId,
        break_block: MirBlockId,
        result_type: bray_symbols::TypeId,
    ) {
        self.loop_targets.push(LoopTarget {
            syntax,
            continue_block,
            break_block,
            result_type,
            scope_depth: self.active_scopes.len(),
        });
    }

    fn finish_iteration_else(
        &mut self,
        else_body: Option<bray_bound_tree::BoundBlockId>,
        exhausted: MirBlockId,
        join: MirBlockId,
        result_type: bray_symbols::TypeId,
        source: &bray_ir::MirSourceAnchor,
    ) -> Result<(), LoweringError> {
        let completion = match else_body {
            Some(body) => self.lower_block(body, exhausted)?,
            None => LoweredExpression::continuing(
                exhausted,
                Some(self.unit_operand(result_type)),
                Self::retained_source(source),
            ),
        };

        self.finish_result_edge(completion, join, result_type)
    }

    pub(in crate::lowering) fn boolean_operand(&self, ty: bray_symbols::TypeId, value: bool) -> MirOperand {
        MirOperand::Immediate { value: MirImmediateValue::Boolean(value), ty }
    }
}
