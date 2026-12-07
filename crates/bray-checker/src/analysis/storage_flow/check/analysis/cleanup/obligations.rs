use crate::analysis::guarantee::CleanupMutation;
use crate::analysis::storage_flow::memory::Effect;

use super::super::core::StorageFlowCollector;
use super::apply::CleanupOperands;
use crate::CheckerRequestContext;
use crate::analysis::guarantee::ExecutionState;
use crate::analysis::model::{AnalysisOperationKind, AnalysisScopeExitPhase};
use crate::analysis::storage_flow::memory::Target;

impl<C: CheckerRequestContext + ?Sized> StorageFlowCollector<'_, C> {
    pub(in crate::analysis::storage_flow::check::analysis) fn collect_callable_cleanup(
        &mut self,
        expression: bray_bound_tree::BoundExpressionId,
    ) -> crate::CheckerQueryResult<(), C::UpstreamError> {
        let request = self.request;

        // A direct call checks its inputs at the call.
        let callee = request.view().expression_parent(expression).is_some_and(|parent| {
            matches!(request.view().expression(parent), Some(bray_bound_tree::BoundExpression::Call(call)) if call.callee() == expression)
        });

        let (instance, template, plain) = if let Some(bray_bound_tree::BoundExpression::AnonymousCallable(body)) =
            request.view().expression(expression)
        {
            (None, request.anonymous_result_dependencies(body.unit()), false)
        } else if let Some(bray_bound_tree::SemanticSelection::CallableReference(instance)) =
            self.execution.semantics.selections().expression(expression)
        {
            let plain = request
                .semantic_values()
                .generic_substitution_data(instance.substitution())
                .bindings()
                .is_empty();

            if plain && callee {
                return Ok(());
            }

            (
                Some(*instance),
                request.callable_result_dependencies(instance.definition().callable_symbol()),
                plain,
            )
        } else {
            return Ok(());
        };

        let template = crate::dependency::resolved_result_template(request, instance, template?, None)?;

        let parameters = match self
            .execution
            .semantics
            .types()
            .expression(expression)
            .map(|ty| request.semantic_values().type_data(ty.ty()))
        {
            Some(bray_symbols::TypeData::Callable(callable)) => callable.parameters().to_vec(),
            _ => Vec::new(),
        };

        let mut shapes = crate::asynchronous::CleanupShapeResolver::new(request);
        let mut checked = std::collections::BTreeMap::new();

        // A call through the value checks each future in its inputs that the call can see. A
        // value of a type parameter may later have any type, and the value cannot carry any other
        // input requirement, so only their types are checked here. A plain declaration checks
        // the rest of its cleanup in its own body.
        for item in template.synchronous_cleanup() {
            match item {
                bray_symbols::DependencyRequirement::SynchronousInputCleanup { subject, ty } => {
                    let future = crate::representation::type_representation(request, *ty)
                        == Some(bray_compiler_known::RepresentationRole::Future);

                    let parameter = match subject.subject_root() {
                        bray_symbols::DependencySubjectRoot::Parameter(ordinal) => usize::try_from(ordinal.raw())
                            .ok()
                            .and_then(|index| Some((index, parameters.get(index)?))),
                        _ => None,
                    };

                    let visible = future
                        && match parameter {
                            Some((index, parameter)) => {
                                let parts = match checked.entry(index) {
                                    std::collections::btree_map::Entry::Occupied(entry) => entry.into_mut(),
                                    std::collections::btree_map::Entry::Vacant(entry) => {
                                        let parts = shapes
                                            .input_parts(parameter.ty())?
                                            .into_iter()
                                            .map(|(projections, _)| projections);

                                        entry.insert(parts.collect::<std::collections::BTreeSet<_>>())
                                    }
                                };

                                parts.contains(subject.projections())
                            }
                            None => false,
                        };

                    if !callee && !visible {
                        self.synchronous_cleanup.insert(item.clone().without_input());
                    }
                }
                _ if plain => {}
                item => {
                    self.synchronous_cleanup.insert(item.clone());
                }
            }
        }

        Ok(())
    }

    pub(in crate::analysis::storage_flow::check::analysis) fn record_cleanup_obligations(
        &mut self,
        operation: AnalysisOperationKind,
        execution: &ExecutionState,
        mutation: &CleanupMutation<'_>,
        operands: &CleanupOperands<'_>,
        input: Option<&bray_symbols::DependencyRequirement>,
        effects: Option<&[Effect]>,
    ) -> bool {
        let (ty, access) = match mutation {
            CleanupMutation::Opaque { ty, access, .. } => (*ty, *access),
            CleanupMutation::Lifecycle(call) => (call.ty, call.access),
            CleanupMutation::Unchanged | CleanupMutation::Recovery => return false,
        };

        let inherited_tail = matches!(operation, AnalysisOperationKind::ScopeExit { .. })
            && self
                .input
                .terminal_receiver
                .as_ref()
                .is_some_and(|receiver| self.storage.root_identity(access) == Some(receiver.root));

        let synchronous = self.synchronous_body();

        let values = self.request.semantic_values();
        let deferred = |ty| (!values.type_is_concrete(ty)).then_some(ty);

        if self.publish {
            if let CleanupMutation::Lifecycle(call) = mutation {
                let contract = &self.dependencies.lifecycle_dependencies()[&call.lifecycle.call.callable];

                // The receiver's own value supplies the lifecycle body's input cleanup.
                let receiver = operands
                    .receiver
                    .as_ref()
                    .filter(|target| target.is_exact())
                    .and_then(Target::value_observation_path)
                    .map(|path| self.execution.storage_path_value(execution, &path));

                for item in contract.synchronous_cleanup() {
                    if let bray_symbols::DependencyRequirement::SynchronousInputCleanup { subject, ty } = item {
                        let value = (subject.subject_root() == bray_symbols::DependencySubjectRoot::Receiver)
                            .then(|| receiver.clone())
                            .flatten();

                        match self.input_cleanup(execution, value, subject.projections(), *ty) {
                            Ok(cleanup) => self.synchronous_cleanup.extend(cleanup),
                            Err(error) => self.fail_query(error),
                        }
                    }
                }

                if call.lifecycle.call.callable.definition().callable_symbol().kind()
                    == bray_symbols::SymbolKind::Finalizer
                {
                    if !contract.synchronous_cleanup().is_empty() {
                        self.synchronous_cleanup
                            .insert(bray_symbols::DependencyRequirement::FinalizerBodyCleanup(call.ty));
                    }
                } else {
                    self.synchronous_cleanup.extend(
                        contract
                            .synchronous_cleanup()
                            .iter()
                            .filter(|item| {
                                !matches!(item, bray_symbols::DependencyRequirement::SynchronousInputCleanup { .. })
                            })
                            .cloned(),
                    );
                }
            }

            if inherited_tail {
                if !matches!(
                    operation,
                    AnalysisOperationKind::ScopeExit {
                        phase: AnalysisScopeExitPhase::TaskCancellationBroadcast,
                        ..
                    }
                ) {
                    self.receiver_cleanup.insert(ty);
                }
            } else if synchronous {
                if let Some(input) = input {
                    self.synchronous_cleanup.insert(input.clone());
                }

                // An unresolved task has compiler-known asynchronous finalization. A future
                // whose frame and supplying input are both unknown keeps its type obligation.
                if let CleanupMutation::Opaque { ty, .. } = mutation
                    && (crate::representation::type_representation(self.request, *ty)
                        == Some(bray_compiler_known::RepresentationRole::Task)
                        || input.is_none() && operands.inactive && operands.inactive_captures.is_none())
                {
                    self.synchronous_cleanup
                        .insert(bray_symbols::DependencyRequirement::SynchronousCleanup(*ty));
                }

                let received = match input {
                    Some(bray_symbols::DependencyRequirement::SynchronousInputCleanup { ty, .. }) => Some(*ty),
                    _ => None,
                };

                self.synchronous_cleanup
                    .extend(effects.into_iter().flatten().filter_map(|effect| {
                        let ty = match effect {
                            Effect::Mutation { kind, .. } | Effect::UnboundedMutation { kind, .. } => {
                                kind.cleanup_type()
                            }
                            Effect::CapturedCleanup { ty, .. } => Some(ty),
                            _ => None,
                        };

                        ty.filter(|&&ty| Some(ty) != received)
                            .and_then(|&ty| deferred(ty))
                            .map(bray_symbols::DependencyRequirement::SynchronousCleanup)
                    }));
            }
        }

        inherited_tail
    }

    fn synchronous_body(&self) -> bool {
        !matches!(
            self.request.unit().root(),
            bray_bound_tree::BoundUnitRoot::CallableBody {
                execution: bray_symbols::CallableExecution::Asynchronous,
                ..
            } | bray_bound_tree::BoundUnitRoot::AnonymousCallable {
                execution: bray_symbols::CallableExecution::Asynchronous,
                ..
            }
        )
    }

    /// Resolves a synchronous input cleanup against the value that supplies the input.
    /// A future whose frame is known needs synchronous cleanup of its captures. The
    /// caller's own unchanged input forwards the requirement to its callers. Otherwise
    /// only the type is known. Inputs that cannot be futures keep their type obligation
    /// on the deferred callee edge.
    pub(in crate::analysis::storage_flow::check::analysis) fn input_cleanup(
        &self,
        execution: &ExecutionState,
        value: Option<crate::ExecutionCondition>,
        projections: &[bray_symbols::DependencyProjection],
        ty: bray_symbols::TypeId,
    ) -> crate::CheckerQueryResult<Vec<bray_symbols::DependencyRequirement>, C::UpstreamError> {
        use bray_symbols::DependencyRequirement;

        if !crate::dependency::call_checks_input(self.request, ty) {
            return Ok(Vec::new());
        }

        let values = self.request.semantic_values();

        let mut value = value;

        for (index, projection) in projections.iter().enumerate() {
            // A part that the value cannot select, such as any element of an array of generic
            // length, stays with the input that supplied the value. Otherwise its type is checked.
            let Some(component) =
                crate::storage::storage_projection(values, *projection).filter(|component| component.names_component())
            else {
                return Ok(match value.as_ref().and_then(|value| self.input_subject(value)) {
                    Some(subject) => vec![DependencyRequirement::SynchronousInputCleanup {
                        subject: bray_symbols::DependencySubject::new(
                            subject.subject_root(),
                            subject.projections().iter().chain(&projections[index..]).copied(),
                        ),
                        ty,
                    }],
                    None => vec![DependencyRequirement::SynchronousCleanup(ty)],
                });
            };

            // A value that holds another variant has no such payload to end.
            if let bray_symbols::DependencyProjection::UnionPayloadField { variant, .. } = *projection
                && let Some(active) = value.as_ref().and_then(crate::ExecutionCondition::known_variant)
                && active != variant
            {
                return Ok(Vec::new());
            }

            value = value.map(|value| value.project(component));
        }

        let future = crate::representation::type_representation(self.request, ty)
            == Some(bray_compiler_known::RepresentationRole::Future);

        if future
            && let Some(frame) = value
                .as_ref()
                .and_then(|value| value.deferred_value())
                .filter(|frame| !frame.unknown_possible(&execution.ordinary_proof()))
            && let Some(captures) = self.execution.inactive_frame_capture_types(execution, frame)
        {
            return Ok(captures.into_iter().map(DependencyRequirement::SynchronousCleanup).collect());
        }

        if let Some(subject) = value.as_ref().and_then(|value| self.input_subject(value)) {
            return Ok(vec![DependencyRequirement::SynchronousInputCleanup { subject, ty }]);
        }

        Ok(vec![DependencyRequirement::SynchronousCleanup(ty)])
    }

    /// The callable input that supplied this value at entry, when it is still that value.
    fn input_subject(&self, value: &crate::ExecutionCondition) -> Option<bray_symbols::DependencySubject> {
        let mut value = value.without_captured_storage();
        let mut components = Vec::new();

        // Cleanup of an owner's other parts and observations keep a part's entry value.
        let place = loop {
            value = match value.kind() {
                crate::ExecutionConditionKind::Input(name) => break name.clone(),
                // An observation without an owner, such as one after a failed cleanup, keeps its contents.
                crate::ExecutionConditionKind::Observation { owner, contents, .. } => if owner.is_unknown() {
                    contents
                } else {
                    owner
                }
                .without_captured_storage(),
                crate::ExecutionConditionKind::DeferredValue { value, .. } => value.without_captured_storage(),
                crate::ExecutionConditionKind::PostState(
                    bray_bound_tree::StorageMutation::Cleanup(_)
                    | bray_bound_tree::StorageMutation::CleanupFailure { .. },
                    owner,
                ) => owner.without_captured_storage(),
                crate::ExecutionConditionKind::Projection(projection, owner) => {
                    components.push(*projection);

                    owner.without_captured_storage()
                }
                _ => return None,
            };
        };

        let root = crate::dependency::parameter_root(self.request, place.reference()?)?;

        let projections = place
            .projections
            .iter()
            .chain(components.iter().rev())
            .map(|projection| crate::storage::dependency_projection(self.request, *projection))
            .collect::<Option<Vec<_>>>()?;

        Some(bray_symbols::DependencySubject::new(root, projections))
    }

    /// A synchronous body ending a value its caller supplied cannot see that value's
    /// inactive frame. Each call checks the actual value instead: an open type, or a future
    /// whose frame this body did not create. The ended value must still be an input's entry
    /// value, such as an unchanged part of an input, or one that a callee returned or took out
    /// of a borrowed input. An open value counts only when its input is owned, since a
    /// borrowed input's target stays with the caller.
    pub(in crate::analysis::storage_flow::check::analysis) fn received_input(
        &self,
        execution: &ExecutionState,
        mutation: &CleanupMutation<'_>,
        operands: &CleanupOperands<'_>,
    ) -> Option<bray_symbols::DependencyRequirement> {
        let CleanupMutation::Opaque { ty, .. } = mutation else {
            return None;
        };

        if !self.synchronous_body() {
            return None;
        }

        let path = operands.task_path.as_deref()?;
        let open = !self.request.semantic_values().type_is_concrete(*ty);

        if !open && !(operands.inactive && operands.inactive_captures.is_none()) {
            return None;
        }

        let value = self.execution.storage_path_value(execution, path);

        // A part whose own value is no longer tracked, such as a nullable payload after its
        // presence test or an enum payload after its variant test, is still the matching part of an
        // owned root that holds its entry value. An observation of nothing is not tracked either.
        let untracked = value.is_unknown()
            || matches!(value.kind(),
            crate::ExecutionConditionKind::Observation { owner, contents, .. } if owner.is_unknown() && contents.is_unknown());

        let subject = if untracked && self.owned_input(path.root) {
            let entry = bray_bound_tree::StoragePath {
                root: path.root,
                projections: std::sync::Arc::new([]),
            };

            let root = self.input_subject(&self.execution.storage_path_value(execution, &entry))?;
            let projections = crate::storage::dependency_projections(self.request, &path.projections)?;

            bray_symbols::DependencySubject::new(
                root.subject_root(),
                root.projections().iter().copied().chain(projections),
            )
        } else {
            self.input_subject(&value)?
        };

        if open
            && !self.storage.identity_entries().any(|(identity, _)| {
                self.formal_root(identity) == Some(subject.subject_root()) && self.owned_input(identity)
            })
        {
            return None;
        }

        Some(bray_symbols::DependencyRequirement::SynchronousInputCleanup { subject, ty: *ty })
    }

    /// Whether the callable owns this input rather than borrowing it from its caller.
    fn owned_input(&self, identity: bray_bound_tree::StorageIdentityId) -> bool {
        self.storage.identity_type(identity).is_some_and(|input| {
            !matches!(
                self.request.semantic_values().type_data(input),
                bray_symbols::TypeData::Borrow { .. }
            )
        })
    }
}
