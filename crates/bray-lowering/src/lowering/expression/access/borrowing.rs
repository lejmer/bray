use crate::lowering::LoweringError;
use crate::lowering::block::LoweredExpression;
use crate::lowering::lowerer::Lowerer;
use bray_bound_tree::{BoundExpression, BoundExpressionId, SelectedReceiver, StorageAccessPurpose};
use bray_ir::{MirBlockId, MirOperand, MirOperationKind, MirPlace, MirProjectionKind, MirSourceAnchor};
use bray_symbols::{BorrowKind, ConstantValueKind, ReceiverMode, TypeData, TypeId};

impl Lowerer<'_> {
    pub(in crate::lowering::expression) fn staged_receiver_target(
        &self,
        operand: &MirOperand,
        target: TypeId,
    ) -> MirPlace {
        let (MirOperand::Move(place) | MirOperand::Copy(place)) = operand else {
            panic!("staged receiver retains its actual private input place");
        };

        let mut projections = place.projections().to_vec();
        let ty = self.append_reached_dereference(place.ty(), target, &mut projections);

        assert_eq!(ty, target, "selected receiver targets its checked reached type");

        MirPlace::new(place.storage(), projections, ty).with_access(place.access())
    }

    pub(in crate::lowering::expression) fn lower_selected_receiver_input(
        &mut self,
        call: BoundExpressionId,
        selection: &bray_bound_tree::SelectedCall,
        receiver: &SelectedReceiver,
        current: MirBlockId,
        source: &MirSourceAnchor,
    ) -> Result<(LoweredExpression, TypeId), LoweringError> {
        let input = bray_bound_tree::BoundExecutionSite::CallInput {
            expression: call,
            ordinal: bray_symbols::SymbolOrdinal::new(0),
        };

        let (lowered, ty) = self.lower_call_receiver(input, receiver, current)?;

        let Some(current) = lowered.block else {
            return Ok((lowered, ty));
        };

        let operand = lowered.value.expect("selected receiver produces its evaluated value");

        let (current, operand) = self.consume_staged_input(input, current, source, operand, true)?;

        // A consumed trait view reaches its planned input only when the call begins.
        let operand = if self.consumes_trait_view(selection) {
            self.materialize_owned_input(current, source, operand, ty)?
        } else {
            self.materialize_call_input(input, receiver.expression(), current, source, operand, ty)?
        };

        Ok((
            LoweredExpression::continuing(current, Some(operand), Self::retained_source(source)),
            ty,
        ))
    }

    pub(in crate::lowering::expression) fn lower_selected_argument_input(
        &mut self,
        call: BoundExpressionId,
        argument: &bray_bound_tree::SelectedArgument,
        current: MirBlockId,
        source: &MirSourceAnchor,
    ) -> Result<LoweredExpression, LoweringError> {
        let bray_bound_tree::SelectedArgument::Explicit { expression, conversion, reborrow, .. } = argument else {
            panic!("explicit input lowering retains its selected source and conversion");
        };

        let selection = self
            .input
            .semantic_selections()
            .expression(call)
            .expect("selected call input retains its checked selection");

        // A predicate only observes its arguments, so it takes a borrow as it is.
        let reborrow = reborrow.filter(|_| selection.stages_inputs());

        let ordinal = selection.input_ordinal(bray_bound_tree::SelectedInput::Argument(argument));

        let input = bray_bound_tree::BoundExecutionSite::CallInput { expression: call, ordinal };
        let lowered = self.lower_call_argument(*expression, reborrow, current)?;

        let Some(current) = lowered.block else {
            return Ok(lowered);
        };

        let operand = lowered.value.expect("selected argument produces its evaluated value");

        let (current, operand) = self.consume_staged_input(input, current, source, operand, true)?;

        let operand = self.view_box(*expression, current, source, operand)?;

        let (current, operand) =
            self.convert_operand(call, current, Self::retained_source(source), operand, conversion)?;

        let ty = self.builder.operand_type(&operand);
        let operand = self.materialize_call_input(input, *expression, current, source, operand, ty)?;

        Ok(LoweredExpression::continuing(
            current,
            Some(operand),
            Self::retained_source(source),
        ))
    }

    pub(in crate::lowering::expression) fn lower_call_argument(
        &mut self,
        expression: BoundExpressionId,
        reborrow: Option<BorrowKind>,
        current: MirBlockId,
    ) -> Result<LoweredExpression, LoweringError> {
        let written = match self.input.unit().view().expression(expression) {
            Some(BoundExpression::Structured(borrow)) => borrow.borrow_kind(),
            _ => None,
        };

        // An argument that is written as a borrow already makes a new one.
        let Some(kind) = reborrow.filter(|kind| written != Some(*kind)) else {
            return self.lower_expression(expression, current);
        };

        let result_type = self.expression_type(expression);
        let data = self.input.semantic_values().type_data(result_type);

        let TypeData::Borrow { target, .. } = data else {
            panic!("selected call reborrow must have a borrow argument type");
        };

        let source = self.expression_source(expression);

        self.lower_storage_borrow(expression, expression, current, kind, *target, result_type, source)
    }

    pub(in crate::lowering::expression) fn lower_borrow(
        &mut self,
        id: BoundExpressionId,
        expression: &bray_bound_tree::BoundStructuredExpression,
        current: MirBlockId,
    ) -> Result<LoweredExpression, LoweringError> {
        let kind = expression
            .borrow_kind()
            .unwrap_or_else(|| panic!("lowering contract violation: UnsupportedExpression {value:?}", value = id));

        let source = self.source(expression.origin());
        let result_type = self.expression_type(id);

        let result_data = self.input.semantic_values().type_data(result_type);

        let TypeData::Borrow { kind: result_kind, target } = result_data else {
            panic!("lowering contract violation: UnsupportedExpression {value:?}", value = id);
        };

        if *result_kind != kind {
            panic!("lowering contract violation: UnsupportedExpression {value:?}", value = id);
        }

        let [operand] = expression.operands() else {
            panic!("lowering contract violation: UnsupportedExpression {value:?}", value = id);
        };

        if let Some(bray_bound_tree::SemanticSelection::Operation(bray_bound_tree::SelectedOperation::TraitView(
            view,
        ))) = self.input.semantic_selections().expression(id)
        {
            let view = view.clone();

            return self.lower_trait_view(id, current, kind, source, &view);
        }

        if let Some(value) = self.static_string_literal_borrow(*operand, kind, result_type) {
            return Ok(LoweredExpression::continuing(current, Some(value), source));
        }

        self.lower_storage_borrow(id, id, current, kind, *target, result_type, source)
    }

    fn lower_call_receiver(
        &mut self,
        input: bray_bound_tree::BoundExecutionSite,
        receiver: &SelectedReceiver,
        current: MirBlockId,
    ) -> Result<(LoweredExpression, TypeId), LoweringError> {
        let target = receiver.target_type();

        let kind = match receiver.mode() {
            ReceiverMode::Shared => BorrowKind::Shared,
            ReceiverMode::Mutable => BorrowKind::Mutable,
            ReceiverMode::Consuming | ReceiverMode::ConsumingMutable if self.is_inside_box(receiver) => {
                let access = self
                    .storage_access_plan(input, |purpose| purpose != StorageAccessPurpose::Initialize)
                    .access();

                let source = self.expression_source(receiver.expression());

                return self
                    .lower_materialized_access_place_with(
                        receiver.expression(),
                        access,
                        current,
                        |_, current, place| {
                            Ok(LoweredExpression::continuing(current, Some(MirOperand::Copy(place)), source))
                        },
                    )
                    .map(|lowered| (lowered, target));
            }
            ReceiverMode::Consuming | ReceiverMode::ConsumingMutable => {
                return self
                    .lower_expression(receiver.expression(), current)
                    .map(|lowered| (lowered, target));
            }
        };

        let result_type = receiver.input_type(self.input.semantic_values())?;

        let source = self.expression_source(receiver.expression());

        self.lower_storage_borrow(
            receiver.expression(),
            receiver.expression(),
            current,
            kind,
            target,
            result_type,
            source,
        )
        .map(|lowered| (lowered, result_type))
    }

    /// Returns whether the receiver of a call is the content of the box that the receiver's expression produces.
    fn is_inside_box(&self, receiver: &SelectedReceiver) -> bool {
        let values = self.input.semantic_values();
        let owner = values.unborrowed_type(self.expression_type(receiver.expression()));

        owner != receiver.target_type() && matches!(values.type_data(owner), TypeData::OwnedIndirection { .. })
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "borrow lowering requires both source occurrences and the checked borrow types"
    )]
    pub(in crate::lowering::expression) fn lower_storage_borrow(
        &mut self,
        access_expression: BoundExpressionId,
        initialization_expression: BoundExpressionId,
        current: MirBlockId,
        kind: BorrowKind,
        target: TypeId,
        result_type: TypeId,
        source: bray_ir::MirSourceAnchor,
    ) -> Result<LoweredExpression, LoweringError> {
        let is_borrow = |purpose| purpose == StorageAccessPurpose::Borrow(kind);

        // A receiver can be written as the borrow of a box, and the borrow of its target is another one.
        let plan = self
            .find_storage_plan_reaching(access_expression, result_type, is_borrow)
            .unwrap_or_else(|| self.storage_access_plan(access_expression.into(), is_borrow));

        let storage = self.input.storage_plan();

        let access = storage
            .access(plan.access())
            .and_then(|access| match access.root() {
                bray_bound_tree::StorageAccessRoot::Borrow(capability) => Some(capability),
                _ => None,
            })
            .and_then(|id| storage.borrow_capability(id))
            .filter(|borrow| borrow.occurrence() == Some(access_expression.into()))
            .map_or(plan.access(), |borrow| borrow.access());

        self.lower_materialized_access_place_with(
            initialization_expression,
            access,
            current,
            |lowerer, current, place| {
                let mut projections = place.projections().to_vec();

                let place_type = lowerer.append_reached_dereference(place.ty(), target, &mut projections);

                let place = MirPlace::new(place.storage(), projections, place_type).with_access(place.access());

                let commit = lowerer.builder.push_operation(
                    current,
                    Self::retained_source(&source),
                    MirOperationKind::Borrow { kind, place },
                    Some(result_type),
                )?;

                let value = commit.result().map(MirOperand::Value).unwrap_or_else(|| {
                    panic!(
                        "lowering contract violation: MissingOperationResult {value:?}",
                        value = access_expression
                    )
                });

                Ok(LoweredExpression::continuing(current, Some(value), source))
            },
        )
    }

    pub(in crate::lowering::expression) fn lower_implicit_shared_borrow(
        &mut self,
        parent: BoundExpressionId,
        operand: BoundExpressionId,
        current: MirBlockId,
    ) -> Result<LoweredExpression, LoweringError> {
        self.lower_implicit_borrow(parent, operand, current, BorrowKind::Shared)
    }

    pub(in crate::lowering::expression) fn lower_implicit_borrow(
        &mut self,
        parent: BoundExpressionId,
        operand: BoundExpressionId,
        current: MirBlockId,
        kind: BorrowKind,
    ) -> Result<LoweredExpression, LoweringError> {
        let target = self.expression_type(operand);

        let result_type = self.input.semantic_values().intern_type(TypeData::Borrow { kind, target })?;

        let source = self.expression_source(operand);

        if let Some(value) = self.static_string_literal_borrow(operand, kind, result_type) {
            return Ok(LoweredExpression::continuing(current, Some(value), source));
        }

        self.lower_storage_borrow(operand, parent, current, kind, target, result_type, source)
    }

    /// Takes the value out of a place. A mutable borrow that lies behind a reference stays there, because the place can't
    /// lose its value, so what takes it gets a reborrow.
    pub(in crate::lowering) fn taken_operand(
        &mut self,
        place: MirPlace,
        current: MirBlockId,
        source: MirSourceAnchor,
    ) -> Result<MirOperand, LoweringError> {
        let ty = place.ty();

        let target = match self.input.semantic_values().type_data(ty) {
            TypeData::Borrow { kind: BorrowKind::Mutable, target } if self.is_behind_reference(&place) => *target,
            _ => return Ok(MirOperand::Move(place)),
        };

        let reborrow = self.builder.push_operation(
            current,
            source,
            MirOperationKind::Borrow {
                kind: BorrowKind::Mutable,
                place: place.project(MirProjectionKind::Dereference, target),
            },
            Some(ty),
        )?;

        Ok(MirOperand::Value(reborrow.result().expect("a borrow has a result")))
    }

    fn is_behind_reference(&self, place: &MirPlace) -> bool {
        place.projections().iter().any(|projection| {
            matches!(projection.kind(), MirProjectionKind::Dereference)
                && matches!(
                    self.input.semantic_values().type_data(projection.source_type()),
                    TypeData::Borrow { .. }
                )
        })
    }

    fn static_string_literal_borrow(
        &self,
        expression: BoundExpressionId,
        kind: BorrowKind,
        result_type: TypeId,
    ) -> Option<MirOperand> {
        if kind != BorrowKind::Shared {
            return None;
        }

        let value = self.input.literal_values().expression(expression)?;

        let data = self.input.semantic_values().constant_value_data(value);

        let representation = self.input.semantic_values().type_data(result_type);

        let TypeData::Borrow { target, .. } = representation else {
            return None;
        };

        let ConstantValueKind::String(_) = data.kind() else {
            return None;
        };

        if data.ty() != *target {
            return None;
        }

        Some(MirOperand::Constant { value, ty: result_type })
    }
}
