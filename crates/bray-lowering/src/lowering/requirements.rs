use bray_bound_tree::{
    AnyBoundNodeId, BoundCallableTarget, BoundExecutionSite, BoundExpressionId, BoundNodeOrigin,
    SelectedCall, SelectedImplementationWitness, StorageIdentity,
};
use bray_compiler_known::RepresentationRole;
use bray_ir::{
    MirBlockId, MirCall, MirCallArgument, MirCallTarget, MirCallableReference, MirEdge,
    MirOperand, MirOperationKind, MirPlace, MirPredicateReference, MirProjectionKind,
    MirSourceAnchor,
    MirTerminatorKind,
};
use bray_symbols::{
    BorrowKind, CallablePhaseBehavior, CallablePhaseBehaviors, ReceiverMode, TypeId,
};

use super::LoweringError;
use super::lowerer::Lowerer;
use crate::input::EntryCheck;

impl Lowerer<'_> {
    pub(in crate::lowering) fn lower_primitive_requirements(
        &mut self,
        expression: BoundExpressionId,
        block: MirBlockId,
        source: &MirSourceAnchor,
        selection: &SelectedCall,
        values: &[MirOperand],
    ) -> Result<MirBlockId, LoweringError> {
        if self
            .input
            .storage_flow()
            .preconditions_proven(expression.into())
            || selection
                .phase_behaviors()
                .invocation()
                .predicate_requirements()
                .iter()
                .all(|requirement| !requirement.requires_runtime_check())
        {
            return Ok(block);
        }

        assert_eq!(
            values.len(),
            selection.arguments().len() + usize::from(selection.receiver().is_some()),
            "checked primitive requirement retains every evaluated input: {expression:?}"
        );

        let mut arguments = Vec::with_capacity(values.len());
        let offset = usize::from(selection.receiver().is_some());

        for (index, value) in values.iter().enumerate() {
            let argument = if index < offset {
                MirCallArgument::Receiver {
                    parameter: selection
                        .receiver()
                        .expect("receiver-first input retains its selected receiver")
                        .parameter(),
                    value: value.clone(),
                }
            } else {
                let argument = &selection.arguments()[index - offset];

                let (parameter, ordinal) = match argument {
                    bray_bound_tree::SelectedArgument::Explicit {
                        parameter, ordinal, ..
                    } => (*parameter, *ordinal),
                    bray_bound_tree::SelectedArgument::Default {
                        parameter, ordinal, ..
                    } => (Some(*parameter), *ordinal),
                };

                MirCallArgument::Explicit {
                    parameter,
                    ordinal,
                    value: value.clone(),
                }
            };

            arguments.push(argument);
        }

        self.lower_call_requirements(expression, block, source, selection, &arguments)
    }

    pub(super) fn lower_call_requirements(
        &mut self,
        expression: BoundExpressionId,
        block: MirBlockId,
        source: &MirSourceAnchor,
        selection: &SelectedCall,
        arguments: &[MirCallArgument],
    ) -> Result<MirBlockId, LoweringError> {
        if self
            .input
            .storage_flow()
            .preconditions_proven(expression.into())
        {
            return Ok(block);
        }

        let checks = self.requirement_checks(selection, arguments);

        self.lower_requirement_checks(
            expression.into(),
            block,
            source,
            &checks,
            arguments,
            selection.receiver().map(|receiver| receiver.mode()),
            selection.witnesses(),
        )
    }

    pub(in crate::lowering) fn lower_declared_requirements(
        &mut self,
        site: BoundExecutionSite,
        block: MirBlockId,
        source: &MirSourceAnchor,
        callable: MirCallableReference,
        arguments: &[MirCallArgument],
        receiver: Option<ReceiverMode>,
    ) -> Result<MirBlockId, LoweringError> {
        if self.input.storage_flow().preconditions_proven(site) {
            return Ok(block);
        }

        let checks = self.declaration_requirement_checks(callable);

        self.lower_requirement_checks(site, block, source, &checks, arguments, receiver, &[])
    }

    pub(in crate::lowering) fn lower_protocol_requirements(
        &mut self,
        site: BoundExecutionSite,
        block: MirBlockId,
        source: &MirSourceAnchor,
        call: MirCall,
    ) -> Result<(MirBlockId, MirCall), LoweringError> {
        let MirCallTarget::Direct(callable) = call.target() else {
            return Ok((block, call));
        };

        let Some(preconditions) = self
            .input
            .declaration_preconditions(callable.instance().definition())
        else {
            return Ok((block, call));
        };

        if self.input.storage_flow().preconditions_proven(site)
            && self.input.semantic_selections().invoked_callable(site) == Some(callable.instance())
        {
            return Ok((block, call));
        }

        let checks = self.declaration_requirement_checks(*callable);
        let receiver = preconditions.receiver();

        let call = call.try_map_inputs(|value| {
            let ty = self.builder.operand_type(value);

            // The call keeps its input descriptor after ownership moves into staging.
            self.materialize_owned_input(block, source, value.clone(), ty)
        })?;

        let block = self.lower_requirement_checks(
            site,
            block,
            source,
            &checks,
            call.arguments(),
            receiver,
            call.witnesses(),
        )?;

        Ok((block, call))
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "requirement checks join selected predicates, receiver, arguments, and implementation witnesses"
    )]
    fn lower_requirement_checks(
        &mut self,
        site: BoundExecutionSite,
        mut block: MirBlockId,
        source: &MirSourceAnchor,
        checks: &[EntryCheck],
        arguments: &[MirCallArgument],
        receiver: Option<ReceiverMode>,
        witnesses: &[SelectedImplementationWitness],
    ) -> Result<MirBlockId, LoweringError> {
        if checks.is_empty() {
            return Ok(block);
        }

        let expression = site
            .expression()
            .expect("source requirement retains its invocation expression");

        let boolean = self.representation_type(RepresentationRole::ScalarBool)?;

        // Inputs in the receiver-first order that a requirement's positions index.
        let mut staged = arguments
            .iter()
            .enumerate()
            .map(|(index, argument)| match argument {
                MirCallArgument::Receiver { value, .. } => (None, value),
                MirCallArgument::Explicit { value, .. } if receiver.is_some() && index == 0 => {
                    (None, value)
                }
                MirCallArgument::Explicit { ordinal, value, .. } => (Some(*ordinal), value),
            })
            .collect::<Vec<_>>();

        staged.sort_by_key(|(ordinal, _)| *ordinal);

        for check in checks {
            // Checks branch independently. Observe the same staged owners through
            // borrows defined in this clause's block rather than an earlier one.
            let inputs = self.borrow_staged_inputs(
                expression,
                block,
                source,
                receiver,
                check.inputs.iter().map(|position| staged[*position]),
            )?;

            let condition = self.requirement_value(
                expression,
                block,
                source,
                &check.predicate,
                &inputs,
                witnesses,
            )?;

            let (continued, condition) = self.finish_typed_call_panic_check(
                site,
                block,
                source,
                &condition,
                boolean,
                None,
                crate::lowering::expression::CallOutcome::Runtime,
            )?;

            block = continued;

            let (success, failure) = self.branch_on_boolean(block, source, condition)?;

            let message = self.assertion_message(check.message)?;

            self.finish_assertion_report(expression, failure, source, message)?;
            block = success;
        }

        Ok(block)
    }

    fn requirement_value(
        &mut self,
        expression: BoundExpressionId,
        block: MirBlockId,
        source: &MirSourceAnchor,
        reference: &MirPredicateReference,
        inputs: &[MirOperand],
        witnesses: &[SelectedImplementationWitness],
    ) -> Result<MirOperand, LoweringError> {
        let boolean = self.representation_type(RepresentationRole::ScalarBool)?;

        // Each clause shares readonly descriptors of the same evaluated inputs.
        let predicate = MirCall::protocol(
            MirCallTarget::Predicate(reference.clone()),
            bray_bound_tree::BoundCallResult::Immediate(boolean),
            inputs.iter().cloned(),
            witnesses.iter().copied(),
        );

        self.push_typed_value_operation(
            expression,
            block,
            Self::retained_source(source),
            MirOperationKind::Call(predicate),
            boolean,
        )
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "scoped exit checks retain callable, storage, shielding, and continuation destinations"
    )]
    pub(super) fn lower_scoped_exit_requirements(
        &mut self,
        expression: BoundExpressionId,
        mut block: MirBlockId,
        source: &MirSourceAnchor,
        callable: MirCallableReference,
        place: &bray_ir::MirPlace,
        shielded: bool,
        continuations: &mut Vec<MirBlockId>,
    ) -> Result<MirBlockId, LoweringError> {
        if self
            .input
            .storage_flow()
            .preconditions_proven(BoundExecutionSite::ScopedExit(expression))
        {
            return Ok(block);
        }

        let checks = self.declaration_requirement_checks(callable);

        if checks.is_empty() {
            return Ok(block);
        }

        let value = MirOperand::Move(Self::retained_place(place));
        let staged = [(Some(0), &value)];

        for check in checks {
            let inputs = self.borrow_staged_inputs(
                expression,
                block,
                source,
                None,
                check.inputs.iter().map(|position| staged[*position]),
            )?;

            let condition =
                self.requirement_value(expression, block, source, &check.predicate, &inputs, &[])?;

            let (continued, condition) = self.check_scoped_exit_call(
                expression,
                block,
                source,
                shielded,
                continuations,
                false,
                condition,
            )?;

            let (success, failure) = self.branch_on_boolean(continued, source, condition)?;

            let report_type = self.representation_type(RepresentationRole::PanicReport)?;

            let message = self.assertion_message(check.message)?;

            let report = self.push_panic_report(
                expression,
                failure,
                source,
                bray_ir::MirPanicCause::Assertion(message),
                report_type,
            )?;

            if let Some(outcome) = &self.cleanup_outcome {
                let continuation = self.builder.push_block(
                    Self::retained_source(source),
                    self.builder.block_kind(failure),
                )?;

                outcome.retain_report(
                    &mut self.builder,
                    failure,
                    source,
                    bray_ir::MirEdge::new(continuation, []),
                    bray_ir::MirCleanupState::Panicked,
                    report,
                )?;

                continuations.push(continuation);
            } else {
                let super::cleanup::CleanupFailureTargets { panicked, report: destination, .. } = self
                    .register_cleanup_continuation(source, None)?
                    .expect("ordinary scoped exit retains its prepared cleanup failure targets");

                self.push_operation(
                    failure,
                    Self::retained_source(source),
                    MirOperationKind::Store {
                        kind: bray_ir::MirStoreKind::Initialize,
                        destination,
                        value: report,
                    },
                    None,
                )?;

                if shielded {
                    self.cleanup_shield(
                        failure,
                        source,
                        bray_runtime_interface::RuntimeAbiRole::CleanupShieldLeave,
                    )?;
                }

                self.set_terminator(
                    failure,
                    Self::retained_source(source),
                    bray_ir::MirTerminatorKind::Goto(bray_ir::MirEdge::new(panicked, [])),
                )?;
            }

            block = success;
        }

        Ok(block)
    }

    /// Evaluates the guards that the unproven asserted postconditions read, once, before user
    /// code runs. Each check then reads whether its guards held at entry. An inner guard may be
    /// defined only where its enclosing guards hold, so it is evaluated only there.
    pub(super) fn lower_postcondition_guards(
        &mut self,
        mut block: MirBlockId,
        source: &MirSourceAnchor,
    ) -> Result<MirBlockId, LoweringError> {
        let Some(postconditions) = self.input.asserted_postconditions() else {
            return Ok(block);
        };

        // Whether each evaluated chain of enclosing guards held. Sibling groups can have equal
        // guard predicates over different inputs, so a guard is identified with its inputs.
        let mut evaluated = Vec::<(&[EntryCheck], MirPlace)>::new();
        let mut held = Vec::with_capacity(postconditions.entries().len());

        for entry in postconditions.entries() {
            let mut enclosing = None::<MirPlace>;

            for depth in 1..=entry.guards.len() {
                let chain = &entry.guards[..depth];

                let place = match evaluated.iter().find(|(guards, _)| *guards == chain) {
                    Some((_, place)) => Self::retained_place(place),
                    None => {
                        let (continued, place) = self.lower_postcondition_guard(
                            block,
                            source,
                            &chain[depth - 1],
                            enclosing.as_ref(),
                        )?;

                        evaluated.push((chain, Self::retained_place(&place)));
                        block = continued;

                        place
                    }
                };

                enclosing = Some(place);
            }

            held.push(enclosing);
        }

        self.postcondition_guards = held;

        Ok(block)
    }

    /// Evaluates one guard where its enclosing guards held, and stores whether they all held.
    fn lower_postcondition_guard(
        &mut self,
        block: MirBlockId,
        source: &MirSourceAnchor,
        guard: &EntryCheck,
        enclosing: Option<&MirPlace>,
    ) -> Result<(MirBlockId, MirPlace), LoweringError> {
        let boolean = self.representation_type(RepresentationRole::ScalarBool)?;

        let Some(enclosing) = enclosing else {
            let value = self.postcondition_value(block, source, guard, None)?;

            let place =
                self.materialize_synthetic_place(block, Self::retained_source(source), value, boolean)?;

            return Ok((block, place));
        };

        let joined = self
            .builder
            .push_block(Self::retained_source(source), self.builder.block_kind(block))?;

        let value = self
            .builder
            .push_block_parameter(joined, Self::retained_source(source), boolean)?;

        let held = MirOperand::Copy(Self::retained_place(enclosing));

        let (evaluated, skipped) = self.branch_on_boolean(block, source, Self::retained_operand(&held))?;

        let guard = self.postcondition_value(evaluated, source, guard, None)?;

        // Where an enclosing guard didn't hold, the chain didn't either.
        for (block, value) in [(evaluated, guard), (skipped, held)] {
            self.set_terminator(
                block,
                Self::retained_source(source),
                MirTerminatorKind::Goto(MirEdge::new(joined, [value])),
            )?;
        }

        let place = self.materialize_synthetic_place(
            joined,
            Self::retained_source(source),
            MirOperand::Value(value),
            boolean,
        )?;

        Ok((joined, place))
    }

    /// Checks each unproven asserted postcondition at a normal completion, after every local is
    /// cleaned up and before the parameters are. A failed check panics out of the callable, past
    /// any catch in its body.
    pub(in crate::lowering) fn lower_postcondition_checks(
        &mut self,
        block: MirBlockId,
        source: &MirSourceAnchor,
        exit: AnyBoundNodeId,
        value: Option<(MirOperand, TypeId)>,
    ) -> Result<(MirBlockId, Option<(MirOperand, TypeId)>), LoweringError> {
        let Some(postconditions) = self.input.asserted_postconditions() else {
            return Ok((block, value));
        };

        let retained = self.input_temporaries.len();
        let catches = std::mem::take(&mut self.catch_targets);

        let reads_result = postconditions.entries().iter().any(|entry| entry.entry.reads_result);

        let checked = (|| {
            // The checks branch, so the result moves into a slot that owns it until the return.
            // The predicate helpers borrow it from there.
            let (value, result) = match value {
                Some((value, ty)) => {
                    let value = self.materialize_owned_input(block, source, value, ty)?;

                    (Some((Self::retained_operand(&value), ty)), Some(value))
                }
                None if reads_result => {
                    let ty = self
                        .input
                        .expression_types()
                        .callable_result_type()
                        .expect("checked callable body retains its result type");

                    let unit = self.unit_operand(ty);

                    let place = self.materialize_synthetic_place(
                        block,
                        Self::retained_source(source),
                        unit,
                        ty,
                    )?;

                    (None, Some(MirOperand::Move(place)))
                }
                None => (None, None),
            };

            let mut block = block;

            for (index, entry) in postconditions.entries().iter().enumerate() {
                let guards = self.postcondition_guards[index].as_ref().map(Self::retained_place);

                block = self.lower_postcondition_check(
                    block,
                    source,
                    exit,
                    entry,
                    guards,
                    result.as_ref().filter(|_| entry.entry.reads_result),
                )?;
            }

            Ok((block, value))
        })();

        self.catch_targets = catches;
        self.input_temporaries.truncate(retained);

        checked
    }

    fn lower_postcondition_check(
        &mut self,
        block: MirBlockId,
        source: &MirSourceAnchor,
        exit: AnyBoundNodeId,
        entry: &crate::input::AssertedPostcondition,
        guards: Option<MirPlace>,
        result: Option<&MirOperand>,
    ) -> Result<MirBlockId, LoweringError> {
        let mut checked = block;
        let mut joined = None;

        // The check runs only when every guard of its group held at entry.
        if let Some(guards) = guards {
            let join = self
                .builder
                .push_block(Self::retained_source(source), self.builder.block_kind(block))?;

            let (success, failure) =
                self.branch_on_boolean(block, source, MirOperand::Copy(guards))?;

            self.goto(failure, source, join)?;
            checked = success;
            joined = Some(join);
        }

        let condition = self.postcondition_value(checked, source, &entry.entry, result)?;

        let (success, failure) = self.branch_on_boolean(checked, source, condition)?;

        let message = self.assertion_message(entry.entry.message)?;

        self.finish_assertion_report(exit, failure, source, message)?;

        let Some(joined) = joined else {
            return Ok(success);
        };

        self.goto(success, source, joined)?;

        Ok(joined)
    }

    fn goto(
        &mut self,
        block: MirBlockId,
        source: &MirSourceAnchor,
        target: MirBlockId,
    ) -> Result<(), LoweringError> {
        self.set_terminator(
            block,
            Self::retained_source(source),
            MirTerminatorKind::Goto(MirEdge::new(target, [])),
        )?;

        Ok(())
    }

    /// Evaluates one contract entry of this callable over the current values of the parameters
    /// it reads and, when it reads it, the result.
    fn postcondition_value(
        &mut self,
        block: MirBlockId,
        source: &MirSourceAnchor,
        clause: &EntryCheck,
        result: Option<&MirOperand>,
    ) -> Result<MirOperand, LoweringError> {
        let postconditions = self
            .input
            .asserted_postconditions()
            .expect("postcondition helper belongs to a checked callable");

        let boolean = self.representation_type(RepresentationRole::ScalarBool)?;
        let origin = BoundNodeOrigin::source(self.input.unit().key().source());

        let mut parameters = self
            .parameter_positions
            .iter()
            .map(|(identity, position)| (*position, *identity))
            .collect::<Vec<_>>();

        parameters.sort_unstable();

        let mut places = Vec::with_capacity(clause.inputs.len() + 1);

        for identity in clause.inputs.iter().map(|position| parameters[*position].1) {
            let ty = self
                .input
                .storage_plan()
                .identity_type(identity)
                .expect("callable parameter retains its planned type");

            let mut place = self.place_for_identity(identity, ty, origin)?;

            // A borrowed receiver is observed through its reference, as at a call.
            if matches!(
                self.input.storage_plan().identity(identity),
                Some(StorageIdentity::Receiver(_))
            ) && matches!(
                postconditions.receiver(),
                Some(ReceiverMode::Shared | ReceiverMode::Mutable)
            ) {
                let bray_symbols::TypeData::Borrow { target, .. } =
                    self.input.semantic_values().type_data(ty)
                else {
                    panic!("checked receiver parameter retains its selected borrow");
                };

                place = place.project(MirProjectionKind::Dereference, *target);
            }

            places.push(place);
        }

        if let Some(result) = result {
            let MirOperand::Move(place) = result else {
                panic!("checked postcondition reads its staged result");
            };

            places.push(Self::retained_place(place));
        }

        let mut inputs = Vec::with_capacity(places.len());

        for place in places {
            let ty = self
                .input
                .semantic_values()
                .intern_type(bray_symbols::TypeData::Borrow {
                    kind: BorrowKind::Shared,
                    target: place.ty(),
                })?;

            let borrow = self.push_operation(
                block,
                Self::retained_source(source),
                MirOperationKind::Borrow {
                    kind: BorrowKind::Shared,
                    place,
                },
                Some(ty),
            )?;

            inputs.push(MirOperand::Value(
                borrow.result().expect("borrow operation produces its reference"),
            ));
        }

        // A contract condition is total, so its helper neither panics nor cancels, and the call
        // needs no failure edge. Such an edge would leave with the cleanup of some other point.
        let total = CallablePhaseBehaviors::synchronous(
            CallablePhaseBehavior::empty(self.input.semantic_values().empty_dependency_contract_template()?)
                .with_may_unwind(false),
        );

        let predicate = MirCall::protocol(
            MirCallTarget::Predicate(clause.predicate.clone()),
            bray_bound_tree::BoundCallResult::Immediate(boolean),
            inputs,
            [],
        )
        .with_phase_behaviors(std::sync::Arc::new(total));

        let value = self
            .push_operation(
                block,
                Self::retained_source(source),
                MirOperationKind::Call(predicate),
                Some(boolean),
            )?
            .result()
            .expect("predicate call produces its Boolean");

        Ok(MirOperand::Value(value))
    }

    /// Returns the check of each runtime requirement of `callable`.
    fn declaration_requirement_checks(&self, callable: MirCallableReference) -> Vec<EntryCheck> {
        self.input
            .declaration_preconditions(callable.instance().definition())
            .into_iter()
            .flat_map(|preconditions| preconditions.clauses())
            .map(|clause| EntryCheck {
                predicate: MirPredicateReference::Clause {
                    callable,
                    ordinal: clause.ordinal,
                },
                inputs: std::sync::Arc::clone(&clause.inputs),
                reads_result: false,
                message: clause.message,
            })
            .collect()
    }

    fn requirement_checks(
        &self,
        selection: &SelectedCall,
        arguments: &[MirCallArgument],
    ) -> Vec<EntryCheck> {
        if let BoundCallableTarget::Declaration(instance) = selection.target() {
            return self.declaration_requirement_checks(MirCallableReference::new(
                instance,
                selection.abi(),
            ));
        }

        let mut inputs = arguments
            .iter()
            .map(|argument| {
                let (ordinal, value) = match argument {
                    MirCallArgument::Receiver { value, .. } => (None, value),
                    MirCallArgument::Explicit { ordinal, value, .. } => (Some(*ordinal), value),
                };

                let MirOperand::Move(place) = value else {
                    panic!("requirement observes staged caller-owned inputs");
                };

                (ordinal, place.ty())
            })
            .collect::<Vec<_>>();

        inputs.sort_by_key(|(ordinal, _)| *ordinal);

        // An erased condition takes every input.
        let positions = (0..inputs.len()).collect::<std::sync::Arc<[_]>>();

        selection
            .phase_behaviors()
            .invocation()
            .predicate_requirements()
            .iter()
            .filter(|requirement| requirement.requires_runtime_check())
            .map(|requirement| {
                let condition = requirement
                    .condition()
                    .expect("erased callable requirement retains its checked executable condition");

                EntryCheck {
                    predicate: MirPredicateReference::condition(
                        condition,
                        inputs.iter().map(|(_, ty)| *ty),
                    ),
                    inputs: std::sync::Arc::clone(&positions),
                    reads_result: false,
                    message: requirement.assertion().map(|message| {
                        message.unwrap_or_else(|| {
                            self.input
                                .erased_requirement_report(selection.callable_type(), condition)
                        })
                    }),
                }
            })
            .collect()
    }
}
