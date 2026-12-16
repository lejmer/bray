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

        let observational = matches!(semantic_selection, Some(SemanticSelection::Predicate(_)))
            || selection.is_some_and(|call| matches!(call.target(), BoundCallableTarget::Predicate(_)));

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
                Some(self.request.semantic_values().unborrowed_type(receiver.target_type())),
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

        self.temporary_access(id)
    }

    pub(super) const fn call_receiver_purpose(mode: ReceiverMode) -> StorageAccessPurpose {
        match mode {
            ReceiverMode::Shared => StorageAccessPurpose::Borrow(BorrowKind::Shared),
            ReceiverMode::Mutable => StorageAccessPurpose::Borrow(BorrowKind::Mutable),
            ReceiverMode::Consuming | ReceiverMode::ConsumingMutable => StorageAccessPurpose::Move,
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

    /// Plans an input that a call receives as its receiver or indexing subject. When the subject's type is given, the
    /// input reaches it through the boxes that the expression holds, as implicit projection does.
    pub(super) fn plan_receiver_input(
        &mut self,
        occurrence: bray_bound_tree::BoundExecutionSite,
        expression: BoundExpressionId,
        purpose: StorageAccessPurpose,
        subject: Option<bray_symbols::TypeId>,
    ) -> Result<bray_bound_tree::StorageAccessId, PlanError<C::UpstreamError>> {
        let through_box = subject.is_some_and(|subject| {
            let values = self.request.semantic_values();
            let owner = values.unborrowed_type(self.expression_type(expression).ty());

            owner != subject && matches!(values.type_data(owner), TypeData::OwnedIndirection { .. })
        });

        if !matches!(purpose, StorageAccessPurpose::Borrow(_)) && occurrence == expression.into() && !through_box {
            return self.plan_expression(expression, Some(purpose));
        }

        let source = self.plan_expression(expression, Some(StorageAccessPurpose::Read))?;

        let source = if through_box {
            self.through_boxes(expression, source, subject)?
        } else {
            source
        };

        let source = if let StorageAccessPurpose::Borrow(kind) = purpose
            && !(self.has_fresh_borrow(expression, source)
                && self
                    .builder()
                    .access(source)
                    .and_then(|access| access.root().borrow_capability())
                    .and_then(|capability| self.builder().borrow_capability(capability))
                    .is_some_and(|capability| capability.kind() == kind))
        {
            // Invocation borrows reach the referent through existing borrows,
            // rather than retaining the local slot containing the reference.
            let reached = self
                .builder()
                .access(source)
                .expect("an invocation input has a planned source")
                .reached_type();

            let target = self.request.semantic_values().unborrowed_type(reached);

            let source = self.access_with_reached_type(expression, source, target)?;

            let result = if through_box {
                self.request
                    .semantic_values()
                    .intern_type(TypeData::Borrow { kind, target })
                    .unwrap_or_else(|error| {
                        panic!("the semantic value store interns the borrow of an implicit projection: {error:?}")
                    })
            } else {
                self.expression_type(expression).ty()
            };

            self.borrow_access(occurrence, source, kind, result)?
        } else {
            source
        };

        let purpose = self.materialization_purpose(expression, purpose, source)?;

        self.builder_mut()
            .plan_occurrence_access(occurrence, expression, purpose, source)
            .unwrap_or_else(|error| panic!("input access must match its invocation: {error:?}"));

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
        let access = self.borrowed_value_access(expression, access)?;

        // A newly produced borrow already establishes this occurrence's loan.
        if self.has_fresh_borrow(expression, access) {
            return Ok(());
        }

        let data = self.request.semantic_values().type_data(self.expression_type(expression).ty());

        let TypeData::Borrow { target, .. } = data else {
            panic!("selected call reborrow must have a borrow argument type");
        };

        let source = self.access_with_reached_type(expression, access, *target)?;

        let borrowed = self.borrow_access(expression, source, kind, self.expression_type(expression).ty())?;

        self.record_purpose(expression, Some(StorageAccessPurpose::Borrow(kind)), borrowed)?;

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

            return self.recovery_access(id);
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
            )?;
        }

        if crate::representation::type_representation(self.request, exit_type)
            == Some(bray_compiler_known::RepresentationRole::Result)
        {
            self.protocol_access(
                id,
                StorageIdentity::InvocationResult(bray_bound_tree::BoundExecutionSite::ScopedExit(id)),
                exit_type,
            )?;

            let slot = self
                .bind_identity(
                    bray_bound_tree::StorageBindingTarget::ScopedResultReplacement(id),
                    StorageIdentity::ScopedResultReplacement(id),
                    Some(self.expression_type(id).ty()),
                )?
                .expect("fallible exit retains one displaced result owner");

            self.direct_access(id, slot)?;
        }

        let capability = self.protocol_access(
            id,
            StorageIdentity::ScopedCapability { expression: id, pattern: *pattern, fallible_entry },
            capability_type,
        )?;

        self.builder_mut()
            .plan_access((*pattern).into(), id, StorageAccessPurpose::Initialize, capability)
            .unwrap_or_else(|error| {
                panic!("The storage-plan builder rejected one exact relationship. in plan_scoped_use: {error:?}")
            });

        self.builder_mut()
            .plan_occurrence_access(
                bray_bound_tree::BoundExecutionSite::ScopedExit(id),
                id,
                StorageAccessPurpose::Move,
                capability,
            )
            .unwrap_or_else(|error| {
                panic!("The storage-plan builder rejected one exact relationship. in plan_scoped_use: {error:?}")
            });

        let bray_bound_tree::StorageAccessRoot::Storage(root) = self
            .builder()
            .access(capability)
            .expect("scoped entry retains its produced access")
            .root()
        else {
            unreachable!("scoped entry produces an owned capability slot");
        };

        self.builder_mut()
            .consume_value(
                bray_bound_tree::BoundExecutionSite::ScopedExit(id),
                StorageValueConsumptionPhase::Admission,
                bray_bound_tree::StoragePath::root(root),
            )
            .expect("scoped exit consumes the actual admitted capability result");

        self.plan_pattern(*pattern, id, capability)?;
        self.plan_block(*body)?;

        self.temporary_access(id)
    }
}
