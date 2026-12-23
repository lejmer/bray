use super::build::{SourceTemplateBuilder, incomplete, index};
use crate::fact::FactQueryError;
use bray_binder::BindingQueryContext;
use bray_bound_tree::{
    BoundCallableTarget, BoundExpressionId, CheckedTemplateDispatch, CheckedTemplateNode, CheckedTemplateNodeId,
    CheckedTemplateOperation, SelectedArgument, SemanticSelection,
};
use bray_symbols::{ImplementationInstanceId, ImplementationRequirementKey};

/// The values that a call passes, with the parameter ordinal of each one.
#[derive(Default)]
struct CallInputs {
    arguments: Vec<CheckedTemplateNodeId>,
    ordinals: Vec<u32>,
}

impl SourceTemplateBuilder<'_, '_, '_> {
    pub(super) fn call(&mut self, expression: BoundExpressionId) -> Result<CheckedTemplateOperation, FactQueryError> {
        match self.selections.expression(expression) {
            Some(SemanticSelection::Call(call)) => self.callable_call(expression, call),
            Some(SemanticSelection::Operation(bray_bound_tree::SelectedOperation::Construction(construction))) => {
                self.construction(construction)
            }
            _ => Err(incomplete("invalid_call_selection")),
        }
    }

    /// Returns what selects the implementation that a function of a trait comes from.
    pub(super) fn dispatch(
        &self,
        requirement: Option<ImplementationRequirementKey>,
        witness: Option<ImplementationInstanceId>,
    ) -> Option<CheckedTemplateDispatch> {
        if let Some(requirement) = requirement {
            return Some(CheckedTemplateDispatch::Requirement(requirement));
        }

        witness.map(|witness| {
            let (implementation, substitution) = self.implementation_reference(witness);

            CheckedTemplateDispatch::Implementation(implementation, substitution)
        })
    }

    fn callable_call(
        &mut self,
        expression: BoundExpressionId,
        call: &bray_bound_tree::SelectedCall,
    ) -> Result<CheckedTemplateOperation, FactQueryError> {
        if self.kind.runs_code()
            && call.implementation_hook() == Some(bray_compiler_known::ImplementationHook::RangeNext)
            && let Some(receiver) = call.receiver()
        {
            return self.advance_range(expression, receiver);
        }

        if matches!(
            call.implementation_hook(),
            Some(
                bray_compiler_known::ImplementationHook::RangeSharedIterate
                    | bray_compiler_known::ImplementationHook::RangeMoveIterate
            )
        ) {
            let receiver = call.receiver().expect("selected range iteration retains its receiver");

            let value = self.operand(receiver.expression())?;

            let target = self
                .types
                .expression(expression)
                .expect("range iteration retains its result")
                .ty();

            return Ok(CheckedTemplateOperation::Convert { value, target });
        }

        let target = call
            .resolution()
            .declaration_source()
            .map(BoundCallableTarget::Declaration)
            .unwrap_or(call.target());

        if matches!(target, BoundCallableTarget::Anonymous(_) | BoundCallableTarget::Indirect(_)) {
            return self.anonymous_call(expression, call);
        }

        let (declaration, substitution) = match target {
            BoundCallableTarget::Declaration(callable) | BoundCallableTarget::TraitView { member: callable, .. } => {
                (callable.definition().symbol(), callable.substitution())
            }
            BoundCallableTarget::Predicate(predicate) => (predicate.definition().into_any(), predicate.substitution()),
            BoundCallableTarget::Anonymous(_) | BoundCallableTarget::Indirect(_) => {
                unreachable!("anonymous and indirect template calls were handled before declaration lookup");
            }
        };

        let dispatch = self.dispatch(call.resolution().trait_dispatch(), call.dispatch_implementation());

        let witnesses = call
            .resolution()
            .implementation_witnesses()
            .iter()
            .map(|witness| self.implementation_reference(*witness))
            .collect::<Vec<_>>();

        let mut inputs = self.call_inputs(call)?;
        let offset = u32::from(call.receiver().is_some());

        for argument in call.arguments() {
            let SelectedArgument::Default { provider, ordinal, ty, .. } = argument else {
                continue;
            };

            let count = ordinal
                .checked_add(offset)
                .expect("checked default ordinal includes its receiver");

            let mut preceding = vec![None; usize::try_from(count).expect("checked default input count fits host")];

            for (argument, ordinal) in inputs.arguments.iter().zip(&inputs.ordinals) {
                if *ordinal < count {
                    preceding[usize::try_from(*ordinal).expect("checked argument ordinal fits host")] = Some(*argument);
                }
            }

            let preceding = preceding
                .into_iter()
                .map(|value| value.expect("default invocation has every earlier argument"));

            let provider = (*provider).into();

            let default =
                CheckedTemplateOperation::ordered_call(provider, substitution, preceding, 0..count, dispatch.clone())
                    .with_implementation_witnesses(witnesses.iter().cloned());

            let default = self.called(default, *ty)?;
            let value = self.push_node(default, *ty);

            inputs.arguments.push(value);
            inputs.ordinals.push(count);
        }

        let CallInputs { arguments, ordinals } = inputs;

        let mut operation =
            CheckedTemplateOperation::ordered_call(declaration, substitution, arguments, ordinals, dispatch)
                .with_implementation_witnesses(witnesses);

        // Code can call a function that isn't declared `const` when its body turns out to have a constant value.
        if self.kind.runs_code() && call.constness() != bray_symbols::CallableConstness::Constant {
            operation = operation.with_state_inputs([]);
        }

        let result = self
            .types
            .expression(expression)
            .expect("checked call retains its result type")
            .ty();

        self.called(operation, result)
    }

    /// Builds the receiver and the arguments that the source writes, in their order.
    fn call_inputs(&mut self, call: &bray_bound_tree::SelectedCall) -> Result<CallInputs, FactQueryError> {
        let mut inputs = CallInputs::default();
        let offset = u32::from(call.receiver().is_some());

        if let Some(receiver) = call.receiver() {
            let value = self.receiver_input(receiver)?;

            inputs.arguments.push(value);
            inputs.ordinals.push(0);
        }

        for argument in call.arguments() {
            let SelectedArgument::Explicit { expression, conversion, ordinal, .. } = argument else {
                continue;
            };

            let ordinal = ordinal
                .checked_add(offset)
                .expect("checked callable ordinal includes its receiver");

            let value = self.converted_expression(*expression, conversion)?;

            inputs.arguments.push(value);
            inputs.ordinals.push(ordinal);
        }

        Ok(inputs)
    }

    fn receiver_input(
        &mut self,
        receiver: &bray_bound_tree::SelectedReceiver,
    ) -> Result<CheckedTemplateNodeId, FactQueryError> {
        use bray_symbols::{BorrowKind, ReceiverMode, TypeData};

        let kind = match receiver.mode() {
            ReceiverMode::Shared => BorrowKind::Shared,
            ReceiverMode::Mutable => BorrowKind::Mutable,
            ReceiverMode::Consuming | ReceiverMode::ConsumingMutable => return self.expression(receiver.expression()),
        };

        let ty = receiver.input_type(self.context.semantic_values())?;

        let TypeData::Borrow { target, .. } = *self.context.semantic_values().type_data(ty) else {
            panic!("a method borrows its receiver");
        };

        if kind == BorrowKind::Mutable && self.kind.runs_code() {
            return self.mutable_place(receiver.expression(), target);
        }

        let operand = self.expression(receiver.expression())?;
        let operand = self.reached_value(operand, target)?;

        Ok(self.push_node(CheckedTemplateOperation::Borrow { kind, operand }, ty))
    }

    /// Copies `template` into this template over `arguments`. It returns the copy of each node of `template`.
    ///
    /// The variables that the code of `template` has in memory become variables of this template.
    pub(super) fn apply_template(
        &mut self,
        template: &bray_bound_tree::CheckedTemplate,
        arguments: &[Option<CheckedTemplateNodeId>],
        substitution: Option<bray_symbols::GenericSubstitutionId>,
    ) -> Result<Vec<CheckedTemplateNodeId>, FactQueryError> {
        let mut nodes = Vec::with_capacity(template.nodes().len());
        let first_cell = self.cells;
        let mut temporaries = vec![None; template.temporaries().len()];

        for node in template.nodes() {
            let result = if let CheckedTemplateOperation::Input(input) = node.operation() {
                let input = &template.inputs()[usize::try_from(input.raw()).expect("checked input index fits host")];

                match input.kind() {
                    bray_bound_tree::CheckedTemplateInputKind::Parameter(ordinal) => {
                        arguments[ordinal.to_index().expect("argument ordinal fits host")
                            + usize::from(
                                template
                                    .inputs()
                                    .iter()
                                    .any(|input| input.kind() == &bray_bound_tree::CheckedTemplateInputKind::Receiver),
                            )]
                        .expect("checked template application supplies its parameter")
                    }
                    bray_bound_tree::CheckedTemplateInputKind::Receiver => {
                        arguments[0].expect("checked template application supplies its receiver")
                    }
                    bray_bound_tree::CheckedTemplateInputKind::GenericConstant(parameter) => {
                        let bray_symbols::AnySymbolId::GenericConstParameter(parameter) = *parameter else {
                            panic!("checked generic constant input names its parameter");
                        };

                        let values = self.context.semantic_values();

                        let term = values.intern_constant_term(bray_symbols::ConstantTermData::Parameter(parameter))?;

                        let term = substitution
                            .map(|substitution| values.substitute_constant_term(term, substitution))
                            .transpose()?
                            .unwrap_or(term);

                        let ty = substitution
                            .map(|substitution| values.substitute_type(input.ty(), substitution))
                            .transpose()?
                            .unwrap_or(input.ty());

                        self.push_node(CheckedTemplateOperation::Constant { term, usage: Default::default() }, ty)
                    }
                    kind => {
                        let ordinal = self
                            .inputs
                            .iter()
                            .position(|input| input.kind() == kind)
                            .expect("applied const template retains its enclosing generic input");

                        self.push_node(
                            CheckedTemplateOperation::Input(bray_bound_tree::CheckedTemplateInputId::new(index(
                                ordinal,
                            ))),
                            input.ty(),
                        )
                    }
                }
            } else if let CheckedTemplateOperation::Memory { cells } = node.operation() {
                self.cells += cells;

                self.memory()
            } else {
                let values = self.context.semantic_values();

                let mut operation = if let Some(substitution) = substitution {
                    values.substitute_value(node.operation(), substitution)?
                } else {
                    // Lexical anonymous application shares all stable semantic references.
                    node.operation().clone()
                };

                operation.map_node_references(|node| {
                    nodes[usize::try_from(node.raw()).expect("checked node index fits host")]
                });

                if let CheckedTemplateOperation::Cell { cell } = &mut operation {
                    *cell += first_cell;
                }

                let ty = substitution
                    .map(|substitution| values.substitute_type(node.ty(), substitution))
                    .transpose()?
                    .unwrap_or(node.ty());

                if let CheckedTemplateOperation::Temporary(temporary) = &mut operation {
                    let old = usize::try_from(temporary.raw()).expect("checked temporary fits host");

                    let rebased = match temporaries[old] {
                        Some(rebased) => rebased,
                        None => {
                            let initializer = nodes[usize::try_from(template.temporaries()[old].initializer().raw())
                                .expect("checked initializer fits host")];

                            let rebased =
                                bray_bound_tree::CheckedTemplateTemporaryId::new(index(self.temporaries.len()));

                            self.temporaries
                                .push(bray_bound_tree::CheckedTemplateTemporary::new(initializer, ty));

                            temporaries[old] = Some(rebased);

                            rebased
                        }
                    };

                    *temporary = rebased;
                }

                let result = CheckedTemplateNodeId::new(index(self.nodes.len()));

                self.nodes.push(
                    CheckedTemplateNode::new(operation, ty).with_unsigned_integer_bits(node.unsigned_integer_bits()),
                );

                result
            };

            let result = if matches!(node.operation(), CheckedTemplateOperation::Input(_))
                && let Some(bits) = node.unsigned_integer_bits()
            {
                let ty = self.nodes[usize::try_from(result.raw()).expect("checked input fits host")].ty();

                let bounded = CheckedTemplateNodeId::new(index(self.nodes.len()));

                self.nodes.push(
                    CheckedTemplateNode::new(CheckedTemplateOperation::Convert { value: result, target: ty }, ty)
                        .with_unsigned_integer_bits(Some(bits)),
                );

                bounded
            } else {
                result
            };

            nodes.push(result);
        }

        if let Some(memory) = template.memory() {
            let memory = nodes[usize::try_from(memory.raw()).expect("checked node index fits host")];

            self.assign_state(super::state::StateOwner::Memory, memory);
        }

        Ok(nodes)
    }

    /// Calls the function that a callable value stands for.
    fn value_call(
        &mut self,
        expression: BoundExpressionId,
        call: &bray_bound_tree::SelectedCall,
    ) -> Result<CheckedTemplateOperation, FactQueryError> {
        let Some(bray_bound_tree::BoundExpression::Call(source)) = self.unit.view().expression(expression) else {
            panic!("a call of a callable value has a callee: {expression:?}");
        };

        let callee = self.operand(source.callee())?;
        let CallInputs { arguments, ordinals } = self.call_inputs(call)?;

        let result = self
            .types
            .expression(expression)
            .expect("a checked call has a result type")
            .ty();

        self.called(
            CheckedTemplateOperation::CallValue {
                callee,
                arguments: arguments.into(),
                ordinals: ordinals.into(),
                memory: None,
            },
            result,
        )
    }

    /// Rejects an expression that needs a callable as a value where a condition only observes values.
    pub(super) fn callable_value(&mut self, expression: BoundExpressionId) -> CheckedTemplateOperation {
        let source = self
            .unit
            .view()
            .expression(expression)
            .expect("checked callable value exists")
            .origin()
            .source_anchor()
            .syntax();

        let id = bray_diagnostics::DiagnosticId::from_index(self.diagnostics.len());
        let span = bray_source::SourceSpan::new(source.source_id(), source.range());

        self.diagnostics
            .add(bray_checker::constant_eligibility_diagnostic(id, self.unit, span));

        CheckedTemplateOperation::Unreachable
    }

    fn anonymous_call(
        &mut self,
        expression: BoundExpressionId,
        call: &bray_bound_tree::SelectedCall,
    ) -> Result<CheckedTemplateOperation, FactQueryError> {
        if self.kind.runs_code() {
            return self.value_call(expression, call);
        }

        let Some((body, _)) = call.resolution().anonymous_body() else {
            return Ok(self.callable_value(expression));
        };

        // The application and cache retain the same immutable anonymous body key.
        let body = self
            .context
            .compilation()
            .constant_body_template(body.clone(), self.context.cancellation())?;

        let Some(super::SourceTemplate { template: body, .. }) = body.result().value() else {
            self.diagnostics.add_range(body.result().diagnostics().clone());

            return Ok(CheckedTemplateOperation::Unreachable);
        };

        // Only a template that runs code has the memory that the code of the callable needs.
        if body.uses_memory() && !self.kind.runs_code() {
            return Ok(self.callable_value(expression));
        }

        if call
            .arguments()
            .iter()
            .any(|argument| !matches!(argument, SelectedArgument::Explicit { .. }))
        {
            return Err(incomplete("anonymous const default lacks its checked provider"));
        }

        let inputs = self.call_inputs(call)?;
        let mut arguments = vec![None; inputs.arguments.len()];

        for (value, ordinal) in inputs.arguments.into_iter().zip(inputs.ordinals) {
            arguments[usize::try_from(ordinal).expect("argument ordinal fits host")] = Some(value);
        }

        let copies = self.apply_template(body, &arguments, None)?;
        let result = copies[usize::try_from(body.result().raw()).expect("checked node fits host")];

        let target = self
            .types
            .expression(expression)
            .expect("admitted call retains its result type")
            .ty();

        Ok(CheckedTemplateOperation::Convert { value: result, target })
    }
}

impl SourceTemplateBuilder<'_, '_, '_> {
    pub(super) fn operator(
        &mut self,
        id: BoundExpressionId,
        operator: bray_bound_tree::BoundOperator,
        operands: &[BoundExpressionId],
    ) -> Result<CheckedTemplateOperation, FactQueryError> {
        use bray_bound_tree::{BoundOperator, OperatorTarget, SelectedOperation};

        let Some(SemanticSelection::Operation(SelectedOperation::Operator { target, result_type, .. })) =
            self.selections.expression(id)
        else {
            panic!("checked operator {id:?} retains its selected implementation");
        };

        let target = *target;
        let result_type = *result_type;

        let (callable, dispatch) = match target {
            OperatorTarget::BuiltIn(_) => {
                return match operands {
                    [_] => self.unary(operator, operands),
                    [_, _] => self.binary(operator, operands),
                    _ => panic!("checked operator {id:?} retains unary or binary operands"),
                };
            }
            OperatorTarget::Trait { fulfillment, witness, .. } => {
                let (implementation, substitution) = self.implementation_reference(witness);

                (
                    fulfillment,
                    bray_bound_tree::CheckedTemplateDispatch::Implementation(implementation, substitution),
                )
            }
            OperatorTarget::TraitConstraint { member, requirement, .. } => {
                (member, bray_bound_tree::CheckedTemplateDispatch::Requirement(requirement))
            }
        };

        let (callable, substitution) = (callable.definition().symbol(), callable.substitution());

        let mut arguments = operands
            .iter()
            .map(|operand| self.operand(*operand))
            .collect::<Result<Vec<_>, _>>()?;

        // A right operand that the implementation compares as a nullable value becomes present first.
        if let Some(present) = target.present_right_operand() {
            arguments[1] = self.converted(arguments[1], present)?;
        }

        let call = CheckedTemplateOperation::call(callable, substitution, arguments, Some(dispatch));

        let relation = operator.ordering_test((), ()).is_some();

        if !relation && operator != BoundOperator::NotEqual {
            return self.called(call, result_type);
        }

        let ordering = relation.then(|| {
            self.context
                .compilation()
                .available_compiler_known_symbols()
                .ordering_representation()
                .expect("checked relational operator retains Ordering representation")
        });

        let Some(ordering) = ordering else {
            let call = self.called(call, result_type)?;
            let call_id = self.push_node(call, result_type);

            return Ok(CheckedTemplateOperation::Unary {
                operation: bray_symbols::ConstantUnaryOperation::LogicalNot,
                operand: call_id,
            });
        };

        // `compare` returns `Ordering?`. The operator holds when the result is present and passes the variant test.
        let values = self.context.semantic_values();

        let ordering_type =
            values.intern_non_generic_named_type(bray_symbols::NamedTypeSymbolId::Union(ordering.definition()))?;

        let call_type = values.intern_type(bray_symbols::TypeData::Nullable(ordering_type))?;

        let call = self.called(call, call_type)?;
        let call_id = self.push_node(call, call_type);

        let present = self.nullable_test(call_id, call_type, true)?;
        let present = self.push_node(present, result_type);

        let payload = self.push_node(CheckedTemplateOperation::NullableValue { subject: call_id }, ordering_type);

        let (variant, matched_result) = operator
            .ordering_test(ordering.less_variant(), ordering.greater_variant())
            .expect("relational operator retains its Ordering test");

        let mut test = self.push_node(
            CheckedTemplateOperation::VariantTest { subject: payload, variant: variant.into() },
            result_type,
        );

        if !matched_result {
            test = self.push_node(
                CheckedTemplateOperation::Unary {
                    operation: bray_symbols::ConstantUnaryOperation::LogicalNot,
                    operand: test,
                },
                result_type,
            );
        }

        Ok(CheckedTemplateOperation::ShortCircuit {
            kind: bray_bound_tree::CheckedTemplateShortCircuitKind::And,
            left: present,
            right: test,
        })
    }
}
