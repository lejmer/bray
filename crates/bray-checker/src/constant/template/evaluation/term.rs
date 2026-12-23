use crate::constant::operator::binary_operator;
use bray_compiler_known::IntegerRepresentation;
use bray_symbols::{
    AnyConstantDefinitionId, AnySymbolId, ConstantBinaryOperation, ConstantInstanceKey, ConstantProjection,
    ConstantProjectionKind, ConstantTermData, ConstantTermId, ConstantValueId, ConstantValueKind,
    ImplementationInstanceId, TargetSizedIntegerType, TypeData, TypeId,
};

use super::evaluator::TemplateEvaluator;
use super::support::{TemplateEvaluationFailure, integer_index, operation_failure};
use crate::CheckerRequestContext;
use crate::constant::ConstantReferenceResolution;
use crate::constant::call::ConstantCallRequest;
use crate::constant::diagnostic::{ConstantDiagnostic, ConstantLimitKind, diagnostic_operation};
use crate::constant::integer::fits_integer_representation;
use crate::constant::operation::fold_binary;
use crate::execution_guarantees::{ExecutionCondition, ExecutionConditionKind, ValueName};

impl<C> TemplateEvaluator<'_, C>
where
    C: CheckerRequestContext + ?Sized,
{
    pub(in crate::constant::template::evaluation) fn evaluate_typed_term(
        &mut self,
        term: ConstantTermId,
        ty: TypeId,
    ) -> Result<ConstantValueId, TemplateEvaluationFailure> {
        let value = self.evaluate_term(term, ty)?;
        let values = self.context.semantic_values();
        let data = values.constant_value_data(value);

        let Some(role) = crate::representation::type_representation_for_context(self.context, ty)
            .filter(|role| role.integer_representation().is_some())
        else {
            return Ok(value);
        };

        // The error of an invalid term is already reported.
        if matches!(data.kind(), ConstantValueKind::Error) {
            return Err(TemplateEvaluationFailure::Diagnosed);
        }

        let kind = crate::constant::conversion::convert_scalar(data.kind(), role, || {
            self.budget.pointer_width_bits(self.context)
        })
        .map_err(|error| self.conversion_failure(error, ty))?;

        Ok(self.intern_value(ty, kind))
    }

    /// Returns the implementation choices that a call saved and those around it, in lookup priority order.
    fn witnesses(&self, saved: &[ImplementationInstanceId]) -> Vec<ImplementationInstanceId> {
        saved.iter().chain(self.implementation_witnesses).copied().collect()
    }

    fn evaluate_predicate(
        &mut self,
        predicate: bray_symbols::PredicateInstanceData,
        arguments: &[ConstantTermId],
        ty: TypeId,
    ) -> Result<ConstantValueId, TemplateEvaluationFailure> {
        let witnesses = self.witnesses(&[]);

        let Some((predicate, implementation)) = self.select_predicate(predicate, &witnesses)? else {
            return Ok(super::support::recovery_value(self.context.semantic_values(), ty));
        };

        self.evaluate_invocation(
            crate::ConstantCallTarget::Predicate(predicate),
            implementation,
            &[],
            arguments,
            ty,
        )
    }

    fn evaluate_invocation(
        &mut self,
        target: crate::ConstantCallTarget,
        implementation: Option<ImplementationInstanceId>,
        witnesses: &[ImplementationInstanceId],
        arguments: &[ConstantTermId],
        recovery_type: TypeId,
    ) -> Result<ConstantValueId, TemplateEvaluationFailure> {
        let witnesses = self.witnesses(witnesses);

        let contract = self
            .resolver
            .contract(&target, implementation, &witnesses)
            .map_err(|error| self.record_query_failure(error))?;

        self.diagnostics.add_range(contract.diagnostics().iter().cloned());

        let Some(contract) = contract.value() else {
            return Ok(super::support::recovery_value(self.context.semantic_values(), recovery_type));
        };

        assert_eq!(
            arguments.len(),
            contract.inputs().len(),
            "checked constant term retains its selected argument mapping"
        );

        let arguments = arguments
            .iter()
            .zip(contract.inputs())
            .map(|(argument, ty)| self.evaluate_term(*argument, *ty))
            .collect::<Result<Vec<_>, _>>()?;

        let limits = self.budget.remaining_limits(self.limits).nested_call().ok_or_else(|| {
            TemplateEvaluationFailure::Diagnostic(ConstantDiagnostic::limit(ConstantLimitKind::EvaluationSteps, 1, 0))
        })?;

        let request = ConstantCallRequest::new(target, implementation, arguments, contract.result(), limits)
            .with_implementation_witnesses(witnesses);

        self.resolve_call(&request, contract.result())
    }

    pub(super) fn evaluate_requirements(
        &mut self,
        request: &ConstantCallRequest,
        requirements: &[bray_symbols::PredicateSemanticSummary],
    ) -> Result<bool, TemplateEvaluationFailure> {
        if requirements.is_empty() {
            return Ok(true);
        }

        let values = self.context.semantic_values();

        let boolean = crate::representation::representation_type_for_context(
            self.context,
            bray_compiler_known::RepresentationRole::ScalarBool,
        );

        // A requirement observes the values that mutable borrows lead to.
        let observed = match self.memory {
            Some(_) => {
                let memory = self.caller_memory();

                self.arguments.iter().map(|argument| memory.observed(*argument)).collect()
            }
            None => self.arguments.to_vec(),
        };

        let arguments = constant_arguments(values, &observed);

        for (index, requirement) in requirements.iter().enumerate() {
            let established = if requirement.domain() == bray_symbols::PredicateDomain::Value {
                let template = self
                    .resolver
                    .requirement_template(request.target(), index)
                    .map_err(|error| self.record_query_failure(error))?;

                self.diagnostics.add_range(template.diagnostics().iter().cloned());

                if self.diagnostics.has_errors() {
                    return Ok(false);
                }

                let template = template
                    .value()
                    .as_ref()
                    .expect("admitted ordinary requirement retains its complete checked graph");

                let mut evaluator = TemplateEvaluator::new(
                    self.context,
                    Some(template),
                    self.substitution,
                    self.resolver,
                    self.limits,
                    self.budget,
                );

                evaluator.selected_implementation = self.selected_implementation;
                evaluator.implementation_witnesses = self.implementation_witnesses;
                evaluator.contextual_self = self.contextual_self;
                evaluator.arguments = &observed;

                let result = evaluator.evaluate_generic_inputs().and_then(|()| {
                    evaluator.evaluate_result(bray_bound_tree::CheckedTemplateKind::CallableContract, boolean)
                });

                self.diagnostics.add_range(evaluator.diagnostics);
                self.upstream_failure = evaluator.upstream_failure;

                let value = result?;

                if self.diagnostics.has_errors() {
                    return Ok(false);
                }

                match values.constant_value_data(value).kind() {
                    ConstantValueKind::Boolean(value) => *value,
                    value => {
                        panic!("checked constant requirement produces a Boolean, got {value:?}")
                    }
                }
            } else if request.has_checked_caller() {
                true
            } else if let Some(term) = requirement.condition() {
                self.budget.try_charge_step().map_err(TemplateEvaluationFailure::Diagnostic)?;

                let term = self.substitute_term(term);

                let condition = crate::execution_condition_from_type_term(values, term, 0)
                    .expect("checked compiler-only requirement has portable predicate meaning");

                requirement_is_proved(&arguments, &condition)
            } else {
                false
            };

            if !established {
                return Err(TemplateEvaluationFailure::Diagnostic(ConstantDiagnostic::Precondition {
                    index,
                }));
            }
        }

        Ok(true)
    }

    pub(super) fn evaluate_term(
        &mut self,
        term: ConstantTermId,
        ty: TypeId,
    ) -> Result<ConstantValueId, TemplateEvaluationFailure> {
        evaluate_term(self, term, ty)
    }
}

pub(super) fn evaluate_term<C>(
    evaluator: &mut TemplateEvaluator<'_, C>,
    term: ConstantTermId,
    ty: TypeId,
) -> Result<ConstantValueId, TemplateEvaluationFailure>
where
    C: CheckerRequestContext + ?Sized,
{
    evaluator.observe_cancellation()?;

    evaluator
        .budget
        .try_charge_step()
        .map_err(TemplateEvaluationFailure::Diagnostic)?;

    let data = evaluator.context.semantic_values().constant_term_data(term);

    match data {
        ConstantTermData::Typed { term, ty } => {
            let ty = evaluator.instantiate_type(*ty)?;

            evaluator.evaluate_term(*term, ty)
        }
        ConstantTermData::Value(value) => Ok(*value),
        ConstantTermData::Unary { operation, operand } => {
            let operand = evaluator.evaluate_term(*operand, ty)?;

            evaluator.evaluate_unary(*operation, operand, ty)
        }
        ConstantTermData::Binary { operation, left, right } => {
            let left = evaluator.evaluate_term(*left, ty)?;

            if decides(*operation, evaluator.context.semantic_values().constant_value_data(left).kind()) {
                return Ok(left);
            }

            let right = evaluator.evaluate_term(*right, ty)?;

            let left = evaluator.context.semantic_values().constant_value_data(left);

            let right = evaluator.context.semantic_values().constant_value_data(right);

            let kind = fold_binary(
                binary_operator(*operation),
                left.kind(),
                right.kind(),
                evaluator.limits.integer_bits(),
            )
            .map_err(|error| operation_failure(diagnostic_operation(binary_operator(*operation)), error))?;

            Ok(evaluator.intern_value(ty, kind))
        }
        ConstantTermData::Conversion { operand, target } => {
            let operand = evaluator.evaluate_term(*operand, ty)?;
            let target = evaluator.instantiate_type(*target)?;

            evaluator.evaluate_conversion(operand, target)
        }
        ConstantTermData::VariantTest { subject, variant } => {
            let subject = evaluator.evaluate_term(*subject, ty)?;

            let value = evaluator.context.semantic_values().constant_value_data(subject);

            let ConstantValueKind::Union { variant: active, .. } = value.kind() else {
                panic!("checked variant test must observe a union value");
            };

            Ok(evaluator.intern_value(ty, ConstantValueKind::Boolean(active == variant)))
        }
        ConstantTermData::NullablePresent(value) => {
            let contained = match evaluator.context.semantic_values().type_data(ty) {
                TypeData::Nullable(contained) => *contained,
                _ => ty,
            };

            let value = evaluator.evaluate_term(*value, contained)?;

            Ok(evaluator.intern_value(ty, ConstantValueKind::NullablePresent(value)))
        }
        ConstantTermData::Tuple(values) => {
            let types = match evaluator.context.semantic_values().type_data(ty) {
                TypeData::Tuple(types) => types.as_ref(),
                _ => &[],
            };

            let values = values
                .iter()
                .enumerate()
                .map(|(index, value)| evaluator.evaluate_term(*value, types.get(index).copied().unwrap_or(ty)))
                .collect::<Result<Vec<_>, _>>()?;

            evaluator
                .budget
                .try_charge_elements(values.len())
                .map_err(TemplateEvaluationFailure::Diagnostic)?;

            Ok(evaluator.intern_value(ty, ConstantValueKind::Tuple(values.into())))
        }
        ConstantTermData::RepeatedArray { value, count } => evaluate_repeated_array(evaluator, *value, *count, ty),
        ConstantTermData::Array(values) => {
            let element = match evaluator.context.semantic_values().type_data(ty) {
                TypeData::Array { element, .. } => *element,
                _ => ty,
            };

            let values = values
                .iter()
                .map(|value| evaluator.evaluate_term(*value, element))
                .collect::<Result<Vec<_>, _>>()?;

            evaluator
                .budget
                .try_charge_elements(values.len())
                .map_err(TemplateEvaluationFailure::Diagnostic)?;

            Ok(evaluator.intern_value(ty, ConstantValueKind::Array(values.into())))
        }
        ConstantTermData::Product(fields) => {
            let fields = evaluate_fields(evaluator, fields, ty)?;

            evaluator
                .budget
                .try_charge_elements(fields.len())
                .map_err(TemplateEvaluationFailure::Diagnostic)?;

            Ok(evaluator.intern_value(ty, ConstantValueKind::Product(fields.into())))
        }
        ConstantTermData::Union { variant, fields } => {
            let fields = evaluate_fields(evaluator, fields, ty)?;

            evaluator
                .budget
                .try_charge_elements(fields.len())
                .map_err(TemplateEvaluationFailure::Diagnostic)?;

            Ok(evaluator.intern_value(ty, ConstantValueKind::Union { variant: *variant, fields: fields.into() }))
        }
        ConstantTermData::TraitConstant { .. } | ConstantTermData::DefinitionApplication { .. } => {
            evaluate_constant_reference(evaluator, term, ty)
        }
        ConstantTermData::Code(code) => {
            evaluator.evaluate_invocation(crate::ConstantCallTarget::Code(*code), None, &[], &[], ty)
        }
        ConstantTermData::Call {
            callable,
            implementation,
            arguments,
            implementation_witnesses,
        } => {
            let mut callable = *evaluator.context.semantic_values().callable_instance_data(*callable);
            let mut selected = implementation.and_then(bray_symbols::CallImplementation::selected);

            if let Some(requirement) = implementation.and_then(bray_symbols::CallImplementation::required) {
                let witnesses = evaluator.witnesses(implementation_witnesses);

                let (function, witness) = evaluator.select_callable(callable, requirement, &witnesses)?;

                callable = function;
                selected = Some(witness);
            }

            evaluator.evaluate_invocation(
                crate::ConstantCallTarget::Declaration(callable),
                selected,
                implementation_witnesses,
                arguments,
                ty,
            )
        }
        ConstantTermData::DefaultValue {
            provider,
            substitution,
            implementation,
            implementation_witnesses,
            arguments,
        } => {
            let selected = match implementation {
                Some(bray_symbols::CallImplementation::Selected(implementation)) => Some(*implementation),
                Some(bray_symbols::CallImplementation::Required(requirement)) => {
                    let witnesses = evaluator.witnesses(implementation_witnesses);

                    Some(evaluator.select_implementation(*requirement, &witnesses)?)
                }
                None => None,
            };

            evaluator.evaluate_invocation(
                crate::ConstantCallTarget::Default(*provider, *substitution),
                selected,
                implementation_witnesses,
                arguments,
                ty,
            )
        }
        ConstantTermData::PredicateCall { predicate, arguments } => {
            evaluator.evaluate_predicate(*predicate, arguments, ty)
        }
        ConstantTermData::Projection(projection) => evaluate_projection(evaluator, projection, ty),
        ConstantTermData::Every { position, ty: position_type, start, end, condition } => {
            evaluator.evaluate_every((*position, *position_type), (*start, *end), *condition, ty)
        }
        ConstantTermData::Position { position, .. } => Ok(*evaluator
            .positions
            .get(position)
            .unwrap_or_else(|| panic!("{term:?} is outside of the condition that names its integer"))),
        ConstantTermData::Unnamed { .. } => panic!("no expression names {term:?}, which only a proof reads"),
        ConstantTermData::IntegerLiteral { ty: integer_type, value } => {
            let representation = match integer_type {
                TargetSizedIntegerType::Isize => IntegerRepresentation::TargetSigned,
                TargetSizedIntegerType::Usize => IntegerRepresentation::TargetUnsigned,
            };

            if !fits_integer_representation(value, representation, || {
                evaluator.budget.pointer_width_bits(evaluator.context)
            }) {
                return Err(TemplateEvaluationFailure::Diagnostic(ConstantDiagnostic::Literal(
                    crate::ConstantLiteralError::NotRepresentable,
                )));
            }

            Ok(evaluator.intern_value(ty, ConstantValueKind::Integer(value.clone())))
        }
        ConstantTermData::CallableArgument(ordinal) => Ok(ordinal
            .to_index()
            .and_then(|index| evaluator.arguments.get(index))
            .copied()
            .unwrap_or_else(|| panic!("constant callable argument {ordinal:?} must exist in the application"))),
        ConstantTermData::Parameter(_) | ConstantTermData::TargetProperty(_) => {
            panic!("constant term must be closed before evaluation, term: {term:?}, type: {ty:?}")
        }
    }
}

/// Evaluates an array of type `ty` that holds the same value `count` times.
fn evaluate_repeated_array<C>(
    evaluator: &mut TemplateEvaluator<'_, C>,
    value: ConstantTermId,
    count: ConstantTermId,
    ty: TypeId,
) -> Result<ConstantValueId, TemplateEvaluationFailure>
where
    C: CheckerRequestContext + ?Sized,
{
    let data = evaluator.context.semantic_values().type_data(ty);

    let TypeData::Array { element, .. } = data else {
        panic!("checked repeated-array term retains its array type");
    };

    let value = evaluator.evaluate_term(value, *element)?;

    let usize_type = crate::representation::representation_type_for_context(
        evaluator.context,
        bray_compiler_known::RepresentationRole::ScalarUsize,
    );

    let count = evaluator.evaluate_term(count, usize_type)?;

    let count = evaluator.context.semantic_values().constant_value_data(count);

    let count =
        super::support::integer_index(count.kind()).expect("checked repeated-array count retains its usize value");

    evaluator.repeat_array_value(value, count, ty)
}

/// Evaluates the fields of a value of type `owner`. Each field has its own type.
fn evaluate_fields<C, F>(
    evaluator: &mut TemplateEvaluator<'_, C>,
    fields: &[(F, ConstantTermId)],
    owner: TypeId,
) -> Result<Vec<(F, ConstantValueId)>, TemplateEvaluationFailure>
where
    C: CheckerRequestContext + ?Sized,
    F: Copy + Into<AnySymbolId>,
{
    let context = evaluator.context;

    let TypeData::Named { substitution, .. } = *context.semantic_values().type_data(owner) else {
        // The value is an operand, and only its parts are used.
        return fields
            .iter()
            .map(|(field, term)| Ok((*field, evaluator.evaluate_term(*term, owner)?)))
            .collect();
    };

    fields
        .iter()
        .map(|(field, term)| {
            let declared = context
                .storage_declaration_type((*field).into())
                .map_err(|error| evaluator.record_query_failure(error))?;

            let ty = crate::constant::checked_substituted_type(context, declared.value(), substitution)
                .map_err(|error| evaluator.record_query_failure(error))?;

            let ty = ty.value().expect("a checked construction has fields with valid types");

            Ok((*field, evaluator.evaluate_term(*term, ty)?))
        })
        .collect()
}

/// Whether the left operand of `&&` or `||` decides the result, so that the right one isn't evaluated.
pub(super) const fn decides(operation: ConstantBinaryOperation, left: &ConstantValueKind) -> bool {
    matches!(
        (operation, left),
        (ConstantBinaryOperation::LogicalAnd, ConstantValueKind::Boolean(false))
            | (ConstantBinaryOperation::LogicalOr, ConstantValueKind::Boolean(true))
    )
}

fn evaluate_projection<C>(
    evaluator: &mut TemplateEvaluator<'_, C>,
    projection: &ConstantProjection,
    ty: TypeId,
) -> Result<ConstantValueId, TemplateEvaluationFailure>
where
    C: CheckerRequestContext + ?Sized,
{
    let subject = evaluator.evaluate_term(projection.subject(), ty)?;

    let subject = evaluator.context.semantic_values().constant_value_data(subject);

    let value = match (subject.kind(), projection.kind()) {
        (ConstantValueKind::Tuple(elements), ConstantProjectionKind::TupleElement(ordinal)) => {
            ordinal.to_index().and_then(|index| elements.get(index)).copied()
        }
        (ConstantValueKind::Array(elements), ConstantProjectionKind::ArrayElementOrdinal(index)) => {
            index.to_index().and_then(|index| elements.get(index)).copied()
        }
        (ConstantValueKind::Array(elements), ConstantProjectionKind::ArrayElement(index)) => {
            let index = evaluator.evaluate_term(index, ty)?;

            let index = evaluator.context.semantic_values().constant_value_data(index);

            integer_index(index.kind()).and_then(|index| elements.get(index)).copied()
        }
        (ConstantValueKind::Array(elements), ConstantProjectionKind::ArraySlice { lower, upper }) => {
            let mut bounds = [None, None];

            for (destination, bound) in bounds.iter_mut().zip([lower, upper]) {
                if let Some(bound) = bound {
                    let bound = evaluator.evaluate_term(bound, ty)?;

                    let bound = evaluator.context.semantic_values().constant_value_data(bound);

                    *destination = Some(integer_index(bound.kind()).ok_or_else(|| {
                        TemplateEvaluationFailure::invalid_expression(
                            bray_diagnostics::DiagnosticExpressionCategory::Indexing,
                        )
                    })?);
                }
            }

            let elements = crate::constant::array::slice_elements(elements, bounds[0], bounds[1]).ok_or_else(|| {
                TemplateEvaluationFailure::invalid_expression(bray_diagnostics::DiagnosticExpressionCategory::Indexing)
            })?;

            evaluator
                .budget
                .try_charge_elements(elements.len())
                .map_err(TemplateEvaluationFailure::Diagnostic)?;

            return Ok(evaluator.intern_value(ty, ConstantValueKind::array(elements.iter().copied())));
        }
        (ConstantValueKind::Product(fields), ConstantProjectionKind::ProductField(field)) => {
            fields.iter().find(|entry| entry.0 == field).map(|entry| entry.1)
        }
        (ConstantValueKind::Union { fields, .. }, ConstantProjectionKind::UnionPayloadField { field, .. }) => {
            fields.iter().find(|entry| entry.0 == field).map(|entry| entry.1)
        }
        (ConstantValueKind::NullablePresent(value), ConstantProjectionKind::NullableValue) => Some(*value),
        _ => None,
    };

    value.ok_or_else(|| {
        TemplateEvaluationFailure::invalid_expression(match projection.kind() {
            ConstantProjectionKind::ArrayElement(_) | ConstantProjectionKind::ArraySlice { .. } => {
                bray_diagnostics::DiagnosticExpressionCategory::Indexing
            }
            _ => bray_diagnostics::DiagnosticExpressionCategory::MemberAccess,
        })
    })
}

fn evaluate_constant_reference<C: CheckerRequestContext + ?Sized>(
    evaluator: &mut TemplateEvaluator<'_, C>,
    reference: ConstantTermId,
    ty: TypeId,
) -> Result<ConstantValueId, TemplateEvaluationFailure> {
    let data = evaluator.context.semantic_values().constant_term_data(reference);

    let result = match data {
        ConstantTermData::TraitConstant { requirement, member } => {
            evaluator.resolver.resolve_trait_constant(*requirement, *member, None)
        }
        ConstantTermData::DefinitionApplication { definition, substitution, selected_implementation } => {
            let witness = selected_implementation.or_else(|| {
                matches!(definition, AnyConstantDefinitionId::TraitMember(_))
                    .then_some(evaluator.selected_implementation)
                    .flatten()
            });

            evaluator
                .resolver
                .resolve_constant(ConstantInstanceKey::new(*definition, *substitution, witness))
        }
        _ => unreachable!("constant reference evaluation receives a selected declaration or trait member"),
    }
    .map_err(|error| evaluator.record_query_failure(error))?;

    evaluate_reference_result(evaluator, reference, result, ty)
}

fn evaluate_reference_result<C: CheckerRequestContext + ?Sized>(
    evaluator: &mut TemplateEvaluator<'_, C>,
    reference: ConstantTermId,
    result: bray_diagnostics::DiagnosticResult<ConstantReferenceResolution>,
    ty: TypeId,
) -> Result<ConstantValueId, TemplateEvaluationFailure> {
    evaluator.diagnostics = evaluator.diagnostics.merged(result.diagnostics());

    if evaluator.diagnostics.has_errors() {
        return Err(TemplateEvaluationFailure::Diagnosed);
    }

    match result.value() {
        ConstantReferenceResolution::Value(value) => Ok(*value),
        ConstantReferenceResolution::Evaluated(result) => {
            evaluator
                .budget
                .try_charge_usage(result.usage())
                .map_err(TemplateEvaluationFailure::Diagnostic)?;

            Ok(result.value())
        }
        ConstantReferenceResolution::Term(term) => {
            assert_ne!(
                *term,
                reference,
                "closed constant reference must make evaluation progress: {:?}",
                evaluator.context.semantic_values().constant_term_data(reference)
            );

            evaluator.evaluate_term(*term, ty)
        }
        ConstantReferenceResolution::Cycle { definition } => {
            Err(TemplateEvaluationFailure::Diagnostic(ConstantDiagnostic::Cycle {
                definition: *definition,
            }))
        }
        ConstantReferenceResolution::Invalid => panic!(
            "checked constant reference must resolve: {:?}",
            evaluator.context.semantic_values().constant_term_data(reference),
        ),
    }
}

/// Names the constant call arguments by their receiver-first position.
fn constant_arguments(
    values: &bray_symbols::SemanticValueStore,
    arguments: &[ConstantValueId],
) -> std::collections::BTreeMap<ValueName, ExecutionCondition> {
    arguments
        .iter()
        .enumerate()
        .map(|(index, value)| {
            (
                ValueName::argument(bray_symbols::SymbolOrdinal::new(
                    u32::try_from(index).expect("constant call argument index fits its signature"),
                )),
                ExecutionCondition::from_constant(values, *value),
            )
        })
        .collect()
}

/// Whether a requirement holds from the constant arguments alone, with no assumptions.
fn requirement_is_proved(
    arguments: &std::collections::BTreeMap<ValueName, ExecutionCondition>,
    required: &ExecutionCondition,
) -> bool {
    let condition = required.substitute(
        &|input| {
            input
                .value_in(arguments)
                .or_else(|| {
                    input
                        .constant_term()
                        .map(|_| ExecutionCondition::new(ExecutionConditionKind::Input(input.clone())))
                })
                .or_else(|| match input.reference() {
                    Some(bray_bound_tree::BoundReferenceTarget::Surface(
                        bray_symbols::AnySymbolId::GenericConstParameter(_),
                    )) => {
                        // Generic substitution has already mapped this immutable compile-time input into the caller.
                        Some(ExecutionCondition::new(ExecutionConditionKind::Input(input.clone())))
                    }
                    _ => None,
                })
                .unwrap_or_else(ExecutionCondition::unknown)
        },
        &ExecutionCondition::unknown(),
    );

    condition.prove(&std::collections::BTreeSet::new()) == Some(true)
}
