use std::collections::BTreeMap;

use super::build::{SourceTemplateBuilder, incomplete, index};
use crate::fact::FactQueryError;
use bray_binder::BindingQueryContext;
use bray_bound_tree::{
    BoundCallableTarget, BoundExpressionId, CheckedTemplateNode, CheckedTemplateNodeId, CheckedTemplateOperation,
    SelectedArgument, SemanticSelection,
};

/// The values that a call passes, with the parameter ordinal of each one.
#[derive(Default)]
struct CallInputs {
    arguments: Vec<CheckedTemplateNodeId>,
    ordinals: Vec<u32>,
    states: Vec<InputState>,
}

/// The storage of this template that a mutable input reaches.
struct InputState {
    ordinal: u32,
    path: bray_bound_tree::StoragePath,
    base: CheckedTemplateNodeId,
    component: CheckedTemplateNodeId,
}

impl SourceTemplateBuilder<'_, '_, '_> {
    pub(super) fn call(&mut self, expression: BoundExpressionId) -> Result<CheckedTemplateOperation, FactQueryError> {
        match self.selections.expression(expression) {
            Some(SemanticSelection::Call(call)) => self.callable_call(expression, call),
            Some(SemanticSelection::Predicate(predicate)) => self.predicate_call(predicate),
            Some(SemanticSelection::Operation(bray_bound_tree::SelectedOperation::Construction(construction))) => {
                self.construction(construction)
            }
            _ => Err(incomplete("invalid_call_selection")),
        }
    }

    fn callable_call(
        &mut self,
        expression: BoundExpressionId,
        call: &bray_bound_tree::SelectedCall,
    ) -> Result<CheckedTemplateOperation, FactQueryError> {
        if self.kind == bray_bound_tree::CheckedTemplateKind::ConstantCallableBody
            && call.implementation_hook() == Some(bray_compiler_known::ImplementationHook::RangeNext)
            && let Some(receiver) = call.receiver()
            && let Some(cursor) = self.borrowed_path(receiver.expression())?
        {
            return self.advance_range(expression, &cursor);
        }

        if matches!(
            call.implementation_hook(),
            Some(
                bray_compiler_known::ImplementationHook::RangeSharedIterate
                    | bray_compiler_known::ImplementationHook::RangeMoveIterate
            )
        ) {
            let receiver = call.receiver().expect("selected range iteration retains its receiver");

            let value = self.expression(receiver.expression())?;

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

        let in_body = self.kind == bray_bound_tree::CheckedTemplateKind::ConstantCallableBody;

        let dispatch = if let Some(requirement) = call.resolution().trait_dispatch() {
            Some(bray_bound_tree::CheckedTemplateDispatch::Requirement(requirement))
        } else if let Some(witness) = call.dispatch_implementation() {
            let (key, substitution) = self.implementation_reference(witness);

            Some(bray_bound_tree::CheckedTemplateDispatch::Implementation(key, substitution))
        } else {
            None
        };

        let witnesses = call
            .resolution()
            .implementation_witnesses()
            .iter()
            .map(|witness| self.implementation_reference(*witness))
            .collect::<Vec<_>>();

        let mut inputs = self.call_inputs(call, in_body)?;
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

            let value = self.push_node(
                CheckedTemplateOperation::ordered_call(provider, substitution, preceding, 0..count, dispatch.clone())
                    .with_implementation_witnesses(witnesses.iter().cloned()),
                *ty,
            );

            inputs.arguments.push(value);
            inputs.ordinals.push(count);
        }

        self.observe_input_states(&mut inputs)?;

        let CallInputs { arguments, ordinals, states } = inputs;

        let operation =
            CheckedTemplateOperation::ordered_call(declaration, substitution, arguments, ordinals, dispatch)
                .with_implementation_witnesses(witnesses);

        // A call to a `const` function that changes none of its inputs has only its result.
        if !in_body || states.is_empty() && call.constness() == bray_symbols::CallableConstness::Constant {
            return Ok(operation);
        }

        let operation = operation.with_state_inputs(states.iter().map(|state| state.ordinal));

        let result_type = self
            .types
            .expression(expression)
            .expect("checked call retains its result type")
            .ty();

        let call = self.push_node(operation, result_type);

        for state in states {
            let ty = self.nodes[usize::try_from(state.component.raw()).expect("component fits host")].ty();

            let value = self.push_node(
                CheckedTemplateOperation::StateAfter { operation: call, ordinal: state.ordinal },
                ty,
            );

            self.commit_input_state(&state, value);
        }

        Ok(CheckedTemplateOperation::Sequence { before: call, value: call })
    }

    /// Builds the receiver and the arguments that the source writes, in their order.
    fn call_inputs(
        &mut self,
        call: &bray_bound_tree::SelectedCall,
        in_body: bool,
    ) -> Result<CallInputs, FactQueryError> {
        let mut paths = if in_body {
            self.mutable_input_paths(call)?
        } else {
            BTreeMap::new()
        };

        let mut inputs = CallInputs::default();
        let offset = u32::from(call.receiver().is_some());

        if let Some(receiver) = call.receiver() {
            let value = if let Some(path) = paths.remove(&0) {
                self.input_state(&mut inputs, 0, path)?
            } else {
                let operand = self.expression(receiver.expression())?;

                match receiver.mode() {
                    bray_symbols::ReceiverMode::Shared | bray_symbols::ReceiverMode::Mutable => {
                        let kind = if receiver.mode() == bray_symbols::ReceiverMode::Shared {
                            bray_symbols::BorrowKind::Shared
                        } else {
                            bray_symbols::BorrowKind::Mutable
                        };

                        let ty = receiver.input_type(self.context.semantic_values())?;

                        self.push_node(CheckedTemplateOperation::Borrow { kind, operand }, ty)
                    }
                    bray_symbols::ReceiverMode::Consuming | bray_symbols::ReceiverMode::ConsumingMutable => operand,
                }
            };

            inputs.arguments.push(value);
            inputs.ordinals.push(0);
        }

        for argument in call.arguments() {
            let SelectedArgument::Explicit { expression, conversion, ordinal, reborrow, .. } = argument else {
                continue;
            };

            let ordinal = ordinal
                .checked_add(offset)
                .expect("checked callable ordinal includes its receiver");

            let value = if let Some(path) = paths.remove(&ordinal) {
                self.input_state(&mut inputs, ordinal, path)?
            } else {
                let value = self.converted_expression(*expression, conversion)?;

                if in_body && *reborrow == Some(bray_symbols::BorrowKind::Mutable) {
                    self.unheld_change(value)?
                } else {
                    value
                }
            };

            inputs.arguments.push(value);
            inputs.ordinals.push(ordinal);
        }

        Ok(inputs)
    }

    /// Selects the storage that a mutable input reaches and returns its value.
    fn input_state(
        &mut self,
        inputs: &mut CallInputs,
        ordinal: u32,
        path: bray_bound_tree::StoragePath,
    ) -> Result<CheckedTemplateNodeId, FactQueryError> {
        let (base, component) = self.prepare_state_path(&path)?;

        inputs.states.push(InputState { ordinal, path, base, component });

        Ok(component)
    }

    /// Gives each mutable input the value that its storage has after every argument is evaluated.
    fn observe_input_states(&mut self, inputs: &mut CallInputs) -> Result<(), FactQueryError> {
        for state in &inputs.states {
            let root = self.state_values[&state.path.root];
            let value = self.project_path(root, &state.path.projections)?;

            let index = inputs
                .ordinals
                .iter()
                .position(|ordinal| *ordinal == state.ordinal)
                .expect("mutable formal retains its source input");

            inputs.arguments[index] = value;
        }

        Ok(())
    }

    /// Gives the storage of a mutable input the value that the call left in it.
    fn commit_input_state(&mut self, state: &InputState, value: CheckedTemplateNodeId) {
        let subject = self.state_values[&state.path.root];
        let ty = self.nodes[usize::try_from(subject.raw()).expect("owner fits host")].ty();

        let updated = self.push_node(
            CheckedTemplateOperation::Update {
                subject,
                base: state.base,
                component: state.component,
                value,
            },
            ty,
        );

        self.assign_state(state.path.root, updated);
    }

    /// Copies `template` into this template over `arguments`. It returns the copy of each node of `template`.
    pub(super) fn apply_template(
        &mut self,
        template: &bray_bound_tree::CheckedTemplate,
        arguments: &[Option<CheckedTemplateNodeId>],
        substitution: Option<bray_symbols::GenericSubstitutionId>,
    ) -> Result<Vec<CheckedTemplateNodeId>, FactQueryError> {
        let mut nodes = Vec::with_capacity(template.nodes().len());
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

        Ok(nodes)
    }

    fn predicate_call(
        &mut self,
        predicate: &bray_bound_tree::SelectedPredicateApplication,
    ) -> Result<CheckedTemplateOperation, FactQueryError> {
        let callable = predicate.predicate().into_any();

        let substitution = predicate.substitution();

        let mut arguments = Vec::with_capacity(predicate.arguments().len());
        let mut ordinals = Vec::with_capacity(predicate.arguments().len());

        for argument in predicate.arguments() {
            let value = self.expression(argument.expression())?;
            let node = CheckedTemplateNodeId::new(index(self.nodes.len()));

            self.nodes.push(CheckedTemplateNode::new(
                CheckedTemplateOperation::Convert { value, target: argument.ty() },
                argument.ty(),
            ));

            arguments.push(node);

            let parameter = self
                .context
                .symbols()
                .predicate_parameter(argument.parameter())
                .expect("checked predicate argument retains its selected parameter");

            ordinals.push(parameter.ordinal());
        }

        Ok(CheckedTemplateOperation::ordered_call(
            callable,
            substitution,
            arguments,
            ordinals,
            None,
        ))
    }

    /// Rejects an expression that needs a callable as a value. A callable has no constant value.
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
        let Some((body, _)) = call.resolution().anonymous_body() else {
            return Ok(self.callable_value(expression));
        };

        // The application and cache retain the same immutable anonymous body key.
        let body = self
            .context
            .compilation()
            .constant_body_template(body.clone(), self.context.cancellation())?;

        let Some(body) = body.result().value().as_ref() else {
            self.diagnostics.add_range(body.result().diagnostics().clone());

            return Ok(CheckedTemplateOperation::Unreachable);
        };

        if call
            .arguments()
            .iter()
            .any(|argument| !matches!(argument, SelectedArgument::Explicit { .. }))
        {
            return Err(incomplete("anonymous const default lacks its checked provider"));
        }

        let in_body = self.kind == bray_bound_tree::CheckedTemplateKind::ConstantCallableBody;
        let mut inputs = self.call_inputs(call, in_body)?;

        self.observe_input_states(&mut inputs)?;

        let mut arguments = vec![None; inputs.arguments.len()];

        for (value, ordinal) in inputs.arguments.into_iter().zip(inputs.ordinals) {
            arguments[usize::try_from(ordinal).expect("argument ordinal fits host")] = Some(value);
        }

        let copies = self.apply_template(body, &arguments, None)?;
        let copy = |node: CheckedTemplateNodeId| copies[usize::try_from(node.raw()).expect("checked node fits host")];
        let result = copy(body.result());

        for state in &inputs.states {
            let kind =
                bray_bound_tree::CheckedTemplateInputKind::Parameter(bray_symbols::SymbolOrdinal::new(state.ordinal));

            let output = body
                .inputs()
                .iter()
                .find(|input| *input.kind() == kind)
                .and_then(bray_bound_tree::CheckedTemplateInput::state_output)
                .expect("a mutable input of an anonymous callable has its final state");

            let ty = self.nodes[usize::try_from(state.component.raw()).expect("component fits host")].ty();

            let value = self.push_node(CheckedTemplateOperation::Sequence { before: result, value: copy(output) }, ty);

            self.commit_input_state(state, value);
        }

        let target = self
            .types
            .expression(expression)
            .expect("admitted call retains its result type")
            .ty();

        Ok(CheckedTemplateOperation::Convert { value: result, target })
    }

    /// Returns the storage that each mutable input of `call` reaches, by the number of the input.
    ///
    /// It leaves out the inputs that reach storage which this template does not hold.
    fn mutable_input_paths(
        &self,
        call: &bray_bound_tree::SelectedCall,
    ) -> Result<BTreeMap<u32, bray_bound_tree::StoragePath>, FactQueryError> {
        let offset = u32::from(call.receiver().is_some());

        let receiver = call
            .receiver()
            .filter(|receiver| receiver.mode() == bray_symbols::ReceiverMode::Mutable)
            .map(|receiver| (0, receiver.expression()));

        let arguments = call.arguments().iter().filter_map(|argument| match argument {
            SelectedArgument::Explicit {
                expression,
                ordinal,
                reborrow: Some(bray_symbols::BorrowKind::Mutable),
                ..
            } => Some((ordinal + offset, *expression)),
            _ => None,
        });

        receiver
            .into_iter()
            .chain(arguments)
            .filter_map(|(ordinal, expression)| {
                self.borrowed_path(expression)
                    .map(|path| path.map(|path| (ordinal, path)))
                    .transpose()
            })
            .collect()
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
            .map(|operand| self.expression(*operand))
            .collect::<Result<Vec<_>, _>>()?;

        // A right operand that the implementation compares as a nullable value becomes present first.
        if let Some(present) = target.present_right_operand() {
            arguments[1] = self.converted(arguments[1], present);
        }

        let call = CheckedTemplateOperation::call(callable, substitution, arguments, Some(dispatch));

        let relation = operator.ordering_test((), ()).is_some();

        if !relation && operator != BoundOperator::NotEqual {
            return Ok(call);
        }

        let ordering = relation.then(|| {
            self.context
                .compilation()
                .available_compiler_known_symbols()
                .ordering_representation()
                .expect("checked relational operator retains Ordering representation")
        });

        let Some(ordering) = ordering else {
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
