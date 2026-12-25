use bray_bound_tree::{
    BoundCallableTarget, BoundExpressionId, PatternOperation, PatternProjection, SelectedCall, SelectedTraitView,
};
use bray_compiler_known::RepresentationRole;
use bray_ir::{
    MirBlockId, MirCallTarget, MirCallableReference, MirCallableSelection, MirHiddenOwner, MirOperand,
    MirOperationKind, MirPlace, MirSourceAnchor,
};
use bray_symbols::{
    BorrowKind, CallableAbi, CallableParameterData, CallableParameterMode, CallableParameterName, CallablePosition,
    CallableTypeData, ReceiverMode, SymbolOrdinal, TypeData,
};

use crate::lowering::{LoweringError, block::LoweredExpression, lowerer::Lowerer};

/// Returns the type of the function that a trait view holds for a method. It takes a pointer to the value first.
pub(crate) fn view_method_type(
    method: &CallableTypeData,
    pointer: bray_symbols::TypeId,
    result: bray_symbols::TypeId,
) -> CallableTypeData {
    let receiver_parameter = CallableParameterData::new(
        CallableParameterName::try_new("self").expect("receiver name is nonempty"),
        CallablePosition::PositionalOrNamed,
        CallableParameterMode::Immutable,
        pointer,
    );

    // The physical signature shares all checked phase contracts with the view surface.
    CallableTypeData::new(
        std::iter::once(receiver_parameter).chain(method.parameters().iter().cloned()),
        result,
        method.constness(),
        method.trust(),
        method.abi(),
        method.execution(),
    )
    .with_variadic(method.is_variadic())
    .with_phase_behaviors(method.phase_behaviors().clone())
}

/// Returns the type of the function that a trait view holds for the value of an omitted argument. It takes a borrow of
/// each input that the value can read, the receiver first.
pub(crate) fn view_default_type(
    inputs: impl IntoIterator<Item = bray_symbols::TypeId>,
    result: bray_symbols::TypeId,
) -> CallableTypeData {
    let parameters = inputs.into_iter().enumerate().map(|(index, ty)| {
        CallableParameterData::new(
            CallableParameterName::try_new(format!("input{index}")).expect("provider parameter name is nonempty"),
            CallablePosition::PositionalOrNamed,
            CallableParameterMode::Immutable,
            ty,
        )
    });

    CallableTypeData::new(
        parameters,
        result,
        bray_symbols::CallableConstness::Runtime,
        bray_symbols::CallableTrust::Safe,
        bray_symbols::CallableAbi::Bray,
        bray_symbols::CallableExecution::Synchronous,
    )
}

impl Lowerer<'_> {
    pub(in crate::lowering::expression) fn lower_trait_view(
        &mut self,
        id: BoundExpressionId,
        current: MirBlockId,
        kind: BorrowKind,
        source: MirSourceAnchor,
        view: &SelectedTraitView,
    ) -> Result<LoweredExpression, LoweringError> {
        let values = self.input.semantic_values();

        let borrow_type = values.intern_type(TypeData::Borrow { kind, target: view.requirement.subject() })?;

        let borrowed = self.lower_storage_borrow(
            id,
            id,
            current,
            kind,
            view.requirement.subject(),
            borrow_type,
            Self::retained_source(&source),
        )?;

        let Some(current) = borrowed.block else {
            return Ok(borrowed);
        };

        let operand = borrowed.value.expect("view formation retains its concrete storage borrow");
        let result = self.push_trait_view(id, current, &source, operand, view)?;

        Ok(LoweredExpression::continuing(current, Some(result), source))
    }

    /// Turns a borrow or a box of a value into a trait view.
    pub(in crate::lowering::expression) fn push_trait_view(
        &mut self,
        id: BoundExpressionId,
        current: MirBlockId,
        source: &MirSourceAnchor,
        operand: MirOperand,
        view: &SelectedTraitView,
    ) -> Result<MirOperand, LoweringError> {
        let values = self.input.semantic_values();

        let owner = view.storage.map(|borrows| {
            std::sync::Arc::new(MirHiddenOwner {
                ty: self.builder.operand_type(&operand),
                borrows: borrows.map(|borrow| {
                    MirCallableSelection::new(MirCallableReference::new(borrow, CallableAbi::Bray), None, None, [])
                }),
            })
        });

        let selection = |method: &bray_bound_tree::MemberTarget| {
            let signature = method
                .callable_signature()
                .expect("view entries retain checked callable signatures");

            let data = values.type_data(signature.callable_type());

            let TypeData::Callable(callable) = data else {
                panic!("view entry retains a callable type")
            };

            MirCallableSelection::new(
                MirCallableReference::new(
                    method
                        .callable_instance()
                        .expect("view entry retains its selected implementation"),
                    callable.abi(),
                ),
                method.trait_dispatch(),
                None,
                method.witnesses().iter().map(|witness| witness.witness()),
            )
        };

        let entries = view
            .methods
            .iter()
            .map(|method| {
                method.as_ref().map(|method| {
                    let consumes = method
                        .callable_signature()
                        .and_then(bray_symbols::CallableSignature::receiver)
                        .is_some_and(|receiver| receiver.mode().consumes());

                    if consumes {
                        bray_ir::MirTraitViewEntry::Consuming(selection(method))
                    } else {
                        bray_ir::MirTraitViewEntry::Callable(selection(method))
                    }
                })
            })
            .chain(view.defaults.iter().map(|entry| {
                entry
                    .as_ref()
                    .map(|(method, provider)| bray_ir::MirTraitViewEntry::DefaultValue {
                        callable: selection(method),
                        provider: *provider,
                    })
            }))
            .collect::<Vec<_>>();

        self.push_typed_value_operation(
            id,
            current,
            Self::retained_source(source),
            MirOperationKind::TraitView { operand, owner, entries: entries.into() },
            view.result_type,
        )
    }

    pub(in crate::lowering) fn is_trait_view_call(&self, selection: &SelectedCall) -> bool {
        matches!(selection.target(), BoundCallableTarget::TraitView { .. })
    }

    /// Whether a call takes the value out of the box of a trait view.
    pub(in crate::lowering::expression) fn consumes_trait_view(&self, selection: &SelectedCall) -> bool {
        self.is_trait_view_call(selection) && selection.receiver().is_some_and(|receiver| receiver.mode().consumes())
    }

    /// Reads the function of a call from the table of a trait view. `returned` is the type that the function returns
    /// where the declaration that the call follows says another one.
    #[expect(
        clippy::too_many_arguments,
        reason = "a view call needs its selection, its callee, its inputs and what the function of its slot returns"
    )]
    pub(in crate::lowering::expression) fn lower_trait_view_call_target(
        &mut self,
        id: BoundExpressionId,
        callee: BoundExpressionId,
        current: MirBlockId,
        selection: &SelectedCall,
        returned: Option<bray_symbols::TypeId>,
        arguments: &mut [bray_ir::MirCallArgument],
        source: &MirSourceAnchor,
    ) -> Result<MirCallTarget, LoweringError> {
        let Some(bray_ir::MirCallArgument::Receiver { value, .. }) = arguments.first_mut() else {
            panic!("view call retains its receiver-first input");
        };

        let values = self.input.semantic_values();
        let receiver = selection.receiver().expect("a view call has a receiver");

        // A consumed value leaves its box here. A failing argument still ends the whole box, but once the call begins, only
        // the storage of the box is left to end. No code can end a value of a hidden type without its box, so the box
        // moves out of the input that the cleanup of the arguments ends.
        let (kind, view) = match receiver.mode() {
            ReceiverMode::Shared => (BorrowKind::Shared, value.clone()),
            ReceiverMode::Mutable => (BorrowKind::Mutable, value.clone()),
            ReceiverMode::Consuming | ReceiverMode::ConsumingMutable => {
                let ty = self.builder.operand_type(value);

                let input = bray_bound_tree::BoundExecutionSite::CallInput {
                    expression: id,
                    ordinal: bray_symbols::SymbolOrdinal::new(0),
                };

                let owner =
                    self.materialize_call_input(input, receiver.expression(), current, source, value.clone(), ty)?;

                let hidden = self.lower_hidden_value(current, source, &owner, BorrowKind::Mutable)?;

                (BorrowKind::Mutable, MirOperand::Move(hidden))
            }
        };

        let BoundCallableTarget::TraitView { slot, .. } = selection.target() else {
            panic!("view call retains its checked table slot")
        };

        // This internal pointer says where the value is and whether the method may change it, but not what its type is.
        let byte = self.representation_type(RepresentationRole::ScalarU8)?;
        let pointer = values.intern_type(TypeData::Borrow { kind, target: byte })?;

        let callable = values.type_data(self.expression_type(callee));

        let TypeData::Callable(callable) = callable else {
            panic!("view method retains its checked callable type")
        };

        let callable = view_method_type(callable, pointer, returned.unwrap_or(callable.result()));
        let callable = values.intern_type(TypeData::Callable(callable))?;

        let (function, receiver) = self.lower_trait_view_lookup(id, current, source, view, slot, callable, pointer)?;

        let (function, receiver) =
            if matches!(selection.resolution().result(), bray_bound_tree::BoundCallResult::LazyFuture(_)) {
                let function =
                    self.materialize_synthetic_place(current, Self::retained_source(source), function, callable)?;

                let receiver =
                    self.materialize_synthetic_place(current, Self::retained_source(source), receiver, pointer)?;

                (MirOperand::Copy(function), MirOperand::Move(receiver))
            } else {
                (function, receiver)
            };

        let target = MirCallTarget::Indirect { callee: function, abi: selection.abi() };

        *value = receiver;

        Ok(target)
    }

    /// Returns the place of the value that the box in an input of a call hides.
    fn lower_hidden_value(
        &mut self,
        current: MirBlockId,
        source: &MirSourceAnchor,
        input: &MirOperand,
        kind: BorrowKind,
    ) -> Result<MirPlace, LoweringError> {
        let (MirOperand::Move(owner) | MirOperand::Copy(owner)) = input else {
            panic!("a call holds its receiver in an input of its own: {input:?}");
        };

        let TypeData::OwnedIndirection { target, .. } = self.input.semantic_values().type_data(owner.ty()) else {
            panic!("a consumed trait view arrives in its box: {owner:?}");
        };

        let target = *target;

        let borrow = self
            .owned_target_call(owner.ty(), kind)
            .expect("the check plans how a consumed trait view leaves its box");

        self.project_owned_target(current, source, owner, borrow, target)
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "a slot lookup reads one witness slot of the view with its callable and pointer types"
    )]
    fn lower_trait_view_lookup(
        &mut self,
        id: BoundExpressionId,
        current: MirBlockId,
        source: &MirSourceAnchor,
        view: MirOperand,
        slot: SymbolOrdinal,
        callable: bray_symbols::TypeId,
        pointer: bray_symbols::TypeId,
    ) -> Result<(MirOperand, MirOperand), LoweringError> {
        let values = self.input.semantic_values();
        let pair = values.intern_type(TypeData::tuple([callable, pointer]))?;

        let pair = self.push_typed_value_operation(
            id,
            current,
            Self::retained_source(source),
            MirOperationKind::TraitViewMethod { operand: view, slot },
            pair,
        )?;

        let function = self.push_typed_value_operation(
            id,
            current,
            Self::retained_source(source),
            MirOperationKind::PatternProjection {
                subject: pair.clone(),
                projection: PatternProjection::TupleElement(SymbolOrdinal::new(0)),
                operation: PatternOperation::Copy,
            },
            callable,
        )?;

        let receiver = self.push_typed_value_operation(
            id,
            current,
            Self::retained_source(source),
            MirOperationKind::PatternProjection {
                subject: pair,
                projection: PatternProjection::TupleElement(SymbolOrdinal::new(1)),
                operation: PatternOperation::Consume,
            },
            pointer,
        )?;

        Ok((function, receiver))
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "a default member call needs the selection, member ordinal, result type, view, and staged arguments"
    )]
    pub(in crate::lowering) fn lower_trait_view_default_target(
        &mut self,
        id: BoundExpressionId,
        current: MirBlockId,
        source: &MirSourceAnchor,
        selection: &SelectedCall,
        ordinal: u32,
        result: bray_symbols::TypeId,
        view: MirOperand,
        arguments: &mut [MirOperand],
    ) -> Result<MirCallTarget, LoweringError> {
        let BoundCallableTarget::TraitView { defaults, .. } = selection.target() else {
            panic!("view default retains its table slot")
        };

        let slot = SymbolOrdinal::new(
            defaults
                .raw()
                .checked_add(ordinal)
                .expect("view default slot fits its checked table"),
        );

        let consumes = self.consumes_trait_view(selection);

        // A provider only looks at the receiver, so a value that the method consumes later stays in its box.
        let view = if consumes {
            let hidden = self.lower_hidden_value(current, source, &view, BorrowKind::Shared)?;

            MirOperand::Copy(hidden.dereferenced().expect("the storage policy lends the value"))
        } else {
            view
        };

        let values = self.input.semantic_values();
        let byte = self.representation_type(RepresentationRole::ScalarU8)?;

        let pointer = values.intern_type(TypeData::Borrow { kind: BorrowKind::Shared, target: byte })?;

        // The provider borrows the receiver as the method declares it. A borrowed receiver is itself a pointer to the value.
        let observed = if consumes {
            pointer
        } else {
            values.intern_type(TypeData::Borrow { kind: BorrowKind::Shared, target: pointer })?
        };

        let inputs = std::iter::once(observed)
            .chain(arguments.iter().skip(1).map(|argument| self.builder.operand_type(argument)));

        let callable = values.intern_type(TypeData::Callable(view_default_type(inputs, result)))?;

        let (function, receiver) = self.lower_trait_view_lookup(id, current, source, view, slot, callable, pointer)?;

        let receiver = if consumes {
            receiver
        } else {
            let place = self.materialize_synthetic_place(current, Self::retained_source(source), receiver, pointer)?;

            self.push_typed_value_operation(
                id,
                current,
                Self::retained_source(source),
                MirOperationKind::Borrow { kind: BorrowKind::Shared, place },
                observed,
            )?
        };

        *arguments
            .first_mut()
            .expect("view provider retains its receiver-first observed input") = receiver;

        Ok(MirCallTarget::Indirect {
            callee: function,
            abi: bray_symbols::CallableAbi::Bray,
        })
    }
}
