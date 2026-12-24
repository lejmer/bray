use bray_bound_tree::{
    BoundExpressionId, BoundStructuredExpression, BoundStructuredExpressionKind, ConstructionTarget,
    SelectedConstructionInput, SelectedOperation,
};
use bray_ir::{
    MirAggregate, MirAggregateKind, MirBlockId, MirConstruction, MirConstructionInput, MirOperand, MirOperationKind,
    MirSourceAnchor,
};
use bray_symbols::{AnySymbolId, TypeData, TypeId};

use super::super::LoweringError;
use super::super::block::LoweredExpression;
use super::super::lowerer::Lowerer;

enum LoweredOperands {
    Continuing {
        block: MirBlockId,
        operands: Vec<MirOperand>,
    },
    Terminated(LoweredExpression),
}
impl Lowerer<'_> {
    pub(in crate::lowering) fn nullable_contains(&self, nullable: TypeId, contained: TypeId) -> bool {
        let data = self.input.semantic_values().type_data(nullable);

        matches!(data, TypeData::Nullable(element) if *element == contained)
    }

    pub(in crate::lowering) fn push_nullable_present(
        &mut self,
        expression: BoundExpressionId,
        current: MirBlockId,
        source: MirSourceAnchor,
        operand: MirOperand,
        result_type: TypeId,
    ) -> Result<MirOperand, LoweringError> {
        let commit = self.builder.push_operation(
            current,
            source,
            MirOperationKind::Aggregate(MirAggregate::new(MirAggregateKind::NullablePresent, [operand])),
            Some(result_type),
        )?;

        Ok(commit.result().map(MirOperand::Value).unwrap_or_else(|| {
            panic!(
                "lowering contract violation: MissingOperationResult {value:?}",
                value = expression
            )
        }))
    }

    /// Makes the taken value of an expression a box of a trait view, when its place gets one.
    pub(in crate::lowering) fn view_box(
        &mut self,
        expression: BoundExpressionId,
        current: MirBlockId,
        source: &MirSourceAnchor,
        operand: MirOperand,
    ) -> Result<MirOperand, LoweringError> {
        // The operation keeps its own copy of the entries.
        match self.input.semantic_selections().box_view(expression).cloned() {
            Some(view) => self.push_trait_view(expression, current, source, operand, &view),
            None => Ok(operand),
        }
    }

    /// Returns whether the value of an expression becomes another one before it reaches a place of type `destination`.
    pub(in crate::lowering) fn adapts_to_place(&self, expression: BoundExpressionId, destination: TypeId) -> bool {
        self.input.semantic_selections().box_view(expression).is_some()
            || self.nullable_contains(destination, self.expression_type(expression))
    }

    /// Gives a place the taken value of an expression, as a view or as a present nullable value where the place needs one.
    pub(in crate::lowering) fn adapt_to_place(
        &mut self,
        expression: BoundExpressionId,
        current: MirBlockId,
        source: MirSourceAnchor,
        operand: MirOperand,
        operand_type: TypeId,
        destination_type: TypeId,
    ) -> Result<(MirOperand, TypeId), LoweringError> {
        let view = self.input.semantic_selections().box_view(expression);
        let operand_type = view.map_or(operand_type, |view| view.result_type);
        let operand = self.view_box(expression, current, &source, operand)?;

        self.adapt_nullable_present(expression, current, source, operand, operand_type, destination_type)
    }

    fn adapt_nullable_present(
        &mut self,
        expression: BoundExpressionId,
        current: MirBlockId,
        source: MirSourceAnchor,
        operand: MirOperand,
        operand_type: TypeId,
        destination_type: TypeId,
    ) -> Result<(MirOperand, TypeId), LoweringError> {
        if !self.nullable_contains(destination_type, operand_type) {
            return Ok((operand, operand_type));
        }

        let operand = self.push_nullable_present(expression, current, source, operand, destination_type)?;

        Ok((operand, destination_type))
    }

    pub(super) fn lower_aggregate(
        &mut self,
        id: BoundExpressionId,
        expression: &BoundStructuredExpression,
        current: MirBlockId,
    ) -> Result<LoweredExpression, LoweringError> {
        let retained = self.input_temporaries.len();
        let result = self.lower_aggregate_inputs(id, expression, current);

        self.input_temporaries.truncate(retained);

        result
    }

    fn lower_aggregate_inputs(
        &mut self,
        id: BoundExpressionId,
        expression: &BoundStructuredExpression,
        current: MirBlockId,
    ) -> Result<LoweredExpression, LoweringError> {
        let kind = match expression.kind() {
            BoundStructuredExpressionKind::Tuple => MirAggregateKind::Tuple,
            BoundStructuredExpressionKind::Array => MirAggregateKind::Array,
            BoundStructuredExpressionKind::RepeatedArray => MirAggregateKind::RepeatedArray,
            BoundStructuredExpressionKind::Range => MirAggregateKind::Range,
            _ => panic!("lowering contract violation: UnsupportedExpression {value:?}", value = id),
        };

        let source = self.source(expression.origin());

        let (block, operands) = match self.lower_operands(id, expression.runtime_operands(), current)? {
            LoweredOperands::Continuing { block, operands } => (block, operands),
            LoweredOperands::Terminated(completion) => return Ok(completion),
        };

        let value = self.push_value_operation(
            id,
            block,
            Self::retained_source(&source),
            MirOperationKind::Aggregate(MirAggregate::new(kind, operands)),
        )?;

        Ok(LoweredExpression::continuing(block, Some(value), source))
    }

    pub(super) fn lower_construction(
        &mut self,
        id: BoundExpressionId,
        current: MirBlockId,
    ) -> Result<LoweredExpression, LoweringError> {
        let retained = self.input_temporaries.len();
        let result = self.lower_construction_inputs(id, current);

        self.input_temporaries.truncate(retained);

        result
    }

    fn lower_construction_inputs(
        &mut self,
        id: BoundExpressionId,
        current: MirBlockId,
    ) -> Result<LoweredExpression, LoweringError> {
        let source = self.expression_source(id);

        let selection = self.selected_operation(id).clone();

        let (target, block, inputs, view) = match selection {
            SelectedOperation::Construction(selection) => {
                let mut block = current;
                let mut inputs = Vec::with_capacity(selection.inputs().len());

                for input in selection.inputs() {
                    match *input {
                        SelectedConstructionInput::Explicit { expression, input, ordinal, ref conversion } => {
                            let lowered = self.lower_expression(expression, block)?;

                            let Some(continuation) = lowered.block else {
                                return Ok(lowered);
                            };

                            let Some(value) = lowered.value else {
                                panic!(
                                    "lowering contract violation: MissingOperationResult {value:?}",
                                    value = expression
                                );
                            };

                            let occurrence = bray_bound_tree::BoundExecutionSite::CallInput {
                                expression: id,
                                ordinal: bray_symbols::SymbolOrdinal::new(ordinal),
                            };

                            let (continuation, value) =
                                self.consume_staged_input(occurrence, continuation, &source, value)?;

                            let value = self.view_box(expression, continuation, &source, value)?;

                            let (continuation, value) = self.convert_operand(
                                id,
                                continuation,
                                Self::retained_source(&source),
                                value,
                                conversion,
                            )?;

                            block = continuation;

                            let ty = self.builder.operand_type(&value);

                            let value = self.materialize_call_input(
                                bray_bound_tree::BoundExecutionSite::CallInput {
                                    expression: id,
                                    ordinal: bray_symbols::SymbolOrdinal::new(ordinal),
                                },
                                expression,
                                block,
                                &source,
                                value,
                                ty,
                            )?;

                            inputs.push(MirConstructionInput::new(input, ordinal, value));
                        }
                        SelectedConstructionInput::Default { input, provider, ordinal, ty } => {
                            let arguments = if matches!(selection.target(), ConstructionTarget::TypeForm { .. }) {
                                self.borrow_staged_inputs(
                                    id,
                                    block,
                                    &source,
                                    None,
                                    inputs
                                        .iter()
                                        .filter(|input| input.ordinal() < ordinal)
                                        .map(|input| (Some(input.ordinal()), input.value())),
                                )?
                            } else {
                                Vec::new()
                            };

                            let call = bray_ir::MirCall::protocol(
                                bray_ir::MirCallTarget::DefaultValue {
                                    owner: match selection.target() {
                                        ConstructionTarget::TypeForm { callable, requirement, witness } => {
                                            bray_ir::MirDefaultOwner::Callable(bray_ir::MirCallableSelection::new(
                                                bray_ir::MirCallableReference::new(
                                                    callable,
                                                    bray_symbols::CallableAbi::Bray,
                                                ),
                                                matches!(
                                                    callable.definition().symbol(),
                                                    bray_symbols::AnySymbolId::TraitCallableMember(_)
                                                )
                                                .then(|| requirement),
                                                None,
                                                [witness],
                                            ))
                                        }
                                        target => {
                                            bray_ir::MirDefaultOwner::Type { target, ty: selection.result_type() }
                                        }
                                    },
                                    provider,
                                },
                                bray_bound_tree::BoundCallResult::Immediate(ty),
                                arguments,
                                [],
                            );

                            let site = bray_bound_tree::BoundExecutionSite::CallInput {
                                expression: id,
                                ordinal: bray_symbols::SymbolOrdinal::new(ordinal),
                            };

                            let (continued, value) = self.lower_default_value(site, block, &source, call, ty)?;

                            block = continued;

                            inputs.push(MirConstructionInput::new(input, ordinal, value));
                        }
                    }
                }

                let view = selection.view().map(|view| (selection.result_type(), view.clone()));

                (selection.target(), block, inputs, view)
            }
            SelectedOperation::Member(member) => {
                let AnySymbolId::UnionVariant(variant) = member.member() else {
                    panic!("lowering contract violation: MissingSemanticSelection {value:?}", value = id);
                };

                (ConstructionTarget::UnionVariant(variant), current, Vec::new(), None)
            }
            _ => panic!("lowering contract violation: MissingSemanticSelection {value:?}", value = id),
        };

        let block = if let ConstructionTarget::TypeForm { callable, .. } = target {
            // The constructor observes inputs before accepting their ownership.
            let arguments = inputs
                .iter()
                .map(|input| bray_ir::MirCallArgument::positional(input.ordinal(), input.value().clone()))
                .collect::<Vec<_>>();

            self.lower_declared_requirements(
                id,
                block,
                &source,
                bray_ir::MirCallableReference::new(callable, bray_symbols::CallableAbi::Bray),
                &arguments,
                None,
            )?
        } else {
            block
        };

        // A box of a trait view is made from the box of its value.
        let owner_type = view.as_ref().map_or_else(|| self.expression_type(id), |(boxed, _)| *boxed);

        if self.type_representation(owner_type) == Some(bray_compiler_known::RepresentationRole::Unit) {
            return Ok(LoweredExpression::continuing(
                block,
                Some(self.unit_operand(owner_type)),
                source,
            ));
        }

        let block = self.admit_outgoing_owner(block, &source, owner_type)?;

        let value = self.push_typed_value_operation(
            id,
            block,
            Self::retained_source(&source),
            MirOperationKind::Construct(MirConstruction::new(target, inputs)),
            owner_type,
        )?;

        let (block, value) = if matches!(target, ConstructionTarget::TypeForm { .. }) {
            let admitted = self.admitted_owner(owner_type);

            self.finish_typed_call_panic_check(
                block,
                &source,
                &value,
                owner_type,
                admitted.as_slice(),
                crate::lowering::expression::CallOutcome::Selected,
            )?
        } else {
            (block, value)
        };

        let value = match view {
            Some((_, view)) => self.push_trait_view(id, block, &source, value, &view)?,
            None => value,
        };

        Ok(LoweredExpression::continuing(block, Some(value), source))
    }

    fn lower_operands(
        &mut self,
        aggregate: BoundExpressionId,
        expressions: &[BoundExpressionId],
        mut current: MirBlockId,
    ) -> Result<LoweredOperands, LoweringError> {
        let mut operands = Vec::with_capacity(expressions.len());
        let ty = self.expression_type(aggregate);

        for (index, expression) in expressions.iter().enumerate() {
            let lowered = self.lower_expression(*expression, current)?;

            let Some(continuation) = lowered.block else {
                return Ok(LoweredOperands::Terminated(lowered));
            };

            let Some(value) = lowered.value else {
                panic!(
                    "lowering contract violation: MissingOperationResult {value:?}",
                    value = *expression
                );
            };

            current = continuation;

            let own_type = self.expression_type(*expression);
            let place = self.input.semantic_values().type_data(ty).element(index).unwrap_or(own_type);

            let (value, _) = self.adapt_to_place(
                *expression,
                current,
                Self::retained_source(&lowered.source),
                value,
                own_type,
                place,
            )?;

            let value = if self.later_evaluation_may_change_block(expressions[index + 1..].iter().copied()) {
                let ty = self.builder.operand_type(&value);

                self.materialize_owned_input(current, &lowered.source, value, ty)?
            } else {
                value
            };

            operands.push(value);
        }

        Ok(LoweredOperands::Continuing { block: current, operands })
    }
}
