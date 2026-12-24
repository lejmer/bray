use bray_binder::{BindingQueryContext, SymbolQueryProvider};
use bray_bound_tree::{
    BoundExpression, BoundUnitKind, ConversionTarget, IndexTarget, OperatorTarget, SelectedCompoundAssignment,
    SelectedConversion, SelectedOperation,
};
use bray_checker::{CompilerKnownOperationEvidence, ImplementationSelectionEvidence};
use bray_diagnostics::DiagnosticBag;
use bray_symbols::{
    AnySymbolId, BorrowKind, CallableParameterSignature, CallableSignature, CallableSignatureQuery, CheckedConstraint,
    GenericArgument, GenericParameterSymbolId, ImplementationSelection, NamedTypeSymbolId, ReceiverMode,
    ReceiverParameterSignature, SymbolQueryRequest, TypeData, TypeId,
};

use super::super::Compilation;
use super::super::binder::{CompilationBindingContext, binding_query_error};
use super::super::implementation::{
    TypeValuedMemberResolution, callable_instance, implementation_callable_instance, implementation_fulfillments,
    implementation_requirement, selected_type_valued_member,
};
use crate::compilation::operation::OperationSubject;
use crate::compilation::{SemanticDataKind, SemanticQueryViolation};
use crate::fact::{CancellationToken, FactQueryError};

use super::model::{SemanticResolution, TraitOperation, TraitOperationCandidate};
use super::query::{expression_type, operation_contract_failure, symbol_contract_failure, unit_contract_failure};
use super::signature::operation_callable_type;

impl Compilation {
    pub(super) fn resolve_operator_operation(
        &self,
        key: &OperationSubject,
        binding_context: &CompilationBindingContext<'_>,
        unit: &bray_bound_tree::BoundUnit,
        types: &bray_bound_tree::CheckedExpressionTypes,
        cancellation: &CancellationToken,
        diagnostics: &mut DiagnosticBag,
    ) -> Result<Option<SemanticResolution>, FactQueryError> {
        let expression = unit.view().expression(key.expression()).ok_or_else(|| {
            operation_contract_failure(key, SemanticQueryViolation::Missing(SemanticDataKind::BoundExpression))
        })?;

        let (operator, operands) = match expression {
            BoundExpression::Unary(expression) => (expression.operator(), expression.operands()),
            BoundExpression::Binary(expression) => (expression.operator(), expression.operands()),
            BoundExpression::Assignment(expression) => {
                let Some(operator) = expression.operator().binary_operator() else {
                    return Ok(None);
                };

                (operator, expression.operands())
            }
            _ => return Ok(None),
        };

        let Some(role) = bray_checker::compiler_known_operation_role(expression, operator) else {
            return Ok(None);
        };

        let operand_types = operands
            .iter()
            .copied()
            .map(|operand| expression_type(types, operand))
            .collect::<Result<Vec<_>, _>>()?;

        let Some((subject, arguments)) = operand_types.split_first().map(|(subject, arguments)| (*subject, arguments))
        else {
            return Err(operation_contract_failure(
                key,
                SemanticQueryViolation::CountMismatch {
                    data: SemanticDataKind::Type,
                    expected: 1,
                    actual: 0,
                },
            ));
        };

        let context = self.checker_context_for(key.unit(), cancellation)?;

        let unary =
            matches!(expression, BoundExpression::Unary(_)) && !unit.view().is_negated_literal(key.expression());

        let built_in = |operand| bray_checker::built_in_operator_supported(&context, operand, operator, unary);

        // Operands of one scalar type apply the operator directly, even where a built-in implementation of its trait
        // exists, so its requirement is checked where it applies.
        if arguments.iter().all(|argument| *argument == subject) && built_in(subject) {
            return Ok(None);
        }

        // The implementations of an operator depend on the declarations that a target gate selects, so a gate has only the
        // built-in operators.
        if unit.key().kind() == BoundUnitKind::TargetGate {
            return self.select_operation(
                key,
                binding_context,
                unit,
                types,
                operands.iter().copied(),
                None,
                cancellation,
                diagnostics,
            );
        }

        let present = self.present_right_operand(binding_context, &context, unit, role, subject, arguments)?;
        let trait_arguments = present.as_ref().map_or(arguments, std::slice::from_ref);

        let candidate = self
            .trait_operation_candidate_data(
                binding_context,
                unit.key(),
                role,
                subject,
                trait_arguments,
                trait_arguments,
                arguments,
                TraitOperation::Operator(operator),
                cancellation,
                diagnostics,
            )?
            .map(TraitOperationCandidate::into_candidate);

        // Without an implementation, operands that all have the operator apply it directly. An operand that never
        // returns fits any other.
        let never = |operand| {
            self.available_compiler_known_symbols()
                .type_representation(binding_context.semantic_values(), operand)
                == Some(bray_compiler_known::RepresentationRole::Never)
        };

        if candidate.is_none()
            && std::iter::once(subject)
                .chain(arguments.iter().copied())
                .all(|operand| never(operand) || built_in(operand))
        {
            return Ok(None);
        }

        let resolution = self.select_operation(
            key,
            binding_context,
            unit,
            types,
            operands.iter().copied(),
            candidate,
            cancellation,
            diagnostics,
        )?;

        let Some(resolution) = resolution else {
            return Ok(None);
        };

        let BoundExpression::Assignment(_) = expression else {
            return Ok(Some(resolution));
        };

        let [destination, _] = operands else {
            return Err(operation_contract_failure(
                key,
                SemanticQueryViolation::CountMismatch {
                    data: SemanticDataKind::BoundExpression,
                    expected: 2,
                    actual: operands.len(),
                },
            ));
        };

        let assignment_type = expression_type(types, key.expression())?;

        let operation_type = resolution.result_type().expect("selected operator determines its result type");

        let Some(bray_bound_tree::SemanticSelection::Operation(SelectedOperation::Operator { target, .. })) =
            resolution.selection()
        else {
            return Err(operation_contract_failure(
                key,
                SemanticQueryViolation::Unsupported(SemanticDataKind::OperationSelection),
            ));
        };

        let selection = SelectedOperation::CompoundAssignment(SelectedCompoundAssignment::new(
            *target,
            operation_type,
            assignment_type,
        ));

        Ok(Some(SemanticResolution::new(
            key.expression(),
            assignment_type,
            [(*destination, operation_type)],
            Some(selection),
        )))
    }

    /// Returns the nullable type that the right operand of a comparison becomes before it is compared, when the left
    /// operand is a nullable value that can hold it. Both operands of the built-in comparison for a nullable type have
    /// the same type. Only a value that can be copied becomes present, because a comparison doesn't consume its
    /// operands.
    fn present_right_operand(
        &self,
        binding_context: &CompilationBindingContext<'_>,
        context: &crate::compilation::checker::CompilationCheckerContext<'_>,
        unit: &bray_bound_tree::BoundUnit,
        role: bray_compiler_known::CompilerKnownOperationRole,
        left: TypeId,
        arguments: &[TypeId],
    ) -> Result<Option<TypeId>, FactQueryError> {
        use bray_compiler_known::CompilerKnownOperationRole::{Comparison, Equality};

        let ([right], Equality | Comparison) = (arguments, role) else {
            return Ok(None);
        };

        let values = self.semantic_value_store()?;

        if !matches!(values.type_data(left), TypeData::Nullable(contained) if contained == right) {
            return Ok(None);
        }

        let semantic_context = bray_checker::semantic_unit_context(binding_context.symbols(), unit);
        let request = bray_checker::CheckerUnitView::new(unit, &semantic_context, context);

        let copyable = crate::compilation::checker::checker_result(bray_checker::type_is_copyable(request, *right))?;

        Ok(copyable.value().then_some(left))
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "compiler-known operation matching exposes the complete trait and callable shape"
    )]
    pub(super) fn trait_operation_candidate_data(
        &self,
        binding_context: &CompilationBindingContext<'_>,
        unit: &bray_bound_tree::BoundUnitKey,
        role: bray_compiler_known::CompilerKnownOperationRole,
        subject: TypeId,
        trait_arguments: &[TypeId],
        callable_parameters: &[TypeId],
        operand_types: &[TypeId],
        operation: TraitOperation,
        cancellation: &CancellationToken,
        diagnostics: &mut DiagnosticBag,
    ) -> Result<Option<TraitOperationCandidate>, FactQueryError> {
        let owner = binding_context
            .symbols()
            .symbol_for_key(unit.declared_owner())
            .ok_or_else(|| unit_contract_failure(unit, SemanticQueryViolation::Missing(SemanticDataKind::Symbol)))?;

        let contract = self
            .available_compiler_known_symbols()
            .operation_contract(role)
            .ok_or_else(|| {
                symbol_contract_failure(owner, SemanticQueryViolation::Missing(SemanticDataKind::OperationSelection))
            })?;

        let trait_symbol = binding_context
            .symbols()
            .trait_symbol(contract.trait_definition())
            .ok_or_else(|| {
                symbol_contract_failure(
                    contract.trait_definition().into(),
                    SemanticQueryViolation::Missing(SemanticDataKind::Symbol),
                )
            })?;

        let parameters = trait_symbol
            .generic_type_parameters()
            .iter()
            .copied()
            .map(GenericParameterSymbolId::Type)
            .collect::<Vec<_>>();

        if parameters.len() != trait_arguments.len() {
            return Err(symbol_contract_failure(
                owner,
                SemanticQueryViolation::CountMismatch {
                    data: SemanticDataKind::GenericSubstitution,
                    expected: parameters.len(),
                    actual: trait_arguments.len(),
                },
            ));
        }

        let requirement = implementation_requirement(
            binding_context.semantic_values(),
            subject,
            contract.trait_definition(),
            parameters,
            trait_arguments.iter().copied().map(GenericArgument::Type),
        )?;

        let Some(member) = contract.callable() else {
            return Err(symbol_contract_failure(
                contract.trait_definition().into(),
                SemanticQueryViolation::Missing(SemanticDataKind::Symbol),
            ));
        };

        let constraints = super::constraint::unit_generic_constraints(binding_context, unit, diagnostics)?;

        if super::access::is_constrained(&constraints, requirement) {
            return self.constrained_trait_operation_candidate(
                binding_context,
                role,
                subject,
                callable_parameters,
                operand_types,
                operation,
                contract,
                member,
                requirement,
                &constraints,
                diagnostics,
            );
        }

        let evidence = super::constraint::constraint_evidence(&constraints);

        let selected = self.implementation_selection_with_constraint_evidence(requirement, &evidence, cancellation)?;

        *diagnostics = diagnostics.merged(selected.diagnostics());

        let ImplementationSelection::Selected(witness) = selected.value() else {
            return Ok(None);
        };

        let instance = binding_context.semantic_values().implementation_instance_data(*witness);

        let fulfillments = implementation_fulfillments(binding_context, instance.definition())?;

        let operation_result_type = match operation {
            TraitOperation::Conversion(target) => Some(target),
            TraitOperation::Operator(_) | TraitOperation::Index(_) => self.operation_result_type(
                binding_context,
                contract,
                instance.substitution(),
                fulfillments.types,
                diagnostics,
            )?,
        };

        let Some(operation_result_type) = operation_result_type else {
            return Ok(None);
        };

        let result_type =
            self.operation_expression_result_type(binding_context, role, operation_result_type, member.into())?;

        let callable_result_type =
            self.operation_callable_result_type(binding_context, operation, operation_result_type)?;

        let trait_application = binding_context
            .semantic_values()
            .trait_application_data(requirement.trait_application());

        let member_instance = callable_instance(
            binding_context.semantic_values(),
            member.into(),
            [trait_application.substitution()],
        )?;

        let Some(fulfillment_instance) = implementation_callable_instance(
            binding_context,
            fulfillments.callables,
            member,
            trait_application.substitution(),
            instance.substitution(),
        )?
        else {
            return Ok(None);
        };

        let fulfillment_instance = fulfillment_instance.instance();

        let selected_operation = match operation {
            TraitOperation::Operator(operator) => SelectedOperation::Operator {
                target: OperatorTarget::Trait {
                    operator,
                    member: member_instance,
                    fulfillment: fulfillment_instance,
                    requirement,
                    witness: *witness,
                    // The callable takes its operands as the trait's arguments, which differ from the operand types
                    // only for a right operand that becomes present.
                    present_right: callable_parameters != operand_types,
                },
                result_type,
            },
            TraitOperation::Index(borrow_kind) => SelectedOperation::Index {
                target: IndexTarget::Custom {
                    borrow_kind,
                    member: member_instance,
                    fulfillment: fulfillment_instance,
                    requirement,
                    witness: *witness,
                },
                result_type,
            },
            TraitOperation::Conversion(target) => SelectedOperation::Conversion(SelectedConversion::new(
                subject,
                target,
                ConversionTarget::Trait {
                    member: member_instance,
                    fulfillment: fulfillment_instance,
                    requirement,
                    witness: *witness,
                },
            )),
        };

        let receiver_mode = match operation {
            TraitOperation::Conversion(_) => ReceiverMode::Consuming,
            TraitOperation::Operator(_) | TraitOperation::Index(BorrowKind::Shared) => ReceiverMode::Shared,
            TraitOperation::Index(BorrowKind::Mutable) => ReceiverMode::Mutable,
        };

        let signature = self.operation_signature(
            binding_context,
            member,
            subject,
            callable_parameters,
            callable_result_type,
            receiver_mode,
            diagnostics,
        )?;

        let evidence = CompilerKnownOperationEvidence::new(role, requirement, member_instance, signature);

        let key = binding_context
            .symbol_key(instance.definition().into_any())
            .map_err(binding_query_error)?
            .ok_or_else(|| {
                symbol_contract_failure(
                    instance.definition().into_any(),
                    SemanticQueryViolation::Missing(SemanticDataKind::Symbol),
                )
            })?;

        // The candidate and its implementation evidence own shared semantic identities.
        Ok(Some(TraitOperationCandidate {
            key: key.clone(),
            operation: selected_operation,
            operand_types: std::iter::once(subject).chain(operand_types.iter().copied()).collect(),
            implementation_selection: Some(ImplementationSelectionEvidence::new(requirement, selected.value().clone())),
            compiler_known_operation: evidence,
        }))
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "generic operation selection retains the exact static contract and callable shape"
    )]
    fn constrained_trait_operation_candidate(
        &self,
        binding_context: &CompilationBindingContext<'_>,
        role: bray_compiler_known::CompilerKnownOperationRole,
        subject: TypeId,
        callable_parameters: &[TypeId],
        operand_types: &[TypeId],
        operation: TraitOperation,
        contract: bray_symbols::CompilerKnownOperationContract,
        member: bray_symbols::TraitCallableMemberSymbolId,
        requirement: bray_symbols::ImplementationRequirementKey,
        constraints: &[CheckedConstraint],
        diagnostics: &mut DiagnosticBag,
    ) -> Result<Option<TraitOperationCandidate>, FactQueryError> {
        let application = binding_context
            .semantic_values()
            .trait_application_data(requirement.trait_application());

        let member_instance =
            callable_instance(binding_context.semantic_values(), member.into(), [application.substitution()])?;

        let operation_result_type = match operation {
            TraitOperation::Conversion(target) => target,
            TraitOperation::Operator(_) | TraitOperation::Index(_) => self
                .constrained_operation_result_type(
                    binding_context,
                    contract,
                    subject,
                    requirement.trait_application(),
                    constraints,
                    diagnostics,
                )?
                .ok_or_else(|| {
                    symbol_contract_failure(member.into(), SemanticQueryViolation::Missing(SemanticDataKind::Type))
                })?,
        };

        let result_type =
            self.operation_expression_result_type(binding_context, role, operation_result_type, member.into())?;

        let callable_result_type =
            self.operation_callable_result_type(binding_context, operation, operation_result_type)?;

        let selected_operation = match operation {
            TraitOperation::Operator(operator) => SelectedOperation::Operator {
                target: OperatorTarget::TraitConstraint {
                    operator,
                    member: member_instance,
                    requirement,
                    present_right: callable_parameters != operand_types,
                },
                result_type,
            },
            TraitOperation::Index(borrow_kind) => SelectedOperation::Index {
                target: IndexTarget::TraitConstraint { borrow_kind, member: member_instance, requirement },
                result_type,
            },
            TraitOperation::Conversion(target) => SelectedOperation::Conversion(SelectedConversion::new(
                subject,
                target,
                ConversionTarget::TraitConstraint { member: member_instance, requirement },
            )),
        };

        let receiver_mode = match operation {
            TraitOperation::Conversion(_) => ReceiverMode::Consuming,
            TraitOperation::Operator(_) | TraitOperation::Index(BorrowKind::Shared) => ReceiverMode::Shared,
            TraitOperation::Index(BorrowKind::Mutable) => ReceiverMode::Mutable,
        };

        let signature = self.operation_signature(
            binding_context,
            member,
            subject,
            callable_parameters,
            callable_result_type,
            receiver_mode,
            diagnostics,
        )?;

        let evidence = CompilerKnownOperationEvidence::new(role, requirement, member_instance, signature);

        let key = binding_context
            .symbol_key(member.into())
            .map_err(binding_query_error)?
            .ok_or_else(|| {
                symbol_contract_failure(member.into(), SemanticQueryViolation::Missing(SemanticDataKind::Symbol))
            })?;

        Ok(Some(TraitOperationCandidate {
            key: key.clone(),
            operation: selected_operation,
            operand_types: std::iter::once(subject).chain(operand_types.iter().copied()).collect(),
            implementation_selection: None,
            compiler_known_operation: evidence,
        }))
    }

    fn constrained_operation_result_type(
        &self,
        binding_context: &CompilationBindingContext<'_>,
        contract: bray_symbols::CompilerKnownOperationContract,
        subject: TypeId,
        application: bray_symbols::TraitApplicationId,
        constraints: &[CheckedConstraint],
        diagnostics: &mut DiagnosticBag,
    ) -> Result<Option<TypeId>, FactQueryError> {
        if let Some(member) = contract.result_type_member() {
            let projection = binding_context
                .semantic_values()
                .intern_type(TypeData::TypeValuedMemberProjection { subject, application, member })
                .map_err(FactQueryError::SemanticValueStore)?;

            let checker = crate::compilation::checker::CompilationCheckerContext::new(*binding_context)
                .with_type_constraints(constraints);

            return bray_checker::normalize_type_valued_members(&checker, projection, diagnostics)
                .map(Some)
                .map_err(FactQueryError::from);
        }

        if let Some(result) = contract.intern_fixed_callable_result(binding_context.semantic_values()) {
            return result.map(Some).map_err(FactQueryError::SemanticValueStore);
        }

        if contract.role() == bray_compiler_known::CompilerKnownOperationRole::Equality {
            return self
                .representation_type(
                    binding_context,
                    bray_compiler_known::RepresentationRole::ScalarBool,
                    contract.trait_definition().into(),
                )
                .map(Some);
        }

        Ok(None)
    }

    fn operation_result_type(
        &self,
        binding_context: &CompilationBindingContext<'_>,
        contract: bray_symbols::CompilerKnownOperationContract,
        substitution: bray_symbols::GenericSubstitutionId,
        fulfillments: &[bray_symbols::TraitTypeFulfillmentSymbolId],
        diagnostics: &mut DiagnosticBag,
    ) -> Result<Option<TypeId>, FactQueryError> {
        if let Some(member) = contract.result_type_member() {
            return match selected_type_valued_member(binding_context, substitution, fulfillments, member, diagnostics)?
            {
                TypeValuedMemberResolution::Resolved(ty) => Ok(Some(ty)),
                TypeValuedMemberResolution::Invalid | TypeValuedMemberResolution::Deferred => Ok(None),
            };
        }

        if let Some(result) = contract.intern_fixed_callable_result(binding_context.semantic_values()) {
            return result.map(Some).map_err(FactQueryError::SemanticValueStore);
        }

        if contract.role() == bray_compiler_known::CompilerKnownOperationRole::Equality {
            return self
                .representation_type(
                    binding_context,
                    bray_compiler_known::RepresentationRole::ScalarBool,
                    contract.trait_definition().into(),
                )
                .map(Some);
        }

        Ok(None)
    }

    fn representation_type(
        &self,
        binding_context: &CompilationBindingContext<'_>,
        role: bray_compiler_known::RepresentationRole,
        subject: AnySymbolId,
    ) -> Result<TypeId, FactQueryError> {
        let definition = self
            .available_compiler_known_symbols()
            .representation_symbol::<bray_symbols::StructSymbolId>(role)
            .ok_or_else(|| symbol_contract_failure(subject, SemanticQueryViolation::Missing(SemanticDataKind::Type)))?;

        super::super::substitution::named_type(binding_context.semantic_values(), NamedTypeSymbolId::Struct(definition))
    }

    fn operation_expression_result_type(
        &self,
        binding_context: &CompilationBindingContext<'_>,
        role: bray_compiler_known::CompilerKnownOperationRole,
        callable_result: TypeId,
        subject: AnySymbolId,
    ) -> Result<TypeId, FactQueryError> {
        if role == bray_compiler_known::CompilerKnownOperationRole::Comparison {
            return self.representation_type(
                binding_context,
                bray_compiler_known::RepresentationRole::ScalarBool,
                subject,
            );
        }

        Ok(callable_result)
    }

    fn operation_callable_result_type(
        &self,
        binding_context: &CompilationBindingContext<'_>,
        operation: TraitOperation,
        result: TypeId,
    ) -> Result<TypeId, FactQueryError> {
        let TraitOperation::Index(kind) = operation else {
            return Ok(result);
        };

        binding_context
            .semantic_values()
            .intern_type(TypeData::Borrow { kind, target: result })
            .map_err(FactQueryError::SemanticValueStore)
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "an operation signature combines the trait member with the selected receiver, parameters, result and receiver mode"
    )]
    fn operation_signature(
        &self,
        binding_context: &CompilationBindingContext<'_>,
        member: bray_symbols::TraitCallableMemberSymbolId,
        receiver: TypeId,
        parameters: &[TypeId],
        result: TypeId,
        receiver_mode: ReceiverMode,
        diagnostics: &mut DiagnosticBag,
    ) -> Result<CallableSignature, FactQueryError> {
        let template = binding_context
            .resolve_symbol_query(SymbolQueryRequest::<CallableSignatureQuery>::new(member.into()))
            .map_err(binding_query_error)?;

        *diagnostics = diagnostics.merged(template.diagnostics());

        let receiver_parameter = template
            .value()
            .receiver()
            .ok_or_else(|| {
                symbol_contract_failure(
                    member.into(),
                    SemanticQueryViolation::Missing(SemanticDataKind::CallableSignature),
                )
            })?
            .parameter();

        if template.value().parameters().len() != parameters.len() {
            return Err(symbol_contract_failure(
                member.into(),
                SemanticQueryViolation::CountMismatch {
                    data: SemanticDataKind::CallableSignature,
                    expected: template.value().parameters().len(),
                    actual: parameters.len(),
                },
            ));
        }

        let callable_type = operation_callable_type(
            binding_context.semantic_values(),
            template.value().callable_type(),
            parameters,
            result,
            member.into(),
        )?;

        let parameters = template
            .value()
            .parameters()
            .iter()
            .copied()
            .zip(parameters.iter().copied())
            .map(|(parameter, ty)| CallableParameterSignature::new(parameter, ty));

        Ok(CallableSignature::new(
            callable_type,
            Some(ReceiverParameterSignature::new(receiver_parameter, receiver, receiver_mode)),
            parameters,
            result,
        )
        .with_invocation(template.value().invocation()))
    }
}
