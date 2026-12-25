use bray_bound_tree::{
    BoundBlockExpression, BoundBlockId, BoundBlockItem, BoundExpressionId, BoundLocalBinding, BoundUnitRoot,
};
use bray_ir::{MirBlockId, MirEdge, MirOperand, MirOperationKind, MirSourceAnchor};
use bray_symbols::{BorrowKind, TypeData, TypeId};

use super::LoweringError;
use super::lowerer::{Lowerer, YieldTarget};

pub(super) struct LoweredExpression {
    pub(super) block: Option<MirBlockId>,
    pub(super) value: Option<MirOperand>,
    pub(super) source: MirSourceAnchor,
}
impl LoweredExpression {
    pub(super) const fn continuing(block: MirBlockId, value: Option<MirOperand>, source: MirSourceAnchor) -> Self {
        Self { block: Some(block), value, source }
    }

    pub(super) const fn terminated(source: MirSourceAnchor) -> Self {
        Self { block: None, value: None, source }
    }
}

impl Lowerer<'_> {
    pub(super) fn lower_block_expression(
        &mut self,
        expression_id: BoundExpressionId,
        expression: &BoundBlockExpression,
        current: MirBlockId,
    ) -> Result<LoweredExpression, LoweringError> {
        let source = self.source(expression.origin());

        let (join, result, result_type) = self.push_result_join(expression_id, expression.origin())?;

        let completion =
            self.lower_yielding_block(expression.block(), current, join, result_type, self.active_scopes.len(), None)?;

        self.finish_result_edge(completion, join, result_type)?;

        self.finish_result_join(current, join, result, source)
    }

    pub(super) fn lower_block(
        &mut self,
        id: BoundBlockId,
        mut current: MirBlockId,
    ) -> Result<LoweredExpression, LoweringError> {
        let block = self
            .input
            .unit()
            .view()
            .block(id)
            .unwrap_or_else(|| panic!("lowering contract violation: MissingBoundNode {value:?}", value = id));

        if block.is_recovered() {
            panic!("lowering contract violation: RecoveredBoundNode {value:?}", value = id);
        }

        let source = self.source(block.origin());
        let is_clause = self.input.unit().root() == BoundUnitRoot::ExpressionSequence(id);

        if self.active_scopes.is_empty() {
            // A refused admission leaves the parameters to the caller, so no scope ends them yet.
            current = self.admit_foreign_parameters(current, &source)?;
        }

        self.active_scopes.push(id.into());

        if self.active_scopes.len() == 1 && self.input.unit_kind().protected_frame().is_some() {
            self.initial_broadcast = Some(self.capture_broadcast(&source)?);

            self.synchronous_disposal = self.synchronous_disposal(&source)?;

            let cancellation = self.suspension_cleanup_edge(&source, self.initial_frame_retention())?;

            let resume = self
                .builder
                .push_block(Self::retained_source(&source), bray_ir::MirBlockKind::Ordinary)?;

            self.branch_frame_cancellation(current, &source, MirEdge::new(resume, []), cancellation)?;

            current = resume;
        }

        let result = (|| {
            if self.active_scopes.len() == 1 {
                current = self.lower_entry_checks(current, &source, id.into())?;
                current = self.lower_postcondition_guards(current, &source)?;
            }

            for item in block.items() {
                let lowered = match item {
                    BoundBlockItem::LocalBinding(binding) => self.lower_local_binding(binding, current)?,
                    BoundBlockItem::LocalConstant(_) => {
                        LoweredExpression::continuing(current, None, Self::retained_source(&source))
                    }
                    BoundBlockItem::Expression(expression) if is_clause => {
                        self.lower_clause_entry(*expression, current)?
                    }
                    BoundBlockItem::Expression(expression) => {
                        let lowered = self.lower_expression(*expression, current)?;

                        self.observe_unused(&lowered)?;

                        lowered
                    }
                };

                let Some(continuation) = lowered.block else {
                    return Ok(lowered);
                };

                current = continuation;
            }

            if let Some(YieldTarget::Result {
                block: target,
                result_type,
                success_type: Some(success_type),
                scope_depth,
                ..
            }) = self
                .yield_targets
                .last()
                .filter(|target| target.syntax() == block.origin().source_anchor())
                .cloned()
            {
                let value =
                    self.construct_result(current, &source, result_type, true, self.unit_operand(success_type))?;

                self.finish_exit_to_block(
                    current,
                    &source,
                    scope_depth,
                    target,
                    Some((value, result_type)),
                    id.into(),
                )?;

                return Ok(LoweredExpression::terminated(source));
            }

            // Falling through the callable body is a normal completion, which checking admits only
            // for a unit result. Every inner scope is already finished here.
            current = if self.active_scopes.len() == 1
                && self.input.expression_types().callable_result_type().is_some_and(|result| {
                    self.type_representation(result) == Some(bray_compiler_known::RepresentationRole::Unit)
                }) {
                self.finish_body_fallthrough(id.into(), current, &source, id.into())?
            } else {
                self.finish_scope(id.into(), current, &source, id.into())?
            };

            Ok(LoweredExpression::continuing(current, None, source))
        })();

        self.active_scopes.pop();

        result
    }

    pub(super) fn lower_yielding_block(
        &mut self,
        id: BoundBlockId,
        current: MirBlockId,
        target: MirBlockId,
        result_type: TypeId,
        scope_depth: usize,
        success_type: Option<TypeId>,
    ) -> Result<LoweredExpression, LoweringError> {
        let syntax = self
            .input
            .unit()
            .view()
            .block(id)
            .map(|block| block.origin().source_anchor())
            .unwrap_or_else(|| panic!("lowering contract violation: MissingBoundNode {value:?}", value = id));

        self.yield_targets.push(YieldTarget::Result {
            syntax,
            block: target,
            result_type,
            success_type,
            scope_depth,
        });

        let completion = self.lower_block(id, current);

        self.yield_targets.pop();

        completion
    }

    /// Observes the place that a statement names without using its value.
    ///
    /// No operation would need the value, so the flow checker couldn't tell that the program reads the place.
    fn observe_unused(&mut self, lowered: &LoweredExpression) -> Result<(), LoweringError> {
        let LoweredExpression {
            block: Some(block),
            value: Some(MirOperand::Copy(place) | MirOperand::Move(place)),
            source,
        } = lowered
        else {
            return Ok(());
        };

        if place.access().is_none() {
            return Ok(());
        }

        let borrow = self
            .input
            .semantic_values()
            .intern_type(TypeData::Borrow { kind: BorrowKind::Shared, target: place.ty() })?;

        self.builder.push_operation(
            *block,
            Self::retained_source(source),
            MirOperationKind::Borrow { kind: BorrowKind::Shared, place: place.clone() },
            Some(borrow),
        )?;

        Ok(())
    }

    fn lower_local_binding(
        &mut self,
        binding: &BoundLocalBinding,
        current: MirBlockId,
    ) -> Result<LoweredExpression, LoweringError> {
        if binding.is_recovered() {
            panic!(
                "lowering contract violation: RecoveredBoundNode {value:?}",
                value = binding.pattern()
            );
        }

        let initializer = self.lower_expression(binding.initializer(), current)?;

        let Some(current) = initializer.block else {
            return Ok(initializer);
        };

        if self.input.observed_generator(binding.initializer()).is_some() {
            return Ok(initializer);
        }

        let Some(mut value) = initializer.value else {
            panic!(
                "lowering contract violation: MissingOperationResult {value:?}",
                value = binding.initializer()
            );
        };

        let source = self.source(binding.origin());

        if let Some(declared) = self
            .input
            .patterns()
            .pattern(binding.pattern())
            .map(|pattern| pattern.input_type())
        {
            let initializer_type = self.expression_type(binding.initializer());

            if self.adapts_to_place(binding.initializer(), declared) {
                // The adapted value takes the initializer, so the binding only sees the adapted value.
                value = self.transferred_operand(binding.pattern(), value, current, &source)?;
            }

            value = self
                .adapt_to_place(
                    binding.initializer(),
                    current,
                    Self::retained_source(&source),
                    value,
                    initializer_type,
                    declared,
                )?
                .0;
        }

        let current = self.lower_pattern_bindings(binding.pattern(), value, current)?;

        Ok(LoweredExpression::continuing(current, None, source))
    }
}
