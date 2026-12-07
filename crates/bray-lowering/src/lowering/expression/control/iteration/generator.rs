use bray_bound_tree::{
    BoundExpression, BoundExpressionId, BoundGeneratorExpression, BoundStructuredExpression,
    CheckedMemoryOperationKind, MemoryLayoutQueryKind,
};
use bray_compiler_known::RepresentationRole;
use bray_ir::{
    MirBlockId, MirBlockKind, MirEdge, MirMemoryOperation, MirOperand, MirOperationKind, MirStoreKind,
    MirTerminatorKind,
};

use super::super::super::super::LoweringError;
use super::super::super::super::block::LoweredExpression;
use super::super::super::super::lowerer::{LoopTarget, Lowerer, YieldTarget};

#[derive(Clone, Copy, Eq, PartialEq)]
pub(in super::super) enum GeneratorKind {
    Array,
    General,
}

impl Lowerer<'_> {
    pub(in super::super) fn lower_generator(
        &mut self,
        result_id: BoundExpressionId,
        iteration_id: BoundExpressionId,
        expression: &BoundGeneratorExpression,
        mut current: MirBlockId,
        kind: GeneratorKind,
    ) -> Result<LoweredExpression, LoweringError> {
        if self.input.observed_generator(result_id).is_some() {
            return self.lower_generator_observation(result_id, iteration_id, current);
        }

        let source = self.source(expression.origin());
        let result_type = self.expression_type(result_id);
        let result_data = self.input.semantic_values().type_data(result_type);

        let element_type = match (kind, result_data) {
            (GeneratorKind::Array, bray_symbols::TypeData::Array { element, .. })
            | (GeneratorKind::General, bray_symbols::TypeData::Generator(element)) => *element,
            _ => panic!("generator result type must match its checked region: {result_type:?}"),
        };

        let retained = self.input_temporaries.len();
        let storage = self.input.storage_plan();

        let owner = storage
            .value_slot(result_id)
            .expect("generator retains its planned accumulation slot");

        let access = storage
            .root_access(owner)
            .expect("generator accumulation retains its planned access");

        let destination = self.place_for_access(access, false)?;

        let (array_count, range) = if kind == GeneratorKind::Array {
            let integer = self.representation_type(RepresentationRole::ScalarUsize)?;
            let zero = crate::operand::integer_constant(self.input.semantic_values(), integer, 0)?;

            let count = self.materialize_synthetic_place(
                current,
                Self::retained_source(&source),
                Self::retained_operand(&zero),
                integer,
            )?;

            let range = [zero, MirOperand::Copy(Self::retained_place(&count))];

            (Some(count), Some((element_type, range)))
        } else {
            current = self.admit_outgoing_owner(result_id, current, &source, result_type)?;

            let integer = self.representation_type(RepresentationRole::ScalarUsize)?;
            let zero = crate::operand::integer_constant(self.input.semantic_values(), integer, 0)?;

            let alignment = self.push_typed_value_operation(
                result_id,
                current,
                Self::retained_source(&source),
                MirOperationKind::Memory(Box::new(MirMemoryOperation::new(
                    CheckedMemoryOperationKind::LayoutQuery {
                        ty: element_type,
                        kind: MemoryLayoutQueryKind::Alignment,
                    },
                    [],
                    [],
                    Some(integer),
                ))),
                integer,
            )?;

            let empty = self.push_typed_value_operation(
                result_id,
                current,
                Self::retained_source(&source),
                MirOperationKind::Memory(Box::new(MirMemoryOperation::new(
                    CheckedMemoryOperationKind::RawBufferAllocate,
                    [Self::retained_operand(&zero), zero, alignment],
                    [integer, integer, integer],
                    Some(result_type),
                ))),
                result_type,
            )?;

            let (completed, empty) = self.finish_typed_call_panic_check(
                result_id,
                current,
                &source,
                &empty,
                result_type,
                Some(result_type),
                crate::lowering::expression::CallOutcome::Runtime,
            )?;

            current = completed;

            self.push_operation(
                current,
                Self::retained_source(&source),
                MirOperationKind::Store {
                    kind: MirStoreKind::Initialize,
                    destination: Self::retained_place(&destination),
                    value: empty,
                },
                None,
            )?;

            (None, None)
        };

        let result_syntax = self
            .input
            .unit()
            .view()
            .expression(result_id)
            .map(BoundExpression::origin)
            .unwrap_or_else(|| panic!("lowering contract violation: MissingBoundNode {value:?}", value = result_id))
            .source_anchor()
            .syntax();

        let depth = self.active_scopes.len();

        self.active_scopes
            .push(bray_bound_tree::StorageScope::AbandonedTransfer { transfer: result_id.into(), value: owner });

        let iteration = self
            .track_generator_input(current, &source, access, Self::retained_place(&destination), range)
            .and_then(|()| {
                self.yield_targets.push(YieldTarget::Generator {
                    syntax: result_syntax,
                    destination: Self::retained_place(&destination),
                    element_type,
                    array_count,
                });

                let iteration = self.lower_expression(iteration_id, current);

                self.yield_targets.pop();

                iteration
            });

        self.active_scopes.truncate(depth);
        self.input_temporaries.truncate(retained);

        let Some(completed) = iteration?.block else {
            return Ok(LoweredExpression::terminated(source));
        };

        self.set_storage_initialized(completed, &source, &destination, true)?;

        Ok(LoweredExpression::continuing(
            completed,
            Some(MirOperand::Move(destination)),
            source,
        ))
    }

    pub(in crate::lowering::expression) fn lower_generator_iteration(
        &mut self,
        id: BoundExpressionId,
        expression: &BoundGeneratorExpression,
        current: MirBlockId,
    ) -> Result<LoweredExpression, LoweringError> {
        let source = self.source(expression.origin());

        let Some(iteration) = self.begin_iteration(id, expression.source(), current)? else {
            return Ok(LoweredExpression::terminated(source));
        };

        let result_type = self.expression_type(id);

        let break_block = self
            .builder
            .push_block(Self::retained_source(&iteration.source), MirBlockKind::Ordinary)?;

        self.builder
            .push_block_parameter(break_block, Self::retained_source(&iteration.source), result_type)?;

        self.set_terminator(
            break_block,
            Self::retained_source(&iteration.source),
            MirTerminatorKind::Goto(MirEdge::new(iteration.exhausted, [])),
        )?;

        self.loop_targets.push(LoopTarget {
            syntax: expression.region(),
            continue_block: iteration.header,
            break_block,
            result_type,
            scope_depth: self.active_scopes.len(),
        });

        let pattern_subject =
            self.pattern_place_operand(expression.pattern(), Self::retained_place(&iteration.element), iteration.item)?;

        let item = self.lower_pattern_bindings(expression.pattern(), pattern_subject, iteration.item)?;

        let body = self.lower_block(expression.body(), item)?;

        self.finish_edge(body, iteration.header)?;

        self.loop_targets.pop();

        Ok(LoweredExpression::continuing(
            iteration.exhausted,
            Some(self.unit_operand(result_type)),
            source,
        ))
    }

    pub(in super::super) fn lower_generator_region(
        &mut self,
        id: BoundExpressionId,
        expression: &BoundStructuredExpression,
        current: MirBlockId,
        kind: GeneratorKind,
    ) -> Result<LoweredExpression, LoweringError> {
        let [iteration_id] = expression.operands() else {
            panic!("lowering contract violation: UnsupportedExpression {value:?}", value = id);
        };

        let Some(BoundExpression::Generator(iteration)) = self.input.unit().view().expression(*iteration_id) else {
            panic!("lowering contract violation: UnsupportedExpression {value:?}", value = id);
        };

        let iteration = *iteration;

        self.lower_generator(id, *iteration_id, &iteration, current, kind)
    }
}
