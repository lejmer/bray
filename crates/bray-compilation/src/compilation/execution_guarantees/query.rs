use std::sync::Arc;

use bray_bound_tree::BoundUnitKey;
use bray_checker::semantic_unit_context;
use bray_checker::{
    ExecutionCertification, ExecutionDeclaration, ExecutionProperty, declared_execution_properties,
    with_execution_candidate_checker,
};
use bray_declarations::SyntaxAnchor;
use bray_diagnostics::{DiagnosticBag, DiagnosticResult};

use crate::compilation::checker::checker_result;

use crate::compilation::{
    Compilation, SemanticDataKind, SemanticQueryContext, SemanticQueryFailure, SemanticQueryViolation,
};
use crate::fact::{CancellationToken, CompilationFactKey, FactQueryError, PublishedUnitResult};

impl Compilation {
    pub(in crate::compilation) fn unit_requires_constant_evaluation(
        &self,
        key: &BoundUnitKey,
        cancellation: &CancellationToken,
    ) -> Result<bool, FactQueryError> {
        match key.kind() {
            bray_bound_tree::BoundUnitKind::CallableBody => {
                let definition = self
                    .symbol_graph()?
                    .symbol_for_key(key.declared_owner())
                    .and_then(bray_symbols::CallableDefinitionId::try_new)
                    .expect("callable body retains its declaration identity");

                self.declares_constant_callable(definition, cancellation)
            }
            bray_bound_tree::BoundUnitKind::AnonymousCallable => {
                let syntax = self.execution_declaration_node(key.source().syntax())?;

                let lambda = syntax
                    .cast::<bray_syntax::LambdaExpressionSyntax>()
                    .expect("anonymous callable retains its lambda syntax");

                Ok(lambda.callable_modifiers().const_token().is_some())
            }
            bray_bound_tree::BoundUnitKind::RuntimeDefault => Ok(false),
            _ => Ok(true),
        }
    }

    pub(in crate::compilation) fn execution_unit_declaration(
        &self,
        key: &BoundUnitKey,
    ) -> Result<DiagnosticResult<ExecutionDeclaration>, FactQueryError> {
        match key.kind() {
            bray_bound_tree::BoundUnitKind::CallableBody | bray_bound_tree::BoundUnitKind::AnonymousCallable => {
                self.execution_declaration(key.source().syntax())
            }
            _ => Ok(DiagnosticResult::new(ExecutionDeclaration::default(), DiagnosticBag::new())),
        }
    }

    pub(in crate::compilation) fn execution_declaration(
        &self,
        anchor: SyntaxAnchor,
    ) -> Result<DiagnosticResult<ExecutionDeclaration>, FactQueryError> {
        Ok(declared_execution_properties(self.execution_declaration_node(anchor)?))
    }

    pub(in crate::compilation) fn execution_declaration_node(
        &self,
        anchor: SyntaxAnchor,
    ) -> Result<bray_syntax::SyntaxNodeView<'_>, FactQueryError> {
        self.syntax_tree()
            .find_node(
                anchor.source_id(),
                anchor.syntax_kind(),
                anchor.full_range(),
                anchor.is_recovered(),
            )
            .ok_or_else(|| {
                SemanticQueryFailure::contract(
                    SemanticQueryContext::Source(anchor.source_id()),
                    SemanticQueryViolation::Missing(SemanticDataKind::Syntax),
                )
            })
            .map_err(Into::into)
    }

    /// Returns certified entry-domain properties and completion predicates after checking dependencies.
    pub fn execution_properties(
        &self,
        key: BoundUnitKey,
    ) -> Result<Arc<DiagnosticResult<ExecutionCertification>>, FactQueryError> {
        let published = self.certified_execution_with_cancellation(key, &self.state.cancellation)?;

        Ok(Arc::clone(published.result()))
    }

    pub(in crate::compilation) fn certified_execution_with_cancellation(
        &self,
        key: BoundUnitKey,
        cancellation: &CancellationToken,
    ) -> Result<Arc<PublishedUnitResult<ExecutionCertification>>, FactQueryError> {
        // Fact keys and their immutable publications retain shared unit identities independently.
        self.unit_query(
            &self.state.certified_execution,
            CompilationFactKey::CertifiedExecution(key.clone()),
            key.clone(),
            cancellation,
            |cancellation| {
                let result = self.compute_certified_execution(&key, cancellation)?;

                Ok((result, Box::new([])))
            },
        )
    }

    pub(in crate::compilation) fn execution_candidates_with_cancellation(
        &self,
        key: BoundUnitKey,
        cancellation: &CancellationToken,
    ) -> Result<Arc<PublishedUnitResult<bray_checker::ExecutionCandidates>>, FactQueryError> {
        let predicate = !key.is_static_initializer()
            && (key.kind() == bray_bound_tree::BoundUnitKind::RuntimeDefault
                || self.unit_requires_constant_evaluation(&key, cancellation)?);

        self.unit_query(
            &self.state.execution_candidates,
            CompilationFactKey::ExecutionCandidates(key.clone()),
            key.clone(),
            cancellation,
            |cancellation| Ok((self.collect_execution_candidates(&key, predicate, cancellation)?, Box::new([]))),
        )
    }

    fn collect_execution_candidates(
        &self,
        key: &BoundUnitKey,
        predicate: bool,
        cancellation: &CancellationToken,
    ) -> Result<DiagnosticResult<bray_checker::ExecutionCandidates>, FactQueryError> {
        // Each queried publication owns this Arc-backed unit identity.
        let bound = self.bound_unit_with_cancellation(key.clone(), cancellation)?;

        let expressions = self.expression_semantics_with_cancellation(key.clone(), cancellation)?;

        let prepared = self.prepared_body_analysis_with_cancellation(key.clone(), cancellation)?;

        let storage = self.storage_plan_with_cancellation(key.clone(), cancellation)?;
        let body = self.body_semantics_with_cancellation(key.clone(), cancellation)?;
        let memory = self.memory_operations_with_cancellation(key.clone(), cancellation)?;
        let flow = self.control_flow_with_cancellation(key.clone(), cancellation)?;
        let context = self.checker_context_for(key, cancellation)?;

        let semantic_context = semantic_unit_context(context.symbols(), bound.result().value());

        let trusted =
            self.trusted_contract_inputs(key, bound.result().value(), expressions.result().value(), cancellation)?;

        let behavior = self.selected_body_behavior_with_cancellation(key.clone(), cancellation)?;

        let defaults = self.execution_default_inputs(behavior.result().value(), cancellation)?;

        let recursive = Default::default();

        let static_dependencies =
            self.static_dependency_roots(key, expressions.result().value().selections(), cancellation)?;

        let unit = bray_checker::CheckerUnitView::new(bound.result().value(), &semantic_context, &context)
            .with_trusted_contracts(trusted.value())
            .with_result_dependencies(&defaults, &recursive)
            .with_unwind(body.result().value().unwind())
            .with_static_dependencies(&static_dependencies);

        let mut diagnostics = DiagnosticBag::merged_all([
            bound.result().diagnostics(),
            expressions.result().diagnostics(),
            prepared.result().diagnostics(),
            storage.result().diagnostics(),
            body.result().diagnostics(),
            memory.result().diagnostics(),
            flow.result().diagnostics(),
            trusted.diagnostics(),
        ]);

        let declaration = self.execution_unit_declaration(key)?;

        let requirements = self.execution_condition_inputs(key, declaration.value().requirements(), cancellation)?;

        diagnostics.add_range(requirements.diagnostics().iter().cloned());

        let mut requirements = requirements
            .into_parts()
            .0
            .into_iter()
            .map(|(condition, _)| condition)
            .collect::<Vec<_>>();

        if key.kind() == bray_bound_tree::BoundUnitKind::ContractClause {
            let entry = self.clause_entry_conditions(key, cancellation)?;

            diagnostics.add_range(entry.diagnostics().iter().cloned());
            requirements.extend(entry.into_parts().0);
        }

        let contracts =
            self.execution_call_contracts(bound.result().value(), expressions.result().value(), cancellation)?;

        diagnostics.add_range(contracts.diagnostics().iter().cloned());

        with_execution_candidate_checker(
            unit,
            prepared.result().value(),
            predicate,
            contracts.value(),
            expressions.result().value(),
            storage.result().value(),
            body.result().value(),
            memory.result().value(),
            |check| {
                let mut evaluate =
                    |property,
                     assumptions: &[bray_checker::ExecutionCondition],
                     postconditions: &[(bray_checker::ExecutionCondition, bray_source::SourceSpan)],
                     references: &[bray_checker::PostconditionInputReference],
                     diagnostics: &mut DiagnosticBag| {
                        let candidate = checker_result(check(property, assumptions, postconditions, references))?;

                        diagnostics.add_range(candidate.diagnostics().iter().cloned());

                        Ok::<_, FactQueryError>(Arc::new(candidate.into_parts().0))
                    };

                let mut candidates = bray_checker::ExecutionCandidates::new();

                let catches = prepared.result().value().catches_panics();

                // The other checks can reuse the flow of the last property. A body that catches panics
                // shares its flow with purity, and any other body shares it with totality.
                let properties = if catches {
                    [ExecutionProperty::Total, ExecutionProperty::Pure]
                } else {
                    [ExecutionProperty::Pure, ExecutionProperty::Total]
                };

                for property in properties {
                    let candidate = evaluate(
                        Some(bray_checker::ExecutionObligation::Property(property, None)),
                        &requirements,
                        &[],
                        &[],
                        &mut diagnostics,
                    )?;

                    candidates.insert(bray_checker::ExecutionObligation::Property(property, None), candidate);
                }

                {
                    let total =
                        &candidates[&bray_checker::ExecutionObligation::Property(ExecutionProperty::Total, None)];

                    let candidate = if total_covers_termination(
                        predicate,
                        catches,
                        total,
                        trusted.value(),
                        expressions.result().value().types(),
                        storage.result().value(),
                        self.semantic_value_store()?,
                    ) {
                        Arc::clone(total)
                    } else {
                        evaluate(
                            Some(bray_checker::ExecutionObligation::Termination),
                            &requirements,
                            &[],
                            &[],
                            &mut diagnostics,
                        )?
                    };

                    candidates.insert(bray_checker::ExecutionObligation::Termination, candidate);
                }

                let mut totals = Vec::new();
                let mut asserted = Vec::new();

                for domain in declaration.value().domains() {
                    let (guards, posts) = self.domain_condition_inputs(key, domain, &mut diagnostics, cancellation)?;

                    let assumptions = requirements.iter().chain(&guards).cloned().collect::<Vec<_>>();

                    for property in &domain.properties {
                        if property.property == ExecutionProperty::Total {
                            totals.push((property.source, domain.guards.as_slice(), guards.clone()));
                        }
                    }

                    if !domain.guards.is_empty() {
                        for property in &domain.properties {
                            let candidate = evaluate(
                                Some(bray_checker::ExecutionObligation::Property(property.property, None)),
                                &assumptions,
                                &[],
                                &[],
                                &mut diagnostics,
                            )?;

                            candidates.insert(
                                bray_checker::ExecutionObligation::Property(
                                    property.property,
                                    Some(property.source.into()),
                                ),
                                candidate,
                            );
                        }
                    }

                    for clause in self.postcondition_clauses(key, &domain.postconditions, &posts, cancellation)? {
                        let candidate =
                            evaluate(None, &assumptions, &clause.conditions, &clause.references, &mut diagnostics)?;

                        candidates.insert(
                            bray_checker::ExecutionObligation::Postcondition(clause.source.into()),
                            candidate,
                        );

                        if clause.asserted {
                            asserted.push((clause, domain.guards.as_slice(), guards.clone()));
                        }
                    }
                }

                insert_total_entry_candidates(
                    &requirements,
                    &totals,
                    &asserted,
                    &mut candidates,
                    |assumptions, clause| {
                        evaluate(None, assumptions, &clause.conditions, &clause.references, &mut diagnostics)
                    },
                )?;

                Ok(DiagnosticResult::new(candidates, diagnostics))
            },
        )
    }

    /// Normalizes the guards and postconditions of one execution domain.
    fn domain_condition_inputs(
        &self,
        key: &BoundUnitKey,
        domain: &bray_checker::ExecutionDomain,
        diagnostics: &mut DiagnosticBag,
        cancellation: &CancellationToken,
    ) -> Result<DomainConditions, FactQueryError> {
        let guards = self.execution_condition_inputs(key, &domain.guards, cancellation)?;
        let posts = self.predicate_condition_inputs(key, &domain.postconditions, cancellation)?;

        diagnostics.add_range(guards.diagnostics().iter().cloned());
        diagnostics.add_range(posts.diagnostics().iter().cloned());

        let trusted_producer = self.trusted_predicate_producer(key)?;

        // Trusted predicate guarantees are declared sources of authority. Execution
        // properties and ordinary postconditions still require their independent proofs.
        let posts = posts
            .into_parts()
            .0
            .into_iter()
            .map(|(condition, domain, span)| {
                (
                    if domain == bray_symbols::PredicateDomain::Trusted && trusted_producer {
                        bray_checker::ExecutionCondition::boolean(true)
                    } else {
                        condition
                    },
                    span,
                )
            })
            .collect();

        let guards = guards.into_parts().0.into_iter().map(|(condition, _)| condition).collect();

        Ok((guards, posts))
    }

    /// Groups normalized postcondition entries by clause, with the clause's mentions of owner
    /// inputs. Each asserted entry forms its own group, after the group of its clause.
    fn postcondition_clauses(
        &self,
        owner: &BoundUnitKey,
        anchors: &[SyntaxAnchor],
        posts: &[(bray_checker::ExecutionCondition, bray_source::SourceSpan)],
        cancellation: &CancellationToken,
    ) -> Result<Vec<PostconditionClause>, FactQueryError> {
        let mut clauses = Vec::new();

        for anchor in anchors {
            let source = super::failure::source_span(*anchor);
            let references = self.postcondition_input_references(owner, *anchor, cancellation)?;

            // Each clause proof owns shared immutable condition terms from this normalized domain.
            let group = |span: bray_source::SourceSpan| {
                posts
                    .iter()
                    .filter(move |(_, entry)| *entry == span)
                    .cloned()
                    .collect::<Vec<_>>()
            };

            // The clause stays certifiable when all of its entries are asserted.
            clauses.push(PostconditionClause {
                source,
                conditions: group(source),
                references: references.clone(),
                asserted: false,
            });

            let entries = posts
                .iter()
                .map(|(_, span)| *span)
                .filter(|span| *span != source && source.range().contains_range(span.range()))
                .collect::<std::collections::BTreeSet<_>>();

            for entry in entries {
                clauses.push(PostconditionClause {
                    source: entry,
                    conditions: group(entry),
                    references: references.clone(),
                    asserted: true,
                });
            }
        }

        Ok(clauses)
    }
}

/// The normalized guards and postconditions of one execution domain.
type DomainConditions = (
    Vec<bray_checker::ExecutionCondition>,
    Vec<(bray_checker::ExecutionCondition, bray_source::SourceSpan)>,
);

/// A `total` promise or an asserted entry, with the guard anchors and conditions of its domain.
type GuardedDomain<'a, T> = (T, &'a [SyntaxAnchor], Vec<bray_checker::ExecutionCondition>);

/// Adds the candidate that proves each asserted entry under the guards of each `total` promise
/// that doesn't already apply to it. A total body can't fail an asserted check.
fn insert_total_entry_candidates(
    requirements: &[bray_checker::ExecutionCondition],
    totals: &[GuardedDomain<'_, bray_source::SourceSpan>],
    asserted: &[GuardedDomain<'_, PostconditionClause>],
    candidates: &mut bray_checker::ExecutionCandidates,
    mut evaluate: impl FnMut(
        &[bray_checker::ExecutionCondition],
        &PostconditionClause,
    ) -> Result<Arc<bray_checker::ExecutionCandidate>, FactQueryError>,
) -> Result<(), FactQueryError> {
    for (property, total_guards, total_conditions) in totals {
        for (clause, entry_guards, entry_conditions) in asserted {
            if total_guards.iter().all(|guard| entry_guards.contains(guard)) {
                continue;
            }

            let assumptions = requirements
                .iter()
                .chain(total_conditions)
                .chain(entry_conditions)
                .cloned()
                .collect::<Vec<_>>();

            candidates.insert(
                bray_checker::ExecutionObligation::Postcondition(bray_checker::ExecutionClauseId::TotalEntry {
                    property: *property,
                    entry: clause.source,
                }),
                evaluate(&assumptions, clause)?,
            );
        }
    }

    Ok(())
}

/// The normalized entries of one postcondition clause, or of one asserted entry, that one
/// candidate proves together.
struct PostconditionClause {
    source: bray_source::SourceSpan,
    conditions: Vec<(bray_checker::ExecutionCondition, bray_source::SourceSpan)>,
    references: Vec<bray_checker::PostconditionInputReference>,
    asserted: bool,
}

fn total_covers_termination(
    predicate: bool,
    catches: bool,
    total: &bray_checker::ExecutionCandidate,
    trusted: &bray_checker::TrustedContractInputs,
    types: &bray_bound_tree::CheckedExpressionTypes,
    storage: &bray_bound_tree::StoragePlan,
    values: &bray_symbols::SemanticValueStore,
) -> bool {
    let optional_step = types
        .callable_result_type()
        .is_some_and(|ty| matches!(values.type_data(ty), bray_symbols::TypeData::Nullable(_)))
        && storage.identity_entries().any(|(root, identity)| {
            matches!(identity, bray_bound_tree::StorageIdentity::Receiver(_))
                && storage.storage_type(root).is_some_and(|ty| {
                    matches!(
                        values.type_data(ty),
                        bray_symbols::TypeData::Borrow { kind: bray_symbols::BorrowKind::Mutable, .. }
                    )
                })
        });

    // Runtime checks make admission and normal-completion evidence distinct.
    let same_entry = !trusted
        .calls
        .values()
        .any(bray_checker::TrustedCallContract::checks_preconditions);

    // A total call never fails, but a call that only terminates can fail into the catch.
    same_entry && !catches && (predicate || total.failure().is_none() && (!optional_step || total.finite_iteration()))
}

#[cfg(test)]
mod tests {
    use crate::test_support::{compilation, source_function_body_key};
    use bray_checker::ExecutionProperty::{Pure, Total};
    use bray_diagnostics::DiagnosticKind;

    /// A callable that declares an execution property name the language does not define.
    const UNKNOWN_EXECUTION_PROPERTY: &str = r#"
    module app;

    func bad()
        executes(magic) {}
    "#;

    /// Asserts that a source checks without errors exactly when `error` is absent, and otherwise reports `error`.
    #[track_caller]
    fn assert_execution_outcome(source: &str, error: Option<DiagnosticKind>) {
        let application = compilation(source);
        let diagnostics = application.check_diagnostics();

        bray_testing::assert_error_free(diagnostics, error.is_none(), source);

        if let Some(error) = error {
            assert!(
                diagnostics.iter().any(|diagnostic| diagnostic.kind() == error),
                "{diagnostics:#?}"
            );
        }
    }

    #[test]
    fn fallible_array_cleanup_work_grows_linearly_with_length() {
        // Each element's cleanup can fail, and every failure resumes the later elements. The resumed runs must
        // join before each element, or the cleanup work grows with the square of the length.
        let cleanup_parts = |length: usize| {
            let compilation = compilation(&format!(
                r#"
            module app;

            async func ready() {{}}

            async func run()
            {{
                let values: [Future<unit>?; {length}] = [each item in 0..{length} {{ yield none; }}];
            }}
            "#
            ));

            // A serial compilation checks the body on its one worker thread, which owns the counter.
            let counted = compilation
                .state
                .fact_runtime
                .map_indexed(1, |_| {
                    let before = bray_checker::testing::cleanup_parts();
                    let clean = compilation.check_diagnostics().is_empty();

                    (bray_checker::testing::cleanup_parts() - before, clean)
                })
                .unwrap_or_else(|error| panic!("fixture compilation must check: {error:?}"));

            counted[0]
        };

        let [four, eight, sixteen] = [4, 8, 16].map(|length| {
            let (parts, clean) = cleanup_parts(length);

            assert!(clean, "the fixture with {length} elements checks without diagnostics");

            parts
        });

        // Linear work adds the same amount for each added element. Doubling the added elements may at most double
        // the added work.
        assert!(four < eight, "checking the body runs element cleanup");

        assert!(
            sixteen - eight <= 2 * (eight - four),
            "cleanup work grows faster than the length: {four}, {eight} and {sixteen} parts for 4, 8 and 16 elements",
        );
    }

    #[test]
    fn certified_dependencies_preserve_selected_generic_arguments() {
        for required in ["bool", "u32"] {
            let compilation = compilation(&format!(
                r#"
            trusted module app;
            trusted predicate ready<T>();
            trusted func helper<T>() -> bool requires(trusted ready<T>()) executes(total) {{ return true; }}
            trusted func root() -> bool requires(trusted ready<{required}>()) executes(total) {{ return trusted helper<bool>(); }}
        "#
            ));

            if required != "bool" {
                bray_testing::assert_goal_state_diagnostic_kind(
                    compilation.check_diagnostics(),
                    DiagnosticKind::CheckingTrustedObligationNotProven,
                );

                continue;
            }

            assert!(
                compilation.check_diagnostics().is_empty(),
                "{:?}",
                compilation.check_diagnostics()
            );

            let proof = compilation
                .execution_properties(source_function_body_key(&compilation, "root"))
                .expect("fixture callable must resolve its execution properties");

            let values = compilation
                .semantic_value_store()
                .expect("fixture compilation must provide its semantic value store");

            assert!(proof.value().dependencies.iter().any(|(_, _, target, obligation)| {
                let Some(bray_bound_tree::BoundCallableTarget::Declaration(instance)) = target.callable() else {
                    return false;
                };
                *obligation == bray_checker::ExecutionObligation::Property(Total, None)
                    && values.generic_substitution_data(instance.substitution()).bindings().len() == 1
            }));
        }
    }

    #[test]
    fn unconditional_execution_properties_check_source_bodies() {
        let compilation = compilation(
            r#"
                trusted module app;

                func identity(pos value: bool) -> bool
                    executes(pure, total)
                {
                    return value;
                }

                trusted func trusted_identity(pos value: bool) -> bool
                    executes(pure, total)
                {
                    return identity(value);
                }
            "#,
        );

        assert!(
            compilation.check_diagnostics().is_empty(),
            "{:?}",
            compilation.check_diagnostics()
        );

        for name in ["identity", "trusted_identity"] {
            let proof = compilation
                .execution_properties(source_function_body_key(&compilation, name))
                .expect("fixture callable must resolve its execution properties");

            assert_eq!(&proof.value().properties, &std::collections::BTreeSet::from([Pure, Total]));
        }
    }

    #[test]
    fn declarations_do_not_certify_effects_or_recursive_termination() {
        for source in [
            r#"
                module app;

                func change(pos value: &mut bool)
                    executes(pure)
                {
                    value = false;
                }
            "#,
            r#"
                trusted module app;

                trusted func change(pos value: &mut bool)
                    executes(pure)
                {
                    value = false;
                }
            "#,
            r#"
                module app;

                func forever()
                    executes(total)
                {
                    loop {}
                }
            "#,
            r#"
                module app;

                func missing() {}

                func caller()
                    executes(total)
                {
                    missing();
                }
            "#,
        ] {
            let compilation = compilation(source);

            bray_testing::assert_goal_state_diagnostic_kind(
                compilation.check_diagnostics(),
                DiagnosticKind::CheckingExecutionGuaranteeNotProven,
            );
        }

        for source in [
            r#"
                module app;

                func first()
                    executes(pure, total)
                {
                    second();
                }

                func second()
                    executes(pure, total)
                {
                    first();
                }
            "#,
            r#"
                module app;
                trait Readable { func read() -> bool executes(pure, total); }
                struct Value {}
                impl Value(Readable) {
                    func read() -> bool executes(pure, total) { return first(); }
                }
                func relay<T>(pos value: &T) -> bool
                    with(T: Readable)
                    executes(pure, total)
                {
                    return value.read();
                }
                func first() -> bool executes(pure, total) {
                    let value = Value {};
                    return relay<Value>(&value);
                }
            "#,
        ] {
            let compilation = compilation(source);

            bray_testing::assert_goal_state_diagnostic_kind(
                compilation.check_diagnostics(),
                DiagnosticKind::CheckingCircularExecutionGuarantee,
            );

            let proof = compilation
                .execution_properties(source_function_body_key(&compilation, "first"))
                .expect("fixture callable must resolve its execution properties");

            assert_eq!(&proof.value().properties, &std::collections::BTreeSet::from([Pure]));
        }
    }

    #[test]
    fn error_results_complete_normally() {
        let compilation = compilation(
            r#"
                module app;

                func failure() -> Result<bool, bool>
                    executes(pure, total)
                {
                    return Error(false);
                }

                func propagate() -> Result<bool, bool>
                    executes(pure, total)
                {
                    return Ok(try failure());
                }
            "#,
        );

        assert!(
            compilation.check_diagnostics().is_empty(),
            "{:?}",
            compilation.check_diagnostics()
        );
    }
    #[test]
    fn owned_and_local_destructors_participate_in_certification() {
        let compilation = compilation(
            r#"
                module app;

                struct Value
                {
                    destruct()
                        executes(pure, total) {}
                }

                func dispose(pos value: Value)
                    executes(pure, total) {}

                func local()
                    executes(pure, total)
                {
                    let value = Value
                    {
                    };
                }
            "#,
        );

        assert!(
            compilation.check_diagnostics().is_empty(),
            "{:?}",
            compilation.check_diagnostics()
        );
    }

    #[test]
    fn cleanup_effects_and_admission_prevent_certification() {
        for source in [
            r#"
                module app;

                struct Value
                {
                    destruct()
                    {
                        panic("cleanup");
                    }
                }

                func dispose(pos value: Value)
                    executes(total) {}
            "#,
            r#"
                module app;

                struct Value
                {
                    finalize() -> Result<unit, bool>
                        executes(total)
                    {
                        return Error(false);
                    }
                }

                func dispose(pos value: Value)
                    executes(total) {}
            "#,
            r#"
                module app;

                struct Value
                {
                    destruct()
                    {
                        panic("cleanup");
                    }
                }

                func make() -> Value
                    executes(pure, total)
                {
                    return Value
                    {
                    };
                }
            "#,
        ] {
            let compilation = compilation(source);

            bray_testing::assert_goal_state_diagnostic_kind(
                compilation.check_diagnostics(),
                DiagnosticKind::CheckingExecutionGuaranteeNotProven,
            );
        }
    }

    #[test]
    fn construction_admission_uses_local_pure_total_actions() {
        for action in ["finalize", "destruct"] {
            let source = r#"
                module app;

                struct Value
                {
                    ACTION()
                        executes(pure, total) {}
                }

                func make() -> Value
                    executes(pure, total)
                {
                    return Value {};
                }

                func make_array() -> [Value; 2]
                    executes(pure, total)
                {
                    return [each item in 0..2 { yield Value {}; }];
                }
            "#
            .replace("ACTION", action);

            let compilation = compilation(&source);

            assert!(
                compilation.check_diagnostics().is_empty(),
                "{source}: {:?}",
                compilation.check_diagnostics()
            );
        }
    }

    #[test]
    fn pure_array_cleanup_requires_both_finalizer_guarantees() {
        for (property, valid) in [("pure", false), ("total", false), ("pure, total", true)] {
            let source = r#"
                module app;
                struct Value
                {
                    finalize() executes(PROPERTY) {}
                }
                func make_array() -> [Value; 2]
                    executes(pure, total)
                {
                    return [each item in 0..2 { yield Value {}; }];
                }
            "#
            .replace("PROPERTY", property);

            let compilation = compilation(&source);
            let diagnostics = compilation.check_diagnostics();

            if valid {
                assert!(!diagnostics.has_errors(), "{property}: {diagnostics:#?}");
            } else {
                bray_testing::assert_goal_state_diagnostic_kind(
                    diagnostics,
                    DiagnosticKind::CheckingExecutionGuaranteeNotProven,
                );
            }
        }
    }

    #[test]
    fn construction_transfers_child_admission() {
        let compilation = compilation(
            r#"
            module app;

            struct Child
            {
                destruct() { panic("later"); }
            }

            struct Parent { child: Child; }

            func wrap(pos child: Child) -> Parent
                executes(pure, total)
            {
                return Parent { child = child };
            }
        "#,
        );

        assert!(
            compilation.check_diagnostics().is_empty(),
            "{:?}",
            compilation.check_diagnostics()
        );
    }

    #[test]
    fn exceptional_cleanup_participates_in_pure_certification() {
        for operation in ["risky(value)", "1 / value", "Maker(value)"] {
            for (destructor, pure) in [
                (
                    r#"
                        destruct()
                        {
                            panic("cleanup");
                        }
                    "#,
                    false,
                ),
                (
                    r#"
                        destruct()
                            executes(pure, total) {}
                    "#,
                    true,
                ),
            ] {
                let source = r#"
                    module app;

                    struct Value
                    {
                        DESTRUCTOR
                    }

                    struct Maker
                    {
                        construct(pos value: i32) -> Self
                            executes(pure)
                        {
                            risky(value);

                            return Maker
                            {
                            };
                        }
                    }

                    func risky(pos value: i32) -> i32
                        executes(pure)
                    {
                        return 1 / value;
                    }

                    func relay(pos owner: Value, pos value: i32) -> Value
                        executes(pure)
                    {
                        OPERATION;
                        return owner;
                    }
                "#
                .replace("DESTRUCTOR", destructor)
                .replace("OPERATION", operation);

                let compilation = compilation(&source);

                let proof = compilation
                    .execution_properties(source_function_body_key(&compilation, "relay"))
                    .expect("fixture callable must resolve its execution properties");

                assert_eq!(proof.value().properties.contains(&Pure), pure, "{source}: {proof:?}");
            }
        }
    }

    #[test]
    fn returning_an_owner_transfers_its_later_cleanup() {
        let compilation = compilation(
            r#"
                module app;

                struct Value
                {
                    finalize()
                    {
                        panic("later");
                    }
                }

                func relay(pos value: Value) -> Value
                    executes(pure, total)
                {
                    return value;
                }
            "#,
        );

        assert!(
            compilation.check_diagnostics().is_empty(),
            "{:?}",
            compilation.check_diagnostics()
        );
    }

    #[test]
    fn cleanup_cycles_cannot_certify_total_execution() {
        let compilation = compilation(
            r#"
                module app;

                struct Value
                {
                    destruct()
                        executes(total)
                    {
                        recurse();
                    }
                }

                func recurse()
                    executes(total)
                {
                    let value = Value
                    {
                    };
                }
            "#,
        );

        bray_testing::assert_goal_state_diagnostic_kind(
            compilation.check_diagnostics(),
            DiagnosticKind::CheckingCircularExecutionGuarantee,
        );
    }

    #[test]
    fn invalid_declarations_do_not_supply_execution_evidence() {
        for source in [
            r#"
                module app;

                func bad()
                    executes(total)
                {
                    missing();
                }
            "#,
            UNKNOWN_EXECUTION_PROPERTY,
            r#"
                module app;

                func bad()
                    executes(total)
                {
                    return ; ;
                }
            "#,
            r#"
                module app;

                func bad() -> bool
                    executes(total) {}
            "#,
        ] {
            let compilation = compilation(source);

            assert!(compilation.check_diagnostics().has_errors(), "{source}");

            if compilation.syntax_tree_result().diagnostics().is_empty() {
                let proof = compilation
                    .execution_properties(source_function_body_key(&compilation, "bad"))
                    .expect("fixture callable must resolve its execution properties");

                assert!(proof.value().properties.is_empty(), "{source}: {proof:?}");
            }
        }
    }

    #[test]
    fn opaque_foreign_assertions_retain_their_provenance() {
        for (requirement, argument, valid) in [
            ("", "0", true),
            ("requires(value > 0)", "1", true),
            ("requires(value > 0)", "0", false),
        ] {
            let options = crate::CompilationOptions::new(
                crate::WorkerBudget::serial(),
                bray_symbols::ProductKind::Library,
                crate::SelectedTarget::baseline(),
            )
            .with_native_link_inputs([bray_symbols::NativeLinkRequirement::new(
                bray_base::NonEmptySharedStr::try_new("c").expect("fixture non empty shared str must be valid"),
                bray_symbols::NativeLinkKind::Dynamic,
            )]);

            let source = r#"
                trusted module app;

                @link(name = "c")
                @symbol(name = "native_value")
                @abi(c)
                extern trusted func native_value(pos value: i32) -> i32
                    REQUIREMENT
                    uses(foreign_call)
                    executes(total);

                trusted func wrapper() -> i32
                    uses(foreign_call)
                    executes(total)
                {
                    return native_value(ARGUMENT);
                }
            "#
            .replace("REQUIREMENT", requirement)
            .replace("ARGUMENT", argument);

            let compilation = crate::test_support::compilation_with_options(&source, options);

            bray_testing::assert_error_free(compilation.check_diagnostics(), valid, "");

            if !valid {
                continue;
            }

            let evidence = compilation
                .execution_properties(source_function_body_key(&compilation, "wrapper"))
                .expect("fixture callable must resolve its execution properties");

            assert_eq!(evidence.value().properties, std::collections::BTreeSet::from([Total]));

            assert_eq!(evidence.value().foreign_assertions.len(), 1);
        }
    }

    #[test]
    fn unknown_execution_property_names_have_source_diagnostics() {
        let compilation = compilation(UNKNOWN_EXECUTION_PROPERTY);

        bray_testing::assert_goal_state_diagnostic_kind(
            compilation.check_diagnostics(),
            DiagnosticKind::CheckingUnknownExecutionProperty,
        );
    }

    #[test]
    fn certifications_are_immutable_and_invalidated_with_their_source() {
        let original = compilation(
            r#"
                module app;

                func identity(pos value: bool) -> bool
                    executes(total)
                {
                    return value;
                }
            "#,
        );

        let key = source_function_body_key(&original, "identity");

        let first = original
            .execution_properties(key.clone())
            .expect("fixture callable must resolve its execution properties");

        std::thread::scope(|scope| {
            let requests = (0..4)
                .map(|_| {
                    scope.spawn(|| {
                        original
                            .execution_properties(key.clone())
                            .expect("fixture callable must resolve its execution properties")
                    })
                })
                .collect::<Vec<_>>();

            for request in requests {
                assert!(std::sync::Arc::ptr_eq(
                    &first,
                    &request.join().expect("fixture query worker must join successfully")
                ));
            }
        });

        let updated = original
            .updated_sources(vec![crate::test_support::source_input(
                r#"
                    module app;

                    func identity(pos value: bool) -> bool
                        executes(total)
                    {
                        loop {}
                    }
                "#,
                1,
            )])
            .expect("fixture `updated_sources` call must succeed");

        let proof = updated
            .execution_properties(source_function_body_key(&updated, "identity"))
            .expect("fixture callable must resolve its execution properties");

        assert!(proof.value().properties.is_empty());

        assert_eq!(first.value().properties, std::collections::BTreeSet::from([Total]));
    }
    #[test]
    fn callee_requirements_are_not_unconditional_caller_evidence() {
        let compilation = compilation(
            r#"
                module app;

                func guarded(pos value: bool)
                    requires(value)
                    executes(total) {}

                func caller(pos value: bool)
                    executes(total)
                {
                    guarded(value);
                }
            "#,
        );

        bray_testing::assert_goal_state_diagnostic_kind(
            compilation.check_diagnostics(),
            DiagnosticKind::CheckingRequirementNotProven,
        );

        let proof = compilation
            .execution_properties(source_function_body_key(&compilation, "guarded"))
            .expect("fixture callable must resolve its execution properties");

        assert_eq!(proof.value().properties, std::collections::BTreeSet::from([Total]));
    }
    #[test]
    fn nullable_match_execution_proofs_respect_payload_conditions() {
        for (parameter, requirement, arms, valid) in [
            (
                "value: bool",
                "value",
                "case true { return; } case false { panic(\"false\"); }",
                true,
            ),
            (
                "value: u32?",
                "value matches ?_",
                "case ?held { return; } case none { panic(\"absent\"); }",
                true,
            ),
            (
                "value: &(u32?)",
                "value matches ?_",
                "case ?held { return; } case none { panic(\"absent\"); }",
                true,
            ),
            (
                "value: u32?",
                "value matches none",
                "case ?held { panic(\"present\"); } case none { return; }",
                true,
            ),
            (
                "value: u32?",
                "value matches ?_",
                "case ?1 { return; } case _ { panic(\"other payload\"); }",
                false,
            ),
            (
                "value: u32?",
                "true",
                "case ?held { return; } case none { panic(\"absent\"); }",
                false,
            ),
        ] {
            let source = format!(
                "module app; func root(pos {parameter}) requires({requirement}) executes(pure, total) {{ match value {{ {arms} }} }}"
            );

            let application = compilation(&source);

            let evidence = application
                .execution_properties(source_function_body_key(&application, "root"))
                .expect("fixture callable must resolve its execution properties");

            bray_testing::assert_error_free(evidence.diagnostics(), valid, &source);
        }
    }

    #[test]
    fn local_callable_targets_keep_checked_termination_dependencies() {
        for (setup, valid) in [
            ("let action = lambda() executes(pure, total) {}; action();", true),
            (
                "let action = lambda() executes(pure, total) {}; let forwarded = action; forwarded();",
                true,
            ),
            ("let action = lambda() { while true {} }; action();", false),
            ("let action = lambda() executes(total) { root(flag); }; action();", false),
            (
                "let mut action: func() -> unit = lambda() executes(total) {}; action = lambda() { while true {} }; action();",
                false,
            ),
            (
                "let mut action: func() -> unit = lambda() executes(total) {}; if flag { action = lambda() { while true {} }; } action();",
                false,
            ),
        ] {
            let source = format!("module app; func root(pos flag: bool) executes(total) {{ {setup} }}");

            let application = compilation(&source);

            let evidence = application
                .execution_properties(source_function_body_key(&application, "root"))
                .expect("fixture callable must resolve its execution properties");

            bray_testing::assert_error_free(evidence.diagnostics(), valid, &source);
        }
    }

    #[test]
    fn borrowed_boolean_requirements_survive_forwarding_but_not_mutation_or_owner_changes() {
        for asynchronous in ["", "async "] {
            for (body, valid) in [
                ("checked(lease); authorize(lease);", true),
                ("lease.active = false; checked(lease);", false),
                ("authorize(other);", false),
            ] {
                let source = format!(
                    r#"
                    module app;

                    struct Lease
                    {{
                        mut active: bool;
                    }}

                    func checked(pos lease: &mut Lease)
                        requires(lease.active)
                        executes(pure, total)
                    {{
                    }}

                    {asynchronous}func forward(pos lease: &mut Lease, pos other: &mut Lease)
                        requires(lease.active)
                        executes(total)
                    {{
                        let authorize = lambda(pos lease: &mut Lease)
                            requires(lease.active)
                            executes(pure, total)
                        {{
                        }};

                        {body}
                    }}
                "#
                );

                assert_execution_outcome(&source, (!valid).then_some(DiagnosticKind::CheckingRequirementNotProven));
            }
        }
    }

    #[test]
    fn loop_progress_reads_current_scalar_contents_and_requires_every_back_edge_to_advance() {
        for asynchronous in ["", "async "] {
            for (initial, guard, step, valid) in [
                (0, "index < 32", "index += 1;", true),
                (0, "index < 32 && flag", "index += 1;", true),
                (32, "index > 0", "index -= 1;", true),
                (0, "index <= 255", "index += 1;", false),
                (
                    0,
                    "index < 32",
                    r#"if flag
                        {
                            continue;
                        }

                        index += 1;"#,
                    false,
                ),
                (0, "index < 32", "index = 0;", false),
            ] {
                let source = format!(
                    r#"
                    module app;

                    {asynchronous}func progress(pos flag: bool) -> u8
                        executes(pure, total)
                    {{
                        let mut index: u8 = {initial};

                        while {guard}
                        {{
                            {step}
                        }}

                        return index;
                    }}
                "#
                );

                assert_execution_outcome(
                    &source,
                    (!valid).then_some(DiagnosticKind::CheckingExecutionGuaranteeNotProven),
                );
            }
        }
    }

    #[test]
    fn joined_copies_keep_the_facts_that_hold_on_every_path() {
        const JOIN: &str = "if flag { x = a; y = a; } else { x = b; y = b; }";

        // This call needs a false requirement, so it must be unreachable.
        const UNEQUAL: &str = "if x < 5 { if y >= 5 { small(40); } }";

        for (body, valid) in [
            ("if flag { x = a; } else { x = b; } small(x);".to_owned(), true),
            ("if flag { x = a; } else { x = 11; } small(x);".to_owned(), false),
            (format!("{JOIN} small(x); small(y); {UNEQUAL}"), true),
            (format!("{JOIN} x = 50; small(y);"), true),
            (format!("if flag {{ x = 1; y = 1; }} else {{ x = 20; y = 20; }} {UNEQUAL} if x < 5 {{ small(y); }}"), true),
            (format!("{JOIN} x = 50; small(x);"), false),

            // The copies differ after one of them changes in a loop.
            (format!("{JOIN} while index < 3 {{ if index == 1 {{ x = 1; }} index += 1; }} small(x); small(y);"), true),
            (format!("{JOIN} while index < 3 {{ if index == 1 {{ x = 1; }} index += 1; }} {UNEQUAL}"), false),

            // The copies are equal only in the first iteration.
            ("while index < 3 { if flag { x = a; y = other; } else { x = b; y = b; } small(x); small(y); other = 9; index += 1; }".to_owned(), true),
            (format!("while index < 3 {{ if flag {{ x = a; y = other; }} else {{ x = b; y = b; }} {UNEQUAL} other = 9; index += 1; }}"), false),

            // The third path gives the copies different values.
            ("if flag { x = a; y = a; } else if a < 3 { x = b; y = b; } else { x = 3; y = 4; } small(x); small(y);".to_owned(), true),
            (format!("if flag {{ x = a; y = a; }} else if a < 3 {{ x = b; y = b; }} else {{ x = 3; y = 7; }} {UNEQUAL}"), false),
        ] {
            let source = format!(r#"
                module app;

                func small(pos value: u32)
                    requires(value < 10)
                    executes(pure, total)
                {{
                }}

                func run(flag: bool, a: u32, b: u32)
                    requires(a < 10, b < 10)
                    executes(pure, total)
                {{
                    let mut x: u32 = 0;
                    let mut y: u32 = 0;
                    let mut other: u32 = a;
                    let mut index: u8 = 0;

                    {body}
                }}
            "#);

            assert_execution_outcome(&source, (!valid).then_some(DiagnosticKind::CheckingRequirementNotProven));
        }
    }

    #[test]
    fn loops_keep_the_facts_of_every_variable() {
        // Together, the variables have more facts than the work limit of a single condition.
        for (variables, requirement) in [(150, "value < 10"), (2, "value == 0 || value > 5")] {
            let declarations = (0..variables)
                .map(|index| format!("let mut x{index}: u32 = a;"))
                .collect::<String>();

            let assignments = (0..variables).map(|index| format!("x{index} = b;")).collect::<String>();
            let calls = (0..variables).map(|index| format!("accept(x{index});")).collect::<String>();

            let [a, b] = ["a", "b"].map(|name| requirement.replace("value", name));

            let source = format!(
                r#"
                module app;

                func accept(pos value: u32)
                    requires({requirement})
                    executes(pure, total)
                {{
                }}

                func run(flag: bool, a: u32, b: u32)
                    requires({a}, {b})
                    executes(pure, total)
                {{
                    {declarations}
                    let mut index: u8 = 0;

                    while index < 3
                    {{
                        if flag {{ {assignments} }}

                        index += 1;
                    }}

                    {calls}
                }}
            "#
            );

            let application = compilation(&source);
            let diagnostics = application.check_diagnostics();

            assert!(!diagnostics.has_errors(), "{requirement}: {diagnostics:#?}");
        }
    }

    #[test]
    fn loops_forget_the_facts_of_replaced_values() {
        // The `continue` gives the loop two ways back to its start. Only the first one keeps the requirement.
        for body in [
            "let mut value: u32 = 0;
             while value < 2 { if value == 0 { value = 1; continue; } value = 2; }
             accept(value < 2);",
            "let mut pair: Pair = { left = 0, right = 0 };
             while pair.left < 2 { if pair.left == 0 { pair.left = 1; continue; } pair.left = 2; }
             accept(pair.left < 2);",
            "let mut valid: bool = true;
             let mut index: u32 = 0;
             while index < 9 { index += 1; if valid { if index < 4 { valid = known; continue; } valid = false; } }
             accept(valid);",
        ] {
            let source = format!(
                r#"
                module app;

                struct Pair {{ mut left: u32; mut right: u32; }}

                func accept(pos value: bool)
                    requires(value)
                    executes(pure, total)
                {{
                }}

                func run(known: bool)
                    requires(known)
                    executes(pure, total)
                {{
                    {body}
                }}
            "#
            );

            let application = compilation(&source);
            let diagnostics = application.check_diagnostics();

            assert!(
                diagnostics.iter().any(|diagnostic| {
                    diagnostic.kind() == bray_diagnostics::DiagnosticKind::CheckingRequirementNotProven
                }),
                "{body}: {diagnostics:#?}"
            );
        }
    }

    #[test]
    fn produced_copyable_components_transfer_witnesses_without_permitting_stored_copies() {
        use bray_diagnostics::DiagnosticKind;

        for (asynchronous, call) in [
            ("", "produce(context)"),
            ("async ", "await produce(context)"),
        ] {
            for (body, failure) in [
                (
                    format!(
                        "let (value, outgoing) = {call};\n                        initialize(&value, context, outgoing);"
                    ),
                    None,
                ),
                (
                    format!("let pair = {call};\n                        initialize(&pair.0, context, pair.1);"),
                    None,
                ),
                (
                    format!(
                        "let pair = {call};\n                        let (value, outgoing) = pair;\n                        initialize(&value, context, outgoing);"
                    ),
                    Some(DiagnosticKind::CheckingTrustedWitnessTransferNotProven),
                ),
                (
                    format!(
                        "let (value, outgoing) = {call};\n                        initialize(&value, context + 1, outgoing);"
                    ),
                    Some(DiagnosticKind::CheckingTrustedObligationNotProven),
                ),
            ] {
                let source = format!(
                    r#"
                    trusted module app;

                    @copy
                    struct Owner
                    {{
                        value: u32;
                    }}

                    struct Outgoing
                    {{
                        value: u32;
                    }}

                    trusted predicate constructing(owner: &Owner, context: usize);

                    trusted {asynchronous}func produce(pos context: usize) -> (Owner, Outgoing)
                        ensures(trusted constructing(owner = &result.0, context = context))
                    {{
                        return (
                            Owner
                            {{
                                value = 1
                            }},
                            Outgoing
                            {{
                                value = 2
                            }}
                        );
                    }}

                    func initialize(pos owner: &Owner, pos context: usize, pos outgoing: Outgoing)
                        requires(trusted constructing(owner = owner, context = context))
                    {{
                    }}

                    {asynchronous}func forward(pos context: usize)
                    {{
                        {body}
                    }}
                "#
                );

                let application = compilation(&source);
                let diagnostics = application.check_diagnostics();

                assert_eq!(diagnostics.has_errors(), failure.is_some(), "{source}: {diagnostics:#?}");

                if let Some(kind) = failure {
                    assert!(
                        diagnostics.iter().any(|diagnostic| diagnostic.kind() == kind),
                        "{diagnostics:#?}"
                    );
                }
            }
        }
    }

    #[test]
    fn const_reference_results_keep_computed_data_without_equating_other_or_mutated_inputs() {
        for asynchronous in ["", "async "] {
            for (body, valid) in [
                ("assert(selected(container, &fallback).active);", true),
                ("assert(selected(container, other).active);", false),
                (
                    "fallback.active = false;\n                        assert(selected(container, &fallback).active);",
                    false,
                ),
            ] {
                let source = format!(
                    r#"
                    module app;

                    struct Owner
                    {{
                        mut active: bool;
                    }}

                    union Container
                    {{
                        Left(pos owner: Owner);
                        Right(pos owner: Owner);
                    }}

                    const func selected(pos container: &Container, pos fallback: &Owner) -> &Owner
                        executes(pure, total)
                    {{
                        return match container
                        {{
                            case Container.Left(value) {{ yield &value; }}
                            case Container.Right(_) {{ yield fallback; }}
                        }};
                    }}

                    {asynchronous}func caller(pos container: &Container, pos fallback: &mut Owner, pos other: &Owner)
                        requires(selected(container, &fallback).active)
                        executes(total)
                    {{
                        {body}
                    }}
                "#
                );

                assert_execution_outcome(
                    &source,
                    (!valid).then_some(DiagnosticKind::CheckingExecutionGuaranteeNotProven),
                );
            }
        }
    }

    #[test]
    fn guarded_reference_accessors_preserve_their_predicate_meaning() {
        let mut failures = Vec::new();

        for (asynchronous, outside_origin) in [("", false), ("async ", false), ("", true), ("async ", true)] {
            for (body, valid) in [
                ("observe(selected(container, other, bypass));", true),
                (
                    r#"match container
                        {
                            case Container.Left(value) { observe(&value); }
                            case Container.Right(value) { observe(&value); }
                        }"#,
                    !outside_origin,
                ),
                ("observe(other);", false),
                (
                    r#"match container
                        {
                            case Container.Left(_) { observe(other); }
                            case Container.Right(_) { observe(other); }
                        }"#,
                    false,
                ),
            ] {
                let source = format!(
                    r#"
                    trusted module app;

                    struct Marker
                    {{
                    }}

                    struct Owner
                    {{
                        marker: Marker;
                    }}

                    union Container
                    {{
                        Left(pos owner: Owner);
                        Right(pos owner: Owner);
                    }}

                    trusted predicate live(marker: &Marker);

                    const func selected(pos container: &Container, pos other: &Owner, pos bypass: bool) -> &Owner
                        executes(pure, total)
                    {{
                        {outside}
                        return match container
                        {{
                            case Container.Left(value) {{ yield &value; }}
                            case Container.Right(value) {{ yield &value; }}
                        }};
                    }}

                    func observe(pos owner: &Owner)
                        requires(trusted live(marker = &owner.marker))
                    {{
                    }}

                    {asynchronous}func caller(pos container: &Container, pos other: &Owner, pos bypass: bool)
                        requires(trusted live(marker = &selected(container, other, bypass).marker))
                    {{
                        {body}
                    }}
                "#,
                    outside = if outside_origin {
                        "if bypass\n                        {\n                            return other;\n                        }"
                    } else {
                        ""
                    }
                );

                let application = compilation(&source);
                let diagnostics = application.check_diagnostics();

                if !diagnostics.has_errors() != valid {
                    failures.push(format!("{source}: {diagnostics:#?}"));
                }

                if !valid {
                    assert!(
                        diagnostics.iter().any(|diagnostic| diagnostic.kind()
                            == bray_diagnostics::DiagnosticKind::CheckingTrustedObligationNotProven),
                        "{diagnostics:#?}"
                    );
                }
            }
        }

        assert!(failures.is_empty(), "{}", failures.join("\n"));
    }

    #[test]
    fn guarded_union_carriers_move_with_their_complete_payloads() {
        for asynchronous in [false, true] {
            let mut source = include_str!("fixtures/guarded-union-carrier.bray").replace("\r\n", "\n");

            if asynchronous {
                source = source
                    .replace("callable Close = trusted func", "callable Close = trusted async func")
                    .replace("func close_binding", "async func close_binding")
                    .replace("yield close(value);", "yield await close(value);");
            }

            let missing_entry = source.replacen("    requires(trusted valid(owner = &owner))\n", "", 1);

            let fabricated = source.replace("ownership = Ownership.Cleanup(execution_pin),",
                "ownership = Ownership.Cleanup(\n            {\n                marker = {},\n            }\n        ),");

            for (variant, valid) in [
                (&source, true),
                (&missing_entry, false),
                (&fabricated, false),
            ] {
                let application = compilation(variant);
                let diagnostics = application.check_diagnostics();

                bray_testing::assert_error_free(diagnostics, valid, format_args!("async={asynchronous}, {variant}"));

                if valid {
                    for name in [
                        "reference",
                        "open_owner",
                        "close_binding",
                        "release_binding",
                    ] {
                        let lowered = crate::test_support::source_function_lowering(&application, name);

                        assert!(
                            !lowered.diagnostics().has_errors(),
                            "async={asynchronous}, {name}: {:?}",
                            lowered.diagnostics()
                        );
                    }
                } else {
                    assert!(
                        diagnostics.iter().any(|diagnostic| diagnostic.kind()
                            == bray_diagnostics::DiagnosticKind::CheckingTrustedObligationNotProven),
                        "{diagnostics:#?}"
                    );
                }
            }
        }
    }

    #[test]
    fn initialized_sibling_authority_survives_partial_input_consumption() {
        for asynchronous in [false, true] {
            let mut source = include_str!("fixtures/retired-components.bray").to_owned();

            if asynchronous {
                source = source
                    .replace("trusted func release_pin", "trusted async func release_pin")
                    .replace("func dispose", "async func dispose")
                    .replace("func produced", "async func produced")
                    .replace("let status = release_pin", "let status = await release_pin");
            }

            let missing_arena = source.replace(" && live(marker = &owner.arena.marker)", "");

            for (variant, valid) in [(&source, true), (&missing_arena, false)] {
                let application = compilation(variant);
                let diagnostics = application.check_diagnostics();

                bray_testing::assert_error_free(diagnostics, valid, format_args!("async={asynchronous}, {variant}"));

                if valid {
                    for name in ["dispose", "produced"] {
                        let lowered = crate::test_support::source_function_lowering(&application, name);

                        assert!(
                            !lowered.diagnostics().has_errors(),
                            "async={asynchronous}, {name}: {:?}",
                            lowered.diagnostics()
                        );
                    }
                } else {
                    assert!(
                        diagnostics.iter().any(|diagnostic| diagnostic.kind()
                            == bray_diagnostics::DiagnosticKind::CheckingTrustedObligationNotProven),
                        "{diagnostics:#?}"
                    );
                }
            }
        }
    }

    #[test]
    fn returned_allocations_keep_their_producer_freshness() {
        for asynchronous in [false, true] {
            let mut source = include_str!("fixtures/fresh-allocation-returns.bray").to_owned();

            if asynchronous {
                source = source
                    .replace("trusted func", "trusted async func")
                    .replace("return fresh();", "return await fresh();")
                    .replace("let pointer = forward();", "let pointer = await forward();");
            }

            let application = compilation(&source);
            let diagnostics = application.check_diagnostics();

            assert!(!diagnostics.has_errors(), "async={asynchronous}: {diagnostics:#?}");

            let lowered = crate::test_support::source_function_lowering(&application, "caller");

            assert!(
                !lowered.diagnostics().has_errors(),
                "async={asynchronous}: {:?}",
                lowered.diagnostics()
            );
        }

        let independent = include_str!("fixtures/fresh-allocation-returns.bray")
            .replace("return core.memory.allocate(bytes = 8, align = 8);", "let temporary = core.memory.allocate(bytes = 8, align = 8);\n    trusted core.memory.deallocate(temporary, bytes = 8, align = 8);\n    return trusted existing();")
            + "\nextern trusted func existing() -> DataPointer<u8>\n    ensures(trusted core.memory.owned_allocation(pointer = result, bytes = 8, align = 8));\n";

        let application = compilation(&independent);
        let diagnostics = application.check_diagnostics();

        assert!(
            diagnostics
                .iter()
                .any(|diagnostic| diagnostic.kind()
                    == bray_diagnostics::DiagnosticKind::CheckingTrustedObligationNotProven),
            "independent return is not fresh: {diagnostics:#?}"
        );
    }

    #[test]
    fn shared_borrows_keep_their_facts_across_any_deallocation() {
        // No deallocation may end storage that an active shared borrow reaches, so the
        // pointer needs no freshness.
        let source = include_str!("fixtures/fresh-allocation-returns.bray")
            .replace(
                "trusted func caller(pos owner: &mut Owner)",
                "trusted func caller(pos owner: &Owner)",
            )
            .replace("observe(&owner);", "observe(owner);")
            .replace(
                "return core.memory.allocate(bytes = 8, align = 8);",
                "let temporary = core.memory.allocate(bytes = 8, align = 8);
    trusted core.memory.deallocate(temporary, bytes = 8, align = 8);
    return trusted existing();",
            )
            + "
extern trusted func existing() -> DataPointer<u8>
    ensures(trusted core.memory.owned_allocation(pointer = result, bytes = 8, align = 8));
";

        let application = compilation(&source);
        let diagnostics = application.check_diagnostics();

        assert!(!diagnostics.has_errors(), "{diagnostics:#?}");
    }

    #[test]
    fn produced_owner_receivers_use_the_same_value_as_explicit_borrows() {
        for call in [
            "owner.access();",
            "observe(&owner);",
            "let anchor_value = &owner;\n                            anchor_value.access();",
        ] {
            let source = format!(
                r#"
                trusted module app;

                struct Marker
                {{
                }}

                trusted predicate live(marker: &Marker);

                struct Prepared
                {{
                    instance: Marker;
                }}

                struct Lock
                {{
                    prepared: Prepared;

                    func access()
                        requires(trusted live(marker = &self.prepared.instance))
                    {{
                    }}

                    trusted destruct()
                        requires(trusted live(marker = &self.prepared.instance))
                    {{
                    }}
                }}

                struct Outgoing
                {{
                }}

                func observe(pos owner: &Lock)
                    requires(trusted live(marker = &owner.prepared.instance))
                {{
                }}

                func forward()
                {{
                    let take = trusted lambda() -> (Outgoing, Lock, Outgoing)
                        ensures(trusted live(marker = &result.1.prepared.instance))
                    {{
                        return (
                            Outgoing
                            {{
                            }},
                            Lock
                            {{
                                prepared = Prepared
                                {{
                                    instance = Marker
                                    {{
                                    }}
                                }}
                            }},
                            Outgoing
                            {{
                            }}
                        );
                    }};

                    let (first, owner, last) = take();

                    {{
                        {call}
                    }}

                    _ = owner;
                    _ = first;
                    _ = last;
                }}
            "#
            );

            let application = compilation(&source);
            let diagnostics = application.check_diagnostics();

            assert!(!diagnostics.has_errors(), "{source}: {diagnostics:#?}");
        }
    }

    #[test]
    fn whole_owner_guarantees_follow_mutating_calls_and_loop_carried_results() {
        for (asynchronous, wait) in [("", ""), ("async ", "await ")] {
            for (body, valid) in [
                (
                    format!("{wait}owner.advance();\n                        observe(&owner);"),
                    true,
                ),
                (
                    format!(
                        "{wait}owner.advance();\n                        {wait}owner.advance();\n                        observe(&owner);"
                    ),
                    true,
                ),
                (
                    format!(
                        r#"let mut index: u32 = 0;

                        while index != 2
                        {{
                            {wait}owner.advance();
                            observe(&owner);
                            index += 1;
                        }}"#
                    ),
                    true,
                ),
                ("owner.visits += 1;\n                        observe(&owner);".to_owned(), false),
            ] {
                let source = format!(
                    r#"
                    trusted module app;

                    trusted predicate coherent(owner: &Owner);

                    struct Owner
                    {{
                        mut visits: u32;

                        trusted mut {asynchronous}func advance()
                            requires(trusted coherent(owner = &self))
                            ensures(trusted coherent(owner = &self))
                        {{
                            self.visits += 1;
                        }}
                    }}

                    func observe(pos owner: &Owner)
                        requires(trusted coherent(owner = owner))
                    {{
                    }}

                    {asynchronous}func transport(pos mut owner: Owner) -> Owner
                        requires(trusted coherent(owner = &owner))
                        ensures(trusted coherent(owner = &result))
                    {{
                        {body}

                        return owner;
                    }}
                "#
                );

                let application = compilation(&source);
                let diagnostics = application.check_diagnostics();

                bray_testing::assert_error_free(diagnostics, valid, &source);

                if !valid {
                    assert!(
                        diagnostics.iter().any(|diagnostic| diagnostic.kind()
                            == bray_diagnostics::DiagnosticKind::CheckingTrustedObligationNotProven),
                        "{diagnostics:#?}"
                    );
                }
            }
        }
    }

    #[test]
    fn guarded_trusted_requirements_accept_weaker_clauses_but_not_changed_storage_or_authority() {
        let weaker = "operation < 4 || (operation == 4 && trusted destination(cursor.pointer, argument)) || (operation == 5 && trusted retiring(cursor.pointer))";

        for asynchronous in ["", "async "] {
            for (requirement, body, valid) in [
                (weaker, "invoke(cursor, operation, argument);", true),
                (
                    "operation < 4 || (operation == 5 && trusted retiring(cursor.pointer))",
                    "invoke(cursor, operation, argument);",
                    false,
                ),
                (
                    weaker,
                    "cursor.pointer = 1;\n                        invoke(cursor, operation, argument);",
                    false,
                ),
            ] {
                let source = format!(
                    r#"
                    trusted module app;

                    struct Cursor
                    {{
                        mut pointer: usize;
                    }}

                    trusted predicate destination(pointer: usize, address: usize);
                    trusted predicate retiring(pointer: usize);

                    func invoke(pos cursor: &mut Cursor, pos operation: u32, pos argument: usize)
                        requires({requirement})
                    {{
                    }}

                    {asynchronous}func forward(pos cursor: &mut Cursor, pos operation: u32, pos argument: usize)
                        requires(operation < 4 || (operation == 4 && trusted destination(cursor.pointer, argument)))
                    {{
                        {body}
                    }}
                "#
                );

                let application = compilation(&source);
                let diagnostics = application.check_diagnostics();

                bray_testing::assert_error_free(diagnostics, valid, &source);

                if !valid {
                    assert!(
                        diagnostics.iter().any(|diagnostic| diagnostic.kind()
                            == bray_diagnostics::DiagnosticKind::CheckingTrustedObligationNotProven),
                        "{diagnostics:#?}"
                    );
                }
            }
        }
    }

    #[test]
    fn methods_constructors_and_lambda_bodies_establish_their_own_evidence() {
        let compilation = compilation(
            r#"
                module app;

                struct Value
                {
                    construct() -> Self
                        executes(pure, total)
                    {
                        return Value
                        {
                        };
                    }

                    func value() -> bool
                        executes(pure, total)
                    {
                        return true;
                    }

                    static func helper()
                        executes(pure, total) {}
                }

                func make() -> Value
                    executes(pure, total)
                {
                    return Value();
                }

                func outer()
                {
                    let action = lambda()
                        executes(pure, total) {};
                }
            "#,
        );

        assert!(
            compilation.check_diagnostics().is_empty(),
            "{:?}",
            compilation.check_diagnostics()
        );
    }

    #[test]
    fn replacing_local_owners_requires_the_selected_destructor() {
        for (promise, valid) in [("executes(total)", true), ("", false)] {
            let source = r#"
                module app;

                struct Value
                {
                    destruct()
                        PROMISE {}
                }

                func replace()
                    executes(total)
                {
                    let mut value = Value
                    {
                    };

                    value = Value
                    {
                    };
                }
            "#
            .replace("PROMISE", promise);

            bray_testing::assert_error_free(compilation(&source).check_diagnostics(), valid, &source);
        }
    }
    #[test]
    fn deferred_trait_dispatch_cannot_certify_from_a_default_body() {
        let compilation = compilation(
            r#"
                module app;

                trait Value
                {
                    func get() -> bool
                    {
                        return true;
                    }

                    func read() -> bool
                        executes(total)
                    {
                        return self.get();
                    }
                }
            "#,
        );

        bray_testing::assert_goal_state_diagnostic_kind(
            compilation.check_diagnostics(),
            DiagnosticKind::CheckingExecutionGuaranteeNotProven,
        );

        let proof = compilation
            .execution_properties(crate::test_support::source_trait_callable_member_body_key(&compilation, "read"))
            .expect("fixture callable must resolve its execution properties");

        assert!(proof.value().properties.is_empty());
    }
}
