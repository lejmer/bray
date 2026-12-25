use super::super::support::{
    TemplateEvaluationFailure, integer_index, operation_failure, target_integer_width, template_index,
};
use super::super::term::decides;
use crate::CheckerRequestContext;
use crate::constant::conversion::convert_scalar;
use crate::constant::diagnostic::diagnostic_operation;
use crate::constant::integer::fits_integer_representation;
use crate::constant::operation::{fold_binary, fold_unary};
use crate::constant::operator::{binary_operator, unary_operator};
use crate::representation::type_representation_for_context;
use bray_bound_tree::{CheckedTemplateInputKind, CheckedTemplateNodeId, CheckedTemplateOperation};
use bray_symbols::{
    AnySymbolId, ConstantBinaryOperation, ConstantUnaryOperation, ConstantValueId, ConstantValueKind, GenericArgument,
    GenericParameterSymbolId, TypeId,
};

use super::control::TemplateEvaluator;

impl<C> TemplateEvaluator<'_, C>
where
    C: CheckerRequestContext + ?Sized,
{
    pub(super) fn evaluate_borrow(
        &mut self,
        kind: bray_symbols::BorrowKind,
        operand: CheckedTemplateNodeId,
        ty: TypeId,
    ) -> Result<ConstantValueId, TemplateEvaluationFailure> {
        if kind == bray_symbols::BorrowKind::Mutable {
            // A borrow of storage that a constant evaluation can change is the place of a variable.
            Err(TemplateEvaluationFailure::invalid_expression(
                bray_diagnostics::DiagnosticExpressionCategory::Borrow,
            ))
        } else if self.initializes_static()
            && matches!(
                self.template().nodes()[template_index(operand.raw())].operation(),
                CheckedTemplateOperation::Declaration { .. }
            )
        {
            self.evaluate_static_address(operand, ty)
        } else {
            let value = self.evaluate_node(operand)?;

            self.evaluate_conversion(value, ty)
        }
    }

    pub(in crate::constant::template::evaluation) fn evaluate_index_bound(
        &mut self,
        node: CheckedTemplateNodeId,
    ) -> Result<usize, TemplateEvaluationFailure> {
        let value = self.evaluate_node(node)?;
        let value = self.context.semantic_values().constant_value_data(value);

        Ok(integer_index(value.kind()).unwrap_or_else(|| {
            panic!(
                "checked constant index bound at {node:?} must be a nonnegative host-sized integer, actual: {value:?}"
            )
        }))
    }

    pub(super) fn evaluate_static_address(
        &mut self,
        operand: CheckedTemplateNodeId,
        ty: TypeId,
    ) -> Result<ConstantValueId, TemplateEvaluationFailure> {
        let index = template_index(operand.raw());

        let Some(CheckedTemplateOperation::Declaration {
            declaration: AnySymbolId::Static(declaration),
            substitution: Some(substitution),
            ..
        }) = self.template().nodes().get(index).map(|node| node.operation())
        else {
            panic!("static address operand {operand:?} must be a static declaration node");
        };

        let substitution = self.substitute_arguments(*substitution);

        let selection = self
            .resolver
            .resolve_static(*declaration, substitution)
            .map_err(|error| self.record_query_failure(error))?;

        let (selection, diagnostics) = selection.into_parts();

        self.diagnostics = self.diagnostics.merged(&diagnostics);

        Ok(self.intern_value(ty, ConstantValueKind::StaticAddress(selection)))
    }

    pub(super) fn evaluate_fields<F>(
        &mut self,
        fields: &[(AnySymbolId, CheckedTemplateNodeId)],
        field_id: impl Fn(AnySymbolId) -> Option<F>,
    ) -> Result<Vec<(F, ConstantValueId)>, TemplateEvaluationFailure> {
        let mut values = Vec::with_capacity(fields.len());

        for field in fields {
            let id = field_id(field.0).expect("checked constructor retains its field category");

            values.push((id, self.evaluate_node(field.1)?));
        }

        self.budget
            .try_charge_elements(values.len())
            .map_err(TemplateEvaluationFailure::Diagnostic)?;

        Ok(values)
    }

    pub(super) fn evaluate_input(
        &mut self,
        input: bray_bound_tree::CheckedTemplateInputId,
    ) -> Result<ConstantValueId, TemplateEvaluationFailure> {
        let index = template_index(input.raw());

        let input = self.template().inputs().get(index).unwrap_or_else(|| {
            panic!("evaluate_input requires constant template input, input: {input:?}, index: {index:?}")
        });

        match input.kind() {
            CheckedTemplateInputKind::Parameter(ordinal) => ordinal
                .to_index()
                .and_then(|index| {
                    self.arguments.get(
                        index
                            + usize::from(
                                self.template()
                                    .inputs()
                                    .iter()
                                    .any(|input| input.kind() == &CheckedTemplateInputKind::Receiver),
                            ),
                    )
                })
                .copied()
                // The check of an implementation reports a member that takes more parameters than its trait declares.
                .ok_or(TemplateEvaluationFailure::Diagnosed),
            CheckedTemplateInputKind::GenericConstant(parameter) => {
                let AnySymbolId::GenericConstParameter(parameter) = *parameter else {
                    panic!("constant template parameter must name a generic constant, actual: {parameter:?}");
                };

                let substitution = self.context.semantic_values().generic_substitution_data(
                    self.substitution.expect("generic input nodes retain their environment"),
                );

                let Some(GenericArgument::Constant(term)) =
                    substitution.argument_for(GenericParameterSymbolId::Const(parameter))
                else {
                    panic!("generic constant {parameter:?} must have a constant substitution argument");
                };

                if let Some(value) = self.generic_inputs.get(index).copied().flatten() {
                    return Ok(value);
                }

                let ty = self.instantiate_type(input.ty())?;
                let value = self.evaluate_typed_term(term, ty)?;

                self.generic_inputs.resize(self.template().inputs().len(), None);
                self.generic_inputs[index] = Some(value);

                Ok(value)
            }
            CheckedTemplateInputKind::Receiver => Ok(*self
                .arguments
                .first()
                .expect("checked constant method application supplies its receiver")),
            CheckedTemplateInputKind::GenericType(_) | CheckedTemplateInputKind::PostconditionResult => {
                panic!("constant template input kind must be evaluable at compile time, actual: {input:?}")
            }
        }
    }

    pub(in crate::constant::template::evaluation) fn evaluate_unary(
        &self,
        operation: ConstantUnaryOperation,
        operand: ConstantValueId,
        ty: TypeId,
    ) -> Result<ConstantValueId, TemplateEvaluationFailure> {
        if operation == ConstantUnaryOperation::BorrowObservation {
            return Ok(self.context.semantic_values().observed_constant_value(operand));
        }

        if matches!(
            operation,
            ConstantUnaryOperation::PredicateTrust
                | ConstantUnaryOperation::BorrowObservation
                | ConstantUnaryOperation::DescriptorObservation
                | ConstantUnaryOperation::ValueDescriptorObservation
                | ConstantUnaryOperation::EntryCondition
                | ConstantUnaryOperation::OwnerObservation
        ) {
            return Ok(operand);
        }

        let operand = self
            .context
            .semantic_values()
            .constant_value_data(self.context.semantic_values().observed_constant_value(operand));

        let representation = type_representation_for_context(self.context, ty);

        let kind = fold_unary(
            unary_operator(operation),
            operand.kind(),
            representation,
            target_integer_width(self.context, self.budget, representation),
        )
        .map_err(|error| operation_failure(diagnostic_operation(unary_operator(operation)), error))?;

        Ok(self.intern_value(ty, kind))
    }

    pub(super) fn evaluate_machine_unary(
        &self,
        operation: ConstantUnaryOperation,
        operand: ConstantValueId,
        ty: TypeId,
    ) -> Result<ConstantValueId, TemplateEvaluationFailure> {
        let data = self
            .context
            .semantic_values()
            .constant_value_data(self.context.semantic_values().observed_constant_value(operand));

        let role = type_representation_for_context(self.context, ty);

        if matches!(operation, ConstantUnaryOperation::Negate | ConstantUnaryOperation::BitwiseNot)
            && let ConstantValueKind::Integer(value) = data.kind()
            && let Some(role) = role.filter(|role| role.integer_representation().is_some())
        {
            let kind = crate::constant::machine::fold_machine_integer_unary(
                unary_operator(operation),
                value,
                role,
                self.budget.pointer_width_bits(self.context),
            );

            return Ok(self.intern_value(ty, kind));
        }

        self.evaluate_unary(operation, operand, ty)
    }

    pub(super) fn evaluate_binary(
        &mut self,
        operation: ConstantBinaryOperation,
        left: CheckedTemplateNodeId,
        right: CheckedTemplateNodeId,
        ty: TypeId,
        machine: bool,
    ) -> Result<ConstantValueId, TemplateEvaluationFailure> {
        let left = self.evaluate_exact(left)?;

        let left_data = self
            .context
            .semantic_values()
            .constant_value_data(self.context.semantic_values().observed_constant_value(left));

        if decides(operation, left_data.kind()) {
            return Ok(left);
        }

        let right = self.evaluate_exact(right)?;

        let right_data = self
            .context
            .semantic_values()
            .constant_value_data(self.context.semantic_values().observed_constant_value(right));

        if machine
            && let (ConstantValueKind::Integer(left), ConstantValueKind::Integer(right)) =
                (left_data.kind(), right_data.kind())
            && let Some(representation) = type_representation_for_context(self.context, left_data.ty())
                .and_then(bray_compiler_known::RepresentationRole::integer_representation)
        {
            if let Some(kind) = crate::constant::machine::fold_machine_integer_binary(
                binary_operator(operation),
                left,
                right,
                representation,
                self.budget.pointer_width_bits(self.context),
            ) {
                return Ok(self.intern_value(ty, kind));
            }

            // Recover a specific arithmetic failure only on the failed path.
            let cause = fold_binary(
                binary_operator(operation),
                left_data.kind(),
                right_data.kind(),
                self.limits.integer_bits(),
            )
            .err()
            .unwrap_or(crate::constant::operation::ConstantOperationError::Invalid);

            return Err(operation_failure(diagnostic_operation(binary_operator(operation)), cause));
        }

        let kind = fold_binary(
            binary_operator(operation),
            left_data.kind(),
            right_data.kind(),
            self.limits.integer_bits(),
        )
        .map_err(|error| operation_failure(diagnostic_operation(binary_operator(operation)), error))?;

        Ok(self.intern_value(ty, kind))
    }

    /// Reports an integer value that its type can't represent.
    pub(super) fn check_representable(&mut self, value: ConstantValueId) -> Result<(), TemplateEvaluationFailure> {
        let data = self.context.semantic_values().constant_value_data(value);

        let ConstantValueKind::Integer(integer) = data.kind() else {
            return Ok(());
        };

        let Some(representation) = type_representation_for_context(self.context, data.ty())
            .and_then(bray_compiler_known::RepresentationRole::integer_representation)
        else {
            return Ok(());
        };

        if fits_integer_representation(integer, representation, || self.budget.pointer_width_bits(self.context)) {
            return Ok(());
        }

        Err(self.conversion_failure(crate::constant::operation::ConstantOperationError::NotRepresentable, data.ty()))
    }

    pub(in crate::constant::template::evaluation) fn conversion_failure(
        &mut self,
        error: crate::constant::operation::ConstantOperationError,
        target: TypeId,
    ) -> TemplateEvaluationFailure {
        let problem = crate::constant::diagnostic::ConstantDiagnostic::operation(
            bray_diagnostics::DiagnosticConstantOperation::Conversion,
            error,
        );

        match problem.render(self.context, None, || Ok(target)) {
            Ok(diagnostic) => {
                self.diagnostics.add(diagnostic);

                TemplateEvaluationFailure::Diagnosed
            }
            Err(error) => self.record_query_failure(error),
        }
    }

    pub(in crate::constant::template::evaluation) fn evaluate_conversion(
        &mut self,
        value: ConstantValueId,
        target: TypeId,
    ) -> Result<ConstantValueId, TemplateEvaluationFailure> {
        let data = self.context.semantic_values().constant_value_data(value);

        if data.ty() == target {
            return Ok(value);
        }

        if let ConstantValueKind::Place { .. } = data.kind() {
            return self.convert_place(value, target);
        }

        if let bray_symbols::TypeData::Borrow { target: referent, .. } =
            self.context.semantic_values().type_data(target)
        {
            let observed = if data.ty() == *referent {
                value
            } else {
                self.context.semantic_values().observed_constant_value(value)
            };

            return Ok(self.intern_value(target, ConstantValueKind::Borrowed(observed)));
        }

        if let ConstantValueKind::Borrowed(_) = data.kind() {
            return self.evaluate_conversion(self.context.semantic_values().observed_constant_value(value), target);
        }

        if let bray_symbols::TypeData::ExactInteger { .. } = self.context.semantic_values().type_data(target) {
            let ConstantValueKind::Integer(integer) = data.kind() else {
                panic!("checked exact-integer conversion has an integer operand");
            };

            return Ok(self.intern_value(target, ConstantValueKind::Integer(integer.clone())));
        }

        if matches!(self.context.semantic_values().type_data(target),
            bray_symbols::TypeData::Nullable(contained) if *contained == data.ty())
        {
            return Ok(self.intern_value(target, ConstantValueKind::NullablePresent(value)));
        }

        let target_data = self.context.semantic_values().type_data(target);

        let composite = match (data.kind(), target_data) {
            (ConstantValueKind::Tuple(elements), bray_symbols::TypeData::Tuple(types)) => {
                assert_eq!(elements.len(), types.len(), "checked tuple conversion preserves arity");

                Some(ConstantValueKind::tuple(
                    elements
                        .iter()
                        .zip(types.iter())
                        .map(|(value, target)| self.evaluate_conversion(*value, *target))
                        .collect::<Result<Vec<_>, _>>()?,
                ))
            }
            (ConstantValueKind::Array(elements), bray_symbols::TypeData::Array { element, .. }) => {
                Some(ConstantValueKind::array(
                    elements
                        .iter()
                        .map(|value| self.evaluate_conversion(*value, *element))
                        .collect::<Result<Vec<_>, _>>()?,
                ))
            }
            (ConstantValueKind::NullableAbsent, bray_symbols::TypeData::Nullable(_)) => {
                Some(ConstantValueKind::NullableAbsent)
            }
            (ConstantValueKind::NullablePresent(value), bray_symbols::TypeData::Nullable(contained)) => Some(
                ConstantValueKind::NullablePresent(self.evaluate_conversion(*value, *contained)?),
            ),
            _ => None,
        };

        if let Some(kind) = composite {
            return Ok(self.intern_value(target, kind));
        }

        if let ConstantValueKind::Callable(callable) = data.kind() {
            return Ok(self.intern_value(target, ConstantValueKind::Callable(callable.clone())));
        }

        let Some(representation) = type_representation_for_context(self.context, target) else {
            let values = self.context.semantic_values();

            let error = values
                .intern_type(bray_symbols::TypeData::Error)
                .expect("the error type is always available");

            assert!(
                values.names_type(target, error),
                "checked constant conversion must have a scalar target representation, target: {target:?}"
            );

            // The declaration that gives the target its type reports the error.
            return Err(TemplateEvaluationFailure::Diagnosed);
        };

        if representation.complex_component().is_some()
            && let ConstantValueKind::Tuple(elements) = data.kind()
        {
            let [real, imaginary] = elements.as_ref() else {
                panic!("checked tuple-to-complex conversion has two components");
            };

            let kind = crate::constant::conversion::complex_from_components(
                self.context.semantic_values(),
                [*real, *imaginary],
            )
            .expect("checked tuple-to-complex conversion has converted real components");

            return Ok(self.intern_value(target, kind));
        }

        let kind = convert_scalar(data.kind(), representation, || self.budget.pointer_width_bits(self.context))
            .map_err(|error| self.conversion_failure(error, target))?;

        Ok(self.intern_value(target, kind))
    }

    /// Converts a mutable borrow to the type of another mutable borrow, or puts it in a nullable value.
    fn convert_place(
        &self,
        place: ConstantValueId,
        target: TypeId,
    ) -> Result<ConstantValueId, TemplateEvaluationFailure> {
        use bray_symbols::{BorrowKind, ConstantPlaceStep, TypeData};

        let values = self.context.semantic_values();
        let source = values.constant_value_data(place).ty();

        if let TypeData::Nullable(contained) = *values.type_data(target) {
            let place = if contained == source {
                place
            } else {
                self.convert_place(place, contained)?
            };

            return Ok(self.intern_value(target, ConstantValueKind::NullablePresent(place)));
        }

        // A mutable borrow of an array is also one of a slice with all its elements.
        if let TypeData::Borrow { kind: BorrowKind::Mutable, target: slice } = *values.type_data(target)
            && matches!(values.type_data(slice), TypeData::Slice(_))
        {
            let count = crate::constant::memory::place_length(values, place);
            let elements = ConstantPlaceStep::Elements { start: 0, count };

            return Ok(crate::constant::memory::part_place(values, place, elements, target)
                .expect("an array has all its elements"));
        }

        Err(TemplateEvaluationFailure::invalid_expression(
            bray_diagnostics::DiagnosticExpressionCategory::Conversion,
        ))
    }

    pub(in crate::constant::template::evaluation) fn observed_value(
        &self,
        value: ConstantValueId,
    ) -> Result<std::sync::Arc<bray_symbols::ConstantValueData>, TemplateEvaluationFailure> {
        let values = self.context.semantic_values();
        let data = values.shared_constant_value_data(values.observed_constant_value(value));

        match data.kind() {
            ConstantValueKind::StaticAddress(_) => Err(TemplateEvaluationFailure::invalid_expression(
                bray_diagnostics::DiagnosticExpressionCategory::MemberAccess,
            )),
            // The error of an invalid value is already reported.
            ConstantValueKind::Error => Err(TemplateEvaluationFailure::Diagnosed),
            _ => Ok(data),
        }
    }

    pub(super) fn evaluate_construction(
        &mut self,
        variant: Option<AnySymbolId>,
        fields: &[(AnySymbolId, CheckedTemplateNodeId)],
        ty: TypeId,
    ) -> Result<ConstantValueId, TemplateEvaluationFailure> {
        let kind = match variant {
            Some(variant) => {
                let AnySymbolId::UnionVariant(variant) = variant else {
                    panic!("checked union constructor retains its active variant");
                };

                let fields = self.evaluate_fields(fields, |symbol| match symbol {
                    AnySymbolId::UnionPayloadField(field) => Some(field),
                    _ => None,
                })?;

                ConstantValueKind::union(variant, fields)
            }
            None => ConstantValueKind::product(self.evaluate_fields(fields, |symbol| match symbol {
                AnySymbolId::StructField(field) => Some(field),
                _ => None,
            })?),
        };

        Ok(self.intern_value(ty, kind))
    }

    pub(super) fn evaluate_variant_test(
        &mut self,
        subject: CheckedTemplateNodeId,
        variant: AnySymbolId,
        ty: TypeId,
    ) -> Result<ConstantValueId, TemplateEvaluationFailure> {
        let subject = self.evaluate_node(subject)?;
        let subject = self.observed_value(subject)?;

        let AnySymbolId::UnionVariant(variant) = variant else {
            panic!("checked variant test retains its union variant");
        };

        let ConstantValueKind::Union { variant: active, .. } = subject.kind() else {
            panic!("checked variant test observes a union value");
        };

        Ok(self.intern_value(ty, ConstantValueKind::Boolean(*active == variant)))
    }
}
