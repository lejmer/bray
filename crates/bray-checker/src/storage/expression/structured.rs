use bray_bound_tree::{
    BoundExpression, BoundExpressionId, BoundStructuredExpressionKind, IndexTarget, SelectedOperation,
    SemanticSelection, StorageAccessId, StorageAccessPurpose, StorageIdentity, StorageProjection,
    StorageValueConsumptionPhase,
};
use bray_symbols::BorrowKind;

use super::super::plan::{PlanError, Planner, iteration_purpose, missing_node};
use crate::CheckerRequestContext;

impl<C> Planner<'_, C>
where
    C: CheckerRequestContext + ?Sized,
{
    pub(super) fn plan_structured(
        &mut self,
        id: BoundExpressionId,
        kind: BoundStructuredExpressionKind,
        operands: &[BoundExpressionId],
    ) -> Result<StorageAccessId, PlanError<C::UpstreamError>> {
        match kind {
            BoundStructuredExpressionKind::TrustBoundary => {
                let Some(operand) = operands.first().copied() else {
                    return self.recovery_access(id);
                };

                // Only a name has no use of its own. A name relies on no trust, so its boundary is an error already.
                let purpose = matches!(
                    self.request.view().expression(operand),
                    Some(BoundExpression::Name(_) | BoundExpression::PatternReference(_))
                )
                .then_some(StorageAccessPurpose::Read);

                let access = self.plan_expression(operand, purpose)?;

                let access = if self.builder().value_slot(operand).is_some() {
                    // A produced value moves through the boundary. The boundary's
                    // result cannot remain an access to the retired operand slot.
                    self.plan_transferred_operand(id, operand, StorageValueConsumptionPhase::Completion)?
                } else {
                    access
                };

                for operand in &operands[1..] {
                    self.plan_expression(*operand, Some(StorageAccessPurpose::Read))?;
                }

                Ok(access)
            }
            BoundStructuredExpressionKind::Borrow => {
                let Some(operand) = operands.first().copied() else {
                    return self.recovery_access(id);
                };

                let operand_access = self.plan_expression(operand, None)?;
                let operand_access = self.borrowable_access(operand, operand_access)?;

                let borrow_kind = self
                    .request
                    .view()
                    .expression(id)
                    .and_then(|expression| match expression {
                        BoundExpression::Structured(expression) => expression.borrow_kind(),
                        _ => None,
                    })
                    .unwrap_or_else(|| panic!("plan_structured requires checked structured borrow kind, id: {id:?}"));

                let access = self.borrow_access(id, operand_access, borrow_kind, self.expression_type(id).ty())?;

                self.record_purpose(id, Some(StorageAccessPurpose::Borrow(borrow_kind)), access)?;

                self.consume_expression_value(
                    id.into(),
                    StorageValueConsumptionPhase::Completion,
                    operand,
                    StorageAccessPurpose::Borrow(borrow_kind),
                );

                for operand in &operands[1..] {
                    self.plan_expression(*operand, Some(StorageAccessPurpose::Read))?;
                }

                Ok(access)
            }
            BoundStructuredExpressionKind::ElementIndex | BoundStructuredExpressionKind::SliceIndex => {
                self.plan_structured_projection(id, kind, operands)
            }
            BoundStructuredExpressionKind::NullablePropagation | BoundStructuredExpressionKind::ResultPropagation => {
                for operand in operands {
                    self.plan_expression(*operand, Some(StorageAccessPurpose::ValueTransfer))?;

                    self.consume_expression_value(
                        id.into(),
                        StorageValueConsumptionPhase::Completion,
                        *operand,
                        StorageAccessPurpose::ValueTransfer,
                    );
                }

                if matches!(self.selections.expression(id), Some(SemanticSelection::Propagation(selection))
                    if selection.boundary() == Some(bray_bound_tree::SelectedPropagationBoundary::Callable))
                {
                    self.result_access(id, operands.first().copied())?;
                }

                // Propagation transfers the selected payload out of its container.
                // Observers of the result must retain that new value, not the consumed input.
                self.temporary_access(id)
            }
            BoundStructuredExpressionKind::BooleanAllFold | BoundStructuredExpressionKind::BooleanAnyFold => {
                let Some(source) = operands.first().copied() else {
                    return self.recovery_access(id);
                };

                self.plan_iteration_source(id, source, bray_bound_tree::IterationSourceMode::Move)?;

                self.temporary_access(id)
            }
            BoundStructuredExpressionKind::Tuple
            | BoundStructuredExpressionKind::Array
            | BoundStructuredExpressionKind::RepeatedArray => {
                let operands = if kind == BoundStructuredExpressionKind::RepeatedArray {
                    operands.get(..1).unwrap_or_default()
                } else {
                    operands
                };

                for operand in operands {
                    self.plan_expression(*operand, Some(StorageAccessPurpose::ValueTransfer))?;

                    self.consume_expression_value(
                        id.into(),
                        StorageValueConsumptionPhase::Completion,
                        *operand,
                        StorageAccessPurpose::ValueTransfer,
                    );
                }

                self.temporary_access(id)
            }
            _ => {
                let purpose = match kind {
                    BoundStructuredExpressionKind::Catch => StorageAccessPurpose::ValueTransfer,
                    _ => StorageAccessPurpose::Read,
                };

                for operand in operands {
                    self.plan_expression(*operand, Some(purpose))?;

                    let consumption = if matches!(
                        kind,
                        BoundStructuredExpressionKind::ArrayGenerator | BoundStructuredExpressionKind::GeneralGenerator
                    ) {
                        StorageAccessPurpose::ValueTransfer
                    } else {
                        purpose
                    };

                    // Observed pattern bindings remain views into the subject through
                    // their condition scope. Testing the pattern does not consume it.
                    if kind != BoundStructuredExpressionKind::PatternBinding {
                        self.consume_expression_value(
                            id.into(),
                            StorageValueConsumptionPhase::Completion,
                            *operand,
                            consumption,
                        );
                    }
                }

                // The immutable node is cloned so recursive planning can mutably advance
                // task-local state.
                let expression = self.request.view().expression(id).unwrap_or_else(|| missing_node(id)).clone();

                for block in expression.child_blocks() {
                    self.plan_block(block)?;
                }

                self.temporary_access(id)
            }
        }
    }

    pub(super) fn plan_iteration_source(
        &mut self,
        expression: BoundExpressionId,
        source: BoundExpressionId,
        recovery_mode: bray_bound_tree::IterationSourceMode,
    ) -> Result<StorageAccessId, PlanError<C::UpstreamError>> {
        let source_access = self.plan_expression(source, None)?;

        let Some(selection) = self.iterations.get(&expression) else {
            self.record_purpose(source, Some(iteration_purpose(recovery_mode)), source_access)?;

            return Ok(source_access);
        };

        let cursor_type = selection.cursor_type();
        let element_type = selection.element_type();
        let mode = selection.mode();
        let iterate = bray_bound_tree::BoundExecutionSite::Iterate(expression);
        let next = bray_bound_tree::BoundExecutionSite::Next(expression);

        self.plan_invocation_input(iterate, source, iteration_purpose(mode))?;

        let cursor = self.protocol_access(expression, StorageIdentity::InvocationResult(iterate), cursor_type)?;

        let next_type = self
            .request
            .semantic_values()
            .intern_type(bray_symbols::TypeData::Nullable(element_type))
            .expect("selected iterator returns its nullable element type");

        let step = self.protocol_access(expression, StorageIdentity::InvocationResult(next), next_type)?;

        let receiver = self.borrow_access(next, cursor, BorrowKind::Mutable, cursor_type)?;

        for (site, purpose, access) in [
            (iterate, StorageAccessPurpose::Initialize, cursor),
            (next, StorageAccessPurpose::Borrow(BorrowKind::Mutable), receiver),
            (next, StorageAccessPurpose::Initialize, step),
        ] {
            self.builder_mut()
                .plan_occurrence_access(site, expression, purpose, access)
                .expect("protocol operation retains its exact invocation");
        }

        let root = self.builder().access(step).expect("step result has its slot").root();

        self.push_expression_access(
            expression,
            root,
            [StorageProjection::NullableValue],
            bray_bound_tree::ExpressionTypeResult::new(element_type, self.expression_type(expression).status()),
        )
    }

    fn plan_structured_projection(
        &mut self,
        id: BoundExpressionId,
        kind: BoundStructuredExpressionKind,
        operands: &[BoundExpressionId],
    ) -> Result<StorageAccessId, PlanError<C::UpstreamError>> {
        let Some(receiver) = operands.first().copied() else {
            return self.recovery_access(id);
        };

        let target = match kind {
            BoundStructuredExpressionKind::ElementIndex | BoundStructuredExpressionKind::SliceIndex => {
                self.selected_index_target(id)?
            }
            _ => None,
        };

        let custom_borrow_kind = target.and_then(IndexTarget::custom_borrow_kind);
        let custom = custom_borrow_kind.is_some();

        let receiver_access = if let Some(kind) = custom_borrow_kind {
            let subject = target.and_then(IndexTarget::custom_subject);

            self.plan_receiver_input(receiver.into(), receiver, StorageAccessPurpose::Borrow(kind), subject)?
        } else {
            let access = self.plan_expression(receiver, None)?;

            self.through_boxes(receiver, access, None)?
        };

        let phase = self.value_consumer_phase(id);

        if let Some(kind) = custom_borrow_kind {
            self.consume_expression_value(id.into(), phase, receiver, StorageAccessPurpose::Borrow(kind));
        }

        for selector in &operands[1..] {
            let purpose = match (kind, custom) {
                (BoundStructuredExpressionKind::ElementIndex, true) => StorageAccessPurpose::Borrow(BorrowKind::Shared),
                (BoundStructuredExpressionKind::SliceIndex, true) => StorageAccessPurpose::ValueTransfer,
                _ => StorageAccessPurpose::Read,
            };

            self.plan_invocation_input((*selector).into(), *selector, purpose)?;
            self.consume_expression_value(id.into(), phase, *selector, purpose);
        }

        let (projection, purpose) = match kind {
            BoundStructuredExpressionKind::ElementIndex => {
                match target {
                    Some(
                        IndexTarget::ArrayElement
                        | IndexTarget::SliceElement
                        | IndexTarget::RawElement
                        | IndexTarget::Custom { .. }
                        | IndexTarget::TraitConstraint { .. },
                    ) => {}
                    Some(IndexTarget::ArraySlice | IndexTarget::Slice | IndexTarget::RawRange) => {
                        panic!(
                            "Storage-planning inputs or constructed records violate the requested unit contract. in plan_structured_projection"
                        );
                    }
                    None => {
                        let access = self.conservative_subject_access(id, receiver_access)?;

                        self.record_purpose(id, Some(StorageAccessPurpose::Index), access)?;

                        return Ok(access);
                    }
                }

                let Some(selector) = operands.get(1).copied() else {
                    return self.recovery_access(id);
                };

                (
                    if matches!(target, Some(IndexTarget::ArrayElement | IndexTarget::SliceElement)) {
                        super::super::projection::element_projection(self.request, self.literals, selector)
                    } else if target == Some(IndexTarget::RawElement) {
                        self.plan_raw_places(self.expression_type(id).ty())?;

                        StorageProjection::AddressElement(selector)
                    } else {
                        StorageProjection::Element(selector)
                    },
                    StorageAccessPurpose::Index,
                )
            }
            BoundStructuredExpressionKind::SliceIndex => {
                match target {
                    Some(
                        IndexTarget::ArraySlice
                        | IndexTarget::Slice
                        | IndexTarget::RawRange
                        | IndexTarget::Custom { .. }
                        | IndexTarget::TraitConstraint { .. },
                    ) => {}
                    Some(IndexTarget::ArrayElement | IndexTarget::SliceElement | IndexTarget::RawElement) => {
                        panic!(
                            "Storage-planning inputs or constructed records violate the requested unit contract. in plan_structured_projection"
                        );
                    }
                    None => {
                        let access = self.conservative_subject_access(id, receiver_access)?;

                        self.record_purpose(id, Some(StorageAccessPurpose::Slice), access)?;

                        return Ok(access);
                    }
                }

                let bounds = self
                    .request
                    .view()
                    .expression(id)
                    .and_then(|expression| match expression {
                        BoundExpression::Structured(expression) => expression.slice_bounds(),
                        _ => None,
                    })
                    .unwrap_or_else(|| panic!("plan_structured_projection requires checked slice bounds, id: {id:?}"));

                let projection = match (target, bounds.lower(), bounds.upper()) {
                    (Some(IndexTarget::RawRange), Some(start), Some(end)) => {
                        self.plan_raw_ranges(self.expression_type(id).ty())?;

                        StorageProjection::AddressRange { start, end }
                    }
                    _ => StorageProjection::SliceRange { start: bounds.lower(), end: bounds.upper() },
                };

                (projection, StorageAccessPurpose::Slice)
            }
            _ => panic!(
                "Storage-planning inputs or constructed records violate the requested unit contract. in plan_structured_projection"
            ),
        };

        let access = match custom_borrow_kind {
            Some(kind) => self.custom_index_access(id, receiver_access, kind)?,
            None => self.project_access(id, receiver_access, projection, self.expression_type(id))?,
        };

        if let Some(kind) = custom_borrow_kind {
            self.record_purpose(id, Some(StorageAccessPurpose::Borrow(kind)), access)?;
        }

        self.record_purpose(id, Some(purpose), access)?;

        Ok(access)
    }

    fn selected_index_target(
        &self,
        expression: BoundExpressionId,
    ) -> Result<Option<IndexTarget>, PlanError<C::UpstreamError>> {
        match self.selections.expression(expression) {
            Some(SemanticSelection::Operation(SelectedOperation::Index { target, .. })) => Ok(Some(*target)),
            Some(_) => panic!(
                "Storage-planning inputs or constructed records violate the requested unit contract. in selected_index_target"
            ),
            None => {
                let bound = self
                    .request
                    .view()
                    .expression(expression)
                    .unwrap_or_else(|| missing_node(expression));

                let BoundExpression::Structured(structured) = bound else {
                    panic!(
                        "Storage-planning inputs or constructed records violate the requested unit contract. in selected_index_target"
                    );
                };

                if structured.is_recovered() {
                    return Ok(None);
                }

                let Some(receiver) = structured.operands().first().copied() else {
                    return Ok(None);
                };

                let receiver = self
                    .types
                    .expression(receiver).unwrap_or_else(|| panic!("selected_index_target requires checked expression type or node, expression: {expression:?}, receiver: {receiver:?}"));

                if receiver.is_recovered() {
                    return Ok(None);
                }

                let data = self.request.semantic_values().type_data(receiver.ty());

                Ok(match (structured.kind(), data) {
                    (BoundStructuredExpressionKind::ElementIndex, bray_symbols::TypeData::Array { .. }) => {
                        Some(IndexTarget::ArrayElement)
                    }
                    (BoundStructuredExpressionKind::ElementIndex, bray_symbols::TypeData::Slice(_)) => {
                        Some(IndexTarget::SliceElement)
                    }
                    (BoundStructuredExpressionKind::SliceIndex, bray_symbols::TypeData::Array { .. }) => {
                        Some(IndexTarget::ArraySlice)
                    }
                    (BoundStructuredExpressionKind::SliceIndex, bray_symbols::TypeData::Slice(_)) => {
                        Some(IndexTarget::Slice)
                    }
                    _ => None,
                })
            }
        }
    }
}
