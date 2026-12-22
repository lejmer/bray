use bray_bound_tree::{
    BoundExecutionSite, BoundExpression, BoundExpressionId, CheckedMemoryOperationKind, IterationSourceMode,
    SelectedCall, SemanticSelection, StorageAccessPurpose, StorageIdentity,
};
use bray_compiler_known::{ImplementationHook, RepresentationRole};
use bray_ir::{
    MirBlockId, MirBlockKind, MirCall, MirCallTarget, MirCallableReference, MirEdge, MirMemoryOperation, MirOperand,
    MirOperationKind, MirPatternPredicate, MirPlace, MirProjection, MirProjectionKind, MirRequiredProof,
    MirSourceAnchor, MirStoreKind, MirTerminatorKind,
};
use bray_symbols::{BorrowKind, CallableAbi, ReceiverMode, TypeData, TypeId};

use super::super::super::super::LoweringError;
use super::super::super::super::block::LoweredExpression;
use super::super::super::super::lowerer::Lowerer;
use super::range::is_range_iterate_hook;

pub(super) struct Iteration {
    pub(super) header: MirBlockId,
    pub(super) item: MirBlockId,
    pub(super) exhausted: MirBlockId,
    pub(super) element: MirPlace,
    pub(super) source: bray_ir::MirSourceAnchor,
}

impl Lowerer<'_> {
    pub(in crate::lowering::expression) fn lower_iteration_call(
        &mut self,
        id: BoundExpressionId,
        current: MirBlockId,
        selection: &SelectedCall,
    ) -> Result<Option<LoweredExpression>, LoweringError> {
        match selection.implementation_hook() {
            hook if is_range_iterate_hook(hook) => {
                let receiver = selection.receiver().unwrap_or_else(|| {
                    panic!("lowering contract violation: MissingSemanticSelection {value:?}", value = id)
                });

                let source = self.expression_source(id);

                let (lowered, _) = self.lower_selected_receiver_input(id, receiver, current, &source)?;

                let Some(current) = lowered.block else {
                    return Ok(Some(lowered));
                };

                let operand = lowered.value.expect("range iteration retains its staged receiver");

                let value = if matches!(receiver.mode(), ReceiverMode::Shared | ReceiverMode::Mutable) {
                    MirOperand::Copy(self.staged_receiver_target(&operand, receiver.target_type()))
                } else {
                    operand
                };

                Ok(Some(LoweredExpression::continuing(current, Some(value), source)))
            }
            Some(ImplementationHook::RangeNext) => self.lower_range_next_call(id, current, selection).map(Some),
            Some(hook @ (ImplementationHook::GeneratorSharedIterate | ImplementationHook::GeneratorMoveIterate)) => {
                let receiver = selection.receiver().expect("selected generator iterate retains its receiver");

                let (lowered, receiver_type) =
                    self.lower_selected_receiver_input(id, receiver, current, &self.expression_source(id))?;

                let Some(block) = lowered.block else {
                    return Ok(Some(lowered));
                };

                let value = lowered.value.expect("generator receiver produces a value");

                let generator = match self.input.semantic_values().type_data(receiver_type) {
                    bray_symbols::TypeData::Borrow { target, .. } => *target,
                    bray_symbols::TypeData::Generator(_) => receiver_type,
                    _ => panic!("generator iterate retains its generator receiver"),
                };

                let cursor = self.expression_type(id);

                let (block, value) = self
                    .iteration_lowering(id)
                    .generator_cursor(block, value, generator, cursor, hook)?;

                Ok(Some(LoweredExpression::continuing(
                    block,
                    Some(value),
                    self.expression_source(id),
                )))
            }
            Some(hook @ (ImplementationHook::GeneratorSharedNext | ImplementationHook::GeneratorMoveNext)) => {
                let receiver = selection.receiver().expect("selected generator next retains its receiver");

                let source = self.expression_source(id);

                let (lowered, _) = self.lower_selected_receiver_input(id, receiver, current, &source)?;

                let Some(current) = lowered.block else {
                    return Ok(Some(lowered));
                };

                let operand = lowered.value.expect("generator next retains its staged receiver");
                let cursor = self.staged_receiver_target(&operand, receiver.target_type());

                let result = self.expression_type(id);

                let (block, value) = self.iteration_lowering(id).generator_next(current, cursor, result, hook)?;

                Ok(Some(LoweredExpression::continuing(block, Some(value), source)))
            }
            _ => Ok(None),
        }
    }

    pub(super) fn begin_iteration(
        &mut self,
        id: BoundExpressionId,
        source_expression: BoundExpressionId,
        current: MirBlockId,
    ) -> Result<Option<Iteration>, LoweringError> {
        // Lowering mutates the MIR builder after consulting this immutable checked selection.
        let selection = self.iteration_selection(id).clone();
        let source = self.expression_source(id);

        let direct_range_source = is_range_iterate_hook(
            self.input
                .available_compiler_known_symbols()
                .symbol_implementation(selection.iterate().definition().symbol()),
        );

        let source_value = if direct_range_source {
            self.lower_range_iteration_source(
                BoundExecutionSite::Iterate(id),
                source_expression,
                selection.mode(),
                current,
            )?
        } else {
            self.lower_iteration_source(
                BoundExecutionSite::Iterate(id),
                source_expression,
                selection.mode(),
                selection.source_type(),
                current,
            )?
        };

        let Some(mut current) = source_value.block else {
            return Ok(None);
        };

        let Some(source_operand) = source_value.value else {
            panic!(
                "lowering contract violation: MissingOperationResult {value:?}",
                value = source_expression
            );
        };

        let iterate_hook = self
            .input
            .available_compiler_known_symbols()
            .symbol_implementation(selection.iterate().definition().symbol());

        let generated = self.filled_array(id);

        let count = match iterate_hook {
            Some(ImplementationHook::SequenceIterate | ImplementationHook::ArrayMoveIterate) if generated.is_some() => {
                Some(self.sequence_count(id, current, &source_operand, selection.source_type())?)
            }
            _ => None,
        };

        let cursor_value = if direct_range_source {
            source_operand
        } else if let Some(
            hook @ (ImplementationHook::GeneratorSharedIterate | ImplementationHook::GeneratorMoveIterate),
        ) = iterate_hook
        {
            // Consuming a borrowed generator selects the shared protocol on the borrowed generator.
            let generator = self.input.semantic_values().unborrowed_type(selection.source_type());

            let (continuation, value) = self.iteration_lowering(id).generator_cursor(
                current,
                source_operand,
                generator,
                selection.cursor_type(),
                hook,
            )?;

            current = continuation;

            value
        } else {
            let (continuation, cursor_value) = self.push_checked_call(
                id,
                current,
                Self::retained_source(&source),
                protocol_call(selection.iterable(), source_operand, selection.cursor_type()),
                selection.cursor_type(),
            )?;

            current = continuation;

            cursor_value
        };

        // The cursor comes from what the loop walks, so its storage points there.
        let cursor = self.iteration_place(
            source_expression,
            StorageIdentity::InvocationResult(bray_bound_tree::BoundExecutionSite::Iterate(id)),
            selection.cursor_type(),
        )?;

        let step_type = self
            .input
            .storage_plan()
            .invocation_result(BoundExecutionSite::Next(id))
            .and_then(|access| self.input.storage_plan().access(access))
            .expect("checked next invocation owns its nullable result")
            .reached_type();

        let step =
            self.iteration_place(id, StorageIdentity::InvocationResult(BoundExecutionSite::Next(id)), step_type)?;

        let element = MirPlace::new(
            step.storage(),
            [MirProjection::new(
                MirProjectionKind::NullableValue,
                step_type,
                selection.element_type(),
            )],
            selection.element_type(),
        );

        self.builder.push_operation(
            current,
            Self::retained_source(&source),
            MirOperationKind::Store {
                kind: MirStoreKind::Initialize,
                destination: Self::retained_place(&cursor),
                value: cursor_value,
            },
            None,
        )?;

        let header = self
            .builder
            .push_block(Self::retained_source(&source), MirBlockKind::Ordinary)?;

        self.builder.set_terminator(
            current,
            Self::retained_source(&source),
            MirTerminatorKind::Goto(MirEdge::new(header, [])),
        );

        if let Some(array) = generated {
            let proof = match count {
                Some(count) => MirRequiredProof::ElementsFillArray { count, array },
                None => MirRequiredProof::RangeFillsArray { range: cursor.storage(), array },
            };

            self.builder.require_proof(current, proof);
        }

        let (item, exhausted) = if self.is_range_type(selection.cursor_type()) {
            let next = self.iteration_lowering(id).range_step(header, &cursor)?;

            let present =
                self.push_nullable_present(id, next.item, Self::retained_source(&source), next.value, step_type)?;

            self.store_iteration_step(next.item, &source, step, present)?;

            (next.item, next.exhausted)
        } else {
            let (completed, next_value) = self.next_iteration_value(id, header, &cursor, &selection, step_type)?;

            let item = self
                .builder
                .push_block(Self::retained_source(&source), MirBlockKind::Ordinary)?;

            let exhausted = self
                .builder
                .push_block(Self::retained_source(&source), MirBlockKind::Ordinary)?;

            self.store_iteration_step(completed, &source, Self::retained_place(&step), next_value)?;

            // A `next` that declares the result `Element` instead of `Element?` never runs out of elements.
            let continuation = if self.input.presents_result(selection.next().definition()) {
                MirTerminatorKind::Goto(MirEdge::new(item, []))
            } else {
                MirTerminatorKind::PatternBranch {
                    subject: MirOperand::Copy(step),
                    predicate: MirPatternPredicate::NullablePresent,
                    matched: MirEdge::new(item, []),
                    unmatched: MirEdge::new(exhausted, []),
                }
            };

            self.builder
                .set_terminator(completed, Self::retained_source(&source), continuation);

            (item, exhausted)
        };

        Ok(Some(Iteration { header, item, exhausted, element, source }))
    }

    /// Returns the type of the array that an iteration fills, if it is the one of an array generator.
    fn filled_array(&self, iteration: BoundExpressionId) -> Option<TypeId> {
        let generated = self.yield_targets.last()?.filled_by(iteration)?;

        matches!(self.input.semantic_values().type_data(generated), TypeData::Array { .. }).then_some(generated)
    }

    /// Returns how many elements an iterated array or slice has.
    fn sequence_count(
        &mut self,
        id: BoundExpressionId,
        block: MirBlockId,
        operand: &MirOperand,
        source_type: TypeId,
    ) -> Result<MirOperand, LoweringError> {
        let integer = self.representation_type(RepresentationRole::ScalarUsize)?;
        let values = self.input.semantic_values();

        if let TypeData::Array { length, .. } = values.type_data(values.unborrowed_type(source_type)) {
            return Ok(MirOperand::ConstantTerm { term: *length, ty: integer });
        }

        let slice = match operand {
            MirOperand::Move(place) => MirOperand::Copy(Self::retained_place(place)),
            operand => Self::retained_operand(operand),
        };

        let slice_type = self.builder.operand_type(&slice);
        let source = self.expression_source(id);

        self.push_typed_value_operation(
            id,
            block,
            source,
            MirOperationKind::Memory(Box::new(MirMemoryOperation::new(
                CheckedMemoryOperationKind::SequenceLength,
                [slice],
                [slice_type],
                Some(integer),
            ))),
            integer,
        )
    }

    /// Stores what one step of an iteration gives.
    fn store_iteration_step(
        &mut self,
        block: MirBlockId,
        source: &MirSourceAnchor,
        step: MirPlace,
        value: MirOperand,
    ) -> Result<(), LoweringError> {
        self.builder.push_operation(
            block,
            Self::retained_source(source),
            MirOperationKind::Store {
                kind: MirStoreKind::Initialize,
                destination: step,
                value,
            },
            None,
        )?;

        Ok(())
    }

    fn next_iteration_value(
        &mut self,
        id: BoundExpressionId,
        header: MirBlockId,
        cursor: &MirPlace,
        selection: &bray_bound_tree::SelectedIterationSource,
        step_type: bray_symbols::TypeId,
    ) -> Result<(MirBlockId, MirOperand), LoweringError> {
        let source = self.expression_source(id);

        let (completed, next_value) = if let Some(
            hook @ (ImplementationHook::GeneratorSharedNext | ImplementationHook::GeneratorMoveNext),
        ) = self
            .input
            .available_compiler_known_symbols()
            .symbol_implementation(selection.next().definition().symbol())
        {
            self.iteration_lowering(id)
                .generator_next(header, Self::retained_place(cursor), step_type, hook)?
        } else {
            let receiver_type = self.input.semantic_values().intern_type(bray_symbols::TypeData::Borrow {
                kind: BorrowKind::Mutable,
                target: selection.cursor_type(),
            })?;

            let receiver = self.push_typed_value_operation(
                id,
                header,
                Self::retained_source(&source),
                MirOperationKind::Borrow {
                    kind: BorrowKind::Mutable,
                    place: Self::retained_place(cursor),
                },
                receiver_type,
            )?;

            let call = protocol_call(selection.iterator(), receiver, step_type);

            let call = if selection.is_finite() {
                call.with_finite_step()
            } else {
                call
            };

            self.push_checked_call(id, header, Self::retained_source(&source), call, step_type)?
        };

        Ok((completed, next_value))
    }

    fn lower_iteration_source(
        &mut self,
        invocation: BoundExecutionSite,
        expression: BoundExpressionId,
        mode: IterationSourceMode,
        ty: bray_symbols::TypeId,
        current: MirBlockId,
    ) -> Result<LoweredExpression, LoweringError> {
        let kind = match mode {
            IterationSourceMode::Shared => Some(BorrowKind::Shared),
            IterationSourceMode::Mutable => Some(BorrowKind::Mutable),
            IterationSourceMode::Move => None,
        };

        let Some(kind) = kind else {
            let lowered = self.lower_expression(expression, current)?;

            let Some(current) = lowered.block else {
                return Ok(lowered);
            };

            let source = self.expression_source(expression);
            let operand = lowered.value.expect("a consumed iteration source produces its value");

            let (current, operand) = self.consume_staged_input(invocation, current, &source, operand, true)?;

            return Ok(LoweredExpression::continuing(current, Some(operand), source));
        };

        let plan = self.storage_access_plan(invocation, |purpose| purpose == StorageAccessPurpose::Borrow(kind));

        self.lower_materialized_access_place_with(expression, plan.access(), current, |lowerer, current, place| {
            let source = lowerer.expression_source(expression);

            let ty = lowerer
                .input
                .semantic_values()
                .intern_type(bray_symbols::TypeData::Borrow { kind, target: ty })?;

            let commit = lowerer.builder.push_operation(
                current,
                Self::retained_source(&source),
                MirOperationKind::Borrow { kind, place },
                Some(ty),
            )?;

            let value = commit.result().map(MirOperand::Value).unwrap_or_else(|| {
                panic!(
                    "lowering contract violation: MissingOperationResult {value:?}",
                    value = expression
                )
            });

            Ok(LoweredExpression::continuing(current, Some(value), source))
        })
    }

    fn iteration_selection(&self, expression: BoundExpressionId) -> &bray_bound_tree::SelectedIterationSource {
        self.input
            .semantic_selections()
            .expression(expression)
            .and_then(|selection| match selection {
                SemanticSelection::Iteration(iteration) => Some(iteration),
                _ => None,
            })
            .unwrap_or_else(|| {
                panic!(
                    "lowering contract violation: MissingSemanticSelection {value:?}",
                    value = expression
                )
            })
    }

    /// Returns the place of a storage that a loop makes, with the origin of `expression`.
    fn iteration_place(
        &mut self,
        expression: BoundExpressionId,
        identity: StorageIdentity,
        ty: bray_symbols::TypeId,
    ) -> Result<MirPlace, LoweringError> {
        let (id, _) = self
            .input
            .storage_plan()
            .identity_entries()
            .find(|(_, candidate)| *candidate == identity)
            .unwrap_or_else(|| {
                panic!(
                    "lowering contract violation: MissingIterationStorage {value:?}",
                    value = expression
                )
            });

        let origin = self
            .input
            .unit()
            .view()
            .expression(expression)
            .map(BoundExpression::origin)
            .unwrap_or_else(|| panic!("lowering contract violation: MissingBoundNode {value:?}", value = expression));

        self.place_for_identity(id, ty, origin)
    }
}

/// Returns the call of an operation of an iteration protocol with its only input.
fn protocol_call(
    operation: bray_bound_tree::SelectedIterationProtocolOperation,
    input: MirOperand,
    result: bray_symbols::TypeId,
) -> MirCall {
    let witness = operation
        .witness()
        .map(|witness| bray_bound_tree::SelectedImplementationWitness::new(operation.requirement(), witness));

    let call = MirCall::protocol(
        MirCallTarget::Direct(MirCallableReference::new(operation.callable(), CallableAbi::Bray)),
        bray_bound_tree::BoundCallResult::Immediate(result),
        [input],
        witness,
    );

    if witness.is_some() {
        call
    } else {
        call.with_trait_dispatch(operation.requirement())
    }
}
