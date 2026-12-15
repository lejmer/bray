use std::sync::Arc;

use bray_bound_tree::{
    BoundCallableTarget, BoundExpression, BoundExpressionId, SelectedArgument, SelectedCall, SemanticSelection,
};
use bray_compiler_known::CompilerKnownOperationRole;
use bray_ir::{
    MirBinaryOperator, MirBlockId, MirCall, MirCallArgument, MirCallIntrinsic, MirCallTarget, MirCallableReference,
    MirConstantCall, MirOperationContract, MirSourceAnchor, MirUnaryOperator,
};
use bray_symbols::CallableConstness;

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
            let (lowered, _) = self.lower_selected_receiver_input(id, receiver, current, &source)?;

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

        let target = if self.is_trait_view_call(selection) {
            self.lower_trait_view_call_target(id, callee_expression, current, selection, &mut arguments, &source)?
        } else {
            target.expect("selected call retains its invocation target")
        };

        let call = self.selected_mir_call(selection, target, arguments);

        let (current, value) = self.lower_call_operation(id, current, Self::retained_source(&source), call)?;

        Ok(LoweredExpression::continuing(current, Some(value), source))
    }

    fn selected_mir_call(
        &self,
        selection: &bray_bound_tree::SelectedCall,
        target: MirCallTarget,
        arguments: Vec<MirCallArgument>,
    ) -> MirCall {
        // MIR owns the immutable checked call contract independently of the selection table.
        let call = MirCall::selected(
            target,
            selection.resolution().result(),
            arguments,
            selection.phase_behaviors().clone(),
            selection.contract().cloned(),
            selection.resolution().implementation_witnesses().iter().copied(),
            selection.resolution().trait_dispatch(),
            selection.witnesses().iter().copied(),
        )
        .with_invocation(selection.invocation())
        .with_constant(constant_call(selection));

        match self.compiler_known_direct_call_intrinsic(selection) {
            Some(intrinsic) => call.with_intrinsic(intrinsic),
            None => call,
        }
    }

    fn compiler_known_direct_call_intrinsic(
        &self,
        selection: &bray_bound_tree::SelectedCall,
    ) -> Option<MirCallIntrinsic> {
        selection.resolution().trait_dispatch()?;

        let BoundCallableTarget::Declaration(instance) = selection.target() else {
            return None;
        };

        let callable = instance.definition().symbol();
        let available = self.input.available_compiler_known_symbols();

        if available
            .operation_contract(CompilerKnownOperationRole::Comparison)
            .and_then(|contract| contract.callable())
            .map(Into::into)
            == Some(callable)
        {
            let ordering = available.ordering_representation()?;

            return Some(MirCallIntrinsic::Comparison {
                less: ordering.less_variant(),
                equal: ordering.equal_variant(),
                greater: ordering.greater_variant(),
            });
        }

        [
            (
                CompilerKnownOperationRole::UnaryNegate,
                MirCallIntrinsic::Unary(MirUnaryOperator::Negate),
            ),
            (
                CompilerKnownOperationRole::UnaryBitNot,
                MirCallIntrinsic::Unary(MirUnaryOperator::BitwiseNot),
            ),
            (
                CompilerKnownOperationRole::BinaryAdd,
                MirCallIntrinsic::Binary(MirBinaryOperator::Add),
            ),
            (
                CompilerKnownOperationRole::BinarySubtract,
                MirCallIntrinsic::Binary(MirBinaryOperator::Subtract),
            ),
            (
                CompilerKnownOperationRole::BinaryMultiply,
                MirCallIntrinsic::Binary(MirBinaryOperator::Multiply),
            ),
            (
                CompilerKnownOperationRole::BinaryDivide,
                MirCallIntrinsic::Binary(MirBinaryOperator::Divide),
            ),
            (
                CompilerKnownOperationRole::BinaryRemainder,
                MirCallIntrinsic::Binary(MirBinaryOperator::Remainder),
            ),
            (
                CompilerKnownOperationRole::BinaryBitAnd,
                MirCallIntrinsic::Binary(MirBinaryOperator::BitwiseAnd),
            ),
            (
                CompilerKnownOperationRole::BinaryBitOr,
                MirCallIntrinsic::Binary(MirBinaryOperator::BitwiseOr),
            ),
            (
                CompilerKnownOperationRole::BinaryBitXor,
                MirCallIntrinsic::Binary(MirBinaryOperator::BitwiseXor),
            ),
            (
                CompilerKnownOperationRole::BinaryShiftLeft,
                MirCallIntrinsic::Binary(MirBinaryOperator::ShiftLeft),
            ),
            (
                CompilerKnownOperationRole::BinaryShiftRight,
                MirCallIntrinsic::Binary(MirBinaryOperator::ShiftRight),
            ),
            (
                CompilerKnownOperationRole::Equality,
                MirCallIntrinsic::Binary(MirBinaryOperator::Equal),
            ),
        ]
        .into_iter()
        .find_map(|(role, intrinsic)| {
            let contract = available.operation_contract(role)?;

            (contract.callable().map(Into::into) == Some(callable)).then_some(intrinsic)
        })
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

/// Returns which `const` function a call selected, if it selected one.
fn constant_call(selection: &SelectedCall) -> Option<MirConstantCall> {
    (selection.constness() == CallableConstness::Constant)
        .then(|| selection.resolution().declaration_source())
        .flatten()
        .map(|callable| {
            MirConstantCall::new(
                callable,
                selection.implementation(),
                selection.resolution().implementation_witnesses().iter().copied(),
            )
        })
}
