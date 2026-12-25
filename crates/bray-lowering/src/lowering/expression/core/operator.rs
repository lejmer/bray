use bray_bound_tree::{
    BoundAssignmentOperator, BoundCallResult, BoundExpressionId, BoundOperator, ConversionTarget, OperatorTarget,
    PatternProjection, SelectedConversion, StorageAccessPurpose,
};
use bray_compiler_known::RepresentationRole;
use bray_ir::{
    MirAggregate, MirAggregateKind, MirBinaryOperator, MirBlockId, MirBlockKind, MirCall, MirCallTarget,
    MirCallableReference, MirEdge, MirOperand, MirOperationKind, MirPatternPredicate, MirPlace, MirSourceAnchor,
    MirTerminatorKind, MirUnaryOperator,
};
use bray_symbols::{BorrowKind, CallableAbi, ConstantValueData, ConstantValueKind, TypeData, TypeId};

use super::super::super::LoweringError;
use super::super::super::block::LoweredExpression;
use super::super::super::lowerer::Lowerer;

impl Lowerer<'_> {
    pub(super) fn lower_unary(
        &mut self,
        id: BoundExpressionId,
        operator: BoundOperator,
        operands: &[BoundExpressionId],
        current: MirBlockId,
    ) -> Result<LoweredExpression, LoweringError> {
        let [operand] = operands else {
            panic!("lowering contract violation: UnsupportedExpression {value:?}", value = id);
        };

        let selection = self.selected_operator(id);

        // A signed minimum's positive spelling is valid only with its literal minus.
        // Publish that checked literal as one representable MIR value at every level.
        if matches!(selection, OperatorTarget::BuiltIn(_))
            && operator == BoundOperator::Subtract
            && let Some(value) = self.input.literal_values().expression(*operand)
            && let ConstantValueKind::Integer(integer) = self.input.semantic_values().constant_value_data(value).kind()
        {
            let ty = self.expression_type(id);

            let value = self
                .input
                .semantic_values()
                .intern_constant_value(ConstantValueData::new(ty, ConstantValueKind::Integer(integer.negated())))?;

            return Ok(LoweredExpression::continuing(
                current,
                Some(MirOperand::Constant { value, ty }),
                self.expression_source(id),
            ));
        }

        let lowered = self.lower_operator_operand(id, *operand, selection, current)?;

        let Some(current) = lowered.block else {
            return Ok(lowered);
        };

        let Some(operand) = lowered.value else {
            panic!(
                "lowering contract violation: MissingOperationResult {value:?}",
                value = *operand
            );
        };

        let source = self.expression_source(id);

        let (current, value) = match selection {
            OperatorTarget::BuiltIn(_) => {
                if operator == BoundOperator::Add {
                    return Ok(LoweredExpression::continuing(current, Some(operand), source));
                }

                let checks = self.input.operator_checks(operator, true, self.expression_type(id));

                let (current, operands) = self.lower_operator_checks(id, current, &source, checks, vec![operand])?;

                let [operand] = <[MirOperand; 1]>::try_from(operands).expect("a unary operator has one operand");

                let operator = match operator {
                    BoundOperator::Subtract => MirUnaryOperator::Negate,
                    BoundOperator::LogicalNot => MirUnaryOperator::Not,
                    BoundOperator::BitwiseNot => MirUnaryOperator::BitwiseNot,
                    _ => panic!("lowering contract violation: operator {operator:?} is invalid for {id:?}"),
                };

                let value = self.push_value_operation(
                    id,
                    current,
                    Self::retained_source(&source),
                    MirOperationKind::Unary { operator, operand },
                )?;

                (current, value)
            }
            OperatorTarget::Trait { fulfillment, requirement, witness, .. } => self.push_checked_call(
                id,
                current,
                Self::retained_source(&source),
                MirCall::protocol(
                    MirCallTarget::Direct(MirCallableReference::new(fulfillment, CallableAbi::Bray)),
                    BoundCallResult::Immediate(self.expression_type(id)),
                    [operand],
                    [bray_bound_tree::SelectedImplementationWitness::new(
                        requirement,
                        witness,
                    )],
                ),
                self.expression_type(id),
            )?,
            OperatorTarget::TraitConstraint { member, requirement, .. } => self.push_checked_call(
                id,
                current,
                Self::retained_source(&source),
                MirCall::protocol(
                    MirCallTarget::Direct(MirCallableReference::new(member, CallableAbi::Bray)),
                    BoundCallResult::Immediate(self.expression_type(id)),
                    [operand],
                    [],
                )
                .with_trait_dispatch(requirement),
                self.expression_type(id),
            )?,
        };

        Ok(LoweredExpression::continuing(current, Some(value), source))
    }

    pub(super) fn lower_complex_literal(
        &mut self,
        id: BoundExpressionId,
        operator: BoundOperator,
        components: [BoundExpressionId; 2],
        mut current: MirBlockId,
    ) -> Result<LoweredExpression, LoweringError> {
        let source = self.expression_source(id);
        let component_type = self.expression_type(components[0]);
        let mut operands = Vec::with_capacity(2);

        for component in components {
            let lowered = self.lower_expression(component, current)?;

            current = lowered.block.expect("complex literal component continues evaluation");

            operands.push(lowered.value.expect("checked complex literal component produces a value"));
        }

        if operator == BoundOperator::Subtract {
            let imaginary = operands.pop().expect("complex literal has two components");

            let imaginary = self.push_typed_value_operation(
                id,
                current,
                Self::retained_source(&source),
                MirOperationKind::Unary {
                    operator: MirUnaryOperator::Negate,
                    operand: imaginary,
                },
                component_type,
            )?;

            operands.push(imaginary);
        }

        let tuple_type = self.input.semantic_values().intern_type(TypeData::tuple([component_type; 2]))?;

        let tuple = self.push_typed_value_operation(
            id,
            current,
            Self::retained_source(&source),
            MirOperationKind::Aggregate(MirAggregate::new(MirAggregateKind::Tuple, operands)),
            tuple_type,
        )?;

        let conversion = SelectedConversion::new(
            tuple_type,
            self.expression_type(id),
            ConversionTarget::Composite(
                vec![SelectedConversion::new(component_type, component_type, ConversionTarget::Identity,); 2].into(),
            ),
        );

        let (current, value) = self.convert_operand(id, current, Self::retained_source(&source), tuple, &conversion)?;

        Ok(LoweredExpression::continuing(current, Some(value), source))
    }

    pub(super) fn lower_binary(
        &mut self,
        id: BoundExpressionId,
        operator: BoundOperator,
        operands: &[BoundExpressionId],
        current: MirBlockId,
    ) -> Result<LoweredExpression, LoweringError> {
        if matches!(operator, BoundOperator::LogicalAnd | BoundOperator::LogicalOr) {
            return self.lower_short_circuit(id, operator, operands, current);
        }

        let [left_id, right_id] = operands else {
            panic!("lowering contract violation: UnsupportedExpression {value:?}", value = id);
        };

        let (selection, result_type) = self.selected_operator_operation(id);

        let left = self.lower_operator_operand(id, *left_id, selection, current)?;

        let left_type = if self.borrows_operand(*left_id, selection) {
            self.input.semantic_values().intern_type(TypeData::Borrow {
                kind: BorrowKind::Shared,
                target: self.expression_type(*left_id),
            })?
        } else {
            self.expression_type(*left_id)
        };

        let left = if self.later_evaluation_may_change_block([*right_id]) {
            self.materialize_typed_for_later_evaluation(*left_id, left, left_type)?
        } else {
            left
        };

        let Some(current) = left.block else {
            return Ok(left);
        };

        let Some(left) = left.value else {
            panic!(
                "lowering contract violation: MissingOperationResult {value:?}",
                value = *left_id
            );
        };

        let right = match selection.present_right_operand() {
            Some(present) => self.lower_present_operand(*right_id, present, current)?,
            None => self.lower_operator_operand(id, *right_id, selection, current)?,
        };

        let Some(current) = right.block else {
            return Ok(right);
        };

        let Some(right) = right.value else {
            panic!(
                "lowering contract violation: MissingOperationResult {value:?}",
                value = *right_id
            );
        };

        let source = self.expression_source(id);

        let (current, value) = self.lower_binary_operation(
            id,
            operator,
            selection,
            result_type,
            left_type,
            left,
            right,
            current,
            Self::retained_source(&source),
        )?;

        Ok(LoweredExpression::continuing(current, Some(value), source))
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "binary lowering retains its selected operation, operands, block, and source"
    )]
    fn lower_binary_operation(
        &mut self,
        id: BoundExpressionId,
        operator: BoundOperator,
        selection: OperatorTarget,
        result_type: TypeId,
        operand_type: TypeId,
        left: MirOperand,
        right: MirOperand,
        current: MirBlockId,
        source: MirSourceAnchor,
    ) -> Result<(MirBlockId, MirOperand), LoweringError> {
        match selection {
            OperatorTarget::BuiltIn(_) => {
                // Strings are the only built-in operands that are borrowed.
                if matches!(self.input.semantic_values().type_data(operand_type), TypeData::Borrow { .. }) {
                    return self.lower_string_equality(id, current, source, operator, operand_type, [left, right]);
                }

                let checks = self.input.operator_checks(operator, false, operand_type);

                let (current, operands) =
                    self.lower_operator_checks(id, current, &source, checks, vec![left, right])?;

                let [left, right] = <[MirOperand; 2]>::try_from(operands).expect("a binary operator has two operands");

                let operator = binary_operator(operator).unwrap_or_else(|| {
                    panic!("lowering contract violation: operator {operator:?} is invalid for {id:?}")
                });

                let representation = self.type_representation(operand_type);

                let operator = match representation {
                    Some(role) if role.complex_component().is_some() => operator.for_complex(),
                    Some(role) if role.real_format().is_some() => operator.for_real(),
                    _ => operator,
                };

                let value = self.push_typed_value_operation(
                    id,
                    current,
                    Self::retained_source(&source),
                    MirOperationKind::Binary { operator, left, right },
                    result_type,
                )?;

                Ok((current, value))
            }
            OperatorTarget::Trait { fulfillment, requirement, witness, .. } => {
                let call_result_type = self.trait_binary_result_type(operator, result_type)?;

                let (current, value) = self.push_checked_call(
                    id,
                    current,
                    Self::retained_source(&source),
                    MirCall::protocol(
                        MirCallTarget::Direct(MirCallableReference::new(fulfillment, CallableAbi::Bray)),
                        BoundCallResult::Immediate(call_result_type),
                        [left, right],
                        [bray_bound_tree::SelectedImplementationWitness::new(
                            requirement,
                            witness,
                        )],
                    ),
                    call_result_type,
                )?;

                self.lower_trait_binary_result(id, operator, current, source, value)
            }
            OperatorTarget::TraitConstraint { member, requirement, .. } => {
                let call_result_type = self.trait_binary_result_type(operator, result_type)?;

                let (current, value) = self.push_checked_call(
                    id,
                    current,
                    Self::retained_source(&source),
                    MirCall::protocol(
                        MirCallTarget::Direct(MirCallableReference::new(member, CallableAbi::Bray)),
                        BoundCallResult::Immediate(call_result_type),
                        [left, right],
                        [],
                    )
                    .with_trait_dispatch(requirement),
                    call_result_type,
                )?;

                self.lower_trait_binary_result(id, operator, current, source, value)
            }
        }
    }

    fn trait_binary_result_type(&self, operator: BoundOperator, result_type: TypeId) -> Result<TypeId, LoweringError> {
        if operator.ordering_test((), ()).is_some() {
            return Ok(self.ordering_representation()?.result);
        }

        Ok(result_type)
    }

    fn lower_trait_binary_result(
        &mut self,
        expression: BoundExpressionId,
        operator: BoundOperator,
        current: MirBlockId,
        source: MirSourceAnchor,
        value: MirOperand,
    ) -> Result<(MirBlockId, MirOperand), LoweringError> {
        if operator == BoundOperator::NotEqual {
            let value = self.push_value_operation(
                expression,
                current,
                Self::retained_source(&source),
                MirOperationKind::Unary { operator: MirUnaryOperator::Not, operand: value },
            )?;

            return Ok((current, value));
        }

        if operator.ordering_test((), ()).is_none() {
            return Ok((current, value));
        }

        // `compare` returns `Ordering?`. An absent result makes every relational operator false. A present one is
        // tested against one variant.
        let representation = self.ordering_representation()?;
        let result_type = self.expression_type(expression);

        let join = self
            .builder
            .push_block(Self::retained_source(&source), MirBlockKind::Ordinary)?;

        let result = self
            .builder
            .push_block_parameter(join, Self::retained_source(&source), result_type)?;

        let (present, present_value) = self.propagation_branch(&source, representation.result)?;

        self.builder.set_terminator(
            current,
            Self::retained_source(&source),
            MirTerminatorKind::PatternBranch {
                subject: value.observed(),
                predicate: MirPatternPredicate::NullablePresent,
                matched: MirEdge::new(present, [Self::retained_operand(&value)]),
                unmatched: MirEdge::new(join, [self.boolean_operand(result_type, false)]),
            },
        );

        let ordering = self.project_pattern_value(
            expression,
            present,
            &source,
            present_value,
            PatternProjection::NullableValue,
            representation.ty,
        )?;

        let (variant, matched_result) = operator
            .ordering_test(representation.less_variant, representation.greater_variant)
            .expect("relational operator retains its Ordering test");

        self.builder.set_terminator(
            present,
            source,
            MirTerminatorKind::PatternBranch {
                subject: ordering,
                predicate: MirPatternPredicate::ActiveUnionVariant(variant),
                matched: MirEdge::new(join, [self.boolean_operand(result_type, matched_result)]),
                unmatched: MirEdge::new(join, [self.boolean_operand(result_type, !matched_result)]),
            },
        );

        Ok((join, MirOperand::Value(result)))
    }

    pub(super) fn lower_assignment(
        &mut self,
        id: BoundExpressionId,
        operator: BoundAssignmentOperator,
        operands: &[BoundExpressionId],
        current: MirBlockId,
    ) -> Result<LoweredExpression, LoweringError> {
        let [destination_id, value_id] = operands else {
            panic!("lowering contract violation: UnsupportedExpression {value:?}", value = id);
        };

        let plan = self.storage_access_plan(id.into(), |purpose| purpose == StorageAccessPurpose::Write);

        let (current, destination) =
            match self.lower_materialized_access_place(*destination_id, plan.access(), current)? {
                super::super::access::LoweredPlace::Continuing { block, place } => (block, place),
                super::super::access::LoweredPlace::Terminated(completion) => {
                    return Ok(completion);
                }
            };

        let destination = self.capture_replacement_place(id, current, destination)?;

        let compound = operator.binary_operator().map(|operator| {
            let (selection, result_type) = self.selected_operator_operation(id);

            (operator, selection, result_type)
        });

        let value = match compound {
            Some((operator, selection, result_type)) => self.lower_compound_assignment_value(
                id,
                operator,
                selection,
                result_type,
                *value_id,
                Self::retained_place(&destination),
                current,
            )?,
            None => self.lower_expression(*value_id, current)?,
        };

        let Some(current) = value.block else {
            return Ok(value);
        };

        let Some(mut value) = value.value else {
            panic!(
                "lowering contract violation: MissingOperationResult {value:?}",
                value = *value_id
            );
        };

        let source = self.expression_source(id);

        let value_type = compound
            .map(|(_, _, result_type)| result_type)
            .unwrap_or(self.expression_type(*value_id));

        let destination_type = destination.ty();

        value = self
            .adapt_to_place(
                *value_id,
                current,
                Self::retained_source(&source),
                value,
                value_type,
                destination_type,
            )?
            .0;

        let current = self.replace_value(id, current, &source, destination, value)?;

        let value = self.unit_operand(self.expression_type(id));

        Ok(LoweredExpression::continuing(current, Some(value), source))
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "compound assignment lowering retains checked operator selection and source and destination identities"
    )]
    fn lower_compound_assignment_value(
        &mut self,
        id: BoundExpressionId,
        operator: BoundOperator,
        selection: OperatorTarget,
        result_type: TypeId,
        value: BoundExpressionId,
        destination: MirPlace,
        current: MirBlockId,
    ) -> Result<LoweredExpression, LoweringError> {
        let source = self.expression_source(id);
        let operand_type = destination.ty();

        let left = match selection {
            OperatorTarget::BuiltIn(_) => {
                let captured = self.materialize_synthetic_place(
                    current,
                    Self::retained_source(&source),
                    MirOperand::Copy(destination),
                    operand_type,
                )?;

                MirOperand::Copy(captured)
            }
            OperatorTarget::Trait { .. } | OperatorTarget::TraitConstraint { .. } => {
                let borrow_type = self
                    .input
                    .semantic_values()
                    .intern_type(TypeData::Borrow { kind: BorrowKind::Shared, target: destination.ty() })?;

                self.push_typed_value_operation(
                    id,
                    current,
                    Self::retained_source(&source),
                    MirOperationKind::Borrow { kind: BorrowKind::Shared, place: destination },
                    borrow_type,
                )?
            }
        };

        let right = self.lower_operator_operand(id, value, selection, current)?;

        let Some(current) = right.block else {
            return Ok(right);
        };

        let Some(right) = right.value else {
            panic!("lowering contract violation: MissingOperationResult {value:?}", value = value);
        };

        let (current, value) = self.lower_binary_operation(
            id,
            operator,
            selection,
            result_type,
            operand_type,
            left,
            right,
            current,
            Self::retained_source(&source),
        )?;

        Ok(LoweredExpression::continuing(current, Some(value), source))
    }

    fn selected_operator(&self, expression: BoundExpressionId) -> OperatorTarget {
        self.selected_operator_operation(expression).0
    }

    fn selected_operator_operation(&self, expression: BoundExpressionId) -> (OperatorTarget, TypeId) {
        let operation = self.selected_operation(expression);

        let target = operation.operator_target().unwrap_or_else(|| {
            panic!(
                "lowering contract violation: MissingSemanticSelection {value:?}",
                value = expression
            )
        });

        let result_type = operation.operator_value_type().unwrap_or_else(|| {
            panic!(
                "lowering contract violation: MissingSemanticSelection {value:?}",
                value = expression
            )
        });

        (target, result_type)
    }

    /// Lowers a right operand that the implementation compares as a present value of the nullable type `present`. The
    /// operand can be copied, so its present value is a temporary without cleanup that the comparison borrows.
    fn lower_present_operand(
        &mut self,
        operand: BoundExpressionId,
        present: TypeId,
        current: MirBlockId,
    ) -> Result<LoweredExpression, LoweringError> {
        let lowered = self.lower_expression(operand, current)?;

        let (Some(current), Some(value)) = (lowered.block, &lowered.value) else {
            return Ok(lowered);
        };

        let value = value.clone();
        let source = lowered.source;
        let value = self.push_nullable_present(operand, current, Self::retained_source(&source), value, present)?;
        let place = self.materialize_synthetic_place(current, Self::retained_source(&source), value, present)?;

        let borrow_type = self
            .input
            .semantic_values()
            .intern_type(TypeData::Borrow { kind: BorrowKind::Shared, target: present })?;

        let borrow = self.builder.push_operation(
            current,
            Self::retained_source(&source),
            MirOperationKind::Borrow { kind: BorrowKind::Shared, place },
            Some(borrow_type),
        )?;

        let borrow = borrow.result().map(MirOperand::Value).expect("a borrow has a result");

        Ok(LoweredExpression::continuing(current, Some(borrow), source))
    }

    fn lower_operator_operand(
        &mut self,
        parent: BoundExpressionId,
        operand: BoundExpressionId,
        target: OperatorTarget,
        current: MirBlockId,
    ) -> Result<LoweredExpression, LoweringError> {
        if self.borrows_operand(operand, target) {
            self.lower_implicit_shared_borrow(parent, operand, current)
        } else {
            self.lower_expression(operand, current)
        }
    }

    /// Whether an operator gets a shared borrow of an operand. A string owns memory, so its comparison borrows it. The
    /// other built-in operators work on plain copies.
    fn borrows_operand(&self, operand: BoundExpressionId, target: OperatorTarget) -> bool {
        match target {
            OperatorTarget::BuiltIn(_) => {
                self.type_representation(self.expression_type(operand)) == Some(RepresentationRole::String)
            }
            OperatorTarget::Trait { .. } | OperatorTarget::TraitConstraint { .. } => true,
        }
    }
}

fn binary_operator(operator: BoundOperator) -> Option<MirBinaryOperator> {
    match operator {
        BoundOperator::Equal => Some(MirBinaryOperator::Equal),
        BoundOperator::NotEqual => Some(MirBinaryOperator::NotEqual),
        BoundOperator::Less => Some(MirBinaryOperator::LessThan),
        BoundOperator::LessEqual => Some(MirBinaryOperator::LessThanOrEqual),
        BoundOperator::Greater => Some(MirBinaryOperator::GreaterThan),
        BoundOperator::GreaterEqual => Some(MirBinaryOperator::GreaterThanOrEqual),
        BoundOperator::BitwiseOr => Some(MirBinaryOperator::BitwiseOr),
        BoundOperator::BitwiseXor => Some(MirBinaryOperator::BitwiseXor),
        BoundOperator::BitwiseAnd => Some(MirBinaryOperator::BitwiseAnd),
        BoundOperator::ShiftLeft => Some(MirBinaryOperator::ShiftLeft),
        BoundOperator::ShiftRight => Some(MirBinaryOperator::ShiftRight),
        BoundOperator::Add => Some(MirBinaryOperator::Add),
        BoundOperator::Subtract => Some(MirBinaryOperator::Subtract),
        BoundOperator::Multiply => Some(MirBinaryOperator::Multiply),
        BoundOperator::Exponentiate => Some(MirBinaryOperator::Exponentiate),
        BoundOperator::Divide => Some(MirBinaryOperator::Divide),
        BoundOperator::Remainder => Some(MirBinaryOperator::Remainder),
        BoundOperator::LogicalOr
        | BoundOperator::LogicalAnd
        | BoundOperator::MatrixMultiply
        | BoundOperator::BitwiseNot
        | BoundOperator::LogicalNot => None,
    }
}
