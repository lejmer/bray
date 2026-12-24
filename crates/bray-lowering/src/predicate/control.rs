use bray_bound_tree::{CheckedTemplateNodeId, CheckedTemplateShortCircuitKind};
use bray_compiler_known::RepresentationRole;
use bray_ir::{
    MirBlockId, MirBlockKind, MirCall, MirCallTarget, MirEdge, MirImmediateValue, MirOperand, MirOperationKind,
    MirPlace, MirProjectionKind, MirRuntimeReference, MirStorageKind, MirTerminatorKind, PatternOperation,
    PatternProjection,
};
use bray_runtime_interface::RuntimeAbiRole;
use bray_symbols::{BorrowKind, SymbolOrdinal, TypeData, TypeId};

use super::core::{PredicateLowerer, PredicateLoweringContext, PredicateViewEntry, capacity};

impl<C: PredicateLoweringContext + ?Sized> PredicateLowerer<'_, C> {
    #[expect(
        clippy::too_many_arguments,
        reason = "conditional predicate lowering joins checked branch nodes, merge state, and result type"
    )]
    pub(super) fn conditional(
        &mut self,
        block: MirBlockId,
        owner: CheckedTemplateNodeId,
        condition: CheckedTemplateNodeId,
        when_true: CheckedTemplateNodeId,
        when_false: CheckedTemplateNodeId,
        states: &[(Option<CheckedTemplateNodeId>, Option<CheckedTemplateNodeId>)],
        ty: TypeId,
    ) -> Result<(MirBlockId, MirOperand), C::Error> {
        let condition_node = condition;

        let (block, condition) = self.node(block, condition)?;

        if let MirOperand::Immediate { value: MirImmediateValue::Boolean(selected), .. } = &condition {
            let mut outputs = Vec::with_capacity(states.len());

            let result = self.conditional_value(
                block,
                if *selected {
                    when_true
                } else {
                    when_false
                },
                condition_node,
                *selected,
                states,
                &mut outputs,
            )?;

            self.outputs.insert(owner, outputs);

            return Ok(result);
        }

        let excluded = |node: CheckedTemplateNodeId| {
            matches!(
                self.template.nodes()[usize::try_from(node.raw()).expect("checked node fits host")].operation(),
                bray_bound_tree::CheckedTemplateOperation::Unreachable
            )
        };

        let (true_excluded, false_excluded) = (excluded(when_true), excluded(when_false));

        if true_excluded || false_excluded {
            assert!(
                !(true_excluded && false_excluded),
                "admitted predicate conditional retains a normal result path"
            );

            let (success, failure) = self.branch_blocks(block, condition)?;

            let (excluded, continued, value) = if true_excluded {
                (success, failure, when_false)
            } else {
                (failure, success, when_true)
            };

            self.terminate(excluded, MirTerminatorKind::Unreachable)?;

            let mut outputs = Vec::with_capacity(states.len());

            let result =
                self.conditional_value(continued, value, condition_node, !true_excluded, states, &mut outputs)?;

            self.outputs.insert(owner, outputs);

            return Ok(result);
        }

        let mut true_states = Vec::with_capacity(states.len());
        let mut false_states = Vec::with_capacity(states.len());

        let result = self.branch_values(
            block,
            condition,
            ty,
            |lowerer, block| {
                lowerer.conditional_value(block, when_true, condition_node, true, states, &mut true_states)
            },
            |lowerer, block| {
                lowerer.conditional_value(block, when_false, condition_node, false, states, &mut false_states)
            },
        )?;

        let outputs = true_states
            .into_iter()
            .zip(false_states)
            .map(|(left, right)| match (left, right) {
                (Some(left), Some(right)) => {
                    assert_eq!(left, right, "conditional owner retains one private storage home");

                    Some(left)
                }
                (Some(value), None) | (None, Some(value)) => Some(value),
                (None, None) => {
                    unreachable!("checked state exists on at least one conditional path")
                }
            })
            .collect();

        self.outputs.insert(owner, outputs);

        Ok(result)
    }

    fn conditional_value(
        &mut self,
        block: MirBlockId,
        value: CheckedTemplateNodeId,
        condition: CheckedTemplateNodeId,
        selected: bool,
        states: &[(Option<CheckedTemplateNodeId>, Option<CheckedTemplateNodeId>)],
        outputs: &mut Vec<Option<MirOperand>>,
    ) -> Result<(MirBlockId, MirOperand), C::Error> {
        let known = self.boolean_value(selected);

        let previous = self
            .values
            .insert(condition, known)
            .expect("conditional evaluates its condition before entering an alternative");

        let (mut block, value) = self.node(block, value)?;

        for (left, right) in states {
            let state = if selected {
                left
            } else {
                right
            };

            outputs.push(if let Some(state) = state {
                let (continued, state) = self.node(block, *state)?;

                block = continued;

                let MirOperand::Copy(place) = &state else {
                    panic!("changed owner retains its private storage: {state:?}");
                };

                assert!(
                    self.private_homes.contains(&place.storage()),
                    "owner state uses invocation-private storage"
                );

                Some(state)
            } else {
                None
            });
        }

        self.values.insert(condition, previous);

        Ok((block, value))
    }

    pub(super) fn short_circuit(
        &mut self,
        block: MirBlockId,
        kind: CheckedTemplateShortCircuitKind,
        left: CheckedTemplateNodeId,
        right: CheckedTemplateNodeId,
    ) -> Result<(MirBlockId, MirOperand), C::Error> {
        let (block, left) = self.node(block, left)?;

        let evaluate_when_true = kind == CheckedTemplateShortCircuitKind::And;

        self.branch_values(
            block,
            left,
            self.boolean,
            |lowerer, block| {
                if evaluate_when_true {
                    lowerer.node(block, right)
                } else {
                    Ok((block, lowerer.boolean_value(true)))
                }
            },
            |lowerer, block| {
                if evaluate_when_true {
                    Ok((block, lowerer.boolean_value(false)))
                } else {
                    lowerer.node(block, right)
                }
            },
        )
    }

    pub(super) fn branch_values(
        &mut self,
        block: MirBlockId,
        condition: MirOperand,
        ty: TypeId,
        when_true: impl FnOnce(&mut Self, MirBlockId) -> Result<(MirBlockId, MirOperand), C::Error>,
        when_false: impl FnOnce(&mut Self, MirBlockId) -> Result<(MirBlockId, MirOperand), C::Error>,
    ) -> Result<(MirBlockId, MirOperand), C::Error> {
        if let MirOperand::Immediate { value: MirImmediateValue::Boolean(selected), .. } = &condition {
            return if *selected {
                when_true(self, block)
            } else {
                when_false(self, block)
            };
        }

        let (success, failure) = self.branch_blocks(block, condition)?;

        let join = self
            .builder
            .push_block(self.source.clone(), MirBlockKind::Ordinary)
            .map_err(capacity)?;

        let retained = self.inserted.len();

        let (success, when_true) = when_true(self, success)?;

        self.rewind_values(retained);

        let (failure, when_false) = when_false(self, failure)?;

        self.rewind_values(retained);

        let common = self.common_type(&when_true, &when_false, ty)?;
        let when_true = self.convert(success, when_true, common)?;
        let when_false = self.convert(failure, when_false, common)?;
        let value = self.parameter(join, common)?;

        self.terminate(success, MirTerminatorKind::Goto(MirEdge::new(join, [when_true])))?;

        self.terminate(failure, MirTerminatorKind::Goto(MirEdge::new(join, [when_false])))?;

        Ok((join, MirOperand::Value(value)))
    }

    pub(super) fn branch_blocks(
        &mut self,
        block: MirBlockId,
        condition: MirOperand,
    ) -> Result<(MirBlockId, MirBlockId), C::Error> {
        let success = self
            .builder
            .push_block(self.source.clone(), MirBlockKind::Ordinary)
            .map_err(capacity)?;

        let failure = self
            .builder
            .push_block(self.source.clone(), MirBlockKind::Ordinary)
            .map_err(capacity)?;

        self.terminate(
            block,
            MirTerminatorKind::Branch {
                condition,
                then_edge: MirEdge::new(success, []),
                else_edge: MirEdge::new(failure, []),
            },
        )?;

        Ok((success, failure))
    }

    pub(super) fn rewind_values(&mut self, retained: usize) {
        while self.inserted.len() > retained {
            let id = self.inserted.pop().expect("branch cache contains its newly inserted value");

            self.outputs.remove(&id);

            self.values
                .remove(&id)
                .expect("branch-local value is retained until its branch ends");
        }
    }

    pub(super) fn boolean_value(&self, value: bool) -> MirOperand {
        MirOperand::Immediate {
            value: MirImmediateValue::Boolean(value),
            ty: self.boolean,
        }
    }
}

impl<C: PredicateLoweringContext + ?Sized> PredicateLowerer<'_, C> {
    pub(super) fn variant_test(
        &mut self,
        block: MirBlockId,
        subject: MirOperand,
        variant: bray_symbols::UnionVariantSymbolId,
    ) -> Result<(MirBlockId, MirOperand), C::Error> {
        let join = self
            .builder
            .push_block(self.source.clone(), MirBlockKind::Ordinary)
            .map_err(capacity)?;

        let result = self.parameter(join, self.boolean)?;

        self.terminate(
            block,
            MirTerminatorKind::PatternBranch {
                subject,
                predicate: bray_ir::MirPatternPredicate::ActiveUnionVariant(variant),
                matched: MirEdge::new(join, [self.boolean_value(true)]),
                unmatched: MirEdge::new(join, [self.boolean_value(false)]),
            },
        )?;

        Ok((join, MirOperand::Value(result)))
    }
}

impl<C: PredicateLoweringContext + ?Sized> PredicateLowerer<'_, C> {
    pub(super) fn call(
        &mut self,
        mut block: MirBlockId,
        (call, parameters): (MirCall, Vec<TypeId>),
    ) -> Result<(MirBlockId, MirOperand), C::Error> {
        let ty = call.result().ty();

        // Compiler operations retain checked operand types. Catalog receiver markers are not ABI input types.
        if let Some(value) = self.builtin_call(block, &call, ty)? {
            return Ok((block, value));
        }

        assert_eq!(
            call.arguments().len(),
            parameters.len(),
            "selected predicate call retains its complete parameter mapping"
        );

        let mut parameters = parameters.into_iter();

        let call = call.try_map_inputs(|value| {
            self.convert(
                block,
                value.clone(),
                parameters.next().expect("checked argument has its formal parameter"),
            )
        })?;

        let call = match self.context.predicate_view_entry(&call)? {
            Some(PredicateViewEntry::Method { slot, ty }) => self.view_method_call(block, call, slot, ty)?,
            Some(PredicateViewEntry::Default { slot }) => self.view_default_call(block, call, slot)?,
            None => call,
        };

        let presents_result = call.presents_result();
        let fallible = call.may_propagate_panic();
        let mut value = self.value(block, MirOperationKind::Call(Box::new(call)), ty)?;

        if fallible {
            (block, value) = self.returned_value(block, value)?;
        }

        // The declaration says `T` where the function returns the present state of a `T?`.
        if presents_result {
            let TypeData::Nullable(present) = *self.context.semantic_values().type_data(ty) else {
                panic!("a presented result is nullable: {ty:?}");
            };

            value = self.value(
                block,
                MirOperationKind::PatternProjection {
                    subject: value,
                    projection: PatternProjection::NullableValue,
                    operation: PatternOperation::Consume,
                },
                present,
            )?;
        }

        Ok((block, value))
    }

    /// Continues with the value of a call that can also end by a panic or a cancellation.
    fn returned_value(&mut self, block: MirBlockId, value: MirOperand) -> Result<(MirBlockId, MirOperand), C::Error> {
        let report_type = self.context.representation_type(RepresentationRole::PanicReport)?;

        let storage = self
            .builder
            .push_storage(self.source.clone(), MirStorageKind::Temporary, report_type)
            .map_err(capacity)?;

        let report = MirPlace::new(storage, [], report_type);

        let panicked = self
            .builder
            .push_block(self.source.clone(), MirBlockKind::Ordinary)
            .map_err(capacity)?;

        let cancelled = self
            .builder
            .push_block(self.source.clone(), MirBlockKind::Ordinary)
            .map_err(capacity)?;

        let runtime = MirRuntimeReference::new(RuntimeAbiRole::PanicPropagation, self.builder.target().runtime_abi());

        self.terminate(
            panicked,
            MirTerminatorKind::PropagatePanic { report: MirOperand::Move(report.clone()), runtime },
        )?;

        self.terminate(
            cancelled,
            MirTerminatorKind::PropagateCancellation { report: MirOperand::Move(report.clone()), runtime },
        )?;

        let (continued, value) = crate::continuation::check_call_outcome(
            &mut self.builder,
            block,
            &self.source,
            panicked,
            cancelled,
            report,
            Some(value),
        )
        .map_err(capacity)?;

        let value = value.expect("predicate call retains its checked result");

        let MirOperand::Value(result) = &value else {
            unreachable!("call continuation retains its block parameter");
        };

        self.value_blocks.insert(*result, continued);

        for target in [continued, panicked, cancelled] {
            self.predecessor(block, target)?;
        }

        Ok((continued, value))
    }

    /// Reads the function that a trait view holds for the method of `call`, and calls it with the value of the view.
    fn view_method_call(
        &mut self,
        block: MirBlockId,
        call: MirCall,
        slot: SymbolOrdinal,
        method: TypeId,
    ) -> Result<MirCall, C::Error> {
        let values = self.context.semantic_values();
        let intern = |data| values.intern_type(data).map_err(crate::SyntheticLoweringError::SemanticValue);

        let TypeData::Callable(callable) = values.type_data(method) else {
            panic!("a view method retains its callable type: {method:?}");
        };

        let byte = self.context.representation_type(RepresentationRole::ScalarU8)?;
        let pointer = intern(TypeData::Borrow { kind: BorrowKind::Shared, target: byte })?;

        let function = intern(TypeData::Callable(crate::lowering::expression::trait_view::view_method_type(
            callable,
            pointer,
            call.result().ty(),
        )))?;

        let view = call
            .arguments()
            .first()
            .expect("a view calls only methods, which have a receiver")
            .value()
            .clone();

        let (callee, receiver) = self.view_table_entry(block, view, slot, function, pointer)?;

        let mut receiver = Some(receiver);

        let abi = call.target().abi();
        let call = call.try_map_inputs(|value| Ok(receiver.take().unwrap_or_else(|| value.clone())))?;

        Ok(call.with_view_method(MirCallTarget::Indirect { callee, abi }))
    }

    /// Reads the function that a trait view holds for an omitted argument, and calls it with the value of the view and
    /// the arguments before the omitted one.
    fn view_default_call(
        &mut self,
        block: MirBlockId,
        call: MirCall,
        slot: SymbolOrdinal,
    ) -> Result<MirCall, C::Error> {
        let values = self.context.semantic_values();
        let intern = |data| values.intern_type(data).map_err(crate::SyntheticLoweringError::SemanticValue);

        let byte = self.context.representation_type(RepresentationRole::ScalarU8)?;
        let pointer = intern(TypeData::Borrow { kind: BorrowKind::Shared, target: byte })?;
        let observed = intern(TypeData::Borrow { kind: BorrowKind::Shared, target: pointer })?;

        let mut arguments = call.arguments().iter().map(bray_ir::MirCallArgument::value);

        let receiver = arguments
            .next()
            .expect("a view calls only methods, which have a receiver")
            .clone();

        let inputs = std::iter::once(observed)
            .chain(arguments.map(|argument| self.builder.operand_type(argument)))
            .collect::<Vec<_>>();

        let function = intern(TypeData::Callable(crate::lowering::expression::trait_view::view_default_type(
            inputs,
            call.result().ty(),
        )))?;

        // The function gets a borrow of each input, and the first input is the borrow of the view.
        let receiver = self.place(block, receiver)?;

        let TypeData::Borrow { target: view, .. } = *values.type_data(receiver.ty()) else {
            panic!("a default value observes its receiver: {receiver:?}");
        };

        let view = MirOperand::Copy(receiver.project(MirProjectionKind::Dereference, view));

        let (callee, value) = self.view_table_entry(block, view, slot, function, pointer)?;

        let value = self.place(block, value)?;

        let mut receiver = Some(self.value(
            block,
            MirOperationKind::Borrow { kind: BorrowKind::Shared, place: value },
            observed,
        )?);

        let abi = call.target().abi();
        let call = call.try_map_inputs(|value| Ok(receiver.take().unwrap_or_else(|| value.clone())))?;

        Ok(call.with_view_method(MirCallTarget::Indirect { callee, abi }))
    }

    /// Returns the function in a slot of a trait view's table and the pointer to the value of the view.
    fn view_table_entry(
        &mut self,
        block: MirBlockId,
        view: MirOperand,
        slot: SymbolOrdinal,
        function: TypeId,
        pointer: TypeId,
    ) -> Result<(MirOperand, MirOperand), C::Error> {
        let pair = self
            .context
            .semantic_values()
            .intern_type(TypeData::tuple([function, pointer]))
            .map_err(crate::SyntheticLoweringError::SemanticValue)?;

        let pair = self.value(block, MirOperationKind::TraitViewMethod { operand: view, slot }, pair)?;

        let mut part = |ordinal, operation, ty| {
            self.value(
                block,
                MirOperationKind::PatternProjection {
                    subject: pair.clone(),
                    projection: PatternProjection::TupleElement(SymbolOrdinal::new(ordinal)),
                    operation,
                },
                ty,
            )
        };

        Ok((
            part(0, PatternOperation::Copy, function)?,
            part(1, PatternOperation::Consume, pointer)?,
        ))
    }
}
