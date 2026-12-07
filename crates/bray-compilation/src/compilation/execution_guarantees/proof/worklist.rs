use std::collections::BTreeSet;

use bray_bound_tree::{BoundCallableTarget, BoundUnitKey};
use bray_checker::{ExecutionObligation, ExecutionVerificationFailure};
use bray_declarations::SyntaxAnchor;
use bray_diagnostics::DiagnosticBag;
use bray_diagnostics::DiagnosticExecutionProofFailure as FailureCause;
use bray_source::SourceSpan;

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

impl Compilation {
    // rust-style: allow(function-too-large, reason = "one bounded proof worklist shares visited owners, selected dependencies, and failure state across source and imported edges")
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

        let mut graph = ExecutionProofGraph::new();
        let mut assertions = BTreeSet::new();
        let mut selected_dependencies = BTreeSet::new();
        let mut visited = BTreeSet::new();

        let mut pending = vec![(
            root_owner,
            body,
            obligation,
            source.map(|source| (source, obligation)),
            predicate,
            1usize,
        )];

        let mut failure = None;
        let permit_premises = obligation.is_internal();

        let limit = usize::try_from(bray_checker::ConstantEvaluationLimits::default().call_depth())
            .expect("execution proof budget fits host");

        while let Some((owner, body, required, exported_owner, predicate, depth)) = pending.pop() {
            cancellation.check()?;

            if !visited.insert((owner, required, predicate)) {
                continue;
            }

            if depth > limit {
                failure = Some(ExecutionVerificationFailure {
                    condition: None,
                    source: proof_owner_span(owner, source),
                    cause: FailureCause::DepthLimit {
                        depth: u64::try_from(depth).expect("proof depth fits diagnostic count"),
                        limit: u64::try_from(limit).expect("proof depth limit fits diagnostic count"),
                    },
                });

                break;
            }

            let mut dependencies = BTreeSet::new();
            let mut valid = true;

            if let ExecutionProofOwner::Imported(callable) = owner {
                if self.intrinsic_projection_obligation(callable, required, cancellation)? {
                    graph.insert((owner, required), dependencies);
                    continue;
                }

                let contract = self.imported_execution_contract(callable, diagnostics, cancellation)?;

                let Some(portable) = super::super::imported::portable_imported_obligation(required) else {
                    failure.get_or_insert(ExecutionVerificationFailure {
                        condition: None,
                        source: source.map(source_span),
                        cause: FailureCause::MissingEvidence,
                    });

                    continue;
                };

                let Some(proof) = contract.evidence.iter().find(|proof| proof.obligation == portable) else {
                    failure.get_or_insert(ExecutionVerificationFailure {
                        condition: None,
                        source: source.map(source_span),
                        cause: FailureCause::MissingEvidence,
                    });

                    continue;
                };

                if matches!(
                    proof.origin,
                    bray_symbols::CallableExecutionOrigin::Requirement
                        | bray_symbols::CallableExecutionOrigin::CompilerIntrinsic
                ) {
                    failure.get_or_insert(ExecutionVerificationFailure {
                        condition: None,
                        source: source.map(source_span),
                        cause: FailureCause::MissingEvidence,
                    });

                    continue;
                }

                for (target, obligation) in proof.dependencies.iter() {
                    let obligation = super::super::imported::imported_obligation(*obligation);

                    if let Some((target, selected, body)) = self.selected_execution_target(
                        *target,
                        obligation,
                        ExecutionProofEntry::Dependency,
                        permit_premises,
                        &mut graph,
                        &mut assertions,
                        diagnostics,
                        cancellation,
                    )? {
                        dependencies.insert((target, selected));

                        if body.is_some() || matches!(target, ExecutionProofOwner::Imported(_)) {
                            pending.push((target, body, selected, exported_owner, false, depth + 1));
                        }
                    } else {
                        valid = false;
                    }
                }
            } else {
                let ExecutionProofOwner::Source(anchor, instance) = owner else {
                    unreachable!("leaf execution premises are established before queueing");
                };

                let key = body.expect("source proof retains its cached checked body");

                let predicate = !required.is_internal()
                    && (predicate || self.unit_requires_constant_evaluation(&key, cancellation)?);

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
                    failure.get_or_insert_with(|| {
                        super::super::failure::dependency_verification_failure(error, source_span(anchor))
                    });

                    continue;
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

                    failure.get_or_insert(local.map_source(Some));

                    continue;
                }

                for (original, requested, site, preserving) in candidate_dependencies(candidate) {
                    let requested = if required == ExecutionObligation::Observation
                        && requested == ExecutionObligation::Property(bray_checker::ExecutionProperty::Pure, None)
                    {
                        ExecutionObligation::Observation
                    } else if matches!(
                        required,
                        ExecutionObligation::Termination | ExecutionObligation::FiniteIteration
                    ) && requested
                        == ExecutionObligation::Property(bray_checker::ExecutionProperty::Total, None)
                    {
                        ExecutionObligation::Termination
                    } else {
                        requested
                    };

                    if let bray_checker::ExecutionDependencyTarget::Default(provider) = original {
                        if let Some(body) =
                            self.declared_unit_key(provider.symbol(), bray_bound_tree::BoundUnitKind::RuntimeDefault)?
                        {
                            let target = ExecutionProofOwner::Source(body.source().syntax(), instance);

                            dependencies.insert((target, requested));

                            pending.push((target, Some(body), requested, exported_owner, predicate, depth + 1));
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
                        ) && let Some(body) =
                            evidence.and_then(bray_checker::ExecutionCallEvidence::anonymous_target)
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

                                pending.push((target, Some(body.clone()), selected, exported_owner, false, depth + 1));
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
                            permit_premises,
                            &mut graph,
                            &mut assertions,
                            diagnostics,
                            cancellation,
                        )? {
                            if let Some((anchor, obligation)) = exported_owner {
                                selected_dependencies.insert((anchor, obligation, original, selected));
                            }

                            dependencies.insert((target, selected));

                            if body.is_some() || matches!(target, ExecutionProofOwner::Imported(_)) {
                                let exported = match target {
                                    ExecutionProofOwner::Source(anchor, _) => Some((anchor, selected)),
                                    _ => exported_owner,
                                };

                                pending.push((target, body, selected, exported, false, depth + 1));
                            }
                        } else {
                            let bound = self.bound_unit_with_cancellation(key.clone(), cancellation)?;
                            let source = super::super::failure::execution_site_span(bound.result().value(), &key, site);

                            failure.get_or_insert(ExecutionVerificationFailure {
                                condition: None,
                                source: Some(source),
                                cause: FailureCause::MissingEvidence,
                            });

                            valid = false;
                        }
                    }
                }
            }

            if valid {
                graph.insert((owner, required), dependencies);
            } else {
                failure.get_or_insert(ExecutionVerificationFailure {
                    condition: None,
                    source: proof_owner_span(owner, source),
                    cause: FailureCause::Unproven,
                });
            }
        }

        let failure = execution_proof_failure(&graph, root_owner, source, obligation, failure);

        Ok((failure, assertions, selected_dependencies))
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
