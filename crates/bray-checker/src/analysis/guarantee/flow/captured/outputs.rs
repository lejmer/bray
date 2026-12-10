use bray_bound_tree::{
    BoundExecutionSite, StorageCapturedValue, StorageMutation, StorageValueDestination, StorageValueInput,
};
use bray_symbols::CapturedValueTemplate as Value;

use super::super::super::state::ExecutionState;
use super::super::model::ExecutionFlowDomain;
use crate::{CheckerRequestContext, ExecutionCondition, ExecutionPlace, ValueName};

impl<C: CheckerRequestContext + ?Sized> ExecutionFlowDomain<'_, '_, C> {
    /// The completed current value, independently of its prebound private prediction.
    pub(in crate::analysis) fn captured_output(
        &self,
        state: &ExecutionState,
        invocation: bray_bound_tree::BoundExecutionSite,
        destination: &StorageValueDestination,
    ) -> Option<ExecutionCondition> {
        match destination {
            StorageValueDestination::Region { .. } => None,
            StorageValueDestination::Result => Some(self.invocation_value(state, invocation)),
            StorageValueDestination::Current { target, ty, .. } => self.current_target_value(state, target, Some(*ty)),
        }
    }

    /// Publishes one paired value to current storage and its admitted outcome.
    pub(in crate::analysis) fn publish_captured_output(
        &self,
        state: &mut ExecutionState,
        invocation: bray_bound_tree::BoundExecutionSite,
        destination: &StorageValueDestination,
        value: ExecutionCondition,
    ) {
        match destination {
            StorageValueDestination::Result => {
                if let BoundExecutionSite::Node(bray_bound_tree::AnyBoundNodeId::Expression(expression)) = invocation {
                    if let Some(private) = self.private_operator_result(expression) {
                        state.assign(private, value.clone());
                    } else {
                        self.publish_expression(state, expression, value.clone());
                    }
                } else if let Some(place) = self.invocation_result_place(invocation) {
                    state.assign(place, value.clone());
                }
            }
            StorageValueDestination::Current { target, ty, .. } => {
                self.publish_current_value(state, target, *ty, value.clone())
            }
            StorageValueDestination::Region { .. } => {}
        }

        if let Some(entry) = state.admitted_call_mut(invocation) {
            // The destination and entry retain handles to the same immutable evaluated value.
            entry.outputs.publish(destination.clone(), value);
        }
    }

    pub(in crate::analysis) fn publish_current_value(
        &self,
        state: &mut ExecutionState,
        target: &bray_bound_tree::StorageTarget,
        ty: bray_symbols::TypeId,
        value: ExecutionCondition,
    ) {
        let (place, borrowed) = self.current_target_place(target, ty);

        let value = match place.value_in(&state.current) {
            Some(previous) if borrowed && previous.is_reference() => previous.with_referent(value),
            _ => value,
        };

        state.assign(place, value);
    }

    pub(in crate::analysis) fn bind_cleanup_receiver_outputs(
        &self,
        state: &ExecutionState,
        entry: &crate::ExecutionCallEvidence,
        mutation: StorageMutation,
        input: &bray_bound_tree::StorageCapturedValue,
        transition: &bray_bound_tree::StorageValueTransition,
    ) -> std::collections::BTreeMap<StorageValueDestination, ExecutionCondition> {
        let ordinal = bray_symbols::SymbolOrdinal::new(0);
        let place = ValueName::argument(ordinal);

        let Some(receiver) = place.value_in(&entry.arguments) else {
            return Default::default();
        };

        let reached = receiver.clone().into_referent().captured_value(input.clone());

        let receiver = if receiver.is_reference() {
            receiver.with_referent(reached)
        } else {
            reached.borrowed()
        };

        let arguments = std::collections::BTreeMap::from([(place, receiver.clone())]);
        let result = ExecutionCondition::unknown();

        let argument = |input: &StorageValueInput| match input {
            StorageValueInput::Argument(input) => {
                assert_eq!(*input, ordinal, "the lifecycle has one evaluated receiver");

                receiver.clone()
            }
            StorageValueInput::Term(term) => entry.formal_condition(self.request.semantic_values(), *term).substitute(
                &|name| name.value_in(&arguments).unwrap_or_else(ExecutionCondition::unknown),
                &result,
            ),
        };

        self.bind_transition_values(state, entry, mutation, &result, &transition.outcome.bindings, &argument, &mut 0)
    }

    pub(in crate::analysis::guarantee) fn replay_captured_publications(
        &self,
        state: &mut ExecutionState,
        invocation: bray_bound_tree::BoundExecutionSite,
        completion: &bray_bound_tree::StorageCompletion,
    ) {
        for (destination, snapshot) in completion.publications() {
            let Some(value) = self.captured_output(state, invocation, destination) else {
                continue;
            };

            self.publish_captured_output(state, invocation, destination, value.captured_value(snapshot.clone()));
        }
    }

    pub(in crate::analysis) fn feasible_call_outputs(
        &self,
        state: &ExecutionState,
        invocation: bray_bound_tree::BoundExecutionSite,
    ) -> Vec<usize> {
        let Some(entry) = state.admitted_call(invocation) else {
            return Vec::new();
        };

        self.feasible_entry_outputs(state, entry)
    }

    pub(in crate::analysis::guarantee::flow) fn feasible_entry_outputs(
        &self,
        state: &ExecutionState,
        entry: &crate::ExecutionCallEvidence,
    ) -> Vec<usize> {
        let unknown = ExecutionCondition::unknown();

        entry
            .outputs
            .0
            .iter()
            .enumerate()
            .filter_map(|(index, row)| {
                let result = row.writes.get(&StorageValueDestination::Result).unwrap_or(&unknown);

                let guard = row.guard.bind(entry, result);

                self.admits_output(&state.assumptions, entry, result, &guard, &row.ownership)
                    .then_some(index)
            })
            .collect()
    }

    pub(in crate::analysis) fn prepare_captured_values(
        &self,
        state: &mut ExecutionState,
        invocation: bray_bound_tree::BoundExecutionSite,
        transitions: &[bray_bound_tree::StorageValueTransition],
    ) {
        if transitions.is_empty() {
            return;
        }

        let producer = match invocation {
            BoundExecutionSite::Iterate(_)
            | BoundExecutionSite::Next(_)
            | BoundExecutionSite::ScopedEnter(_)
            | BoundExecutionSite::ScopedExit(_) => self.implicit_invocation_result(invocation),
            _ => invocation
                .expression()
                .map(|expression| {
                    self.observed_call_result(state, expression).unwrap_or_else(|| {
                        ExecutionCondition::new(crate::ExecutionConditionKind::Expression(expression))
                    })
                })
                .unwrap_or_else(ExecutionCondition::unknown),
        };

        let Some(mut entry) = state.entries.remove(&invocation) else {
            return;
        };

        let input_count = self
            .dependencies
            .calls()
            .get(&invocation)
            .map(|call| call.input_count())
            .or_else(|| {
                invocation
                    .expression()
                    .and_then(|expression| self.semantics.selections().expression(expression))
                    .map(|selection| selection.inputs().count())
            })
            .expect("captured transition has a checked receiver-first input environment");

        let outputs = self.bind_entry_outputs(
            state,
            &entry,
            StorageMutation::Operation(invocation),
            input_count,
            producer,
            transitions,
        );

        if entry.outputs != outputs {
            std::sync::Arc::make_mut(&mut entry).outputs = outputs;
        }

        state.entries.insert(invocation, entry);
    }

    pub(in crate::analysis::guarantee::flow) fn bind_entry_outputs<'values>(
        &self,
        state: &ExecutionState,
        entry: &crate::ExecutionCallEvidence,
        mutation: StorageMutation,
        input_count: usize,
        producer: ExecutionCondition,
        transitions: impl IntoIterator<Item = &'values bray_bound_tree::StorageValueTransition>,
    ) -> crate::execution_guarantees::ExecutionOutputs {
        // Each input that the call writes takes a fresh value. The callee's facts describe it through its output.
        let outputs = (0..input_count)
            .filter_map(|input| {
                let ordinal = bray_symbols::SymbolOrdinal::new(u32::try_from(input).expect("checked inputs fit"));
                let actual = ValueName::argument(ordinal).value_in(&entry.arguments)?;
                let output = crate::execution_guarantees::output_ordinal(input, input_count);

                Some((ValueName::argument(output), ExecutionCondition::post_state(mutation, actual)))
            })
            .collect::<std::collections::BTreeMap<_, _>>();

        let decode = |term| {
            entry
                .formal_condition_in(self.request.semantic_values(), term, input_count)
                .substitute(
                    &|name| {
                        name.value_in(&outputs).unwrap_or_else(|| {
                            ExecutionCondition::new(crate::ExecutionConditionKind::Input(name.clone()))
                        })
                    },
                    &ExecutionCondition::result(),
                )
        };

        let term = |term| entry.bind_condition(&decode(term), &producer);

        let input = |input: &StorageValueInput| match input {
            StorageValueInput::Argument(ordinal) => ValueName::argument(*ordinal)
                .value_in(&entry.arguments)
                .unwrap_or_else(ExecutionCondition::unknown),
            StorageValueInput::Term(source) => term(*source),
        };

        let mut outcomes = Vec::new();

        let mut alternative = 0;

        for transition in transitions {
            use crate::execution_guarantees::OutputGuard;

            let sources = transition.source_row.map(|index| [index].into());
            let mut exact = true;

            let reached = transition.write_inputs().iter().all(|write| {
                let bray_bound_tree::StorageWriteInput { input, projections, address: expected } = write;

                let actual = entry
                    .argument_storage(*input)
                    .map(|value| projections.iter().fold(value.clone(), |value, field| value.project(*field)));

                match actual.as_ref().and_then(StorageCapturedValue::known_address) {
                    Some(actual) => actual == expected,
                    None => {
                        exact = false;

                        true
                    }
                }
            });

            let transition = &transition.outcome;

            let guard = match transition.guard.map(&decode) {
                Some(formal) if formal.observes_completion_result() => OutputGuard::Completion(formal),
                Some(formal) => OutputGuard::Bound(entry.bind_condition(&formal, &producer)),
                None => OutputGuard::Bound(ExecutionCondition::boolean(true)),
            };

            // A compound exit guard may already fail its input conditions even
            // while its result condition awaits private production.
            let admission = guard.bind(entry, &ExecutionCondition::unknown());

            if !reached || !state.proofs.ordinary_proof(&entry.assumptions).can_assume(&admission, true) {
                alternative += transition
                    .bindings
                    .iter()
                    .flat_map(|(_, value)| value.nodes())
                    .map(|node| match node {
                        Value::Deferred { alternatives, .. } => alternatives.len(),
                        _ => 0,
                    })
                    .sum::<usize>();

                outcomes.push(crate::execution_guarantees::ExecutionOutput {
                    sources,
                    guard: OutputGuard::Bound(ExecutionCondition::boolean(false)),
                    carriers: Default::default(),
                    ownership: Default::default(),
                    writes: Default::default(),
                });

                continue;
            }

            let mut writes = self.bind_transition_values(
                state,
                entry,
                mutation,
                &producer,
                &transition.bindings,
                &input,
                &mut alternative,
            );

            if !exact {
                writes.retain(|destination, _| !matches!(destination, StorageValueDestination::Current { .. }));
            }

            outcomes.push(crate::execution_guarantees::ExecutionOutput {
                sources,
                guard,
                carriers: std::sync::Arc::clone(&transition.carriers),
                ownership: transition.ownership.clone(),
                writes,
            });
        }

        crate::execution_guarantees::ExecutionOutputs(outcomes.into())
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "binding retains the admitted entry, selected outcome, and stable value identities"
    )]
    fn bind_transition_values(
        &self,
        state: &ExecutionState,
        entry: &crate::ExecutionCallEvidence,
        mutation: StorageMutation,
        producer: &ExecutionCondition,
        bindings: &[(
            StorageValueDestination,
            Value<StorageValueInput, bray_bound_tree::StorageProjection>,
        )],
        input: &impl Fn(&StorageValueInput) -> ExecutionCondition,
        alternative: &mut usize,
    ) -> std::collections::BTreeMap<StorageValueDestination, ExecutionCondition> {
        bindings
            .iter()
            .map(|(destination, recipe)| {
                let value = self.bind_captured_value(state, entry, recipe, input, mutation, alternative);

                (
                    destination.clone(),
                    self.prepare_output_value(mutation, destination, value, producer),
                )
            })
            .collect()
    }

    fn prepare_output_value(
        &self,
        mutation: StorageMutation,
        destination: &StorageValueDestination,
        value: ExecutionCondition,
        producer: &ExecutionCondition,
    ) -> ExecutionCondition {
        match destination {
            StorageValueDestination::Region { .. } => value,
            StorageValueDestination::Result => value.with_producer(producer.clone()),
            StorageValueDestination::Current { target, ty, .. } => {
                let (place, _) = self.current_target_place(target, *ty);

                let contents = ExecutionCondition::post_state(
                    mutation,
                    ExecutionCondition::new(crate::ExecutionConditionKind::Input(ValueName::initial(&place))),
                );

                value.copied_value().clone().with_producer(contents)
            }
        }
    }

    fn bind_captured_value(
        &self,
        state: &ExecutionState,
        entry: &crate::ExecutionCallEvidence,
        value: &Value<StorageValueInput, bray_bound_tree::StorageProjection>,
        input: &impl Fn(&StorageValueInput) -> ExecutionCondition,
        mutation: bray_bound_tree::StorageMutation,
        alternative: &mut usize,
    ) -> ExecutionCondition {
        match value {
            Value::Input(source) => input(source),
            Value::Static(selection) => ExecutionCondition::new(crate::ExecutionConditionKind::Input(
                ValueName::initial(&ExecutionPlace::static_instance(selection.clone())),
            )),
            Value::Data(source) => {
                let value = input(source);

                ExecutionCondition::scalar_observation(value.owner_identity().clone(), value.computed_value().clone())
            }
            Value::Deferred { alternatives, unknown } => {
                let mut frame = if *unknown {
                    crate::ExecutionDeferredValue::unknown(&state.assumptions)
                } else {
                    crate::ExecutionDeferredValue::default()
                };

                for invocation in alternatives.iter() {
                    let callee = invocation.call.clone();

                    let key = bray_bound_tree::StorageDeferredProducer::Summary {
                        instantiation: mutation,
                        callee: callee.clone(),
                        alternative: *alternative,
                    };

                    *alternative += 1;

                    let arguments = invocation
                        .captures
                        .iter()
                        .enumerate()
                        .map(|(index, value)| {
                            let ordinal = bray_symbols::SymbolOrdinal::new(
                                u32::try_from(index).expect("checked capture ordinal fits"),
                            );

                            (
                                ValueName::argument(ordinal),
                                self.bind_captured_value(state, entry, value, input, mutation, alternative),
                            )
                        })
                        .collect();

                    let mut selection = super::super::super::deferred::selection(&state.assumptions);

                    if let Some(guard) = &invocation.guard {
                        input(guard).assume(true, &mut selection);
                    }

                    let mut captured = crate::ExecutionCallEvidence {
                        arguments,
                        owned_inputs: std::sync::Arc::clone(&invocation.owned_inputs),
                        pending_execution: true,
                        types: std::sync::Arc::clone(self.value_types),
                        ..Default::default()
                    };

                    state.transfer_frame_admission(entry, &mut captured);

                    let mut producer = crate::ExecutionDeferredInvocation {
                        callee,
                        transition: None,
                        selection,
                        completed: None,
                        reports: Default::default(),
                        entry: std::sync::Arc::new(captured),
                    };

                    self.bind_carried_report_support(&mut producer);
                    frame.producers.insert(key, producer);
                }

                ExecutionCondition::unknown().with_deferred_value(std::sync::Arc::new(frame))
            }
            Value::Unknown => ExecutionCondition::unknown(),
            Value::Tagged(variant, value) => ExecutionCondition::new(crate::ExecutionConditionKind::Tagged(
                *variant,
                std::sync::Arc::new(self.bind_captured_value(state, entry, value, input, mutation, alternative)),
            )),
            Value::Operation(bray_symbols::CapturedValueOperation::Inline, values) => {
                super::super::preservation::ValuePreservation::inline_snapshot(
                    &self.bind_captured_value(state, entry, &values[0], input, mutation, alternative),
                    mutation,
                )
            }
            Value::Operation(operation, values) => ExecutionCondition::storage_value(
                *operation,
                values
                    .iter()
                    .map(|value| self.bind_captured_value(state, entry, value, input, mutation, alternative))
                    .collect(),
            ),
            Value::Aggregate { base, fields } => ExecutionCondition::constructed(
                self.bind_captured_value(state, entry, base, input, mutation, alternative),
                fields
                    .iter()
                    .map(|(field, value)| {
                        (
                            *field,
                            self.bind_captured_value(state, entry, value, input, mutation, alternative),
                        )
                    })
                    .collect(),
            ),
        }
    }
}

impl ExecutionState {
    pub(in crate::analysis) fn select_call_output(
        &mut self,
        invocation: bray_bound_tree::BoundExecutionSite,
        row: usize,
    ) {
        let entry = self
            .admitted_call_mut(invocation)
            .expect("selected output belongs to an admitted call");

        entry.select_output(row);
    }
}
