use std::collections::BTreeSet;

use bray_bound_tree::{BoundCallableTarget, BoundUnitKey};
use bray_checker::{ExecutionObligation, ExecutionVerificationFailure};
use bray_declarations::SyntaxAnchor;
use bray_diagnostics::DiagnosticBag;
use bray_diagnostics::DiagnosticExecutionProofFailure as FailureCause;
use bray_source::SourceSpan;
use bray_symbols::CallableInstanceData;

use super::super::dependency::ExecutionProofEntry;
use super::super::failure::{execution_proof_failure, proof_owner_span, source_span};
use super::super::imported::{ExecutionProofGraph, ExecutionProofOwner};
use crate::compilation::Compilation;
use crate::fact::{CancellationToken, FactQueryError};

type ProofAssertions = BTreeSet<(SyntaxAnchor, bray_checker::ExecutionProperty)>;
type ProofDependencies = BTreeSet<(
    SyntaxAnchor,
    ExecutionObligation,
    bray_checker::ExecutionDependencyTarget,
    ExecutionObligation,
)>;
pub(super) type CertifiedProof<Failure> = (Option<Failure>, ProofAssertions, ProofDependencies);

/// The proof edges of one expanded step and whether every dependency was selected.
type ProofExpansion = (BTreeSet<(ExecutionProofOwner, ExecutionObligation)>, bool);

/// The shared state of one bounded execution proof search.
struct ProofSearch {
    /// The source declaration whose obligation the search proves, if it has one.
    root: Option<SyntaxAnchor>,
    /// Whether internal premises may satisfy selected dependencies.
    permit_premises: bool,
    graph: ExecutionProofGraph,
    assertions: ProofAssertions,
    selected_dependencies: ProofDependencies,
    pending: Vec<ProofStep>,
    /// The failure the search reports for its root obligation.
    failure: Option<ExecutionVerificationFailure<Option<SourceSpan>>>,
}

/// One owner and obligation that the search still has to prove.
struct ProofStep {
    owner: ExecutionProofOwner,
    body: Option<BoundUnitKey>,
    required: ExecutionObligation,
    /// The exported source obligation whose selected dependencies this step records.
    exported: Option<(SyntaxAnchor, ExecutionObligation)>,
    /// Whether the proof must also hold for constant evaluation.
    predicate: bool,
    depth: usize,
}

impl Compilation {
    pub(in super::super) fn certify_execution_proof(
        &self,
        root_owner: ExecutionProofOwner,
        body: Option<BoundUnitKey>,
        obligation: ExecutionObligation,
        diagnostics: &mut DiagnosticBag,
        predicate: bool,
        cancellation: &CancellationToken,
    ) -> Result<CertifiedProof<ExecutionVerificationFailure<Option<SourceSpan>>>, FactQueryError> {
        let source = match root_owner {
            ExecutionProofOwner::Source(source, _) => Some(source),
            _ => None,
        };

        let mut search = ProofSearch {
            root: source,
            permit_premises: obligation.is_internal(),
            graph: ExecutionProofGraph::new(),
            assertions: BTreeSet::new(),
            selected_dependencies: BTreeSet::new(),
            pending: vec![ProofStep {
                owner: root_owner,
                body,
                required: obligation,
                exported: source.map(|source| (source, obligation)),
                predicate,
                depth: 1,
            }],
            failure: None,
        };

        let mut visited = BTreeSet::new();

        let limit = usize::try_from(bray_checker::ConstantEvaluationLimits::default().call_depth())
            .expect("execution proof budget fits host");

        while let Some(step) = search.pending.pop() {
            cancellation.check()?;

            let (owner, required, depth) = (step.owner, step.required, step.depth);

            if !visited.insert((owner, required, step.predicate)) {
                continue;
            }

            if depth > limit {
                search.failure = Some(ExecutionVerificationFailure {
                    condition: None,
                    source: proof_owner_span(owner, source),
                    cause: FailureCause::DepthLimit {
                        depth: u64::try_from(depth).expect("proof depth fits diagnostic count"),
                        limit: u64::try_from(limit).expect("proof depth limit fits diagnostic count"),
                    },
                });

                break;
            }

            let expansion = match owner {
                ExecutionProofOwner::Imported(callable) => {
                    self.expand_imported_proof(&mut search, callable, step, diagnostics, cancellation)?
                }
                _ => self.expand_source_proof(&mut search, step, diagnostics, cancellation)?,
            };

            let Some((dependencies, valid)) = expansion else {
                continue;
            };

            if valid {
                search.graph.insert((owner, required), dependencies);
            } else {
                search.failure.get_or_insert(ExecutionVerificationFailure {
                    condition: None,
                    source: proof_owner_span(owner, source),
                    cause: FailureCause::Unproven,
                });
            }
        }

        let failure = execution_proof_failure(&search.graph, root_owner, source, obligation, search.failure);

        Ok((failure, search.assertions, search.selected_dependencies))
    }

    /// Expands an imported owner through the portable evidence of its contract.
    /// Returns `None` when the step records a failure instead of proof edges.
    fn expand_imported_proof(
        &self,
        search: &mut ProofSearch,
        callable: CallableInstanceData,
        step: ProofStep,
        diagnostics: &mut DiagnosticBag,
        cancellation: &CancellationToken,
    ) -> Result<Option<ProofExpansion>, FactQueryError> {
        let ProofStep { required, exported: exported_owner, depth, .. } = step;

        let mut dependencies = BTreeSet::new();
        let mut valid = true;

        if self.intrinsic_projection_obligation(callable, required, cancellation)? {
            return Ok(Some((dependencies, true)));
        }

        let contract = self.imported_execution_contract(callable, diagnostics, cancellation)?;

        let Some(portable) = super::super::imported::portable_imported_obligation(required) else {
            search.failure.get_or_insert(ExecutionVerificationFailure {
                condition: None,
                source: search.root.map(source_span),
                cause: FailureCause::MissingEvidence,
            });

            return Ok(None);
        };

        let Some(proof) = contract.evidence.iter().find(|proof| proof.obligation == portable) else {
            search.failure.get_or_insert(ExecutionVerificationFailure {
                condition: None,
                source: search.root.map(source_span),
                cause: FailureCause::MissingEvidence,
            });

            return Ok(None);
        };

        if matches!(
            proof.origin,
            bray_symbols::CallableExecutionOrigin::Requirement
                | bray_symbols::CallableExecutionOrigin::CompilerIntrinsic
        ) {
            search.failure.get_or_insert(ExecutionVerificationFailure {
                condition: None,
                source: search.root.map(source_span),
                cause: FailureCause::MissingEvidence,
            });

            return Ok(None);
        }

        for (target, obligation) in proof.dependencies.iter() {
            let obligation = super::super::imported::imported_obligation(*obligation);

            if let Some((target, selected, body)) = self.selected_execution_target(
                *target,
                obligation,
                ExecutionProofEntry::Dependency,
                search.permit_premises,
                &mut search.graph,
                &mut search.assertions,
                diagnostics,
                cancellation,
            )? {
                dependencies.insert((target, selected));

                if body.is_some() || matches!(target, ExecutionProofOwner::Imported(_)) {
                    search.pending.push(ProofStep {
                        owner: target,
                        body,
                        required: selected,
                        exported: exported_owner,
                        predicate: false,
                        depth: depth + 1,
                    });
                }
            } else {
                valid = false;
            }
        }

        Ok(Some((dependencies, valid)))
    }

    /// Expands a source owner through the checked execution candidate of its body.
    /// Returns `None` when the step records a failure instead of proof edges.
    fn expand_source_proof(
        &self,
        search: &mut ProofSearch,
        step: ProofStep,
        diagnostics: &mut DiagnosticBag,
        cancellation: &CancellationToken,
    ) -> Result<Option<ProofExpansion>, FactQueryError> {
        let ProofStep {
            owner,
            body,
            required,
            exported: exported_owner,
            predicate,
            depth,
        } = step;

        let mut dependencies = BTreeSet::new();
        let mut valid = true;

        let ExecutionProofOwner::Source(anchor, instance) = owner else {
            unreachable!("leaf execution premises are established before queueing");
        };

        let key = body.expect("source proof retains its cached checked body");

        let predicate =
            !required.is_internal() && (predicate || self.unit_requires_constant_evaluation(&key, cancellation)?);

        let candidates = self.execution_candidates_with_cancellation(key.clone(), cancellation)?;

        let goal = match required {
            ExecutionObligation::Observation => {
                ExecutionObligation::Property(bray_checker::ExecutionProperty::Pure, None)
            }
            ExecutionObligation::FiniteIteration => ExecutionObligation::Termination,
            _ => required,
        };

        diagnostics.add_range(candidates.result().diagnostics().iter().cloned());

        if let Some(error) = candidates
            .result()
            .diagnostics()
            .iter()
            .find(|diagnostic| diagnostic.severity() == bray_diagnostics::SeverityKind::Error)
        {
            search.failure.get_or_insert_with(|| {
                super::super::failure::dependency_verification_failure(error, source_span(anchor))
            });

            return Ok(None);
        }

        let candidate = candidates
            .result()
            .value()
            .get(&goal)
            .unwrap_or_else(|| panic!("checked source execution candidates omit {goal:?} for {owner:?}"));

        let unproven = |source| ExecutionVerificationFailure {
            condition: None,
            source,
            cause: FailureCause::Unproven,
        };

        let local_failure = if required == ExecutionObligation::Observation {
            candidate.observation_failure().map(unproven)
        } else {
            candidate
                .failure()
                .or_else(|| predicate.then(|| candidate.constant_failure().map(unproven)).flatten())
        };

        if local_failure.is_some()
            || (required == ExecutionObligation::FiniteIteration && !candidate.finite_iteration())
        {
            let local = local_failure.unwrap_or_else(|| unproven(source_span(anchor)));

            search.failure.get_or_insert(local.map_source(Some));

            return Ok(None);
        }

        for (original, requested, site, preserving) in candidate_dependencies(candidate) {
            let requested = dependency_obligation(required, requested);

            if let bray_checker::ExecutionDependencyTarget::Default(provider) = original {
                if let Some(body) =
                    self.declared_unit_key(provider.symbol(), bray_bound_tree::BoundUnitKind::RuntimeDefault)?
                {
                    let target = ExecutionProofOwner::Source(body.source().syntax(), instance);

                    dependencies.insert((target, requested));

                    search.pending.push(ProofStep {
                        owner: target,
                        body: Some(body),
                        required: requested,
                        exported: exported_owner,
                        predicate,
                        depth: depth + 1,
                    });
                } else {
                    valid &= self.imported_default_proves_execution(
                        provider,
                        requested,
                        predicate,
                        diagnostics,
                        cancellation,
                    )?;
                }

                continue;
            }

            let original_callable = original
                .callable()
                .expect("non-default proof dependency retains its selected callable");

            if matches!(original_callable, BoundCallableTarget::Predicate(_)) {
                continue;
            }

            let mut admissions = preserving
                .or_else(|| candidate.dependency_evidence(site, original_callable))
                .into_iter()
                .flatten()
                .map(std::sync::Arc::as_ref)
                .peekable();

            let absent = admissions.peek().is_none().then_some(None);

            for evidence in absent.into_iter().chain(admissions.map(Some)) {
                if matches!(
                    original_callable,
                    BoundCallableTarget::Anonymous(_) | BoundCallableTarget::Indirect(_)
                ) && let Some(body) = evidence.and_then(bray_checker::ExecutionCallEvidence::anonymous_target)
                {
                    let declared = self.execution_unit_declaration(body)?;

                    diagnostics.add_range(declared.diagnostics().iter().cloned());

                    let selected = self.select_source_execution_obligation(
                        Some(body),
                        None,
                        declared.value(),
                        requested,
                        evidence,
                        diagnostics,
                        cancellation,
                    )?;

                    if let Some(selected) = selected {
                        let target = ExecutionProofOwner::Source(body.source().syntax(), instance);

                        dependencies.insert((target, selected));

                        search.pending.push(ProofStep {
                            owner: target,
                            body: Some(body.clone()),
                            required: selected,
                            exported: exported_owner,
                            predicate: false,
                            depth: depth + 1,
                        });
                    } else {
                        valid = false;
                    }

                    continue;
                }

                let target = self
                    .execution_dependency_target(
                        original,
                        instance.map(|instance| instance.substitution()),
                        cancellation,
                    )?
                    .expect("checked named or opaque dependency normalizes to its semantic target");

                if let Some((target, selected, body)) = self.selected_execution_target(
                    target,
                    requested,
                    ExecutionProofEntry::Invocation(evidence),
                    search.permit_premises,
                    &mut search.graph,
                    &mut search.assertions,
                    diagnostics,
                    cancellation,
                )? {
                    if let Some((anchor, obligation)) = exported_owner {
                        search.selected_dependencies.insert((anchor, obligation, original, selected));
                    }

                    dependencies.insert((target, selected));

                    if body.is_some() || matches!(target, ExecutionProofOwner::Imported(_)) {
                        let exported = match target {
                            ExecutionProofOwner::Source(anchor, _) => Some((anchor, selected)),
                            _ => exported_owner,
                        };

                        search.pending.push(ProofStep {
                            owner: target,
                            body,
                            required: selected,
                            exported,
                            predicate: false,
                            depth: depth + 1,
                        });
                    }
                } else {
                    let bound = self.bound_unit_with_cancellation(key.clone(), cancellation)?;
                    let source = super::super::failure::execution_site_span(bound.result().value(), &key, site);

                    search.failure.get_or_insert(ExecutionVerificationFailure {
                        condition: None,
                        source: Some(source),
                        cause: FailureCause::MissingEvidence,
                    });

                    valid = false;
                }
            }
        }

        Ok(Some((dependencies, valid)))
    }
}

/// The obligation a dependency must meet so that its caller meets `required`.
/// Observation and termination proofs need the same obligation from their dependencies,
/// not only the purity or totality that the candidate requests.
fn dependency_obligation(required: ExecutionObligation, requested: ExecutionObligation) -> ExecutionObligation {
    if required == ExecutionObligation::Observation
        && requested == ExecutionObligation::Property(bray_checker::ExecutionProperty::Pure, None)
    {
        ExecutionObligation::Observation
    } else if matches!(
        required,
        ExecutionObligation::Termination | ExecutionObligation::FiniteIteration
    ) && requested == ExecutionObligation::Property(bray_checker::ExecutionProperty::Total, None)
    {
        ExecutionObligation::Termination
    } else {
        requested
    }
}

fn candidate_dependencies(
    candidate: &bray_checker::ExecutionCandidate,
) -> impl Iterator<
    Item = (
        bray_checker::ExecutionDependencyTarget,
        ExecutionObligation,
        bray_bound_tree::BoundExecutionSite,
        Option<&BTreeSet<std::sync::Arc<bray_checker::ExecutionCallEvidence>>>,
    ),
> + '_ {
    let execution = candidate
        .dependencies()
        .iter()
        .map(|dependency| (dependency.target, dependency.obligation, dependency.occurrence, None));

    let completion = candidate.completion_dependencies().iter().map(|dependency| {
        (
            dependency.target.into(),
            ExecutionObligation::Postcondition(dependency.source),
            dependency.node.into(),
            None,
        )
    });

    let preservation = candidate.preservation_dependencies().iter().map(|(dependency, admissions)| {
        (
            dependency.target,
            dependency.obligation,
            dependency.occurrence,
            Some(admissions),
        )
    });

    execution.chain(completion).chain(preservation)
}
