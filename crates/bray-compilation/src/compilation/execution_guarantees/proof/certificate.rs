use bray_bound_tree::{BoundUnitKey, BoundUnitKind};
use bray_checker::{ExecutionCertification, ExecutionObligation, ExecutionVerificationFailure};
use bray_diagnostics::{DiagnosticBag, DiagnosticResult};
use bray_source::SourceSpan;

use super::super::failure::{guarantee_diagnostic, source_span};
use super::super::imported::ExecutionProofOwner;
use super::worklist::CertifiedProof;
use crate::compilation::Compilation;
use crate::fact::{CancellationToken, FactQueryError};

impl Compilation {
    pub(in super::super) fn compute_certified_execution(
        &self,
        root: &BoundUnitKey,
        cancellation: &CancellationToken,
    ) -> Result<DiagnosticResult<ExecutionCertification>, FactQueryError> {
        if root.is_static_initializer() {
            let diagnostics = self.check_static_initializer_eligibility(root, cancellation)?;

            return Ok(DiagnosticResult::new(ExecutionCertification::default(), diagnostics));
        }

        let declared = self.execution_unit_declaration(root)?;

        // The certificate owns source diagnostics independently of the declaration query.
        let mut diagnostics = declared.diagnostics().clone();
        let mut certified = ExecutionCertification::default();
        let constant = self.unit_requires_constant_evaluation(root, cancellation)?;

        if !constant
            && declared
                .value()
                .domains()
                .iter()
                .all(|domain| domain.properties.is_empty() && domain.postconditions.is_empty())
        {
            return Ok(DiagnosticResult::new(certified, diagnostics));
        }

        let candidates = self.execution_candidates_with_cancellation(root.clone(), cancellation)?;

        diagnostics.add_range(candidates.result().diagnostics().iter().cloned());

        if diagnostics.has_errors() {
            return Ok(DiagnosticResult::new(certified, diagnostics));
        }

        for domain in declared.value().domains() {
            let properties = domain.properties.iter().map(|property| {
                (
                    ExecutionObligation::Property(
                        property.property,
                        (!domain.guards.is_empty()).then_some(property.source.into()),
                    ),
                    property.source,
                )
            });

            let postconditions = domain.postconditions.iter().map(|anchor| {
                let source = source_span(*anchor);

                (ExecutionObligation::Postcondition(source.into()), source)
            });

            for (obligation, source) in properties.chain(postconditions) {
                let (failure, assertions, dependencies) =
                    self.certify_execution_obligation(root, obligation, &mut diagnostics, false, cancellation)?;

                if let Some(failure) = failure {
                    // The body check reports the execution promises of a body.
                    if matches!(obligation, ExecutionObligation::Postcondition(_)) {
                        diagnostics.add(guarantee_diagnostic(obligation, source, failure));
                    }

                    continue;
                }

                match obligation {
                    ExecutionObligation::Property(property, None) => {
                        certified.properties.insert(property);
                    }
                    ExecutionObligation::Property(property, Some(bray_checker::ExecutionClauseId::Source(source))) => {
                        certified.guarded_properties.insert((source, property));
                    }
                    ExecutionObligation::Postcondition(bray_checker::ExecutionClauseId::Source(source)) => {
                        certified.postconditions.insert(source);
                    }
                    _ => continue,
                }

                certified.foreign_assertions.extend(assertions);
                certified.dependencies.extend(dependencies);
            }

            for anchor in &domain.postconditions {
                self.certify_asserted_postconditions(
                    root,
                    declared.value(),
                    domain,
                    source_span(*anchor),
                    candidates.result().value(),
                    &mut certified,
                    &mut diagnostics,
                    cancellation,
                )?;
            }
        }

        if constant {
            let anchor = root.source().syntax();
            let source = source_span(anchor);

            for property in [
                bray_checker::ExecutionProperty::Pure,
                bray_checker::ExecutionProperty::Total,
            ] {
                if declared
                    .value()
                    .properties()
                    .iter()
                    .any(|declared| declared.property == property)
                {
                    continue;
                }

                let obligation = ExecutionObligation::Property(property, None);

                let (failure, assertions, dependencies) =
                    self.certify_execution_obligation(root, obligation, &mut diagnostics, true, cancellation)?;

                if let Some(failure) = failure {
                    // The body check reports the execution promises of a callable's body.
                    if !matches!(root.kind(), BoundUnitKind::CallableBody | BoundUnitKind::AnonymousCallable) {
                        diagnostics.add(guarantee_diagnostic(obligation, source, failure));
                    }
                } else {
                    certified.properties.insert(property);
                    certified.foreign_assertions.extend(assertions);
                    certified.dependencies.extend(dependencies);
                }
            }
        }

        Ok(DiagnosticResult::new(certified, diagnostics))
    }

    /// Certifies each asserted entry of one postcondition clause that the body proves. An
    /// unproven entry is checked at runtime instead, unless a `total` promise applies to it.
    #[expect(
        clippy::too_many_arguments,
        reason = "asserted entries join the declaration, their domain, candidates, and certificate"
    )]
    fn certify_asserted_postconditions(
        &self,
        root: &BoundUnitKey,
        declared: &bray_checker::ExecutionDeclaration,
        domain: &bray_checker::ExecutionDomain,
        clause: SourceSpan,
        candidates: &bray_checker::ExecutionCandidates,
        certified: &mut ExecutionCertification,
        diagnostics: &mut DiagnosticBag,
        cancellation: &CancellationToken,
    ) -> Result<(), FactQueryError> {
        let entries = candidates.keys().filter_map(|obligation| match obligation {
            ExecutionObligation::Postcondition(bray_checker::ExecutionClauseId::Source(entry))
                if *entry != clause && clause.range().contains_range(entry.range()) =>
            {
                Some(*entry)
            }
            _ => None,
        });

        for entry in entries.collect::<Vec<_>>() {
            let obligation = ExecutionObligation::Postcondition(entry.into());

            let (failure, assertions, dependencies) =
                self.certify_execution_obligation(root, obligation, diagnostics, false, cancellation)?;

            let Some(failure) = failure else {
                certified.postconditions.insert(entry);
                certified.foreign_assertions.extend(assertions);
                certified.dependencies.extend(dependencies);

                continue;
            };

            for total in declared.domains() {
                let Some(property) = total
                    .properties
                    .iter()
                    .find(|property| property.property == bray_checker::ExecutionProperty::Total)
                else {
                    continue;
                };

                // A total promise whose guards all apply to the entry needs the entry's own proof.
                let failure = if total.guards.iter().all(|guard| domain.guards.contains(guard)) {
                    Some(failure.clone())
                } else {
                    self.certify_execution_obligation(
                        root,
                        ExecutionObligation::Postcondition(bray_checker::ExecutionClauseId::TotalEntry {
                            property: property.source,
                            entry,
                        }),
                        diagnostics,
                        false,
                        cancellation,
                    )?
                    .0
                };

                if let Some(failure) = failure {
                    diagnostics.add(guarantee_diagnostic(obligation, entry, failure));

                    break;
                }
            }
        }

        Ok(())
    }

    pub(in crate::compilation) fn certify_execution_obligation(
        &self,
        root: &BoundUnitKey,
        obligation: ExecutionObligation,
        diagnostics: &mut DiagnosticBag,
        predicate: bool,
        cancellation: &CancellationToken,
    ) -> Result<CertifiedProof<ExecutionVerificationFailure<SourceSpan>>, FactQueryError> {
        let source = root.source().syntax();

        let (failure, assertions, dependencies) = self.certify_execution_proof(
            ExecutionProofOwner::Source(source, None),
            Some(root.clone()),
            obligation,
            diagnostics,
            predicate,
            cancellation,
        )?;

        Ok((
            failure.map(|failure| failure.map_source(|failed| failed.unwrap_or_else(|| source_span(source)))),
            assertions,
            dependencies,
        ))
    }
}
