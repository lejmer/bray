use bray_bound_tree::{
    BoundCallableTarget, BoundExpressionId, SelectedOperation, SemanticSelection, StorageAccessId,
    StorageAccessPurpose, StorageIdentity, StorageValueConsumptionPhase,
};
use bray_symbols::{BorrowKind, ReceiverMode, TypeData};

use super::super::plan::{PlanError, Planner};
use crate::CheckerRequestContext;

impl<C: CheckerRequestContext + ?Sized> Planner<'_, C> {
    pub(super) fn plan_call(
        &mut self,
        id: BoundExpressionId,
        callee: BoundExpressionId,
        arguments: impl IntoIterator<Item = BoundExpressionId>,
    ) -> Result<StorageAccessId, PlanError<C::UpstreamError>> {
        let semantic_selection = self.selections.expression(id);

        let selection = semantic_selection.and_then(|selection| {
            let SemanticSelection::Call(call) = selection else {
                return None;
            };

            Some(call)
        });

        let direct = selection.is_some_and(|call| {
            matches!(
                call.target(),
                BoundCallableTarget::Declaration(_) | BoundCallableTarget::TraitView { .. }
            )
        }) || matches!(
            semantic_selection,
            Some(SemanticSelection::Operation(SelectedOperation::Construction(_)))
        );

        let observational = selection.is_some_and(|call| call.target().predicate().is_some());

        assert!(
            selection.is_none_or(|call| !call.stages_inputs()),
            "runtime selected calls plan their private inputs before admission"
        );

        let phase = self.value_consumer_phase(id);

        if !direct {
            self.plan_expression(callee, Some(StorageAccessPurpose::Read))?;

            self.consume_expression_value(id.into(), phase, callee, StorageAccessPurpose::Read);
        }

        if let Some(receiver) = selection.and_then(bray_bound_tree::SelectedCall::receiver) {
            self.plan_receiver_input(
                receiver.expression().into(),
                receiver.expression(),
                Self::call_receiver_purpose(receiver.mode()),
                Some(receiver.target_type()),
            )?;

            self.consume_expression_value(
                id.into(),
                phase,
                receiver.expression(),
                Self::call_receiver_purpose(receiver.mode()),
            );
        }

        let mut reborrows =
            selection
                .into_iter()
                .flat_map(|call| call.arguments())
                .filter_map(|argument| match argument {
                    bray_bound_tree::SelectedArgument::Explicit { reborrow, .. } => Some(*reborrow),
                    bray_bound_tree::SelectedArgument::Default { .. } => None,
                });

        for argument in arguments {
            let purpose = if observational {
                self.plan_expression(argument, Some(StorageAccessPurpose::Read))?;

                StorageAccessPurpose::Read
            } else if let Some(kind) = reborrows.next().flatten() {
                self.plan_call_reborrow(argument, kind)?;

                StorageAccessPurpose::Borrow(kind)
            } else {
                self.plan_expression(argument, Some(StorageAccessPurpose::ValueTransfer))?;

                StorageAccessPurpose::ValueTransfer
            };

            self.consume_expression_value(id.into(), phase, argument, purpose);
        }

        Ok(self.temporary_access(id))
    }

    pub(super) const fn call_receiver_purpose(mode: ReceiverMode) -> StorageAccessPurpose {
        match mode {
            ReceiverMode::Shared => StorageAccessPurpose::Borrow(BorrowKind::Shared),
            ReceiverMode::Mutable => StorageAccessPurpose::Borrow(BorrowKind::Mutable),
            ReceiverMode::Consuming | ReceiverMode::ConsumingMutable => StorageAccessPurpose::ValueTransfer,
        }
    }

    pub(super) fn plan_invocation_input(
        &mut self,
        occurrence: bray_bound_tree::BoundExecutionSite,
        expression: BoundExpressionId,
        purpose: StorageAccessPurpose,
    ) -> Result<bray_bound_tree::StorageAccessId, PlanError<C::UpstreamError>> {
        self.plan_receiver_input(occurrence, expression, purpose, None)
    }

    /// Plans an operand of an operator or a selector of an index. An operation that borrows it borrows the operand's
    /// own value, which can be a borrow itself.
    pub(super) fn plan_operand_input(
        &mut self,
        operand: BoundExpressionId,
        purpose: StorageAccessPurpose,
    ) -> Result<bray_bound_tree::StorageAccessId, PlanError<C::UpstreamError>> {
        let subject = self.expression_type(operand).ty();

        self.plan_receiver_input(operand.into(), operand, purpose, Some(subject))
    }

    /// Plans an input that a call receives as its receiver or indexing subject. When the subject's type is given, the
    /// input reaches it through the borrows and boxes that the expression holds, as implicit projection does. That type
    /// can be a borrow itself, which the call then borrows.
    pub(super) fn plan_receiver_input(
        &mut self,
        occurrence: bray_bound_tree::BoundExecutionSite,
        expression: BoundExpressionId,
        purpose: StorageAccessPurpose,
        subject: Option<bray_symbols::TypeId>,
    ) -> Result<bray_bound_tree::StorageAccessId, PlanError<C::UpstreamError>> {
        let values = self.request.semantic_values();
        let given = self.expression_type(expression).ty();

        let through_box = subject.is_some_and(|subject| {
            let owner = values.unborrowed_type(given);

            owner != values.unborrowed_type(subject)
                && matches!(values.type_data(owner), TypeData::OwnedIndirection { .. })
        });

        let is_given = subject.is_none_or(|subject| subject == given);

        if !matches!(purpose, StorageAccessPurpose::Borrow(_)) && occurrence == expression.into() && is_given {
            return self.plan_expression(expression, Some(purpose));
        }

        let source = self.plan_expression(expression, Some(StorageAccessPurpose::Read))?;

        let source = if through_box {
            self.through_boxes(expression, source, subject)?
        } else {
            source
        };

        let source = if let StorageAccessPurpose::Borrow(kind) = purpose {
            let reached = self
                .builder()
                .access(source)
                .expect("an invocation input has a planned source")
                .reached_type();

            // An invocation borrow of a value goes through the existing borrows of that value, and doesn't keep the
            // local slot that holds them.
            let values = self.request.semantic_values();
            let target = subject.unwrap_or_else(|| values.unborrowed_type(reached));

            let borrow = values
                .intern_type(TypeData::Borrow { kind, target })
                .unwrap_or_else(|error| panic!("the semantic value store interns the borrow of an input: {error:?}"));

            if !through_box && reached == borrow && self.has_fresh_borrow(expression, source) {
                source
            } else {
                let source = if reached == target {
                    self.borrowable_access(expression, source)
                } else {
                    self.access_with_reached_type(expression, source, target)
                };

                let result = if subject.is_some() {
                    borrow
                } else {
                    self.expression_type(expression).ty()
                };

                self.borrow_access(occurrence, source, kind, result)
            }
        } else if let Some(subject) = subject
            && !is_given
        {
            self.access_with_reached_type(expression, source, subject)
        } else {
            source
        };

        let purpose = self.materialization_purpose(expression, purpose, source);

        self.builder_mut()
            .plan_occurrence_access(occurrence, expression, purpose, source);

        if occurrence != expression.into() {
            let phase = if matches!(occurrence, bray_bound_tree::BoundExecutionSite::CallInput { .. }) {
                StorageValueConsumptionPhase::Completion
            } else {
                StorageValueConsumptionPhase::Admission
            };

            self.consume_expression_value(occurrence, phase, expression, purpose);
        }

        Ok(source)
    }

    pub(super) fn plan_call_reborrow(
        &mut self,
        expression: BoundExpressionId,
        kind: BorrowKind,
    ) -> Result<(), PlanError<C::UpstreamError>> {
        let access = self.plan_expression(expression, Some(StorageAccessPurpose::Read))?;
        let access = self.borrowed_value_access(expression, access);

        // A newly produced borrow already establishes this occurrence's loan.
        if self.has_fresh_borrow(expression, access) {
            return Ok(());
        }

        let data = self.request.semantic_values().type_data(self.expression_type(expression).ty());

        let TypeData::Borrow { target, .. } = data else {
            panic!("selected call reborrow must have a borrow argument type");
        };

        let source = self.access_with_reached_type(expression, access, *target);

        let borrowed = self.borrow_access(expression, source, kind, self.expression_type(expression).ty());

        self.record_purpose(expression, Some(StorageAccessPurpose::Borrow(kind)), borrowed);

        self.expression_accesses.insert(expression, borrowed);

        Ok(())
    }
    pub(super) fn plan_scoped_use(
        &mut self,
        id: BoundExpressionId,
        expression: &bray_bound_tree::BoundStructuredExpression,
    ) -> Result<StorageAccessId, PlanError<C::UpstreamError>> {
        let ([initializer], [pattern], [body]) = (expression.operands(), expression.patterns(), expression.blocks())
        else {
            panic!("with occurrence {id:?} retains its initializer, pattern and body");
        };

        let Some(SemanticSelection::ScopedUse(scoped)) = self.selections.expression(id) else {
            self.plan_expression(*initializer, Some(StorageAccessPurpose::Read))?;
            self.plan_block(*body)?;

            return Ok(self.recovery_access(id));
        };

        let receiver = scoped.enter().1.receiver().expect("selected enter has a receiver");

        let capability_type = scoped.capability_type();
        let entry_type = scoped.enter_result().completion_type();
        let exit_type = scoped.exit_result().completion_type();
        let fallible_entry = entry_type != capability_type;

        self.plan_invocation_input(
            bray_bound_tree::BoundExecutionSite::ScopedEnter(id),
            *initializer,
            Self::call_receiver_purpose(receiver.mode()),
        )?;

        if fallible_entry {
            self.protocol_access(
                id,
                StorageIdentity::InvocationResult(bray_bound_tree::BoundExecutionSite::ScopedEnter(id)),
                entry_type,
            );
        }

        if crate::representation::type_representation(self.request, exit_type)
            == Some(bray_compiler_known::RepresentationRole::Result)
        {
            self.protocol_access(
                id,
                StorageIdentity::InvocationResult(bray_bound_tree::BoundExecutionSite::ScopedExit(id)),
                exit_type,
            );

            let slot = self
                .bind_identity(
                    bray_bound_tree::StorageBindingTarget::ScopedResultReplacement(id),
                    StorageIdentity::ScopedResultReplacement(id),
                    Some(self.expression_type(id).ty()),
                )
                .expect("fallible exit retains one displaced result owner");

            self.direct_access(id, slot);
        }

        let capability = self.protocol_access(
            id,
            StorageIdentity::ScopedCapability { expression: id, pattern: *pattern, fallible_entry },
            capability_type,
        );

        self.builder_mut()
            .plan_access((*pattern).into(), id, StorageAccessPurpose::Initialize, capability);

        self.builder_mut().plan_occurrence_access(
            bray_bound_tree::BoundExecutionSite::ScopedExit(id),
            id,
            StorageAccessPurpose::Move,
            capability,
        );

        let bray_bound_tree::StorageAccessRoot::Storage(root) = self
            .builder()
            .access(capability)
            .expect("scoped entry retains its produced access")
            .root()
        else {
            unreachable!("scoped entry produces an owned capability slot");
        };

        self.builder_mut().consume_value(
            bray_bound_tree::BoundExecutionSite::ScopedExit(id),
            StorageValueConsumptionPhase::Admission,
            bray_bound_tree::StoragePath::root(root),
        );

        self.plan_pattern(*pattern, id, capability)?;
        self.plan_block(*body)?;

        Ok(self.temporary_access(id))
    }
}
