use bray_bound_tree::CompletedFinalizer;
use bray_checker::{
    ExecutionCallEvidence, ExecutionObligation, ExecutionProperty, FinalizerCompletion,
};
use bray_diagnostics::DiagnosticBag;
use bray_symbols::CallableInstanceData;

use crate::compilation::Compilation;
use crate::fact::{CancellationToken, FactQueryError};

pub(in crate::compilation) type CompletedCleanup = std::collections::BTreeSet<CompletedFinalizer>;

impl Compilation {
    pub(in crate::compilation) fn completed_unit_cleanup(
        &self,
        key: &bray_bound_tree::BoundUnitKey,
        cancellation: &CancellationToken,
    ) -> Result<std::sync::Arc<crate::fact::PublishedUnitResult<CompletedCleanup>>, FactQueryError>
    {
        // The fact and publication each retain the immutable body identity.
        self.unit_query(
            &self.state.cleanup_completion,
            crate::fact::CompilationFactKey::CleanupCompletion(key.clone()),
            key.clone(),
            cancellation,
            |cancellation| {
                Ok((
                    self.compute_cleanup_completion(key, cancellation)?,
                    Box::new([]),
                ))
            },
        )
    }

    fn compute_cleanup_completion(
        &self,
        key: &bray_bound_tree::BoundUnitKey,
        cancellation: &CancellationToken,
    ) -> Result<bray_diagnostics::DiagnosticResult<CompletedCleanup>, FactQueryError> {
        let mut completed = CompletedCleanup::new();
        let prepared = self.prepared_body_analysis_with_cancellation(key.clone(), cancellation)?;
        let mut diagnostics = prepared.result().diagnostics().clone();

        if !diagnostics.has_errors() {
            diagnostics.add_range(self.check_synchronous_cleanup_requirements(
                key,
                prepared.result().value(),
                cancellation,
            )?);
        }

        if prepared
            .result()
            .value()
            .lifecycle_callees()
            .next()
            .is_none()
            || diagnostics.has_errors()
        {
            return Ok(bray_diagnostics::DiagnosticResult::new(
                completed,
                diagnostics,
            ));
        }

        for (ty, finalizer) in prepared.result().value().finalizers() {
            if self.finalizer_is_complete(
                finalizer.callable,
                finalizer.result.completion_type(),
                None,
                cancellation,
            )? {
                completed.insert(CompletedFinalizer::Type(ty));
            }
        }

        // The query publication owns the immutable unit identity independently of its caller.
        let candidates = self.execution_candidates_with_cancellation(key.clone(), cancellation)?;

        diagnostics.add_range(candidates.result().diagnostics().iter().cloned());

        let Some(candidate) = candidates
            .result()
            .value()
            .get(&ExecutionObligation::Property(
                ExecutionProperty::Total,
                None,
            ))
        else {
            return Ok(bray_diagnostics::DiagnosticResult::new(
                completed,
                diagnostics,
            ));
        };

        if candidates.result().diagnostics().has_errors() {
            return Ok(bray_diagnostics::DiagnosticResult::new(
                completed,
                diagnostics,
            ));
        }

        let dependencies_verified = self.cleanup_dependencies_verified(candidate, cancellation)?;

        let bound = self.bound_unit_with_cancellation(key.clone(), cancellation)?;
        let storage = self.storage_plan_with_cancellation(key.clone(), cancellation)?;
        let context = self.checker_context_for(key, cancellation)?;

        let semantic_context =
            bray_binder::semantic_unit_context(context.symbols(), bound.result().value());

        let request =
            bray_checker::CheckerUnitView::new(bound.result().value(), &semantic_context, &context);

        let mut whole = std::collections::BTreeMap::new();
        let mut outcomes = Vec::new();

        for ((node, access, _, slot, normal), cleanup) in candidate.cleanup_candidates() {
            if slot == bray_symbols::TypeAssociatedLifecycleSlot::Destructor {
                outcomes.push((
                    node,
                    access,
                    normal,
                    slot,
                    cleanup,
                    FinalizerCompletion::Infallible,
                ));

                continue;
            }

            assert!(!cleanup.evidence.is_empty(), "a reached finalizer retains its receiver evidence");

            let admissions = cleanup.evidence.iter().filter(|_| dependencies_verified);
            let fallback = (!dependencies_verified).then_some(None);
            let mut completion = FinalizerCompletion::Completed;

            for evidence in fallback.into_iter().chain(admissions.map(|entry| Some(entry.as_ref()))) {
                completion = completion.min(self.finalizer_completion(
                    cleanup.callable, cleanup.result, evidence, cancellation,
                )?);

                if completion == FinalizerCompletion::Unresolved {
                    break;
                }
            }

            let complete = completion == FinalizerCompletion::Completed;

            // Represented children currently use the type-wide selected expansion.
            // Value-specific omission must not authorize an invocation that expansion retains.
            let completion = if complete
                && !cleanup.whole
                && !self.finalizer_is_complete(
                    cleanup.callable,
                    cleanup.result,
                    None,
                    cancellation,
                )? {
                FinalizerCompletion::Infallible
            } else {
                completion
            };

            outcomes.push((node, access, normal, slot, cleanup, completion));

            if cleanup.whole {
                whole
                    .entry((node, access))
                    .and_modify(|previous| *previous &= complete)
                    .or_insert(complete);
            }
        }

        completed.extend(whole.into_iter().filter_map(|((exit, access), complete)| {
            complete.then_some(CompletedFinalizer::Storage { exit, access })
        }));

        let asynchronous = matches!(
            bound.result().value().root(),
            bray_bound_tree::BoundUnitRoot::CallableBody {
                execution: bray_symbols::CallableExecution::Asynchronous,
                ..
            } | bray_bound_tree::BoundUnitRoot::AnonymousCallable {
                execution: bray_symbols::CallableExecution::Asynchronous,
                ..
            }
        );

        let mut destruction = std::collections::BTreeMap::new();

        for (node, access, normal, slot, cleanup, completion) in outcomes {
            let completion = if completion == FinalizerCompletion::Completed
                && cleanup.whole
                && !completed.contains(&CompletedFinalizer::Storage { exit: node, access })
            {
                FinalizerCompletion::Infallible
            } else {
                completion
            };

            let ty = storage
                .result()
                .value()
                .access(access)
                .expect("selected cleanup retains its checked storage")
                .reached_type();

            let mut synchronous = cleanup.synchronous;

            if slot == bray_symbols::TypeAssociatedLifecycleSlot::Destructor
                && !asynchronous
                && !cleanup.caller_continuation
            {
                synchronous = if let Some(synchronous) = destruction.get(&ty) {
                    *synchronous
                } else {
                    let result = prepared
                        .result()
                        .value()
                        .destruction_is_synchronous(request, ty, &mut |call| {
                            self.finalizer_is_complete(
                                call.callable,
                                call.result.completion_type(),
                                None,
                                cancellation,
                            )
                            .map_err(crate::compilation::checker::checker_query_error)
                        })
                        .map_err(FactQueryError::from)?;

                    diagnostics.add_range(result.diagnostics().iter().cloned());
                    destruction.insert(ty, *result.value());

                    *result.value()
                };
            }

            bray_checker::check_implicit_finalization(
                request,
                node,
                ty,
                cleanup,
                synchronous,
                normal,
                completion,
                &mut diagnostics,
            )
            .map_err(FactQueryError::from)?;
        }

        Ok(bray_diagnostics::DiagnosticResult::new(
            completed,
            diagnostics,
        ))
    }

    fn check_synchronous_cleanup_requirements(
        &self,
        key: &bray_bound_tree::BoundUnitKey,
        prepared: &bray_checker::PreparedBodyAnalysis,
        cancellation: &CancellationToken,
    ) -> Result<DiagnosticBag, FactQueryError> {
        let body = self.body_semantics_with_cancellation(key.clone(), cancellation)?;

        let requirements = body
            .result()
            .value()
            .storage_flow()
            .dependencies()
            .synchronous_cleanup();

        if requirements.is_empty() || body.result().diagnostics().has_errors() {
            return Ok(DiagnosticBag::new());
        }

        let bound = self.bound_unit_with_cancellation(key.clone(), cancellation)?;
        let context = self.checker_context_for(key, cancellation)?;

        let semantic_context =
            bray_binder::semantic_unit_context(context.symbols(), bound.result().value());

        let request =
            bray_checker::CheckerUnitView::new(bound.result().value(), &semantic_context, &context);

        let checked = prepared
            .check_synchronous_cleanup(request, requirements, &mut |call| {
                self.finalizer_is_complete(
                    call.callable,
                    call.result.completion_type(),
                    None,
                    cancellation,
                )
                .map_err(crate::compilation::checker::checker_query_error)
            })
            .map_err(FactQueryError::from)?;

        Ok(checked.into_parts().1)
    }

    fn cleanup_dependencies_verified(
        &self,
        candidate: &bray_checker::ExecutionCandidate,
        cancellation: &CancellationToken,
    ) -> Result<bool, FactQueryError> {
        for dependency in candidate.completion_dependencies() {
            let bray_bound_tree::BoundCallableTarget::Declaration(callable) = dependency.target
            else {
                return Ok(false);
            };

            let mut admissions = candidate.call_evidence(dependency.node.into()).peekable();
            let fallback = admissions.peek().is_none().then_some(None);

            for evidence in fallback.into_iter().chain(admissions.map(Some)) {
                if self
                    .verified_execution_obligation(
                        callable,
                        ExecutionObligation::Postcondition(dependency.source),
                        evidence,
                        cancellation,
                    )?
                    .is_none()
                {
                    return Ok(false);
                }
            }
        }

        Ok(true)
    }

    pub(in crate::compilation) fn finalizer_is_complete(
        &self,
        callable: CallableInstanceData,
        result: bray_symbols::TypeId,
        evidence: Option<&ExecutionCallEvidence>,
        cancellation: &CancellationToken,
    ) -> Result<bool, FactQueryError> {
        Ok(
            self.finalizer_completion(callable, result, evidence, cancellation)?
                == FinalizerCompletion::Completed,
        )
    }

    fn finalizer_completion(
        &self,
        callable: CallableInstanceData,
        result: bray_symbols::TypeId,
        evidence: Option<&ExecutionCallEvidence>,
        cancellation: &CancellationToken,
    ) -> Result<FinalizerCompletion, FactQueryError> {
        let total = self.verified_execution_obligation(
            callable,
            ExecutionObligation::Property(ExecutionProperty::Total, None),
            evidence,
            cancellation,
        )?;

        let inferred_success = match total {
            Some(total) => {
                self.finalizer_returns_success(callable, result, total, evidence, cancellation)?
            }
            None => false,
        };

        if !inferred_success
            && !self.finalizer_promises_success(callable, evidence, cancellation)?
        {
            return Ok(FinalizerCompletion::Unresolved);
        }

        if total.is_some()
            && self
                .verified_execution_obligation(
                    callable,
                    ExecutionObligation::Property(ExecutionProperty::Pure, None),
                    evidence,
                    cancellation,
                )?
                .is_some()
        {
            Ok(FinalizerCompletion::Completed)
        } else {
            Ok(FinalizerCompletion::Infallible)
        }
    }

    fn finalizer_promises_success(
        &self,
        callable: CallableInstanceData,
        evidence: Option<&ExecutionCallEvidence>,
        cancellation: &CancellationToken,
    ) -> Result<bool, FactQueryError> {
        let Some(result) = self
            .available_compiler_known_symbols()
            .result_representation()
        else {
            return Ok(false);
        };

        let expected = bray_checker::ExecutionCondition::new(bray_checker::ExecutionConditionKind::VariantTest(
            result.success_variant(),
            std::sync::Arc::new(bray_checker::ExecutionCondition::result()),
        ));

        let mut diagnostics = DiagnosticBag::new();

        let proof = self.instantiate_execution_proof(
            evidence,
            cancellation,
            &mut diagnostics,
        )?;

        if diagnostics.has_errors() {
            return Ok(false);
        }

        let contracts = self.callable_completion_contracts(
            callable,
            proof.implementation_witnesses(),
            cancellation,
        )?;

        if contracts.diagnostics().has_errors() {
            return Ok(false);
        }

        let mut postconditions = Vec::new();

        for contract in contracts.into_parts().0 {
            if !self.proves_call(&proof, &contract.entry, &[], cancellation)? {
                continue;
            }

            for (condition, clause) in contract.postconditions {
                if self
                    .verified_execution_obligation(
                        callable,
                        ExecutionObligation::Postcondition(clause),
                        evidence,
                        cancellation,
                    )?
                    .is_some()
                {
                    postconditions.push(condition);
                }
            }
        }

        Ok(bray_checker::execution_condition_is_implied(
            &expected,
            &postconditions,
            &std::collections::BTreeMap::new(),
            &std::sync::Arc::default(),
        ))
    }

    fn finalizer_returns_success(
        &self,
        callable: CallableInstanceData,
        result: bray_symbols::TypeId,
        total: ExecutionObligation,
        evidence: Option<&ExecutionCallEvidence>,
        cancellation: &CancellationToken,
    ) -> Result<bool, FactQueryError> {
        if self.cleanup_result_is_success(callable, result, total, cancellation)? {
            return Ok(true);
        }

        // A general total promise can return either Result case, while a more
        // specific applicable domain proves Ok. Every applicable guarantee holds.
        let alternatives = if let Some(body) = self.callable_body_key(callable.definition())? {
            let candidates = self.execution_candidates_with_cancellation(body, cancellation)?;

            candidates
                .result()
                .value()
                .keys()
                .copied()
                .collect::<Vec<_>>()
        } else {
            let mut diagnostics = DiagnosticBag::new();

            let contract =
                self.imported_execution_contract(callable, &mut diagnostics, cancellation)?;

            contract
                .domains
                .iter()
                .filter(|domain| domain.properties.contains(&ExecutionProperty::Total))
                .map(|domain| {
                    ExecutionObligation::Property(
                        ExecutionProperty::Total,
                        Some(bray_checker::ExecutionClauseId::Imported(domain.ordinal)),
                    )
                })
                .collect()
        };

        for required in alternatives {
            if required == total
                || !matches!(
                    required,
                    ExecutionObligation::Property(ExecutionProperty::Total, Some(_))
                )
            {
                continue;
            }

            if let Some(selected) =
                self.verified_execution_obligation(callable, required, evidence, cancellation)?
                && self.cleanup_result_is_success(callable, result, selected, cancellation)?
            {
                return Ok(true);
            }
        }

        Ok(false)
    }

    fn cleanup_result_is_success(
        &self,
        callable: CallableInstanceData,
        result: bray_symbols::TypeId,
        total: ExecutionObligation,
        cancellation: &CancellationToken,
    ) -> Result<bool, FactQueryError> {
        use bray_compiler_known::RepresentationRole;
        use bray_symbols::{GenericArgument, TypeData};

        let values = self.semantic_value_store()?;

        let data = values.type_data(result);

        let TypeData::Named {
            definition,
            substitution,
        } = data
        else {
            return Ok(false);
        };

        match super::super::foreign::compiler_known_representation(self, *definition) {
            Some(RepresentationRole::Unit) => return Ok(true),
            Some(RepresentationRole::Result) => {}
            _ => return Ok(false),
        }

        let substitution = values.generic_substitution_data(*substitution);

        let [success, _] = substitution.bindings() else {
            return Ok(false);
        };

        let GenericArgument::Type(success) = success.argument() else {
            return Ok(false);
        };

        let success = values.type_data(success);

        let TypeData::Named { definition, .. } = success else {
            return Ok(false);
        };

        if super::super::foreign::compiler_known_representation(self, *definition)
            != Some(RepresentationRole::Unit)
        {
            return Ok(false);
        }

        let Some(body) = self.callable_body_key(callable.definition())? else {
            return self.imported_cleanup_result_is_success(callable, total, cancellation);
        };

        let candidates = self.execution_candidates_with_cancellation(body, cancellation)?;

        let variant = candidates
            .result()
            .value()
            .get(&total)
            .and_then(|candidate| candidate.result_variant());

        Ok(variant.is_some_and(|variant| {
            self.available_compiler_known_symbols()
                .result_representation()
                .is_some_and(|representation| representation.success_variant() == variant)
        }))
    }

    fn imported_cleanup_result_is_success(
        &self,
        callable: CallableInstanceData,
        total: ExecutionObligation,
        cancellation: &CancellationToken,
    ) -> Result<bool, FactQueryError> {
        let ExecutionObligation::Property(
            ExecutionProperty::Total,
            Some(bray_checker::ExecutionClauseId::Imported(ordinal)),
        ) = total
        else {
            panic!("imported finalizer completion retains its certified total entry domain");
        };

        let mut diagnostics = DiagnosticBag::new();

        let contract =
            self.imported_execution_contract(callable, &mut diagnostics, cancellation)?;

        let domain = contract
            .domains
            .iter()
            .find(|domain| domain.ordinal == ordinal)
            .expect("certified imported execution domain must exist");

        let success = self
            .available_compiler_known_symbols()
            .result_representation()
            .expect("Result finalizer has the checked Result representation")
            .success_variant();

        let expected = bray_checker::ExecutionCondition::new(bray_checker::ExecutionConditionKind::VariantTest(
            success,
            std::sync::Arc::new(bray_checker::ExecutionCondition::result()),
        ));

        for (post, term) in &*domain.postconditions {
            let conditions = self.imported_execution_conditions(
                callable,
                [*term],
                &[],
                cancellation,
                &mut diagnostics,
            )?;

            if conditions.as_slice() == std::slice::from_ref(&expected)
                && self
                    .verified_execution_obligation(
                        callable,
                        ExecutionObligation::Postcondition(
                            bray_checker::ExecutionClauseId::Imported(*post),
                        ),
                        None,
                        cancellation,
                    )?
                    .is_some()
            {
                return Ok(true);
            }
        }

        Ok(false)
    }

    pub(in crate::compilation) fn verified_execution_obligation(
        &self,
        callable: CallableInstanceData,
        required: ExecutionObligation,
        evidence: Option<&ExecutionCallEvidence>,
        cancellation: &CancellationToken,
    ) -> Result<Option<ExecutionObligation>, FactQueryError> {
        if let Some(body) = self.callable_body_key(callable.definition())? {
            let declaration = self.execution_unit_declaration(&body)?;

            if declaration.diagnostics().has_errors() {
                return Ok(None);
            }

            let selected = match required {
                ExecutionObligation::Property(property, _) => self
                    .applicable_execution_obligation(
                        &body,
                        Some(callable),
                        declaration.value(),
                        required,
                        evidence,
                        cancellation,
                    )?
                    .map(|clause| ExecutionObligation::Property(property, clause.map(Into::into))),
                postcondition => Some(postcondition),
            };

            let Some(selected) = selected else {
                return Ok(None);
            };

            let certified = self.certified_execution_with_cancellation(body, cancellation)?;
            let proof = certified.result().value();

            return Ok((!certified.result().diagnostics().has_errors()
                && match selected {
                    ExecutionObligation::Property(property, None) => {
                        proof.properties.contains(&property)
                    }
                    ExecutionObligation::Property(
                        property,
                        Some(bray_checker::ExecutionClauseId::Source(source)),
                    ) => proof.guarded_properties.contains(&(source, property)),
                    ExecutionObligation::Postcondition(
                        bray_checker::ExecutionClauseId::Source(source),
                    ) => proof.postconditions.contains(&source),
                    _ => false,
                })
            .then_some(selected));
        }

        let mut diagnostics = DiagnosticBag::new();

        let Some(selected) = self.select_imported_execution_obligation(
            callable,
            required,
            evidence,
            &mut diagnostics,
            cancellation,
        )?
        else {
            return Ok(None);
        };

        self.verified_imported_execution_obligation(callable, selected, diagnostics, cancellation)
    }

    fn verified_imported_execution_obligation(
        &self,
        callable: CallableInstanceData,
        selected: ExecutionObligation,
        mut diagnostics: DiagnosticBag,
        cancellation: &CancellationToken,
    ) -> Result<Option<ExecutionObligation>, FactQueryError> {
        let (failure, _, _) = self.certify_execution_proof(
            super::imported::ExecutionProofOwner::Imported(callable),
            None,
            selected,
            &mut diagnostics,
            false,
            cancellation,
        )?;

        Ok((failure.is_none() && !diagnostics.has_errors()).then_some(selected))
    }

}

#[cfg(test)]
mod tests {
    use crate::CancellationToken;
    use crate::test_support::{compilation, source_function_body_key};
    use bray_ir::MirOperationKind;

    #[test]
    fn destructor_guarantees_require_the_current_receiver() {
        for (requirements, body, valid) in [
            ("value.ready", "", true),
            ("!value.ready", "", false),
            ("value.ready", "value.ready = false;", false),
            ("!value.ready", "value.ready = true;", true),
        ] {
            let source = format!(
                r#"
                module app;
                struct Value {{
                    mut ready: bool;
                    destruct() when(self.ready) {{ executes(total) }}
                    {{ if !self.ready {{ panic("unfinished"); }} }}
                }}
                func root(pos mut value: Value)
                    requires({requirements}) executes(total)
                {{ {body} }}
            "#
            );

            let compilation = compilation(&source);

            let checked = compilation
                .execution_properties(source_function_body_key(&compilation, "root"))
                .expect("fixture callable must resolve its execution properties");

            assert_eq!(
                !checked.diagnostics().has_errors(),
                valid,
                "{source}: {checked:#?}"
            );
        }
    }

    #[test]
    fn current_value_selects_cleanup_after_mutation() {
        for (requirement, operation, completed) in [
            ("value.ready", "", true),
            ("!value.ready", "", false),
            ("value.ready", "value.ready = false;", false),
            ("!value.ready", "value.ready = true;", true),
        ] {
            let source = format!(
                r#"
                module app;
                struct Value
                {{
                    mut ready: bool;
                    finalize()
                        when(self.ready) {{ executes(pure, total) }}
                    {{
                        if !self.ready
                        {{
                            panic("unfinished");
                        }}
                    }}
                }}
                func root(pos mut value: Value)
                    requires({requirement})
                {{
                    {operation}
                }}
            "#
            );

            assert_cleanup_selection(&source, completed);
        }
    }

    #[test]
    fn async_execution_certification_keeps_body_cancellation_and_suspension() {
        for (body, valid) in [
            ("", true),
            ("await child();", false),
            ("panic(\"failure\");", false),
        ] {
            let source = format!(
                r#"
                module app;
                async func child()
                {{
                }}
                async func root() executes(pure, total)
                {{
                    {body}
                }}
            "#
            );

            let compilation = compilation(&source);

            let checked = compilation
                .execution_properties(source_function_body_key(&compilation, "root"))
                .expect("fixture callable must resolve its execution properties");

            assert_eq!(
                !checked.diagnostics().has_errors(),
                valid,
                "{source}: {checked:#?}"
            );

            if !valid {
                assert!(checked.diagnostics().iter().any(|diagnostic| {
                    diagnostic.kind()
                        == bray_diagnostics::DiagnosticKind::CheckingExecutionGuaranteeNotProven
                }));
            }
        }
    }

    #[test]
    fn completed_async_finalizers_do_not_construct_futures() {
        for (requirement, operation, completed) in [
            ("value.ready", "", true),
            ("!value.ready", "", false),
            ("value.ready", "value.ready = false;", false),
            ("!value.ready", "value.ready = true;", true),
        ] {
            let source = format!(
                r#"
                module app;
                struct Value
                {{
                    mut ready: bool;
                    async finalize()
                        when(self.ready) {{ executes(pure, total) }}
                    {{
                        if !self.ready
                        {{
                            panic("unfinished");
                        }}
                    }}
                    destruct()
                    {{
                        self.ready = false;
                    }}
                }}
                async func root(pos mut value: Value)
                    requires({requirement})
                {{
                    {operation}
                }}
            "#
            );

            let mir = assert_cleanup_selection(&source, completed);

            if completed {
                let entry = mir
                    .block(mir.entry())
                    .expect("fixture MIR block must exist");

                let bray_ir::MirTerminatorKind::Branch { else_edge, .. } =
                    entry.terminator().kind()
                else {
                    panic!("async body entry checks cancellation before executing");
                };

                // Deferred entry requirements hold on the executing path. Abandonment
                // before entry must still resolve captures without those assumptions.
                let mut pending = vec![else_edge.target()];
                let mut visited = std::collections::BTreeSet::new();

                while let Some(id) = pending.pop() {
                    if !visited.insert(id) {
                        continue;
                    }

                    let block = mir.block(id).expect("fixture MIR block must exist");

                    assert!(
                        block.operations().iter().all(|id| !matches!(
                            mir.operation(*id)
                                .expect("fixture MIR operation must exist")
                                .kind(),
                            MirOperationKind::Async(bray_ir::MirAsyncOperation::CreateFrame { .. })
                        )),
                        "discharged finalizer must not construct a future on the executing path: {source}"
                    );

                    block
                        .terminator()
                        .kind()
                        .for_each_successor(|target| pending.push(target));
                }
            }
        }
    }

    #[test]
    fn replacement_uses_old_value_after_rhs_evaluation() {
        for (replacement, completed) in [
            ("Value { ready = false }", true),
            ("value.replace()", false),
        ] {
            let source = format!(
                r#"
                module app;
                struct Value
                {{
                    mut ready: bool;
                    mut func replace() -> Value
                    {{
                        self.ready = false;
                        return Value
                        {{
                            ready = false
                        }};
                    }}
                    finalize()
                        when(self.ready) {{ executes(pure, total) }}
                    {{
                        if !self.ready
                        {{
                            panic("unfinished");
                        }}
                    }}
                }}
                func root(pos mut value: Value)
                    requires(value.ready)
                {{
                    value = {replacement};
                }}
            "#
            );

            assert_cleanup_selection(&source, completed);
        }
    }

    #[test]
    fn successful_unit_result_selects_cleanup() {
        for execution in ["", "async "] {
            for (result, completed) in [("Ok(unit)", true), ("Error(true)", false)] {
                let source = format!(
                    r#"
                    module app;
                    struct Value
                    {{
                        {execution}finalize() -> Result<unit, bool>
                            executes(pure, total)
                        {{
                            return {result};
                        }}
                    }}
                    async func root(pos value: Value)
                    {{
                        panic("abnormal cleanup");
                    }}
                "#
                );

                assert_cleanup_selection(&source, completed);
            }
        }
    }

    #[test]
    fn a_guarded_success_proof_refines_general_total_finalization() {
        for execution in ["", "async "] {
            for (condition, completed) in [("value.ready", true), ("!value.ready", false)] {
                let source = format!(
                    r#"
                    module app;
                    struct Value
                    {{
                        ready: bool;
                        {execution}finalize() -> Result<unit, bool>
                            executes(pure, total)
                            when(self.ready) {{ executes(pure, total) }}
                        {{
                            if self.ready
                            {{
                                return Ok(unit);
                            }}
                            return Error(true);
                        }}
                    }}
                    async func root(pos value: Value) requires({condition})
                    {{
                        panic("abnormal cleanup");
                    }}
                "#
                );

                assert_cleanup_selection(&source, completed);
            }
        }
    }

    #[test]
    fn joins_require_completion_on_every_incoming_path() {
        for (alternative, completed) in [("true", true), ("false", false)] {
            let source = format!(
                r#"
                module app;
                struct Value
                {{
                    mut ready: bool;
                    finalize()
                        when(self.ready) {{ executes(pure, total) }}
                    {{
                        if !self.ready
                        {{
                            panic("unfinished");
                        }}
                    }}
                }}
                func root(pos mut value: Value, pos choose: bool)
                {{
                    if choose
                    {{
                        value.ready = true;
                    }}
                    else
                    {{
                        value.ready = {alternative};
                    }}
                }}
            "#
            );

            assert_cleanup_selection(&source, completed);
        }
    }

    #[test]
    fn returned_errors_preserve_receiver_completion_and_retry_obligations() {
        for (postcondition, state, completed) in [
            ("self.ready", "true", true),
            ("!self.ready", "false", false),
        ] {
            let source = format!(
                r#"
                module app;
                struct Value
                {{
                    mut ready: bool;
                    mut func finish() -> Result<unit, bool>
                        ensures({postcondition})
                    {{
                        self.ready = {state};
                        return Error(true);
                    }}
                    finalize()
                        when(self.ready) {{ executes(pure, total) }}
                    {{
                        if !self.ready
                        {{
                            panic("unfinished");
                        }}
                    }}
                }}
                func root(pos mut value: Value) -> Result<unit, bool>
                {{
                    return value.finish();
                }}
            "#
            );

            let mir = assert_cleanup_selection(&source, completed);

            assert!(
                mir.operations()
                    .iter()
                    .any(|operation| matches!(operation.kind(), MirOperationKind::Call(_)))
            );

            assert!(mir.blocks().iter().any(|block| matches!(
                block.terminator().kind(),
                bray_ir::MirTerminatorKind::Return { value: Some(_), .. }
            )));
        }
    }

    #[test]
    fn normal_cleanup_rejects_unresolved_finalization() {
        for (execution, result, body, expected) in [
            (
                "",
                " -> Result<unit, bool>",
                "return Error(true);",
                bray_diagnostics::DiagnosticKind::CheckingUnresolvedFinalization,
            ),
            (
                "async ",
                "",
                "",
                bray_diagnostics::DiagnosticKind::CheckingAsyncFinalizationOutsideAsyncCallable,
            ),
        ] {
            let source = format!(
                r#"
                module app;
                struct Value
                {{
                    {execution}finalize(){result} executes(total)
                    {{
                        {body}
                    }}
                }}
                func root(pos value: Value) {{}}
            "#
            );

            let compilation = compilation(&source);
            let diagnostics = compilation.check_diagnostics();

            bray_testing::assert_goal_state_diagnostic_kind(diagnostics, expected);

            let key = source_function_body_key(&compilation, "root");
            let cancellation = CancellationToken::new();

            let first = compilation
                .completed_unit_cleanup(&key, &cancellation)
                .expect("fixture completed unit must resolve cleanup");

            let second = compilation
                .completed_unit_cleanup(&key, &cancellation)
                .expect("fixture completed unit must resolve cleanup");

            assert!(std::sync::Arc::ptr_eq(&first, &second));

            assert!(
                compilation
                    .lowered_unit(key)
                    .expect("fixture callable must lower successfully")
                    .value()
                    .is_none()
            );

            let diagnostic = diagnostics
                .iter()
                .find(|item| item.kind() == expected)
                .expect("fixture lookup must find its expected value");

            let rendered = bray_messages::DiagnosticRenderer::english().render(diagnostic);

            assert!(rendered.message().contains("Value"), "{rendered:?}");
            assert_eq!(rendered.labels()[0].message(), "ownership ends here");
        }
    }

    #[test]
    fn synchronous_cleanup_requires_live_async_completion_evidence() {
        for (operation, valid) in [("", true), ("value.ready = false;", false)] {
            let source = format!(
                r#"
                module app;
                struct Value
                {{
                    mut ready: bool;
                    async finalize() when(self.ready) {{ executes(pure, total) }}
                    {{
                        if !self.ready {{ panic("unfinished"); }}
                    }}
                }}
                func root(pos mut value: Value) requires(value.ready)
                {{
                    {operation}
                }}
            "#
            );

            if valid {
                let mir = assert_cleanup_selection(&source, true);

                assert!(mir.operations().iter().all(|operation| !matches!(
                    operation.kind(),
                    MirOperationKind::Async(bray_ir::MirAsyncOperation::CreateFrame { .. })
                )));
            } else {
                let compilation = compilation(&source);

                bray_testing::assert_goal_state_diagnostic_kind(
                    compilation.check_diagnostics(),
                    bray_diagnostics::DiagnosticKind::CheckingAsyncFinalizationOutsideAsyncCallable,
                );
            }
        }
    }

    #[test]
    fn normal_cleanup_tracks_transferred_represented_and_discarded_owners() {
        for (body, valid) in [
            (
                r#"
                func root(pos value: Value) -> Value
                {
                    return value;
                }
            "#,
                true,
            ),
            (
                r#"
                func root(pos value: Value) -> Wrapper
                {
                    return Wrapper { item = value };
                }
            "#,
                true,
            ),
            (
                r#"
                func root(pos owner: Wrapper) -> Value
                {
                    return owner.item;
                }
            "#,
                true,
            ),
            (
                r#"
                func root(pos value: Value)
                {
                    let owner = Wrapper { item = value };
                }
            "#,
                false,
            ),
            (
                r#"
                func root()
                {
                    let value = Value {};
                }
            "#,
                false,
            ),
            (
                r#"
                func make() -> Value
                {
                    return Value {};
                }
                func root()
                {
                    make();
                }
            "#,
                false,
            ),
        ] {
            let source = format!(
                r#"
                module app;
                struct Value
                {{
                    finalize() -> Result<unit, bool> executes(total)
                    {{
                        return Error(true);
                    }}
                }}
                struct Wrapper
                {{
                    item: Value;
                }}
                {body}
            "#
            );

            let compilation = compilation(&source);
            let diagnostics = compilation.check_diagnostics();

            if valid {
                assert!(!diagnostics.has_errors(), "{source}: {diagnostics:?}");
            } else {
                bray_testing::assert_goal_state_diagnostic_kind(
                    diagnostics,
                    bray_diagnostics::DiagnosticKind::CheckingUnresolvedFinalization,
                );
            }
        }
    }

    #[test]
    fn completed_parent_keeps_its_represented_finalization_obligation() {
        let source = r#"
            module app;
            struct Value
            {
                finalize() -> Result<unit, bool> executes(total)
                {
                    return Error(true);
                }
            }
            struct Wrapper
            {
                item: Value;
                finalize() executes(pure, total) {}
            }
            func root(pos owner: Wrapper) {}
        "#;

        let compilation = compilation(source);

        bray_testing::assert_goal_state_diagnostic_kind(
            compilation.check_diagnostics(),
            bray_diagnostics::DiagnosticKind::CheckingUnresolvedFinalization,
        );
    }

    #[test]
    fn normal_cleanup_uses_verified_postconditions_without_total() {
        for (guarded, mutation, valid) in [
            (false, "", true),
            (true, "", true),
            (true, "value.ready = false;", false),
        ] {
            let contract = if guarded {
                "when(self.ready) { ensures(result matches Ok(_)) }"
            } else {
                "ensures(result matches Ok(_))"
            };

            let failure = if guarded {
                "return Error(true);"
            } else {
                r#"panic("failed finalizer");"#
            };

            let source = format!(
                r#"
                module app;
                struct Value
                {{
                    mut ready: bool;
                    finalize() -> Result<unit, bool> {contract}
                    {{
                        if self.ready
                        {{
                            return Ok(unit);
                        }}
                        {failure}
                    }}
                }}
                func root(pos mut value: Value) requires(value.ready)
                {{
                    {mutation}
                }}
            "#
            );

            if valid {
                assert_cleanup_selection(&source, false);
            } else {
                let compilation = compilation(&source);

                bray_testing::assert_goal_state_diagnostic_kind(
                    compilation.check_diagnostics(),
                    bray_diagnostics::DiagnosticKind::CheckingUnresolvedFinalization,
                );
            }
        }
    }

    #[test]
    fn normal_cleanup_accepts_effectful_proven_success_without_omitting_it() {
        let source = r#"
            module app;
            struct Value
            {
                mut ready: bool;
                finalize() -> Result<unit, bool> executes(total)
                {
                    self.ready = true;
                    return Ok(unit);
                }
            }
            func root(pos value: Value) {}
        "#;

        assert_cleanup_selection(source, false);
    }

    #[test]
    fn statically_selected_trait_defaults_keep_later_completion_proofs() {
        for (execution, call) in [
            ("", "value.reset()"),
            ("async ", "await value.reset_async()"),
            ("", "value.forward()"),
            ("async ", "await value.forward_async()"),
        ] {
            let source = format!(
                r#"
                module app;

                trait Reset
                {{
                    mut func step() -> Result<unit, bool>;

                    mut async func step_async() -> Result<unit, bool>;

                    mut func reset() -> Result<unit, bool>
                    {{
                        return Ok(unit);
                    }}

                    mut async func reset_async() -> Result<unit, bool>
                    {{
                        return Ok(unit);
                    }}

                    mut func forward() -> Result<unit, bool>
                    {{
                        return self.step();
                    }}

                    mut async func forward_async() -> Result<unit, bool>
                    {{
                        return await self.step_async();
                    }}
                }}

                struct Value
                {{
                    mut open: bool;

                    finalize() -> Result<unit, bool>
                        when(!self.open)
                        {{
                            executes(pure, total)
                            ensures(result matches Ok(_))
                        }}
                    {{
                        if self.open
                        {{
                            return Error(true);
                        }}

                        return Ok(unit);
                    }}

                    mut func close()
                        ensures(!self.open)
                    {{
                        self.open = false;
                    }}
                }}

                impl ValueReset = Value(Reset)
                {{
                    mut func step() -> Result<unit, bool>
                    {{
                        return Ok(unit);
                    }}

                    mut async func step_async() -> Result<unit, bool>
                    {{
                        return Ok(unit);
                    }}
                }}

                extern func opaque();

                {execution}func root(pos mut value: Value)
                {{
                    _ = {call};
                    value.close();
                    opaque();
                }}
            "#
            );

            let compilation = compilation(&source);

            assert!(
                !compilation.check_diagnostics().has_errors(),
                "{source}: {:?}",
                compilation.check_diagnostics()
            );
        }
    }

    #[test]
    fn selected_trait_default_calls_keep_the_selected_member_writes() {
        for (step, valid) in [("", true), ("self.open = true;", false)] {
            let source = format!(
                r#"
                module app;

                trait Step
                {{
                    mut func step();

                    mut func forward()
                    {{
                        self.step();
                    }}
                }}

                struct Value
                {{
                    mut open: bool;

                    finalize() -> Result<unit, bool>
                        when(!self.open)
                        {{
                            executes(pure, total)
                            ensures(result matches Ok(_))
                        }}
                    {{
                        if self.open
                        {{
                            return Error(true);
                        }}

                        return Ok(unit);
                    }}

                    mut func close()
                        ensures(!self.open)
                    {{
                        self.open = false;
                    }}
                }}

                impl ValueStep = Value(Step)
                {{
                    mut func step()
                    {{
                        {step}
                    }}
                }}

                func root(pos mut value: Value)
                {{
                    value.close();
                    value.forward();
                }}
            "#
            );

            let compilation = compilation(&source);

            if valid {
                assert!(
                    !compilation.check_diagnostics().has_errors(),
                    "{source}: {:?}",
                    compilation.check_diagnostics()
                );
            } else {
                bray_testing::assert_goal_state_diagnostic_kind(
                    compilation.check_diagnostics(),
                    bray_diagnostics::DiagnosticKind::CheckingUnresolvedFinalization,
                );
            }
        }
    }

    fn assert_cleanup_selection(source: &str, completed: bool) -> bray_ir::MirUnit {
        let compilation = compilation(source);

        assert!(
            !compilation.check_diagnostics().has_errors(),
            "{source}: {:?}",
            compilation.check_diagnostics()
        );

        let key = source_function_body_key(&compilation, "root");
        let cancellation = CancellationToken::new();

        let body = compilation
            .body_semantics_with_cancellation(key.clone(), &cancellation)
            .expect("fixture `body_semantics_with_cancellation` call must succeed");

        let selected = compilation
            .completed_unit_cleanup(&key, &cancellation)
            .expect("fixture completed unit must resolve cleanup");

        assert_eq!(
            !selected.result().value().is_empty(),
            completed,
            "{source}: {selected:?}; invalidations: {:?}",
            body.result().value().storage_flow().operation_invalidations().collect::<Vec<_>>(),
        );

        let symbols = compilation
            .symbol_graph()
            .expect("fixture compilation must build its symbol graph");

        let definition = symbols
            .structures()
            .iter()
            .find(|value| value.origin() == bray_symbols::SymbolOrigin::Source)
            .expect("fixture lookup must find its expected value");

        let ty = crate::compilation::substitution::named_type(
            compilation
                .semantic_value_store()
                .expect("fixture compilation must provide its semantic value store"),
            bray_symbols::NamedTypeSymbolId::Struct(definition.id()),
        )
        .expect("fixture `crate::compilation::substitution::named_type` call must succeed");

        let lowered = compilation
            .lowered_unit(key)
            .expect("fixture callable must lower successfully");

        let mir = lowered
            .value()
            .as_ref()
            .expect("fixture optional value must be present")
            .mir()
            .expect("fixture instance must retain its MIR");

        let destroys_owner = mir.operations().iter().any(|operation| {
            matches!(operation.kind(), MirOperationKind::Destroy { place, .. } if place.ty() == ty)
        });

        assert!(
            destroys_owner,
            "resolved or abandoned finalization must still destroy its owner: {source}"
        );

        mir.clone()
    }
}
