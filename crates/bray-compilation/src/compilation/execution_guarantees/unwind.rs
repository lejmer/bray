use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use bray_binder::SymbolQueryProvider;
use bray_checker::semantic_unit_context;
use bray_bound_tree::{BoundCallableTarget, BoundUnitKey, UnwindBehavior};
use bray_checker::{
    CheckerRequestContext, CheckerUnitView, UnwindCandidate, check_unwind_candidate,
};
use bray_compiler_known::ImplementationHook;
use bray_diagnostics::{DiagnosticBag, DiagnosticResult};

use crate::compilation::{Compilation, checker::checker_result};
use crate::fact::{CancellationToken, CompilationFactKey, FactQueryError, PublishedUnitResult};

/// Restricts behavior reached through cleanup admission, which fails only by panicking.
fn admitted_unwind(behavior: UnwindBehavior, admission: bool) -> UnwindBehavior {
    if admission {
        UnwindBehavior::new(
            behavior.may_unwind(),
            bray_symbols::CurrentRunCancellation::NotEntered,
        )
    } else {
        behavior
    }
}

impl Compilation {
    fn unwind_candidate(
        &self,
        key: BoundUnitKey,
        cancellation: &CancellationToken,
    ) -> Result<Arc<PublishedUnitResult<UnwindCandidate>>, FactQueryError> {
        self.unit_query(
            &self.state.unwind_candidates,
            CompilationFactKey::UnwindCandidate(key.clone()),
            key.clone(),
            cancellation,
            |cancellation| {
                let bound = self.bound_unit_with_cancellation(key.clone(), cancellation)?;

                let expressions =
                    self.expression_semantics_with_cancellation(key.clone(), cancellation)?;

                let prepared =
                    self.prepared_body_analysis_with_cancellation(key.clone(), cancellation)?;

                let storage = self.storage_plan_with_cancellation(key.clone(), cancellation)?;
                let memory = self.memory_operations_with_cancellation(key.clone(), cancellation)?;
                let context = self.checker_context_for(&key, cancellation)?;

                let semantic_context =
                    semantic_unit_context(context.symbols(), bound.result().value());

                let static_dependencies = self.static_dependency_roots(
                    &key,
                    expressions.result().value().selections(),
                    cancellation,
                )?;

                let request =
                    CheckerUnitView::new(bound.result().value(), &semantic_context, &context)
                        .with_static_dependencies(&static_dependencies);

                let (entry, entry_diagnostics) = self
                    .unwind_entry_conditions(&key, cancellation)?
                    .into_parts();

                let result = checker_result(check_unwind_candidate(
                    request,
                    prepared.result().value(),
                    expressions.result().value(),
                    storage.result().value(),
                    memory.result().value(),
                    entry,
                ))?;

                let (candidate, diagnostics) = result.into_parts();

                let diagnostics = DiagnosticBag::merged_all([
                    &entry_diagnostics,
                    &diagnostics,
                    bound.result().diagnostics(),
                    expressions.result().diagnostics(),
                    prepared.result().diagnostics(),
                    storage.result().diagnostics(),
                    memory.result().diagnostics(),
                ]);

                Ok((DiagnosticResult::new(candidate, diagnostics), Box::new([])))
            },
        )
    }

    pub(in crate::compilation) fn unwind_behavior(
        &self,
        key: BoundUnitKey,
        cancellation: &CancellationToken,
    ) -> Result<Arc<PublishedUnitResult<UnwindBehavior>>, FactQueryError> {
        self.unit_query(
            &self.state.unwind_behavior,
            CompilationFactKey::UnwindBehavior(key.clone()),
            key.clone(),
            cancellation,
            |cancellation| {
                // A body reached only through cleanup admission contributes its panic, not its cancellation.
                let mut pending = vec![(key.clone(), false)];
                let mut visited = BTreeMap::new();
                let mut diagnostics = DiagnosticBag::new();
                let mut behavior = UnwindBehavior::NONE;

                while let Some((key, admission)) = pending.pop() {
                    cancellation.check()?;

                    if visited.get(&key).is_some_and(|visited: &bool| !*visited || admission) {
                        continue;
                    }

                    visited.insert(key.clone(), admission);

                    let candidate = self.unwind_candidate(key.clone(), cancellation)?;

                    diagnostics = diagnostics.merged(candidate.result().diagnostics());

                    behavior = behavior.merge(admitted_unwind(
                        if candidate.result().diagnostics().has_errors() {
                            UnwindBehavior::ANY
                        } else {
                            candidate.result().value().behavior()
                        },
                        admission,
                    ));

                    if behavior == UnwindBehavior::ANY {
                        break;
                    }

                    let value = candidate.result().value();

                    // Codegen sizes cleanup capacity without the admitting caller's facts.
                    let no_entry = BTreeSet::new();

                    for (target, admission, entry) in value
                        .dependencies()
                        .iter()
                        .map(|target| (target, admission, value.entry_conditions()))
                        .chain(value.admissions().iter().map(|target| (target, true, &no_entry)))
                    {
                        let mut queued = Vec::new();

                        behavior = behavior.merge(admitted_unwind(
                            self.queue_unwind_dependency(*target, entry, &mut queued, cancellation)?,
                            admission,
                        ));

                        pending.extend(queued.into_iter().map(|key| (key, admission)));
                    }
                }

                Ok((DiagnosticResult::new(behavior, diagnostics), Box::new([])))
            },
        )
    }

    fn unwind_entry_conditions(
        &self,
        key: &BoundUnitKey,
        cancellation: &CancellationToken,
    ) -> Result<DiagnosticResult<BTreeSet<bray_checker::ExecutionCondition>>, FactQueryError> {
        if !matches!(
            key.kind(),
            bray_bound_tree::BoundUnitKind::CallableBody
                | bray_bound_tree::BoundUnitKind::AnonymousCallable
        ) {
            return Ok(DiagnosticResult::new(BTreeSet::new(), DiagnosticBag::new()));
        }

        let declared = self.execution_unit_declaration(key)?;

        let inputs =
            self.predicate_condition_inputs(key, declared.value().requirements(), cancellation)?;

        let (inputs, diagnostics) = inputs.into_parts();

        let entry = inputs
            .into_iter()
            .filter_map(|(condition, domain, _)| {
                let bray_checker::ExecutionConditionKind::Predicate(_, _, arguments) = (&condition).kind()
                else {
                    return None;
                };

                (domain == bray_symbols::PredicateDomain::Execution && arguments.is_empty())
                    .then_some(condition)
            })
            .collect();

        Ok(DiagnosticResult::new(entry, diagnostics))
    }

    fn queue_unwind_dependency(
        &self,
        target: bray_checker::ExecutionDependencyTarget,
        entry: &BTreeSet<bray_checker::ExecutionCondition>,
        pending: &mut Vec<BoundUnitKey>,
        cancellation: &CancellationToken,
    ) -> Result<UnwindBehavior, FactQueryError> {
        let target = match target {
            bray_checker::ExecutionDependencyTarget::Callable(target) => target,
            bray_checker::ExecutionDependencyTarget::Requirement { callable, dispatch } => {
                let binding = self.binding_context(cancellation)?;

                let requirement =
                    crate::compilation::implementation::dispatch_requirement(&binding, dispatch)
                        .map_err(FactQueryError::from)?;

                let callable = self
                    .semantic_value_store()?
                    .intern_callable_instance(callable)?;

                let context = crate::compilation::checker::CompilationCheckerContext::new(binding);

                let Some((callable, _, _)) = context
                    .witness_callable(callable, requirement, &[])
                    .map_err(FactQueryError::from)?
                else {
                    return Ok(UnwindBehavior::ANY);
                };

                BoundCallableTarget::Declaration(callable)
            }
            bray_checker::ExecutionDependencyTarget::Default(provider) => {
                if let Some(body) = self.declared_unit_key(
                    provider.symbol(),
                    bray_bound_tree::BoundUnitKind::RuntimeDefault,
                )? {
                    pending.push(body);

                    return Ok(UnwindBehavior::NONE);
                }

                let imported = self.checked_default_template(provider, cancellation)?;

                return Ok(imported
                    .value()
                    .as_ref()
                    .filter(|_| !imported.diagnostics().has_errors())
                    .map_or(UnwindBehavior::ANY, |template| {
                        let execution = template.behavior().execution();

                        UnwindBehavior::new(
                            execution.may_unwind(),
                            execution.current_run_cancellation(),
                        )
                    }));
            }
        };

        let BoundCallableTarget::Declaration(instance) = target else {
            if let BoundCallableTarget::Indirect(ty) | BoundCallableTarget::TraitView { ty, .. } =
                target
            {
                let values = self.semantic_value_store()?;
                let data = values.type_data(ty);

                let bray_symbols::TypeData::Callable(callable) = data else {
                    panic!("checked indirect invocation retains its callable type");
                };

                if callable.abi() != bray_symbols::CallableAbi::Bray
                    || callable.constness() == bray_symbols::CallableConstness::Constant
                    || callable
                        .phase_behaviors()
                        .invocation()
                        .execution_properties()
                        .contains(&bray_symbols::ExecutionProperty::Total)
                {
                    // The callable contract owns both admission and body behavior.
                    // Native bodies cannot unwind through the call boundary, but
                    // ordinary caller-side requirements can still fail before entry.
                    return self.unwind_requirements(
                        callable
                            .phase_behaviors()
                            .invocation()
                            .predicate_requirements()
                            .iter()
                            .copied(),
                        entry,
                    );
                }
            }

            return Ok(UnwindBehavior::ANY);
        };

        let hook = self
            .available_compiler_known_symbols()
            .symbol_implementation(instance.definition().callable_symbol().into_any());

        let context = self.binding_context(cancellation)?;

        let predicates = context
            .resolve_symbol_query(bray_symbols::SymbolQueryRequest::<
                bray_symbols::CallablePredicateContractsQuery,
            >::new(instance.definition().callable_symbol()))
            .map_err(crate::compilation::binder::binding_query_error)?;

        // This analysis has no caller path facts. Value checks can panic and execution
        // requirements need entry authority. Trusted evidence is checked separately.
        let requirements = predicates
            .value()
            .iter()
            .filter(|clause| clause.kind() == bray_symbols::CallableContractClauseKind::Requires)
            .filter_map(|clause| clause.predicate());

        let entry = if predicates.diagnostics().has_errors() {
            UnwindBehavior::PANIC
        } else {
            self.unwind_requirements(requirements, entry)?
        };

        if let Some(hook) = hook.filter(|hook| *hook != ImplementationHook::AtomicWait) {
            let cancellation = if matches!(
                hook,
                ImplementationHook::CurrentRunCancellationPropagation
                    | ImplementationHook::TaskYield
                    | ImplementationHook::TaskEventWait
            ) {
                bray_symbols::CurrentRunCancellation::MayEnter
            } else {
                bray_symbols::CurrentRunCancellation::NotEntered
            };

            let may_unwind = hook == ImplementationHook::TestingFail
                || bray_checker::implementation_hook_may_propagate_synchronous_panic(Some(hook));

            return Ok(entry.merge(UnwindBehavior::new(may_unwind, cancellation)));
        }

        if hook == Some(ImplementationHook::AtomicWait) {
            return Ok(entry);
        }

        let signature = context
            .resolve_symbol_query(bray_symbols::SymbolQueryRequest::<
                bray_symbols::CallableSignatureQuery,
            >::new(instance.definition().callable_symbol()))
            .map_err(crate::compilation::binder::binding_query_error)?;

        if !signature.diagnostics().has_errors()
            && signature.value().invocation() != bray_symbols::CallableInvocation::Bray
        {
            return Ok(entry);
        }

        if let Some(body) = self.callable_body_key(instance.definition())? {
            // Certification verifies a declared unconditional total body.
            let declared = self.execution_unit_declaration(&body)?;

            if declared.diagnostics().has_errors()
                || !declared.value().properties().iter().any(|declared| {
                    declared.property == bray_symbols::ExecutionProperty::Total
                })
            {
                pending.push(body);
            }

            return Ok(entry);
        }

        let contract = context
            .resolve_symbol_query(bray_symbols::SymbolQueryRequest::<
                bray_symbols::CallableContractsQuery,
            >::new(instance.definition().callable_symbol()))
            .map_err(crate::compilation::binder::binding_query_error)?;

        Ok(entry.merge(if contract.diagnostics().has_errors() {
            UnwindBehavior::ANY
        } else {
            let behavior = contract.value().phase_behaviors().invocation();

            // A declared total invocation was certified where its body was checked.
            if behavior.execution_properties().contains(&bray_symbols::ExecutionProperty::Total) {
                UnwindBehavior::NONE
            } else {
                UnwindBehavior::new(behavior.may_unwind(), behavior.current_run_cancellation())
            }
        }))
    }

    /// Resolves the complete unwind behavior of one invoked target under the given entry facts.
    pub(in crate::compilation) fn target_unwind_behavior(
        &self,
        target: bray_checker::ExecutionDependencyTarget,
        entry: &BTreeSet<bray_checker::ExecutionCondition>,
        cancellation: &CancellationToken,
    ) -> Result<UnwindBehavior, FactQueryError> {
        let mut pending = Vec::new();
        let mut behavior = self.queue_unwind_dependency(target, entry, &mut pending, cancellation)?;

        for key in pending {
            let dependency = self.unwind_behavior(key, cancellation)?;

            behavior = behavior.merge(if dependency.result().diagnostics().has_errors() {
                UnwindBehavior::ANY
            } else {
                *dependency.result().value()
            });
        }

        Ok(behavior)
    }

    fn unwind_requirements(
        &self,
        requirements: impl IntoIterator<Item = bray_symbols::PredicateSemanticSummary>,
        entry: &BTreeSet<bray_checker::ExecutionCondition>,
    ) -> Result<UnwindBehavior, FactQueryError> {
        let values = self.semantic_value_store()?;

        for predicate in requirements
            .into_iter()
            .filter(|predicate| !predicate.is_trusted())
        {
            let condition = predicate
                .condition()
                .map(|term| bray_checker::execution_condition_from_term(values, term, &[]))
                .transpose()
                .map_err(FactQueryError::SemanticValueStore)?;

            if condition.is_none_or(|condition| !entry.contains(&condition)) {
                return Ok(UnwindBehavior::PANIC);
            }
        }

        Ok(UnwindBehavior::NONE)
    }

    pub(in crate::compilation) fn checked_unwind(
        &self,
        key: BoundUnitKey,
        cancellation: &CancellationToken,
    ) -> Result<bray_bound_tree::CheckedUnwind, FactQueryError> {
        // Contract expressions describe conditions, not runtime ownership cleanup.
        if !matches!(
            key.kind(),
            bray_bound_tree::BoundUnitKind::CallableBody
                | bray_bound_tree::BoundUnitKind::AnonymousCallable
                | bray_bound_tree::BoundUnitKind::RuntimeDefault
                | bray_bound_tree::BoundUnitKind::ConstantTemplate
        ) {
            return Ok(bray_bound_tree::CheckedUnwind::default());
        }

        let candidate = self.unwind_candidate(key, cancellation)?;

        if candidate.result().diagnostics().has_errors() {
            return Ok(bray_bound_tree::CheckedUnwind::default());
        }

        let candidate = candidate.result().value();
        let mut behaviors = BTreeMap::new();
        let no_entry = BTreeSet::new();

        for target in candidate.dependencies().iter().chain(candidate.admissions()) {
            // Admitted lifecycles use the same caller-independent behavior as codegen.
            let entry = if candidate.admissions().contains(target) {
                &no_entry
            } else {
                candidate.entry_conditions()
            };

            behaviors.insert(*target, self.target_unwind_behavior(*target, entry, cancellation)?);
        }

        let calls = candidate
            .calls()
            .iter()
            .filter(|(_, call)| {
                call.locally_non_unwinding()
                    && call
                        .dependencies()
                        .iter()
                        .all(|target| !behaviors[target].may_unwind())
            })
            .map(|(expression, _)| *expression)
            .collect();

        let non_cancelling = candidate
            .calls()
            .iter()
            .filter(|(_, call)| {
                call.dependencies().iter().all(|target| {
                    behaviors[target].current_run_cancellation()
                        == bray_symbols::CurrentRunCancellation::NotEntered
                })
            })
            .map(|(expression, _)| *expression)
            .collect();

        let targets = behaviors
            .into_iter()
            .filter_map(|(target, behavior)| (!behavior.may_unwind()).then_some(target))
            .collect::<BTreeSet<_>>();

        let targets = targets
            .into_iter()
            .filter_map(|target| match target {
                bray_checker::ExecutionDependencyTarget::Callable(target) => Some(target),
                bray_checker::ExecutionDependencyTarget::Requirement { callable, .. } => {
                    Some(BoundCallableTarget::Declaration(callable))
                }
                bray_checker::ExecutionDependencyTarget::Default(_) => None,
            })
            .collect();

        Ok(bray_bound_tree::CheckedUnwind::new(
            calls,
            targets,
            non_cancelling,
        ))
    }
}

#[cfg(test)]
mod tests {
    use crate::test_support::{compilation, source_function_body_key};

    #[test]
    fn unwind_inference_separates_nontermination_from_failure() {
        for (body, expected, cancellation) in [
            (
                "while true {}",
                false,
                bray_symbols::CurrentRunCancellation::NotEntered,
            ),
            (
                "root();",
                false,
                bray_symbols::CurrentRunCancellation::NotEntered,
            ),
            (
                "if false { let outcome: RunResult<unit> = Cancelled; try outcome; }",
                false,
                bray_symbols::CurrentRunCancellation::NotEntered,
            ),
            (
                "panic(\"stop\");",
                true,
                bray_symbols::CurrentRunCancellation::NotEntered,
            ),
            (
                "let x = divide(2);",
                true,
                bray_symbols::CurrentRunCancellation::NotEntered,
            ),
            (
                "let outcome: RunResult<unit> = Cancelled; try outcome;",
                true,
                bray_symbols::CurrentRunCancellation::MayEnter,
            ),
        ] {
            let compilation = compilation(&format!(
                r#"
                module example;

                func divide(pos divisor: i32) -> i32
                {{
                    return 1 / divisor;
                }}

                trusted func root()
                {{
                    {body}
                }}
                "#
            ));

            let key = source_function_body_key(&compilation, "root");

            let result = compilation
                .unwind_behavior(key.clone(), &compilation.state.cancellation)
                .expect("fixture callable must resolve its unwind behavior");

            assert!(
                !result.result().diagnostics().has_errors(),
                "{body}: {:?}",
                result.result().diagnostics()
            );

            assert_eq!(result.result().value().may_unwind(), expected, "{body}");

            assert_eq!(
                result.result().value().current_run_cancellation(),
                cancellation,
                "{body}"
            );

            assert_eq!(
                compilation.state.body_semantics.is_published(&key),
                Ok(false)
            );

            let repeated = compilation
                .unwind_behavior(key, &compilation.state.cancellation)
                .expect("fixture callable must resolve its unwind behavior");

            assert!(std::sync::Arc::ptr_eq(&result, &repeated));
        }
    }

    #[test]
    fn inherited_execution_context_proves_only_the_matching_requirement() {
        for (requirement, expected) in [
            ("requires(blocking_execution())", false),
            ("", true),
            ("requires(compute_execution())", true),
        ] {
            let source = format!(
                "module example; func wait() requires(blocking_execution()) {{ while true {{}} }} func root() {requirement} {{ wait(); }}"
            );

            let compilation = compilation(&source);

            let result = compilation
                .unwind_behavior(
                    source_function_body_key(&compilation, "root"),
                    &compilation.state.cancellation,
                )
                .expect("fixture callable must resolve its unwind behavior");

            assert!(
                !result.result().diagnostics().has_errors(),
                "{:?}",
                result.result().diagnostics()
            );

            assert_eq!(result.result().value().may_unwind(), expected, "{source}");
        }
    }

    #[test]
    fn atomic_wait_does_not_unwind_after_its_execution_requirement_is_proven() {
        for (requirement, argument, expected) in [
            ("requires(blocking_execution())", "0", false),
            ("", "0", true),
            ("requires(compute_execution())", "0", true),
            ("requires(blocking_execution())", "fail()", true),
        ] {
            let source = format!(
                r#"
                module app;

                using core.atomic;

                func fail() -> u32
                {{
                    panic("argument failed");
                }}

                func root(pos storage: &core.atomic.Atomic<u32>) {requirement}
                {{
                    core.atomic.wait<u32, 1>(storage, {argument});
                }}
            "#
            );

            let compilation = compilation(&source);

            let result = compilation
                .unwind_behavior(
                    source_function_body_key(&compilation, "root"),
                    &compilation.state.cancellation,
                )
                .expect("fixture callable must resolve its unwind behavior");

            assert!(
                !result.result().diagnostics().has_errors(),
                "{source}: {:?}",
                result.result().diagnostics()
            );

            assert_eq!(result.result().value().may_unwind(), expected, "{source}");
        }
    }

    #[test]
    fn unwind_inference_includes_implicit_execution() {
        for (declarations, body, expected) in [
            (
                "struct Value { value: bool; destruct() { panic(\"cleanup\"); } }",
                "let value: Value = { value = true };",
                true,
            ),
            (
                "struct Value { value: bool; destruct() {} }",
                "let value: Value = { value = true };",
                false,
            ),
            (
                "func checked(pos flag: bool) requires(flag) {}",
                "checked(false);",
                true,
            ),
            (
                "struct Value { value: bool; enter() -> bool { return true; } exit(pos lease: bool) { panic(\"exit\"); } }",
                "let value: Value = { value = true }; with lease = value {}",
                true,
            ),
            (
                "struct Value { value: bool; enter() -> bool { panic(\"entry\"); } exit(pos lease: bool) {} }",
                "let value: Value = { value = true }; with lease = value {}",
                true,
            ),
            (
                "struct Value { value: bool; enter() -> bool { return true; } exit(pos lease: bool) {} }",
                "let value: Value = { value = true }; with lease = value {}",
                false,
            ),
            (
                "struct Value { value: bool; enter() -> bool { return false; } exit(pos lease: bool) requires(lease) {} }",
                "let value: Value = { value = true }; with lease = value {}",
                true,
            ),
            (
                "func fail() -> bool { panic(\"default\"); } func accept(value: bool = fail()) {}",
                "accept();",
                true,
            ),
        ] {
            let compilation = compilation(&format!(
                "module example; {declarations} func root() {{ {body} }}"
            ));

            let key = source_function_body_key(&compilation, "root");

            let result = compilation
                .unwind_behavior(key, &compilation.state.cancellation)
                .expect("fixture callable must resolve its unwind behavior");

            assert!(
                !result.result().diagnostics().has_errors(),
                "{declarations}: {:?}",
                result.result().diagnostics()
            );

            assert_eq!(
                result.result().value().may_unwind(),
                expected,
                "{declarations}"
            );
        }
    }

    #[test]
    fn native_unwind_inference_preserves_caller_admission_failures() {
        for (declarations, expected) in [
            (
                "trusted module example; callable Native = @abi(c) trusted func(); trusted func invoke(pos callback: Native) uses(foreign_call) { callback(); }",
                false,
            ),
            (
                "trusted module example; callable Native = @abi(c) trusted func(pos flag: bool) requires(flag); trusted func invoke(pos callback: Native) uses(foreign_call) { callback(false); }",
                true,
            ),
            (
                "trusted module example; callable Native = @abi(c) trusted func(pos flag: bool); func fail() -> bool { panic(\"argument\"); } trusted func invoke(pos callback: Native) uses(foreign_call) { callback(fail()); }",
                true,
            ),
            (
                "module example; @abi(c) func callback() { panic(\"ordinary\"); } func invoke() { callback(); }",
                true,
            ),
            (
                "module example; @abi(c) func callback(pos flag: bool) requires(flag) {} func invoke() { callback(false); }",
                true,
            ),
        ] {
            let compilation = compilation(declarations);
            let key = source_function_body_key(&compilation, "invoke");

            let result = compilation
                .unwind_behavior(key, &compilation.state.cancellation)
                .expect("native invocation must retain its admission and body contracts");

            assert!(
                !result.result().diagnostics().has_errors(),
                "{declarations}: {:?}",
                result.result().diagnostics()
            );

            assert_eq!(
                result.result().value().may_unwind(),
                expected,
                "{declarations}"
            );

            assert_eq!(
                result.result().value().current_run_cancellation(),
                bray_symbols::CurrentRunCancellation::NotEntered,
                "{declarations}"
            );
        }
    }
}
