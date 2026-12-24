//! Checks of the asserted requirements of what a body calls.

use bray_bound_tree::{BoundCallableTarget, BoundExpressionId, SelectedCall, SelectedImplementationWitness};
use bray_compiler_known::RepresentationRole;
use bray_ir::{
    MirBlockId, MirCall, MirCallArgument, MirCallTarget, MirCallableReference, MirConstantCall, MirOperand,
    MirOperationKind, MirPredicateReference, MirSourceAnchor,
};
use bray_symbols::{
    CallableConstness, CallablePhaseBehavior, CallablePhaseBehaviors, CallableSymbolId, ImplementationRequirementKey,
    ReceiverMode,
};

use super::super::LoweringError;
use super::super::lowerer::Lowerer;
use crate::input::{EntryCheck, TraitMemberCall};

/// The implementation that a call reaches, which gives a condition of the called member its meaning.
#[derive(Clone, Copy, Default)]
pub(super) struct CalledImplementation<'call> {
    /// The type and the trait application that a call through a trait asks for.
    dispatch: Option<ImplementationRequirementKey>,
    witnesses: &'call [SelectedImplementationWitness],
}

/// Whether a condition belongs to the contract of a trait member.
fn states_trait_condition(reference: &MirPredicateReference) -> bool {
    matches!(
        reference,
        MirPredicateReference::Clause { callable, .. }
            if matches!(callable.instance().definition().callable_symbol(), CallableSymbolId::TraitMember(_))
    )
}

impl Lowerer<'_> {
    pub(in crate::lowering) fn lower_primitive_requirements(
        &mut self,
        expression: BoundExpressionId,
        block: MirBlockId,
        source: &MirSourceAnchor,
        selection: &SelectedCall,
        values: &[MirOperand],
    ) -> Result<MirBlockId, LoweringError> {
        if selection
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
                    bray_bound_tree::SelectedArgument::Explicit { parameter, ordinal, .. } => (*parameter, *ordinal),
                    bray_bound_tree::SelectedArgument::Default { parameter, ordinal, .. } => {
                        (Some(*parameter), *ordinal)
                    }
                };

                MirCallArgument::Explicit { parameter, ordinal, value: value.clone() }
            };

            arguments.push(argument);
        }

        self.lower_call_requirements(expression, block, source, selection, &arguments)
    }

    pub(in crate::lowering) fn lower_call_requirements(
        &mut self,
        expression: BoundExpressionId,
        block: MirBlockId,
        source: &MirSourceAnchor,
        selection: &SelectedCall,
        arguments: &[MirCallArgument],
    ) -> Result<MirBlockId, LoweringError> {
        let dispatch = selection.resolution().trait_dispatch();

        let checks = match selection.target() {
            BoundCallableTarget::Declaration(instance) => {
                self.followed_requirement_checks(MirCallableReference::new(instance, selection.abi()), dispatch)
            }
            _ => vec![(dispatch, self.erased_requirement_checks(selection, arguments))],
        };

        let receiver = selection.receiver().map(|receiver| receiver.mode());

        self.lower_followed_requirements(expression, block, source, &checks, arguments, receiver, selection.witnesses())
    }

    pub(in crate::lowering) fn lower_declared_requirements(
        &mut self,
        expression: BoundExpressionId,
        block: MirBlockId,
        source: &MirSourceAnchor,
        callable: MirCallableReference,
        arguments: &[MirCallArgument],
        receiver: Option<ReceiverMode>,
    ) -> Result<MirBlockId, LoweringError> {
        let checks = self.declaration_requirement_checks(callable);

        self.lower_requirement_checks(
            expression,
            block,
            source,
            &checks,
            arguments,
            receiver,
            CalledImplementation::default(),
        )
    }

    /// Gives a protocol call what its callable declares, and checks the declared requirements.
    pub(in crate::lowering) fn lower_protocol_requirements(
        &mut self,
        expression: BoundExpressionId,
        block: MirBlockId,
        source: &MirSourceAnchor,
        call: MirCall,
    ) -> Result<(MirBlockId, MirCall), LoweringError> {
        let MirCallTarget::Direct(callable) = *call.target() else {
            return Ok((block, call));
        };

        let Some(declaration) = self.input.invoked_declaration(callable.instance()) else {
            return Ok((block, call));
        };

        let checks = self.followed_requirement_checks(callable, call.trait_dispatch());
        let receiver = declaration.receiver();

        let call = match call.phase_behaviors() {
            Some(_) => call,
            None => call.with_phase_behaviors(std::sync::Arc::clone(declaration.behaviors())),
        };

        let call = if call.constant().is_none() && declaration.constness() == CallableConstness::Constant {
            let witnesses = call.witnesses().iter().map(|witness| witness.witness());
            let constant = MirConstantCall::new(callable.instance(), None, witnesses);

            call.with_constant(Some(constant))
        } else {
            call
        };

        if checks.iter().all(|(_, checks)| checks.is_empty()) {
            return Ok((block, call));
        }

        let call = call.try_map_inputs(|value| {
            let ty = self.builder.operand_type(value);

            // A borrow that the call itself takes, such as an operator's operand, owns nothing, so its staging
            // leaves nothing to clean up.
            if matches!(
                self.input.semantic_values().type_data(ty),
                bray_symbols::TypeData::Borrow { .. }
            ) {
                let place =
                    self.materialize_synthetic_place(block, Self::retained_source(source), value.clone(), ty)?;

                return Ok(MirOperand::Move(place));
            }

            // The call keeps its input descriptor after ownership moves into staging.
            self.materialize_owned_input(block, source, value.clone(), ty)
        })?;

        let block = self.lower_followed_requirements(
            expression,
            block,
            source,
            &checks,
            call.arguments(),
            receiver,
            call.witnesses(),
        )?;

        Ok((block, call))
    }

    /// Returns the checks of the asserted requirements of a call of `callable`, with the trait application whose
    /// implementation gives them their meaning. A call for a generic type follows each trait refinement that restates the
    /// member.
    fn followed_requirement_checks(
        &self,
        callable: MirCallableReference,
        dispatch: Option<ImplementationRequirementKey>,
    ) -> Vec<(Option<ImplementationRequirementKey>, Vec<EntryCheck>)> {
        let restated = dispatch.and_then(|dispatch| {
            self.input
                .restated_members(TraitMemberCall { dispatch, member: callable.instance() })
        });

        let Some(restated) = restated else {
            return vec![(dispatch, self.declaration_requirement_checks(callable))];
        };

        restated
            .iter()
            .map(|restated| {
                let member = MirCallableReference::new(restated.member, callable.abi());

                (Some(restated.dispatch), self.declaration_requirement_checks(member))
            })
            .collect()
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "requirement checks join selected predicates, receiver, arguments, and implementation witnesses"
    )]
    fn lower_followed_requirements(
        &mut self,
        expression: BoundExpressionId,
        mut block: MirBlockId,
        source: &MirSourceAnchor,
        checks: &[(Option<ImplementationRequirementKey>, Vec<EntryCheck>)],
        arguments: &[MirCallArgument],
        receiver: Option<ReceiverMode>,
        witnesses: &[SelectedImplementationWitness],
    ) -> Result<MirBlockId, LoweringError> {
        for (dispatch, checks) in checks {
            let called = CalledImplementation { dispatch: *dispatch, witnesses };

            block = self.lower_requirement_checks(expression, block, source, checks, arguments, receiver, called)?;
        }

        Ok(block)
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "requirement checks join selected predicates, receiver, arguments, and implementation witnesses"
    )]
    fn lower_requirement_checks(
        &mut self,
        expression: BoundExpressionId,
        mut block: MirBlockId,
        source: &MirSourceAnchor,
        checks: &[EntryCheck],
        arguments: &[MirCallArgument],
        receiver: Option<ReceiverMode>,
        called: CalledImplementation<'_>,
    ) -> Result<MirBlockId, LoweringError> {
        if checks.is_empty() {
            return Ok(block);
        }

        // Inputs in the receiver-first order that a requirement's positions index.
        let mut staged = arguments
            .iter()
            .enumerate()
            .map(|(index, argument)| match argument {
                MirCallArgument::Receiver { value, .. } => (None, value),
                MirCallArgument::Explicit { value, .. } if receiver.is_some() && index == 0 => (None, value),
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

            let condition = self.push_predicate(block, source, &check.predicate, inputs, called)?;

            let (success, failure) = self.branch_on_assertion(block, source, condition)?;

            let message = self.assertion_message(check.message)?;

            self.finish_assertion_report(expression, failure, source, message)?;
            block = success;
        }

        Ok(block)
    }

    /// Checks the asserted requirements of a built-in operator before it applies, and returns the operands that it then
    /// reads. A requirement that the flow checker proves leaves no check behind.
    pub(in crate::lowering) fn lower_operator_checks(
        &mut self,
        expression: BoundExpressionId,
        mut block: MirBlockId,
        source: &MirSourceAnchor,
        checks: &[EntryCheck],
        operands: Vec<MirOperand>,
    ) -> Result<(MirBlockId, Vec<MirOperand>), LoweringError> {
        if checks.is_empty() {
            return Ok((block, operands));
        }

        // Each check and the operation read the same operand values.
        let places = operands
            .into_iter()
            .map(|operand| {
                let ty = self.builder.operand_type(&operand);

                self.materialize_synthetic_place(block, Self::retained_source(source), operand, ty)
            })
            .collect::<Result<Vec<_>, _>>()?;

        let staged = places
            .iter()
            .map(|place| MirOperand::Move(Self::retained_place(place)))
            .collect::<Vec<_>>();

        for check in checks {
            let inputs = self.borrow_staged_inputs(
                expression,
                block,
                source,
                None,
                check.inputs.iter().map(|position| {
                    let ordinal = u32::try_from(*position).expect("an operator has few operands");

                    (Some(ordinal), &staged[*position])
                }),
            )?;

            let condition =
                self.push_predicate(block, source, &check.predicate, inputs, CalledImplementation::default())?;

            let (success, failure) = self.branch_on_assertion(block, source, condition)?;

            let message = self.assertion_message(check.message)?;

            self.finish_assertion_report(expression, failure, source, message)?;
            block = success;
        }

        Ok((block, places.into_iter().map(MirOperand::Copy).collect()))
    }

    /// Evaluates a predicate over borrowed inputs.
    pub(super) fn push_predicate(
        &mut self,
        block: MirBlockId,
        source: &MirSourceAnchor,
        reference: &MirPredicateReference,
        inputs: Vec<MirOperand>,
        called: CalledImplementation<'_>,
    ) -> Result<MirOperand, LoweringError> {
        let boolean = self.representation_type(RepresentationRole::ScalarBool)?;

        // A contract condition is total, so its helper neither panics nor cancels, and the call
        // needs no failure edge.
        let total = CallablePhaseBehaviors::synchronous(CallablePhaseBehavior::empty().with_may_unwind(false));

        let predicate = MirCall::protocol(
            MirCallTarget::Predicate(reference.clone()),
            bray_bound_tree::BoundCallResult::Immediate(boolean),
            inputs,
            called.witnesses.iter().copied(),
        )
        .with_phase_behaviors(std::sync::Arc::new(total));

        let predicate = match called.dispatch.filter(|_| states_trait_condition(reference)) {
            Some(dispatch) => predicate.with_trait_dispatch(dispatch),
            None => predicate,
        };

        let value = self
            .builder
            .push_operation(
                block,
                Self::retained_source(source),
                MirOperationKind::Call(Box::new(predicate)),
                Some(boolean),
            )?
            .result()
            .expect("predicate call produces its Boolean");

        Ok(MirOperand::Value(value))
    }

    pub(in crate::lowering) fn lower_scoped_exit_requirements(
        &mut self,
        expression: BoundExpressionId,
        mut block: MirBlockId,
        source: &MirSourceAnchor,
        callable: MirCallableReference,
        place: &bray_ir::MirPlace,
        continuations: &mut Vec<MirBlockId>,
    ) -> Result<MirBlockId, LoweringError> {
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
                self.push_predicate(block, source, &check.predicate, inputs, CalledImplementation::default())?;

            let (success, failure) = self.branch_on_assertion(block, source, condition)?;

            let report_type = self.representation_type(RepresentationRole::PanicReport)?;

            let message = self.assertion_message(check.message)?;

            let report = self.push_panic_report(
                expression,
                failure,
                source,
                bray_ir::MirPanicCause::Assertion(message),
                report_type,
            )?;

            let outcome = self
                .cleanup_outcome
                .as_ref()
                .expect("a scope exit's requirements run inside its exit's collection");

            let continuation = self
                .builder
                .push_block(Self::retained_source(source), self.builder.block_kind(failure))?;

            outcome.retain_report(
                &mut self.builder,
                failure,
                source,
                bray_ir::MirEdge::new(continuation, []),
                bray_ir::MirCleanupState::Panicked,
                report,
            )?;

            continuations.push(continuation);

            block = success;
        }

        Ok(block)
    }

    /// Returns the check of each runtime requirement of `callable`.
    fn declaration_requirement_checks(&self, callable: MirCallableReference) -> Vec<EntryCheck> {
        if self.input.proves_requirements() {
            return Vec::new();
        }

        self.input
            .invoked_declaration(callable.instance())
            .unwrap_or_else(|| panic!("lowering knows the declaration of every invoked callable: {callable:?}"))
            .clauses()
            .iter()
            .map(|clause| EntryCheck {
                predicate: MirPredicateReference::Clause { callable, ordinal: clause.ordinal },
                inputs: std::sync::Arc::clone(&clause.inputs),
                reads_result: false,
                message: clause.message,
            })
            .collect()
    }

    /// Returns the check of each runtime requirement that the type of a called value states.
    fn erased_requirement_checks(&self, selection: &SelectedCall, arguments: &[MirCallArgument]) -> Vec<EntryCheck> {
        if self.input.proves_requirements() {
            return Vec::new();
        }

        let receiver = selection.receiver().map(|receiver| receiver.mode());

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

                (ordinal, self.condition_input_place(ordinal, receiver, place).ty())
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
                    predicate: MirPredicateReference::condition(condition, inputs.iter().map(|(_, ty)| *ty)),
                    inputs: std::sync::Arc::clone(&positions),
                    reads_result: false,
                    message: Some(
                        requirement
                            .assertion()
                            .expect("a checked requirement is asserted")
                            .unwrap_or_else(|| {
                                self.input.erased_requirement_report(selection.callable_type(), condition)
                            }),
                    ),
                }
            })
            .collect()
    }
}
