use crate::fact::FactQueryError;
use bray_binder::BindingQueryContext;
use bray_bound_tree::{
    BoundExpressionId, BoundOperator, BoundReferenceTarget, CheckedTemplateInput, CheckedTemplateInputId,
    CheckedTemplateInputKind, CheckedTemplateNodeId, CheckedTemplateOperation, CheckedTemplateShortCircuitKind,
    ConstructionTarget, SelectedCallableReference, SelectedConstruction, SelectedConstructionInput, SelectedOperation,
    SemanticSelection,
};
use bray_symbols::{
    AnySymbolId, ConstantBinaryOperation, ConstantTermData, ConstantTermId, ConstantUnaryOperation, ConstantValueData,
    ConstantValueId, ConstantValueKind, GenericSubstitutionId, ImplementationInstanceId, TypeId,
};

use super::context::{SourceTemplateBuilder, incomplete, index};

impl<'context, 'compilation, 'unit> SourceTemplateBuilder<'context, 'compilation, 'unit> {
    pub(super) fn literal(
        &mut self,
        expression: BoundExpressionId,
    ) -> Result<CheckedTemplateOperation, FactQueryError> {
        let value = self
            .literals
            .expression(expression)
            .ok_or_else(|| incomplete("missing_literal_value"))?;

        Ok(CheckedTemplateOperation::Constant {
            term: self.constant_value_term(value)?,
            usage: Default::default(),
        })
    }

    /// Builds the value of a complex literal, such as `1.0 - 2.0i`.
    pub(super) fn complex_literal(
        &mut self,
        operator: BoundOperator,
        [real, imaginary]: [BoundExpressionId; 2],
        ty: TypeId,
    ) -> Result<CheckedTemplateOperation, FactQueryError> {
        let real = match self.unit.view().expression(real) {
            Some(bray_bound_tree::BoundExpression::Unary(negated)) => {
                self.real_literal(negated.operands()[0])?.negated()
            }
            _ => self.real_literal(real)?,
        };

        let imaginary = self.real_literal(imaginary)?;

        let imaginary = if operator == BoundOperator::Subtract {
            imaginary.negated()
        } else {
            imaginary
        };

        let value = self
            .context
            .semantic_values()
            .intern_constant_value(ConstantValueData::new(ty, ConstantValueKind::Complex { real, imaginary }))?;

        Ok(CheckedTemplateOperation::Constant {
            term: self.constant_value_term(value)?,
            usage: Default::default(),
        })
    }

    fn real_literal(&self, literal: BoundExpressionId) -> Result<bray_symbols::RealConstantBits, FactQueryError> {
        let value = self
            .literals
            .expression(literal)
            .ok_or_else(|| incomplete("missing_literal_value"))?;

        let ConstantValueKind::Real(value) = self.context.semantic_values().constant_value_data(value).kind() else {
            panic!("a checked part of a complex literal is a real number: {literal:?}");
        };

        Ok(*value)
    }

    pub(super) fn payloadless_variant(
        &mut self,
        expression: BoundExpressionId,
    ) -> Result<CheckedTemplateOperation, FactQueryError> {
        let Some(SemanticSelection::Operation(SelectedOperation::Construction(construction))) =
            self.selections.expression(expression)
        else {
            return Err(incomplete("invalid_payloadless_variant_selection"));
        };

        self.construction(construction)
    }

    pub(in crate::compilation::template) fn construction(
        &mut self,
        construction: &SelectedConstruction,
    ) -> Result<CheckedTemplateOperation, FactQueryError> {
        let substitution = match construction.target() {
            ConstructionTarget::TypeForm { callable, .. } => callable.substitution(),
            ConstructionTarget::Struct(_) | ConstructionTarget::UnionVariant(_) => {
                match self.context.semantic_values().type_data(construction.result_type()) {
                    bray_symbols::TypeData::Named { substitution, .. } => *substitution,
                    _ => panic!("checked nominal construction retains its named application"),
                }
            }
        };

        let nominal = !matches!(construction.target(), ConstructionTarget::TypeForm { .. });
        let count = construction.inputs().len();

        let mut fields = Vec::with_capacity(if nominal {
            count
        } else {
            0
        });

        let mut arguments = Vec::with_capacity(if nominal {
            0
        } else {
            count
        });

        let mut ordinals = Vec::with_capacity(if nominal {
            0
        } else {
            count
        });

        for selected in construction.inputs() {
            let (input, value, ordinal) = match selected {
                SelectedConstructionInput::Explicit { expression, input, conversion, ordinal } => {
                    (*input, self.converted_expression(*expression, conversion)?, *ordinal)
                }
                SelectedConstructionInput::Default { input, provider, ordinal, .. } => {
                    let checked = self
                        .context
                        .compilation()
                        .checked_default_template(*provider, self.context.cancellation())?;

                    let template = checked
                        .value()
                        .as_ref()
                        .expect("checked default construction retains its template");

                    let value = if template.uses_memory() && !self.kind.runs_code() {
                        let result = template.nodes()
                            [usize::try_from(template.result().raw()).expect("checked template result fits host")]
                        .ty();

                        let result = self.context.semantic_values().substitute_type(result, substitution)?;

                        // Only a template that runs code has the memory that the code of the default needs.
                        self.push_node(
                            CheckedTemplateOperation::call((*provider).symbol(), substitution, [], None),
                            result,
                        )
                    } else {
                        let copies = self.apply_template(template, &[], Some(substitution))?;

                        copies[usize::try_from(template.result().raw()).expect("checked template result fits host")]
                    };

                    (*input, value, *ordinal)
                }
            };

            if nominal {
                fields.push((input.symbol(), value));
            } else {
                arguments.push(value);
                ordinals.push(ordinal);
            }
        }

        match construction.target() {
            ConstructionTarget::Struct(_) => Ok(CheckedTemplateOperation::construct(None, fields)),
            ConstructionTarget::UnionVariant(variant) => {
                Ok(CheckedTemplateOperation::construct(Some(variant.into()), fields))
            }
            ConstructionTarget::TypeForm { callable, witness, .. } => {
                let (callable, substitution) = (callable.definition().symbol(), callable.substitution());

                let (witness, witness_substitution) = self.implementation_reference(witness);

                let call = CheckedTemplateOperation::ordered_call(
                    callable,
                    substitution,
                    arguments,
                    ordinals,
                    Some(bray_bound_tree::CheckedTemplateDispatch::Implementation(
                        witness,
                        witness_substitution,
                    )),
                );

                self.called(call, construction.result_type())
            }
        }
    }

    pub(super) fn reference(
        &mut self,
        expression: BoundExpressionId,
        target: BoundReferenceTarget,
        ty: TypeId,
    ) -> Result<CheckedTemplateOperation, FactQueryError> {
        if let Some(input) = self.input_ids.get(&target) {
            return Ok(CheckedTemplateOperation::Input(*input));
        }

        let BoundReferenceTarget::Surface(symbol) = target else {
            if let BoundReferenceTarget::Local(bray_symbols::AnyLocalSymbolId::Constant(constant)) = target {
                let term = self.context.compilation().block_constant_term(
                    self.unit,
                    constant,
                    self.context.cancellation(),
                    &mut self.diagnostics,
                )?;

                return Ok(CheckedTemplateOperation::Constant { term, usage: Default::default() });
            }

            let BoundReferenceTarget::Local(bray_symbols::AnyLocalSymbolId::PostconditionResult(_)) = target else {
                return Err(incomplete("invalid_reference_selection"));
            };

            let input = CheckedTemplateInputId::new(index(self.inputs.len()));

            self.inputs
                .push(CheckedTemplateInput::new(CheckedTemplateInputKind::PostconditionResult, ty));

            self.input_ids.insert(target, input);

            return Ok(CheckedTemplateOperation::Input(input));
        };

        if bray_symbols::AnyConstantDefinitionId::try_from_any(symbol).is_some() {
            let term = self.context.compilation().constant_reference_term(
                self.unit.key(),
                symbol,
                self.context.cancellation(),
            )?;

            return Ok(CheckedTemplateOperation::Constant { term, usage: Default::default() });
        }

        let substitution = match self.selections.expression(expression) {
            Some(SemanticSelection::CallableReference(reference)) => return Ok(self.function(*reference)),
            Some(SemanticSelection::StaticReference(instance)) => Some(instance.substitution()),
            _ if bray_symbols::CallableDefinitionId::try_new(symbol).is_some() => Some(
                crate::compilation::substitution::empty_substitution(self.context.semantic_values(), symbol)?,
            ),
            _ => None,
        };

        Ok(CheckedTemplateOperation::Declaration { declaration: symbol, substitution, dispatch: None })
    }

    /// Names a function as a value.
    pub(super) fn function(&self, reference: SelectedCallableReference) -> CheckedTemplateOperation {
        let callable = reference.callable();
        let witness = reference.witness().map(|witness| witness.witness());

        // Another package that uses this value may not see the implementation that is already known here.
        let requirement = reference.trait_dispatch().filter(|_| witness.is_none());

        CheckedTemplateOperation::Declaration {
            declaration: callable.definition().symbol(),
            substitution: Some(callable.substitution()),
            dispatch: self.dispatch(requirement, witness),
        }
    }

    pub(in crate::compilation::template) fn unary(
        &mut self,
        operator: BoundOperator,
        operands: &[BoundExpressionId],
    ) -> Result<CheckedTemplateOperation, FactQueryError> {
        let [operand] = operands else {
            return Err(incomplete("invalid_unary_operand_count"));
        };

        let operation = unary_operator(operator).ok_or_else(|| incomplete("unsupported_unary_operator"))?;

        let operand = self.operand(*operand)?;

        Ok(if self.unit.key().kind().uses_machine_arithmetic() {
            CheckedTemplateOperation::MachineUnary { operation, operand }
        } else {
            CheckedTemplateOperation::Unary { operation, operand }
        })
    }

    pub(in crate::compilation::template) fn binary(
        &mut self,
        operator: BoundOperator,
        operands: &[BoundExpressionId],
    ) -> Result<CheckedTemplateOperation, FactQueryError> {
        let [left, right] = operands else {
            return Err(incomplete("invalid_binary_operand_count"));
        };

        let left = self.operand(*left)?;
        let path = self.path;

        if matches!(operator, BoundOperator::LogicalAnd | BoundOperator::LogicalOr) {
            self.path = self.refine_path(path, left, operator == BoundOperator::LogicalAnd)?;
        }

        let checkpoint = self.state_changes.len();
        let evaluation = self.evaluation;
        let mut right = self.operand(*right)?;

        if matches!(
            operator,
            BoundOperator::ShiftLeft | BoundOperator::ShiftRight | BoundOperator::Exponentiate
        ) && !self.unit.key().kind().uses_machine_arithmetic()
        {
            right = self.bounded_count(right);
        }

        if matches!(operator, BoundOperator::LogicalAnd | BoundOperator::LogicalOr) {
            self.evaluation = evaluation;

            let updates = self.take_state_updates(checkpoint).outer;
            let skipped = self.refine_path(path, left, operator != BoundOperator::LogicalAnd)?;

            self.path = self.merge_paths(skipped, self.path)?;

            let constant = self.boolean_constant(operator == BoundOperator::LogicalOr)?;
            let ty = self.nodes[usize::try_from(left.raw()).expect("Boolean input fits host")].ty();

            let (when_true, when_false, true_updates, false_updates) = if operator == BoundOperator::LogicalAnd {
                (right, constant, updates, Default::default())
            } else {
                (constant, right, Default::default(), updates)
            };

            let value = self.commit_choice(left, when_true, when_false, ty, true_updates, false_updates);

            return Ok(CheckedTemplateOperation::Sequence { before: value, value });
        }

        match operator {
            BoundOperator::LogicalAnd => Ok(CheckedTemplateOperation::ShortCircuit {
                kind: CheckedTemplateShortCircuitKind::And,
                left,
                right,
            }),
            BoundOperator::LogicalOr => Ok(CheckedTemplateOperation::ShortCircuit {
                kind: CheckedTemplateShortCircuitKind::Or,
                left,
                right,
            }),
            _ => {
                let operation = binary_operator(operator).ok_or_else(|| incomplete("unsupported_binary_operator"))?;

                Ok(if self.unit.key().kind().uses_machine_arithmetic() {
                    CheckedTemplateOperation::MachineBinary { operation, left, right }
                } else {
                    CheckedTemplateOperation::Binary { operation, left, right }
                })
            }
        }
    }

    /// Builds the elements of a tuple or an array of type `ty`.
    pub(super) fn elements(
        &mut self,
        expressions: &[BoundExpressionId],
        ty: TypeId,
    ) -> Result<Vec<CheckedTemplateNodeId>, FactQueryError> {
        (0..)
            .zip(expressions)
            .map(|(position, expression)| self.element(*expression, ty, position))
            .collect()
    }

    /// Builds the element at a position of a tuple or an array of type `ty`, where a nullable place makes a plain value
    /// a present one.
    pub(super) fn element(
        &mut self,
        expression: BoundExpressionId,
        ty: TypeId,
        position: usize,
    ) -> Result<CheckedTemplateNodeId, FactQueryError> {
        let node = self.expression(expression)?;
        let values = self.context.semantic_values();

        match values.type_data(ty).element(position) {
            Some(place) if *values.type_data(place) == bray_symbols::TypeData::Nullable(self.node_type(node)) => {
                self.converted(node, place)
            }
            _ => Ok(node),
        }
    }
}

fn unary_operator(operator: BoundOperator) -> Option<ConstantUnaryOperation> {
    match operator {
        BoundOperator::Add => Some(ConstantUnaryOperation::Identity),
        BoundOperator::Subtract => Some(ConstantUnaryOperation::Negate),
        BoundOperator::LogicalNot => Some(ConstantUnaryOperation::LogicalNot),
        BoundOperator::BitwiseNot => Some(ConstantUnaryOperation::BitwiseNot),
        _ => None,
    }
}

pub(in crate::compilation::template) fn binary_operator(operator: BoundOperator) -> Option<ConstantBinaryOperation> {
    match operator {
        BoundOperator::LogicalOr => Some(ConstantBinaryOperation::LogicalOr),
        BoundOperator::LogicalAnd => Some(ConstantBinaryOperation::LogicalAnd),
        BoundOperator::Equal => Some(ConstantBinaryOperation::Equal),
        BoundOperator::NotEqual => Some(ConstantBinaryOperation::NotEqual),
        BoundOperator::Less => Some(ConstantBinaryOperation::Less),
        BoundOperator::LessEqual => Some(ConstantBinaryOperation::LessOrEqual),
        BoundOperator::Greater => Some(ConstantBinaryOperation::Greater),
        BoundOperator::GreaterEqual => Some(ConstantBinaryOperation::GreaterOrEqual),
        BoundOperator::BitwiseOr => Some(ConstantBinaryOperation::BitwiseOr),
        BoundOperator::BitwiseXor => Some(ConstantBinaryOperation::BitwiseXor),
        BoundOperator::BitwiseAnd => Some(ConstantBinaryOperation::BitwiseAnd),
        BoundOperator::ShiftLeft => Some(ConstantBinaryOperation::ShiftLeft),
        BoundOperator::ShiftRight => Some(ConstantBinaryOperation::ShiftRight),
        BoundOperator::Add => Some(ConstantBinaryOperation::Add),
        BoundOperator::Subtract => Some(ConstantBinaryOperation::Subtract),
        BoundOperator::Multiply => Some(ConstantBinaryOperation::Multiply),
        BoundOperator::Divide => Some(ConstantBinaryOperation::Divide),
        BoundOperator::Remainder => Some(ConstantBinaryOperation::Remainder),
        BoundOperator::Exponentiate => Some(ConstantBinaryOperation::Exponentiate),
        _ => None,
    }
}

impl SourceTemplateBuilder<'_, '_, '_> {
    pub(in crate::compilation::template) fn implementation_reference(
        &self,
        instance: ImplementationInstanceId,
    ) -> (AnySymbolId, GenericSubstitutionId) {
        let data = self.context.semantic_values().implementation_instance_data(instance);

        (data.definition().into_any(), data.substitution())
    }

    pub(super) fn constant_value_term(&self, value: ConstantValueId) -> Result<ConstantTermId, FactQueryError> {
        self.context
            .semantic_values()
            .intern_constant_term(ConstantTermData::Value(value))
            .map_err(FactQueryError::from)
    }

    pub(in crate::compilation::template) fn nullable_absence_term(
        &self,
        ty: TypeId,
    ) -> Result<ConstantTermId, FactQueryError> {
        let value = self
            .context
            .semantic_values()
            .intern_constant_value(ConstantValueData::new(ty, ConstantValueKind::NullableAbsent))?;

        self.constant_value_term(value)
    }
}
