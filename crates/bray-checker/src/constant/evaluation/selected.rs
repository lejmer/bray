use bray_bound_tree::{
    BoundExpressionId, BoundMemberSelector, BoundOperator, ConstructionInputId, ConstructionTarget, ConversionTarget,
    IndexTarget, OperatorTarget, SelectedConstructionInput, SelectedOperation, SemanticSelection,
};
use bray_compiler_known::{NumericRepresentationKind, RepresentationRole};
use bray_diagnostics::DiagnosticConstantOperation;
use bray_symbols::{
    CallableInstanceData, ConstantBinaryOperation, ConstantProjection, ConstantProjectionKind, ConstantTermData,
    ConstantTermId, ConstantUnaryOperation, ConstantValueId, ConstantValueKind, ImplementationInstanceId,
    NamedTypeSymbolId, SymbolOrdinal, TypeData, TypeId,
};

use crate::CheckerRequestContext;
use crate::constant::conversion::convert_scalar;
use crate::constant::diagnostic::diagnostic_operation;
use crate::constant::operation::{fold_binary, fold_unary};
use crate::representation::type_representation;

use super::engine::Evaluator;
use super::support::EvaluationFailure;
use crate::constant::operator::{binary_term_operation, unary_term_operation};

impl<'view, 'input, 'types, C> Evaluator<'view, 'input, 'types, C>
where
    C: CheckerRequestContext + ?Sized,
{
    pub(super) fn evaluate_operator(
        &mut self,
        expression: BoundExpressionId,
        operation: BoundOperator,
        operands: &[BoundExpressionId],
        ty: TypeId,
    ) -> Result<ConstantTermId, EvaluationFailure> {
        let Some(SemanticSelection::Operation(SelectedOperation::Operator { target, .. })) =
            self.input.semantic_selections().expression(expression)
        else {
            return Err(EvaluationFailure::invalid_expression(expression));
        };

        match target {
            OperatorTarget::BuiltIn(selected) if *selected != operation => {
                panic!("built-in operator selection at {expression:?} must match {operation:?}, actual: {target:?}");
            }
            OperatorTarget::BuiltIn(_) => {}
            OperatorTarget::Trait { operator, fulfillment, witness, .. } if *operator == operation => {
                return self.evaluate_trait_operator(expression, *target, *fulfillment, *witness, operands, ty);
            }
            OperatorTarget::Trait { .. } => {
                panic!("trait operator selection at {expression:?} must match {operation:?}, actual: {target:?}");
            }
            OperatorTarget::TraitConstraint { operator, .. } if *operator == operation => {
                return Err(EvaluationFailure::invalid_expression(expression));
            }
            OperatorTarget::TraitConstraint { .. } => {
                panic!("trait constraint selection at {expression:?} must match {operation:?}, actual: {target:?}");
            }
        }

        match operands {
            [operand] => self.evaluate_unary_operator(expression, operation, *operand, ty),
            [left, right] => self.evaluate_binary_operator(expression, operation, *left, *right, ty),
            _ => panic!(
                "checked operator {operation:?} at {expression:?} must have unary or binary operands, actual: {operands:?}"
            ),
        }
    }

    /// Evaluates an operator that a trait implementation carries out. A relational operator tests the ordering that
    /// `compare` returns, and is false when it returns none. A right operand that the implementation compares as a
    /// nullable value becomes present first.
    fn evaluate_trait_operator(
        &mut self,
        expression: BoundExpressionId,
        target: OperatorTarget,
        fulfillment: CallableInstanceData,
        witness: ImplementationInstanceId,
        operands: &[BoundExpressionId],
        ty: TypeId,
    ) -> Result<ConstantTermId, EvaluationFailure> {
        let values = self.request.semantic_values();

        let mut arguments = operands
            .iter()
            .map(|operand| Ok((self.evaluate(*operand)?, self.expression_type(*operand)?)))
            .collect::<Result<Vec<_>, _>>()?;

        if let [_, (term, operand_type)] = arguments.as_mut_slice()
            && let Some(present) = target.present_right_operand()
        {
            *term = self.adapt_nullable_present(*term, *operand_type, present)?;
            *operand_type = present;
        }

        let operation = target.operator();

        if matches!(operation, BoundOperator::Equal | BoundOperator::NotEqual) {
            let equal = self.evaluate_call_terms(
                expression,
                fulfillment,
                Some(bray_symbols::CallImplementation::Selected(witness)),
                &[witness],
                arguments,
                ty,
            )?;

            if operation == BoundOperator::Equal {
                return Ok(equal);
            }

            return match self.term_value(equal).map(|equal| values.constant_value_data(equal).kind()) {
                Some(ConstantValueKind::Boolean(equal)) => {
                    Ok(self.intern_value_term(ty, ConstantValueKind::Boolean(!equal)))
                }
                _ => self.intern_typed_term(
                    ty,
                    ConstantTermData::Unary {
                        operation: ConstantUnaryOperation::LogicalNot,
                        operand: equal,
                    },
                ),
            };
        }

        if !matches!(
            operation,
            BoundOperator::Less | BoundOperator::LessEqual | BoundOperator::Greater | BoundOperator::GreaterEqual
        ) {
            return self.evaluate_call_terms(
                expression,
                fulfillment,
                Some(bray_symbols::CallImplementation::Selected(witness)),
                &[witness],
                arguments,
                ty,
            );
        }

        let representation = self
            .request
            .available_compiler_known_symbols()
            .ordering_representation()
            .expect("a selected comparison has the built-in `Ordering`");

        let ordering_type = values
            .intern_non_generic_named_type(NamedTypeSymbolId::Union(representation.definition()))
            .unwrap_or_else(|error| panic!("`Ordering` must intern: {error:?}"));

        let result_type = values
            .intern_type(TypeData::Nullable(ordering_type))
            .unwrap_or_else(|error| panic!("`Ordering?` must intern: {error:?}"));

        let result = self.evaluate_call_terms(
            expression,
            fulfillment,
            Some(bray_symbols::CallImplementation::Selected(witness)),
            &[witness],
            arguments,
            result_type,
        )?;

        // The orderings that make the operator hold.
        let holding = match operation {
            BoundOperator::Less => vec![representation.less_variant()],
            BoundOperator::LessEqual => vec![
                representation.less_variant(),
                representation.equal_variant(),
            ],
            BoundOperator::Greater => vec![representation.greater_variant()],
            _ => vec![
                representation.greater_variant(),
                representation.equal_variant(),
            ],
        };

        let orderings = holding.into_iter().map(|variant| {
            let ordering =
                self.intern_value(ordering_type, ConstantValueKind::Union { variant, fields: Default::default() });

            self.intern_value(result_type, ConstantValueKind::NullablePresent(ordering))
        });

        let orderings = orderings.collect::<Vec<_>>();

        if let Some(result) = self.term_value(result) {
            return Ok(self.intern_value_term(ty, ConstantValueKind::Boolean(orderings.contains(&result))));
        }

        // An ordering that isn't known yet stays a test of what `compare` returns.
        let tests = orderings
            .into_iter()
            .map(|ordering| {
                let ordering = self.intern_term(ConstantTermData::Value(ordering));

                self.intern_typed_term(
                    ty,
                    ConstantTermData::Binary {
                        operation: ConstantBinaryOperation::Equal,
                        left: result,
                        right: ordering,
                    },
                )
            })
            .collect::<Result<Vec<_>, _>>()?;

        tests
            .into_iter()
            .try_fold(None, |held, test| match held {
                None => Ok(Some(test)),
                Some(held) => self
                    .intern_typed_term(
                        ty,
                        ConstantTermData::Binary {
                            operation: ConstantBinaryOperation::LogicalOr,
                            left: held,
                            right: test,
                        },
                    )
                    .map(Some),
            })
            .map(|test| test.expect("a relational operator holds for some ordering"))
    }

    pub(super) fn evaluate_unary_operator(
        &mut self,
        expression: BoundExpressionId,
        operation: BoundOperator,
        operand: BoundExpressionId,
        ty: TypeId,
    ) -> Result<ConstantTermId, EvaluationFailure> {
        let operand = self.evaluate(operand)?;

        let Some(value) = self.term_value(operand) else {
            let Some(operation) = unary_term_operation(operation) else {
                return Err(EvaluationFailure::invalid_expression(expression));
            };

            return self.intern_typed_term(ty, ConstantTermData::Unary { operation, operand });
        };

        let value = self.request.semantic_values().constant_value_data(value);

        let representation = type_representation(self.request, ty);

        let target_width = self.target_integer_width(representation);

        let kind = fold_unary(operation, value.kind(), representation, target_width)
            .map_err(|error| EvaluationFailure::operation(expression, diagnostic_operation(operation), error))?;

        Ok(self.intern_value_term(ty, kind))
    }

    pub(super) fn evaluate_binary_operator(
        &mut self,
        expression: BoundExpressionId,
        operation: BoundOperator,
        left: BoundExpressionId,
        right: BoundExpressionId,
        ty: TypeId,
    ) -> Result<ConstantTermId, EvaluationFailure> {
        let left = self.evaluate(left)?;

        if let Some(short_circuit) = self.short_circuit(expression, operation, left, ty)? {
            return Ok(short_circuit);
        }

        let right = self.evaluate(right)?;
        let left_value = self.term_value(left);
        let right_value = self.term_value(right);

        let (Some(left_value), Some(right_value)) = (left_value, right_value) else {
            let Some(operation) = binary_term_operation(operation) else {
                return Err(EvaluationFailure::invalid_expression(expression));
            };

            return self.intern_typed_term(ty, ConstantTermData::Binary { operation, left, right });
        };

        let left_value = self.request.semantic_values().constant_value_data(left_value);

        let right_value = self.request.semantic_values().constant_value_data(right_value);

        let kind = fold_binary(
            operation,
            left_value.kind(),
            right_value.kind(),
            self.input.limits().integer_bits(),
        )
        .map_err(|error| EvaluationFailure::operation(expression, diagnostic_operation(operation), error))?;

        Ok(self.intern_value_term(ty, kind))
    }

    pub(super) fn short_circuit(
        &self,
        expression: BoundExpressionId,
        operation: BoundOperator,
        left: ConstantTermId,
        ty: TypeId,
    ) -> Result<Option<ConstantTermId>, EvaluationFailure> {
        if !matches!(operation, BoundOperator::LogicalAnd | BoundOperator::LogicalOr) {
            return Ok(None);
        }

        let Some(left) = self.term_value(left) else {
            return Ok(None);
        };

        let left = self.request.semantic_values().constant_value_data(left);

        let ConstantValueKind::Boolean(left) = left.kind() else {
            return Err(EvaluationFailure::invalid_expression(expression));
        };

        let result = match operation {
            BoundOperator::LogicalAnd if !*left => Some(false),
            BoundOperator::LogicalOr if *left => Some(true),
            _ => None,
        };

        Ok(result.map(|value| self.intern_value_term(ty, ConstantValueKind::Boolean(value))))
    }

    pub(super) fn evaluate_conversion(
        &mut self,
        expression: BoundExpressionId,
        source: bray_bound_tree::BoundConversionExpression,
        ty: TypeId,
    ) -> Result<ConstantTermId, EvaluationFailure> {
        // The evaluator mutates its budget while the immutable selection plan is used recursively.
        let conversion = match self.input.semantic_selections().expression(expression) {
            Some(SemanticSelection::Operation(SelectedOperation::Conversion(conversion))) => conversion.clone(),
            _ => return Err(EvaluationFailure::invalid_expression(expression)),
        };

        if let ConversionTarget::Trait { fulfillment, witness, .. } = conversion.target() {
            return self.evaluate_call(
                expression,
                *fulfillment,
                Some(*witness),
                std::slice::from_ref(&source.operand()),
                ty,
            );
        }

        let operand = self.evaluate(source.operand())?;

        if conversion.target_type() != ty {
            panic!("selected conversion at {expression:?} must have result type {ty:?}, actual: {conversion:?}");
        }

        self.apply_selected_conversion(expression, &conversion, operand)
    }

    pub(super) fn convert_value(
        &mut self,
        expression: BoundExpressionId,
        conversion: &bray_bound_tree::SelectedConversion,
        value: ConstantValueId,
    ) -> Result<ConstantValueId, EvaluationFailure> {
        let data = self.request.semantic_values().constant_value_data(value);

        if data.ty() != conversion.source_type() {
            panic!(
                "selected conversion at {expression:?} must accept constant {value:?}, conversion: {conversion:?}, value: {data:?}"
            );
        }

        let kind = match conversion.target() {
            ConversionTarget::Identity => return Ok(value),
            ConversionTarget::CallableContract => {
                return Err(EvaluationFailure::invalid_expression(expression));
            }
            ConversionTarget::NullablePresent => ConstantValueKind::NullablePresent(value),
            ConversionTarget::BuiltInScalar | ConversionTarget::CVariadicPromotion => {
                let Some(target) = type_representation(self.request, conversion.target_type()) else {
                    return Err(EvaluationFailure::invalid_expression(expression));
                };

                convert_scalar(data.kind(), target, || self.pointer_width_bits()).map_err(|error| {
                    EvaluationFailure::operation(expression, DiagnosticConstantOperation::Conversion, error)
                })?
            }
            ConversionTarget::Composite(children) => {
                self.convert_composite(expression, conversion.target_type(), data.kind(), children)?
            }
            ConversionTarget::Trait { fulfillment, witness, .. } => {
                return self.evaluate_call_values(
                    expression,
                    *fulfillment,
                    Some(*witness),
                    std::slice::from_ref(witness),
                    [value],
                    conversion.target_type(),
                );
            }
            ConversionTarget::TraitConstraint { .. } => {
                return Err(EvaluationFailure::invalid_expression(expression));
            }
        };

        Ok(self.intern_value(conversion.target_type(), kind))
    }

    pub(super) fn convert_composite(
        &mut self,
        expression: BoundExpressionId,
        target: TypeId,
        value: &ConstantValueKind,
        children: &[bray_bound_tree::SelectedConversion],
    ) -> Result<ConstantValueKind, EvaluationFailure> {
        let target_is_complex = type_representation(self.request, target)
            .is_some_and(|role| role.numeric_kind() == Some(NumericRepresentationKind::Complex));

        match value {
            ConstantValueKind::Tuple(values) if target_is_complex && values.len() == 2 && children.len() == 2 => {
                let real = self.convert_value(expression, &children[0], values[0])?;
                let imaginary = self.convert_value(expression, &children[1], values[1])?;

                crate::constant::conversion::complex_from_components(self.request.semantic_values(), [real, imaginary])
                    .ok_or_else(|| EvaluationFailure::invalid_expression(expression))
            }
            ConstantValueKind::Tuple(values) if values.len() == children.len() => values
                .iter()
                .copied()
                .zip(children)
                .map(|(value, conversion)| self.convert_value(expression, conversion, value))
                .collect::<Result<Vec<_>, _>>()
                .map(ConstantValueKind::tuple),
            ConstantValueKind::Array(values) if children.len() == 1 => values
                .iter()
                .copied()
                .map(|value| self.convert_value(expression, &children[0], value))
                .collect::<Result<Vec<_>, _>>()
                .map(ConstantValueKind::array),
            ConstantValueKind::NullableAbsent if children.len() == 1 => Ok(ConstantValueKind::NullableAbsent),
            ConstantValueKind::NullablePresent(value) if children.len() == 1 => self
                .convert_value(expression, &children[0], *value)
                .map(ConstantValueKind::NullablePresent),
            _ => Err(EvaluationFailure::invalid_expression(expression)),
        }
    }

    pub(super) fn evaluate_index(
        &mut self,
        expression: BoundExpressionId,
        structured: &bray_bound_tree::BoundStructuredExpression,
        ty: TypeId,
    ) -> Result<ConstantTermId, EvaluationFailure> {
        let Some(SemanticSelection::Operation(SelectedOperation::Index { target, .. })) =
            self.input.semantic_selections().expression(expression)
        else {
            return Err(EvaluationFailure::invalid_expression(expression));
        };

        if matches!(target, IndexTarget::ArraySlice | IndexTarget::Slice) {
            return self.evaluate_slice(expression, structured, ty);
        }

        if !matches!(target, IndexTarget::ArrayElement | IndexTarget::SliceElement) {
            return Err(EvaluationFailure::invalid_expression(expression));
        }

        let operands = structured.operands();

        let [subject, index] = operands else {
            panic!(
                "checked index expression {expression:?} must have exactly subject and index operands, actual: {operands:?}"
            );
        };

        let subject = self.evaluate(*subject)?;
        let index = self.evaluate(*index)?;

        let (Some(subject_value), Some(index_value)) = (self.term_value(subject), self.term_value(index)) else {
            return self.intern_typed_term(
                ty,
                ConstantTermData::Projection(ConstantProjection::new(
                    subject,
                    ConstantProjectionKind::ArrayElement(index),
                )),
            );
        };

        let subject_value = self.request.semantic_values().constant_value_data(subject_value);

        let ConstantValueKind::Array(elements) = subject_value.kind() else {
            return Err(EvaluationFailure::invalid_expression(expression));
        };

        let index = self.array_count(expression, index_value)?;

        let Some(value) = elements.get(index).copied() else {
            return Err(EvaluationFailure::invalid_expression(expression));
        };

        Ok(self.intern_term(ConstantTermData::Value(value)))
    }

    fn evaluate_slice(
        &mut self,
        expression: BoundExpressionId,
        structured: &bray_bound_tree::BoundStructuredExpression,
        ty: TypeId,
    ) -> Result<ConstantTermId, EvaluationFailure> {
        let Some(subject) = structured.operands().first().copied() else {
            return Err(EvaluationFailure::invalid_expression(expression));
        };

        let subject = self.evaluate(subject)?;

        let bounds = structured
            .slice_bounds()
            .ok_or_else(|| EvaluationFailure::invalid_expression(expression))?;

        let lower = bounds.lower().map(|bound| self.evaluate(bound)).transpose()?;

        let upper = bounds.upper().map(|bound| self.evaluate(bound)).transpose()?;

        let mut closed = true;

        for term in [Some(subject), lower, upper].into_iter().flatten() {
            closed &= self.term_value(term).is_some();
        }

        if !closed {
            return self.intern_typed_term(
                ty,
                ConstantTermData::Projection(ConstantProjection::new(
                    subject,
                    ConstantProjectionKind::ArraySlice { lower, upper },
                )),
            );
        }

        let subject = self.closed_value(subject, expression)?;
        let subject = self.request.semantic_values().constant_value_data(subject);

        let ConstantValueKind::Array(elements) = subject.kind() else {
            return Err(EvaluationFailure::invalid_expression(expression));
        };

        let lower = lower
            .map(|bound| {
                let bound = self.closed_value(bound, expression)?;

                self.array_count(expression, bound)
            })
            .transpose()?;

        let upper = upper
            .map(|bound| {
                let bound = self.closed_value(bound, expression)?;

                self.array_count(expression, bound)
            })
            .transpose()?;

        let values = crate::constant::array::slice_elements(elements, lower, upper)
            .ok_or_else(|| EvaluationFailure::invalid_expression(expression))?;

        self.budget.charge_elements(expression, values.len())?;

        Ok(self.intern_value_term(ty, ConstantValueKind::array(values.iter().copied())))
    }

    pub(super) fn evaluate_member_projection(
        &mut self,
        expression: BoundExpressionId,
        member: &bray_bound_tree::BoundMemberAccessExpression,
        ty: TypeId,
    ) -> Result<ConstantTermId, EvaluationFailure> {
        if member.selector() == Some(&BoundMemberSelector::Target) {
            return self.evaluate_target_selection(expression, member.receiver());
        }

        let projection = if let Some(BoundMemberSelector::TupleElement(ordinal)) = member.selector() {
            ConstantProjectionKind::TupleElement(SymbolOrdinal::new(*ordinal))
        } else {
            match self.input.semantic_selections().expression(expression) {
                Some(SemanticSelection::Operation(SelectedOperation::Member(target))) => {
                    target.projection().and_then(crate::storage::constant_projection)
                }
                _ => None,
            }
            .ok_or_else(|| EvaluationFailure::invalid_expression(expression))?
        };

        let receiver = self.evaluate(member.receiver())?;

        if self.term_value(receiver).is_none() {
            return self
                .intern_typed_term(ty, ConstantTermData::Projection(ConstantProjection::new(receiver, projection)));
        }

        let receiver = self.closed_value(receiver, expression)?;
        let receiver = self.request.semantic_values().constant_value_data(receiver);

        let value = match (receiver.kind(), projection) {
            (ConstantValueKind::Tuple(elements), ConstantProjectionKind::TupleElement(ordinal)) => {
                elements.get(ordinal.raw() as usize).copied()
            }
            (ConstantValueKind::Product(fields), ConstantProjectionKind::ProductField(field)) => {
                fields.iter().find(|entry| entry.0 == field).map(|entry| entry.1)
            }
            (ConstantValueKind::Union { fields, .. }, ConstantProjectionKind::UnionPayloadField { field, .. }) => {
                fields.iter().find(|entry| entry.0 == field).map(|entry| entry.1)
            }
            _ => None,
        };

        let Some(value) = value else {
            return Err(EvaluationFailure::invalid_expression(expression));
        };

        let value_data = self.request.semantic_values().constant_value_data(value);

        if value_data.ty() != ty {
            panic!("constant member projection at {expression:?} must produce type {ty:?}, actual: {value_data:?}");
        }

        Ok(self.intern_term(ConstantTermData::Value(value)))
    }

    /// Evaluates `receiver.*` to the value that a constant borrow refers to.
    fn evaluate_target_selection(
        &mut self,
        expression: BoundExpressionId,
        receiver: BoundExpressionId,
    ) -> Result<ConstantTermId, EvaluationFailure> {
        let receiver = self.evaluate(receiver)?;

        if self.term_value(receiver).is_none() {
            return Err(EvaluationFailure::invalid_expression(expression));
        }

        let receiver = self.closed_value(receiver, expression)?;

        match self.request.semantic_values().constant_value_data(receiver).kind() {
            ConstantValueKind::Borrowed(referent) => Ok(self.intern_term(ConstantTermData::Value(*referent))),
            _ => Err(EvaluationFailure::invalid_expression(expression)),
        }
    }

    pub(super) fn evaluate_construction(
        &mut self,
        expression: BoundExpressionId,
        ty: TypeId,
    ) -> Result<ConstantTermId, EvaluationFailure> {
        let Some(SemanticSelection::Operation(SelectedOperation::Construction(construction))) =
            self.input.semantic_selections().expression(expression)
        else {
            return Err(EvaluationFailure::invalid_expression(expression));
        };

        let target = construction.target();
        let inputs = construction.inputs().to_vec();

        match target {
            ConstructionTarget::Struct(_) => self.evaluate_product_construction(expression, ty, &inputs),
            ConstructionTarget::UnionVariant(variant) => {
                self.evaluate_union_construction(expression, ty, variant, &inputs)
            }
            ConstructionTarget::TypeForm { callable, witness, .. } => {
                let inputs = self.evaluate_construction_inputs(expression, &inputs)?;

                self.evaluate_call_terms(
                    expression,
                    callable,
                    Some(bray_symbols::CallImplementation::Selected(witness)),
                    std::slice::from_ref(&witness),
                    inputs.into_iter().map(|(_, value, ty)| (value, ty)),
                    ty,
                )
            }
        }
    }

    fn evaluate_product_construction(
        &mut self,
        expression: BoundExpressionId,
        ty: TypeId,
        inputs: &[SelectedConstructionInput],
    ) -> Result<ConstantTermId, EvaluationFailure> {
        let inputs = self.evaluate_construction_inputs(expression, inputs)?;
        let mut fields = Vec::with_capacity(inputs.len());

        for (input, value, _) in inputs {
            let ConstructionInputId::StructField(field) = input else {
                return Err(EvaluationFailure::invalid_expression(expression));
            };

            fields.push((field, value));
        }

        if type_representation(self.request, ty) == Some(RepresentationRole::Unit) {
            return Ok(self.intern_value_term(ty, ConstantValueKind::Unit));
        }

        match self.closed_fields(&fields)? {
            Some(fields) => Ok(self.intern_value_term(ty, ConstantValueKind::product(fields))),
            None => self.intern_typed_term(ty, ConstantTermData::product(fields)),
        }
    }

    fn evaluate_union_construction(
        &mut self,
        expression: BoundExpressionId,
        ty: TypeId,
        variant: bray_symbols::UnionVariantSymbolId,
        inputs: &[SelectedConstructionInput],
    ) -> Result<ConstantTermId, EvaluationFailure> {
        let inputs = self.evaluate_construction_inputs(expression, inputs)?;
        let mut fields = Vec::with_capacity(inputs.len());

        for (input, value, _) in inputs {
            let ConstructionInputId::UnionPayloadField(field) = input else {
                return Err(EvaluationFailure::invalid_expression(expression));
            };

            fields.push((field, value));
        }

        match self.closed_fields(&fields)? {
            Some(fields) => Ok(self.intern_value_term(ty, ConstantValueKind::union(variant, fields))),
            None => self.intern_typed_term(ty, ConstantTermData::union(variant, fields)),
        }
    }

    fn evaluate_construction_inputs(
        &mut self,
        expression: BoundExpressionId,
        inputs: &[SelectedConstructionInput],
    ) -> Result<Vec<(ConstructionInputId, ConstantTermId, TypeId)>, EvaluationFailure> {
        let mut evaluated = Vec::with_capacity(inputs.len());

        for input in inputs {
            let SelectedConstructionInput::Explicit { expression: value, input, ordinal, ref conversion } = *input
            else {
                return Err(EvaluationFailure::invalid_expression(expression));
            };

            let term = self.evaluate(value)?;
            let term = self.apply_selected_conversion(value, conversion, term)?;

            evaluated.push((ordinal, input, term, conversion.target_type()));
        }

        evaluated.sort_unstable_by_key(|(ordinal, ..)| *ordinal);

        Ok(evaluated.into_iter().map(|(_, input, value, ty)| (input, value, ty)).collect())
    }

    fn closed_fields<I>(
        &self,
        fields: &[(I, ConstantTermId)],
    ) -> Result<Option<Vec<(I, ConstantValueId)>>, EvaluationFailure>
    where
        I: Copy,
    {
        let mut values = Vec::with_capacity(fields.len());

        for field in fields {
            let Some(value) = self.term_value(field.1) else {
                return Ok(None);
            };

            values.push((field.0, value));
        }

        Ok(Some(values))
    }
}
