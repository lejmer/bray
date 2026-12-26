use std::sync::Arc;

use bray_bound_tree::{
    BoundCallResult, BoundCallableTarget, BoundExpression, BoundExpressionId, PatternProjection, SelectedArgument,
    SelectedCall, SemanticSelection,
};
use bray_ir::{
    MirBlockId, MirCall, MirCallArgument, MirCallTarget, MirCallableReference, MirConstantCall, MirOperationContract,
    MirSourceAnchor,
};
use bray_symbols::{CallableConstness, TypeData};

use super::super::super::LoweringError;
use super::super::super::block::LoweredExpression;
use super::super::super::lowerer::Lowerer;

impl Lowerer<'_> {
    pub(super) fn lower_call(
        &mut self,
        id: BoundExpressionId,
        current: MirBlockId,
    ) -> Result<LoweredExpression, LoweringError> {
        let retained = self.input_temporaries.len();
        let result = self.lower_call_inputs(id, current);

        self.input_temporaries.truncate(retained);

        result
    }

    /// Evaluates the task that a call of a task operation takes and leaves it in the input slot of the call.
    pub(in crate::lowering) fn lower_task_operand(
        &mut self,
        call: BoundExpressionId,
        current: MirBlockId,
        source: &MirSourceAnchor,
    ) -> Result<LoweredExpression, LoweringError> {
        let Some(SemanticSelection::Call(selection)) = self.input.semantic_selections().expression(call) else {
            panic!("a task operation retains its checked selection: {call:?}");
        };

        // Retain the checked call before recursively mutating lowering state.
        let selection = selection.clone();
        let receiver = selection.receiver().expect("a task operation takes its task as the receiver");

        self.lower_selected_receiver_input(call, &selection, receiver, current, source)
            .map(|(lowered, _)| lowered)
    }

    fn lower_call_inputs(
        &mut self,
        id: BoundExpressionId,
        current: MirBlockId,
    ) -> Result<LoweredExpression, LoweringError> {
        let expression = self
            .input
            .unit()
            .view()
            .expression(id)
            .and_then(|expression| match expression {
                BoundExpression::Call(call) => Some(call),
                _ => None,
            })
            .unwrap_or_else(|| panic!("lowering contract violation: MissingBoundNode {value:?}", value = id));

        // Retain the checked call before recursively mutating lowering state.
        let selection = self
            .input
            .semantic_selections()
            .expression(id)
            .and_then(|selection| match selection {
                SemanticSelection::Call(call) => Some(call),
                _ => None,
            })
            .unwrap_or_else(|| {
                panic!(
                    "lowering call contract violation: missing semantic selection for {id:?} in {:?} at {:?}",
                    self.input.unit().key(),
                    expression.origin().source_anchor(),
                )
            })
            .clone();

        let source = self.source(expression.origin());

        if let Some(lowered) = self.lower_run_call(id, current, Self::retained_source(&source), &selection)? {
            return Ok(lowered);
        }

        if let Some(lowered) = self.lower_testing_call(id, current, Self::retained_source(&source), &selection)? {
            return Ok(lowered);
        }

        if let Some(lowered) = self.lower_guarded_call(id, current, Self::retained_source(&source), &selection)? {
            return Ok(lowered);
        }

        if let Some(lowered) = self.lower_numeric_call(id, current, Self::retained_source(&source), &selection)? {
            return Ok(lowered);
        }

        if let Some(lowered) = self.lower_iteration_call(id, current, &selection)? {
            return Ok(lowered);
        }

        if let Some(operation) = self.input.memory_operation(id) {
            return self.lower_memory_call(id, current, source, &selection, operation);
        }

        if let Some(hook) = selection.implementation_hook()
            && let Some(kind) = super::super::nullable::nullable_query_kind(hook)
        {
            return self.lower_nullable_call(id, current, source, &selection, kind);
        }

        if let Some(hook) = selection.implementation_hook()
            && let Some(kind) = super::super::sequence::sequence_operation_kind(hook)
        {
            return self.lower_sequence_call(id, current, source, &selection, kind);
        }

        if let Some(hook) = selection.implementation_hook()
            && let Some(kind) = super::super::text::text_operation_kind(hook)
        {
            return self.lower_text_call(id, current, source, &selection, kind);
        }

        self.lower_selected_call(id, expression.callee(), current, source, &selection)
    }

    fn lower_selected_call(
        &mut self,
        id: BoundExpressionId,
        callee_expression: BoundExpressionId,
        mut current: MirBlockId,
        source: MirSourceAnchor,
        selection: &bray_bound_tree::SelectedCall,
    ) -> Result<LoweredExpression, LoweringError> {
        let mut arguments = Vec::new();

        let target = if self.is_trait_view_call(selection) {
            None
        } else if let Some(role) = super::super::run::runtime_call_role(selection.implementation_hook()).or_else(|| {
            selection
                .target()
                .declaration()
                .and_then(|declaration| self.input.runtime_call(declaration))
        }) {
            Some(MirCallTarget::Runtime(self.runtime_reference(role)))
        } else {
            Some(match selection.target() {
                BoundCallableTarget::Declaration(instance) => {
                    MirCallTarget::Direct(MirCallableReference::new(instance, selection.abi()))
                }
                BoundCallableTarget::Indirect(_) | BoundCallableTarget::Anonymous(_) => {
                    let callee = self.lower_expression(callee_expression, current)?;

                    // Preserve the evaluated callee through argument evaluation and admission.
                    let callee = self.materialize_for_later_evaluation(callee_expression, callee)?;

                    let Some(continuation) = callee.block else {
                        return Ok(callee);
                    };

                    current = continuation;

                    let Some(callee) = callee.value else {
                        panic!(
                            "lowering contract violation: MissingOperationResult {value:?}",
                            value = callee_expression
                        );
                    };

                    MirCallTarget::Indirect { callee, abi: selection.abi() }
                }
                BoundCallableTarget::TraitView { .. } => {
                    unreachable!("view calls resolve their table entry before ordinary callable lowering")
                }
                BoundCallableTarget::Predicate(instance) => {
                    MirCallTarget::Predicate(bray_ir::MirPredicateReference::Predicate(instance))
                }
            })
        };

        if let Some(receiver) = selection.receiver() {
            let (lowered, _) = self.lower_selected_receiver_input(id, selection, receiver, current, &source)?;

            let Some(continuation) = lowered.block else {
                return Ok(lowered);
            };

            current = continuation;

            arguments.push(MirCallArgument::Receiver {
                parameter: receiver.parameter(),
                value: lowered.value.expect("staged receiver retains its actual input slot"),
            });
        }

        for argument in selection.arguments() {
            match argument {
                argument @ SelectedArgument::Default { .. } => {
                    current =
                        self.lower_default_call_input(id, current, &source, selection, argument, &mut arguments)?;
                }
                SelectedArgument::Explicit { parameter, ordinal, .. } => {
                    let lowered = self.lower_selected_argument_input(id, argument, current, &source)?;

                    let Some(continuation) = lowered.block else {
                        return Ok(lowered);
                    };

                    current = continuation;

                    arguments.push(MirCallArgument::Explicit {
                        parameter: *parameter,
                        ordinal: *ordinal,
                        value: lowered.value.expect("staged argument retains its actual input slot"),
                    });
                }
            }
        }

        current = self.lower_call_requirements(id, current, &source, selection, &arguments)?;

        let is_view_call = self.is_trait_view_call(selection);
        let result_type = self.expression_type(id);

        // A declaration that says `T` where its trait member returns `T?` returns the present state of a `T?`. The future
        // of an async one takes the value out when the frame completes.
        let returns_present = (is_view_call || matches!(target, Some(MirCallTarget::Direct(_))))
            && selection
                .target()
                .declaration()
                .is_some_and(|declaration| self.input.presents_result(declaration));

        let is_immediate = matches!(selection.resolution().result(), BoundCallResult::Immediate(_));
        let presented = returns_present && is_immediate;

        let (result, call_type) = if presented {
            let nullable = self.input.semantic_values().intern_type(TypeData::Nullable(result_type))?;

            (BoundCallResult::Immediate(nullable), nullable)
        } else {
            (selection.resolution().result(), result_type)
        };

        let target = if is_view_call {
            self.lower_trait_view_call_target(
                id,
                callee_expression,
                current,
                selection,
                presented.then_some(call_type),
                &mut arguments,
                &source,
            )?
        } else {
            target.expect("selected call retains its invocation target")
        };

        let mut call = self
            .selected_mir_call(selection, target, result, arguments)
            .with_presented_result(presented);

        if returns_present && !is_immediate {
            call = call.with_present_completion();
        }

        let (current, value) =
            self.lower_call_operation(id, current, Self::retained_source(&source), call, call_type)?;

        let value = if presented {
            self.project_pattern_value(id, current, &source, value, PatternProjection::NullableValue, result_type)?
        } else {
            value
        };

        Ok(LoweredExpression::continuing(current, Some(value), source))
    }

    fn selected_mir_call(
        &self,
        selection: &bray_bound_tree::SelectedCall,
        target: MirCallTarget,
        result: BoundCallResult,
        arguments: Vec<MirCallArgument>,
    ) -> MirCall {
        // MIR owns the immutable checked call contract independently of the selection table.
        MirCall::selected(
            target,
            result,
            arguments,
            selection.phase_behaviors().clone(),
            selection.contract().cloned(),
            selection.resolution().implementation_witnesses().iter().copied(),
            selection.resolution().trait_dispatch(),
            selection.witnesses().iter().copied(),
        )
        .with_invocation(selection.invocation())
        .with_constant(constant_call(selection))
    }
}

/// Returns the contract of the declaration that a call selected, for an operation that replaces the call.
pub(in crate::lowering::expression) fn operation_contract(selection: &SelectedCall) -> Option<MirOperationContract> {
    let callable = selection.resolution().declaration_source()?;

    let contract = MirOperationContract::new(
        callable,
        Arc::new(selection.phase_behaviors().clone()),
        selection.arguments().len(),
    );

    Some(contract.with_constant(constant_call(selection)))
}

/// Returns which `const` function a call selected, if it selected one. A call through a trait view selects the function of
/// the trait.
fn constant_call(selection: &SelectedCall) -> Option<MirConstantCall> {
    selection
        .resolution()
        .known_declaration()
        .filter(|_| selection.constness() == CallableConstness::Constant)
        .map(|callable| {
            MirConstantCall::new(
                callable,
                selection.implementation(),
                selection.resolution().implementation_witnesses().iter().copied(),
            )
        })
}
