use bray_bound_tree::{
    BoundControlTransferKind, BoundExpression, BoundExpressionId, BoundPatternMode, BoundReferenceTarget,
    BoundStructuredExpressionKind, OperatorTarget, SelectedOperation, SemanticSelection, StorageAccessId,
    StorageAccessPurpose, StorageIdentity, StorageValueConsumptionPhase,
};
use bray_compiler_known::RepresentationRole;
use bray_symbols::BorrowKind;

use super::super::plan::{PlanError, Planner, missing_node};
use super::access::MemberStorage;
use crate::CheckerRequestContext;
use crate::representation::type_representation;

impl<C> Planner<'_, C>
where
    C: CheckerRequestContext + ?Sized,
{
    pub(in crate::storage) fn plan_expression(
        &mut self,
        id: BoundExpressionId,
        purpose: Option<StorageAccessPurpose>,
    ) -> Result<StorageAccessId, PlanError<C::UpstreamError>> {
        self.check_cancellation()?;

        if let Some(access) = self.expression_accesses.get(&id).copied() {
            self.record_purpose(id, purpose, access)?;

            return Ok(access);
        }

        // The immutable node is cloned so recursive planning can mutably advance task-local state.
        let expression = self.request.view().expression(id).unwrap_or_else(|| missing_node(id)).clone();

        // Reserve result storage before visiting transfers from its nested paths.
        if expression.has_result_region() {
            let access = self.temporary_access(id)?;

            self.plan_value_slot(id, access, None)?;
        }

        let access = match &expression {
            _ if let Some(SemanticSelection::StaticReference(selection)) = self.selections.expression(id) => {
                self.static_access(id, selection)?
            }
            _ if self.selections.expression(id).is_some_and(SemanticSelection::stages_inputs) => {
                let selection = self.selections.expression(id).expect("staged evaluation retains its selection");

                self.plan_selected_inputs(id, selection)?;

                self.temporary_access(id)?
            }
            BoundExpression::Name(name) => self.reference_access(id, name.target())?,
            BoundExpression::PatternReference(reference) => {
                let target = match self.selections.expression(id) {
                    Some(SemanticSelection::Reference(target)) => *target,
                    Some(_) | None => BoundReferenceTarget::Local(reference.binding().into()),
                };

                self.reference_access(id, target)?
            }
            BoundExpression::Assignment(assignment) => {
                self.plan_assignment(id, assignment.operator(), assignment.operands())?
            }
            BoundExpression::Unary(expression) => self.plan_operator(id, expression.operands())?,
            BoundExpression::Binary(expression) => self.plan_operator(id, expression.operands())?,
            BoundExpression::MemberAccess(member) => {
                if self
                    .request
                    .view()
                    .is_compile_time_qualifier(member.receiver(), Some(self.selections))
                {
                    self.temporary_access(id)?
                } else {
                    let receiver = self.plan_expression(member.receiver(), None)?;
                    let projection = self.member_projection(id, member.selector())?;
                    let projects = matches!(projection, MemberStorage::Projection(_));
                    let access = self.member_access(id, receiver, projection)?;

                    self.record_purpose(id, Some(StorageAccessPurpose::Member), access)?;

                    if !projects {
                        self.consume_expression_value(
                            id.into(),
                            StorageValueConsumptionPhase::Completion,
                            member.receiver(),
                            StorageAccessPurpose::Read,
                        );
                    }

                    access
                }
            }
            BoundExpression::TraitQualifiedMember(member) => {
                if self
                    .request
                    .view()
                    .is_compile_time_qualifier(member.receiver(), Some(self.selections))
                {
                    self.temporary_access(id)?
                } else {
                    let receiver = self.plan_expression(member.receiver(), None)?;
                    let projection = self.selected_member_projection(id)?;
                    let projects = matches!(projection, MemberStorage::Projection(_));
                    let access = self.member_access(id, receiver, projection)?;

                    self.record_purpose(id, Some(StorageAccessPurpose::Member), access)?;

                    if !projects {
                        self.consume_expression_value(
                            id.into(),
                            StorageValueConsumptionPhase::Completion,
                            member.receiver(),
                            StorageAccessPurpose::Read,
                        );
                    }

                    access
                }
            }
            BoundExpression::Structured(structured) if structured.kind() == BoundStructuredExpressionKind::With => {
                self.plan_scoped_use(id, structured)?
            }
            BoundExpression::Structured(structured) => {
                if matches!(
                    structured.kind(),
                    BoundStructuredExpressionKind::PatternTest | BoundStructuredExpressionKind::PatternBinding
                ) {
                    let [subject] = structured.operands() else {
                        panic!(
                            "Storage-planning inputs or constructed records violate the requested unit contract. in plan_expression"
                        );
                    };

                    let access = self.plan_expression(*subject, Some(StorageAccessPurpose::Read))?;

                    for pattern in structured.patterns() {
                        self.plan_pattern(*pattern, *subject, access)?;
                    }
                }

                self.plan_structured(id, structured.kind(), structured.operands())?
            }
            BoundExpression::StructConstruction(construction) => {
                self.plan_value_construction(id, construction.fields().iter().map(|field| field.expression()))?
            }
            BoundExpression::BoxConstruction(construction) => {
                let arguments = construction.arguments().iter().map(|argument| argument.expression());
                let access = self.plan_value_construction(id, arguments)?;

                // Another error says why no construction was selected.
                if self.selections.expression(id).is_none() {
                    self.recovery_access(id)?
                } else {
                    access
                }
            }
            BoundExpression::Call(call) => self.plan_call(
                id,
                call.callee(),
                call.arguments().iter().map(bray_bound_tree::BoundArgument::expression),
            )?,
            BoundExpression::ErrorCall(call) => self.plan_call(
                id,
                call.callee(),
                call.arguments().iter().map(bray_bound_tree::BoundArgument::expression),
            )?,
            BoundExpression::Conversion(expression) => {
                self.plan_transferred_operand(id, expression.operand(), self.value_consumer_phase(id))?
            }
            BoundExpression::Await(expression) => {
                self.plan_transferred_operand(id, expression.operand(), StorageValueConsumptionPhase::Admission)?
            }
            BoundExpression::For(expression) => {
                let element = self.plan_iteration_source(id, expression.source(), expression.source_mode())?;

                self.plan_pattern(expression.pattern(), id, element)?;
                self.plan_block(expression.body())?;

                if let Some(else_body) = expression.else_body() {
                    self.plan_block(else_body)?;
                }

                self.temporary_access(id)?
            }
            BoundExpression::Generator(expression) => {
                let element = self.plan_iteration_source(id, expression.source(), expression.source_mode())?;

                self.plan_pattern(expression.pattern(), id, element)?;
                self.plan_block(expression.body())?;

                self.temporary_access(id)?
            }
            BoundExpression::Match(expression) => self.plan_match(id, expression)?,
            BoundExpression::ControlTransfer(transfer) => self.plan_control_transfer(id, transfer)?,
            _ => {
                for child in expression.child_expressions() {
                    self.plan_expression(child, Some(StorageAccessPurpose::Read))?;
                }

                for block in expression.child_blocks() {
                    self.plan_block(block)?;
                }

                self.temporary_access(id)?
            }
        };

        self.expression_accesses.insert(id, access);
        self.record_purpose(id, purpose, access)?;
        self.plan_value_slot(id, access, None)?;

        Ok(access)
    }

    fn plan_value_construction(
        &mut self,
        id: BoundExpressionId,
        operands: impl IntoIterator<Item = BoundExpressionId>,
    ) -> Result<StorageAccessId, PlanError<C::UpstreamError>> {
        let phase = self.value_consumer_phase(id);

        for operand in operands {
            self.plan_expression(operand, Some(StorageAccessPurpose::ValueTransfer))?;
            self.consume_expression_value(id.into(), phase, operand, StorageAccessPurpose::ValueTransfer);
        }

        self.temporary_access(id)
    }

    fn plan_match(
        &mut self,
        id: BoundExpressionId,
        expression: &bray_bound_tree::BoundMatchExpression,
    ) -> Result<StorageAccessId, PlanError<C::UpstreamError>> {
        let subject = self.plan_expression(expression.subject(), None)?;

        let mode = expression.arms().first().map(|arm| {
            self.request
                .view()
                .pattern(arm.pattern())
                .unwrap_or_else(|| missing_node(arm.pattern()))
                .mode()
        });

        assert!(
            matches!(
                mode,
                None | Some(BoundPatternMode::MatchConsume | BoundPatternMode::MatchObserve)
            ),
            "checked match arms retain their consume or observe mode"
        );

        self.record_purpose(expression.subject(), Some(StorageAccessPurpose::Read), subject)?;

        if mode == Some(BoundPatternMode::MatchConsume) {
            self.consume_expression_value(
                id.into(),
                StorageValueConsumptionPhase::Completion,
                expression.subject(),
                StorageAccessPurpose::ValueTransfer,
            );
        }

        for arm in expression.arms() {
            self.plan_pattern(arm.pattern(), expression.subject(), subject)?;

            if let Some(guard) = arm.guard() {
                self.plan_expression(guard, Some(StorageAccessPurpose::Read))?;
            }

            self.plan_block(arm.body())?;
        }

        self.temporary_access(id)
    }

    pub(super) fn plan_transferred_operand(
        &mut self,
        expression: BoundExpressionId,
        operand: BoundExpressionId,
        phase: StorageValueConsumptionPhase,
    ) -> Result<StorageAccessId, PlanError<C::UpstreamError>> {
        self.plan_expression(operand, Some(StorageAccessPurpose::ValueTransfer))?;

        self.consume_expression_value(expression.into(), phase, operand, StorageAccessPurpose::ValueTransfer);

        self.temporary_access(expression)
    }

    fn plan_operator(
        &mut self,
        id: BoundExpressionId,
        operands: &[BoundExpressionId],
    ) -> Result<StorageAccessId, PlanError<C::UpstreamError>> {
        let purpose = self.operator_operand_purpose(id, operands.first().copied());
        let phase = self.value_consumer_phase(id);

        for (position, operand) in operands.iter().enumerate() {
            // A right operand that the implementation compares as a nullable value becomes a present value first.
            let purpose = if position == 1 && self.is_present_operand(id) {
                StorageAccessPurpose::ValueTransfer
            } else {
                purpose
            };

            self.plan_invocation_input((*operand).into(), *operand, purpose)?;
            self.consume_expression_value(id.into(), phase, *operand, purpose);
        }

        self.temporary_access(id)
    }

    fn plan_assignment(
        &mut self,
        id: BoundExpressionId,
        operator: bray_bound_tree::BoundAssignmentOperator,
        operands: &[BoundExpressionId],
    ) -> Result<StorageAccessId, PlanError<C::UpstreamError>> {
        let Some((destination, values)) = operands.split_first() else {
            return self.recovery_access(id);
        };

        let destination_access = self.plan_expression(*destination, None)?;

        if operator.binary_operator().is_some() {
            let purpose = self.operator_operand_purpose(id, Some(*destination));

            self.plan_invocation_input((*destination).into(), *destination, purpose)?;

            if let Some(SemanticSelection::Operation(SelectedOperation::CompoundAssignment(operator))) =
                self.selections.expression(id)
            {
                let ty = operator.value_type();

                self.protocol_access(id, StorageIdentity::InvocationResult(id.into()), ty)?;
            }
        }

        self.builder_mut()
            .plan_access(id.into(), *destination, StorageAccessPurpose::Write, destination_access)
            .expect("assignment checks its destination after evaluating the replacement");

        self.record_purpose(id, Some(StorageAccessPurpose::Assignment), destination_access)?;

        let value_purpose = if operator.binary_operator().is_some() {
            self.operator_operand_purpose(id, Some(*destination))
        } else {
            StorageAccessPurpose::ValueTransfer
        };

        for value in values {
            self.plan_invocation_input((*value).into(), *value, value_purpose)?;
            self.consume_expression_value(id.into(), self.value_consumer_phase(id), *value, value_purpose);
        }

        self.temporary_access(id)
    }

    fn is_present_operand(&self, id: BoundExpressionId) -> bool {
        let Some(SemanticSelection::Operation(operation)) = self.selections.expression(id) else {
            return false;
        };

        operation
            .operator_target()
            .is_some_and(|target| target.present_right_operand().is_some())
    }

    fn operator_operand_purpose(
        &self,
        id: BoundExpressionId,
        first: Option<BoundExpressionId>,
    ) -> StorageAccessPurpose {
        let target = self.selections.expression(id).and_then(|selection| match selection {
            SemanticSelection::Operation(operation) => operation.operator_target(),
            _ => None,
        });

        match target {
            Some(OperatorTarget::Trait { .. } | OperatorTarget::TraitConstraint { .. }) => {
                StorageAccessPurpose::Borrow(BorrowKind::Shared)
            }
            // A string owns memory, so its built-in comparison borrows it as the operator trait would.
            Some(OperatorTarget::BuiltIn(_))
                if first.is_some_and(|first| {
                    type_representation(self.request, self.expression_type(first).ty())
                        == Some(RepresentationRole::String)
                }) =>
            {
                StorageAccessPurpose::Borrow(BorrowKind::Shared)
            }
            Some(OperatorTarget::BuiltIn(_)) | None => StorageAccessPurpose::Read,
        }
    }

    fn plan_control_transfer(
        &mut self,
        id: BoundExpressionId,
        transfer: &bray_bound_tree::BoundControlTransferExpression,
    ) -> Result<StorageAccessId, PlanError<C::UpstreamError>> {
        if let Some(operand) = transfer.operand() {
            self.plan_expression(operand, Some(StorageAccessPurpose::ValueTransfer))?;

            self.consume_expression_value(
                id.into(),
                StorageValueConsumptionPhase::Completion,
                operand,
                StorageAccessPurpose::ValueTransfer,
            );
        }

        if transfer.kind() == BoundControlTransferKind::Return {
            let access = self.result_access(id, transfer.operand())?;

            self.record_purpose(id, Some(StorageAccessPurpose::Initialize), access)?;

            return Ok(access);
        }

        if matches!(
            transfer.kind(),
            BoundControlTransferKind::Yield | BoundControlTransferKind::Break
        ) && let Some(target) = transfer.target().and_then(|anchor| self.transfer_targets.get(&anchor)).copied()
            && let Some(destination) = self.builder().value_slot(target)
        {
            let result = self.expression_type(target);

            let scoped_result = self.selections.expression(target).and_then(|selection| {
                let bray_bound_tree::SemanticSelection::ScopedUse(scoped) = selection else {
                    return None;
                };

                scoped.failure_type().map(|_| {
                    self.request
                        .available_compiler_known_symbols()
                        .result_payloads(self.request.semantic_values(), result.ty())
                        .expect("fallible with has the checked Result representation")
                })
            });

            if let Some(([body, _], representation)) = scoped_result {
                let projection = bray_bound_tree::StorageProjection::ActiveUnionPayloadField {
                    variant: representation.success_variant(),
                    field: representation.success_field(),
                };

                let payload = self.push_expression_access(
                    id,
                    bray_bound_tree::StorageAccessRoot::Storage(destination),
                    [projection],
                    bray_bound_tree::ExpressionTypeResult::new(body, result.status()),
                )?;

                self.builder_mut()
                    .bind(
                        bray_bound_tree::StorageBindingTarget::ScopedResultPayload(id),
                        bray_bound_tree::StorageBinding::Access(payload),
                    )
                    .expect("scoped yield retains its output payload");
            }

            let access =
                self.push_expression_access(id, bray_bound_tree::StorageAccessRoot::Storage(destination), [], result)?;

            self.record_purpose(id, Some(StorageAccessPurpose::Initialize), access)?;
        }

        self.temporary_access(id)
    }
}
