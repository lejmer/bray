use std::collections::BTreeSet;

use bray_bound_tree::BoundUnitKey;
use bray_checker::ExecutionObligation;
use bray_declarations::SyntaxAnchor;
use bray_diagnostics::DiagnosticBag;

use super::super::dependency::ExecutionProofEntry;
use super::super::failure::source_span;
use super::super::imported::{ExecutionProofGraph, ExecutionProofOwner};
use crate::compilation::Compilation;
use crate::fact::{CancellationToken, FactQueryError};

impl Compilation {
    #[expect(
        clippy::too_many_arguments,
        reason = "source proof selection retains declaration, required obligation, call evidence, and diagnostics"
    )]
    pub(super) fn select_source_execution_obligation(
        &self,
        body: Option<&BoundUnitKey>,
        callable: Option<bray_symbols::CallableInstanceData>,
        declaration: &bray_checker::ExecutionDeclaration,
        required: ExecutionObligation,
        evidence: Option<&bray_checker::ExecutionCallEvidence>,
        diagnostics: &mut DiagnosticBag,
        cancellation: &CancellationToken,
    ) -> Result<Option<ExecutionObligation>, FactQueryError> {
        let Some(body) = body else {
            let callable = callable.expect("source declaration without a body retains its selected callable");

            return self.select_foreign_execution_obligation(
                callable,
                declaration,
                required,
                evidence,
                diagnostics,
                cancellation,
            );
        };

        let selected = match required {
            ExecutionObligation::Observation => self
                .applicable_execution_obligation(
                    body,
                    callable,
                    declaration,
                    ExecutionObligation::Property(bray_checker::ExecutionProperty::Pure, None),
                    evidence,
                    cancellation,
                )?
                .map(|source| {
                    ExecutionObligation::Property(bray_checker::ExecutionProperty::Pure, source.map(Into::into))
                })
                .or(Some(ExecutionObligation::Observation)),
            ExecutionObligation::Property(property, _) => {
                let selected = self.applicable_execution_obligation(
                    body,
                    callable,
                    declaration,
                    required,
                    evidence,
                    cancellation,
                )?;

                selected.map(|source| ExecutionObligation::Property(property, source.map(Into::into)))
            }
            postcondition => Some(postcondition),
        };

        Ok(selected)
    }

    fn select_foreign_execution_obligation(
        &self,
        callable: bray_symbols::CallableInstanceData,
        declaration: &bray_checker::ExecutionDeclaration,
        required: ExecutionObligation,
        evidence: Option<&bray_checker::ExecutionCallEvidence>,
        diagnostics: &mut DiagnosticBag,
        cancellation: &CancellationToken,
    ) -> Result<Option<ExecutionObligation>, FactQueryError> {
        let bray_symbols::CallableSymbolId::Function(function) = callable.definition().callable_symbol() else {
            return Ok(None);
        };

        let foreign = self.foreign_callable_contract_with_cancellation(function, cancellation)?;

        diagnostics.add_range(foreign.diagnostics().iter().cloned());

        if foreign.value().is_none() || foreign.diagnostics().has_errors() {
            return Ok(None);
        }

        let Some(owner) = self.execution_contract_owner(function.into())? else {
            return Ok(None);
        };

        match required {
            ExecutionObligation::Property(property, _) => Ok(self
                .applicable_execution_obligation(&owner, Some(callable), declaration, required, evidence, cancellation)?
                .map(|guard| ExecutionObligation::Property(property, guard.map(Into::into)))),
            ExecutionObligation::Postcondition(bray_checker::ExecutionClauseId::Source(source)) => {
                let Some(domain) = declaration
                    .domains()
                    .iter()
                    .find(|domain| domain.postconditions.iter().any(|anchor| source_span(*anchor) == source))
                else {
                    return Ok(None);
                };

                let anchors = declaration
                    .requirements()
                    .iter()
                    .chain(&domain.guards)
                    .copied()
                    .collect::<Vec<_>>();

                let entry = self.execution_condition_inputs(&owner, &anchors, cancellation)?;

                diagnostics.add_range(entry.diagnostics().iter().cloned());

                if entry.diagnostics().has_errors() {
                    return Ok(None);
                }

                let conditions = entry
                    .into_parts()
                    .0
                    .into_iter()
                    .map(|(condition, _)| condition)
                    .collect::<Vec<_>>();

                let inputs = self.execution_unit_inputs(&owner, cancellation)?;

                Ok(evidence
                    .unwrap_or(&bray_checker::ExecutionCallEvidence::default())
                    .prove_trusted_with_inputs(&conditions, &inputs)
                    .is_ok()
                    .then_some(required))
            }
            _ => Ok(None),
        }
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "declared dependencies retain selected callable, obligation, proof entry, graph, and assertions"
    )]
    pub(in super::super) fn declared_execution_dependency(
        &self,
        callable: bray_symbols::CallableInstanceData,
        required: ExecutionObligation,
        entry: ExecutionProofEntry<'_>,
        graph: &mut ExecutionProofGraph,
        assertions: &mut BTreeSet<(SyntaxAnchor, bray_checker::ExecutionProperty)>,
        diagnostics: &mut DiagnosticBag,
        cancellation: &CancellationToken,
    ) -> Result<Option<(ExecutionProofOwner, ExecutionObligation, Option<BoundUnitKey>)>, FactQueryError> {
        let Some(anchor) = self.symbol_graph()?.declaration_syntax_anchor(callable.definition().symbol()) else {
            let selected = match entry {
                ExecutionProofEntry::Invocation(evidence) => {
                    self.select_imported_execution_obligation(callable, required, evidence, diagnostics, cancellation)?
                }
                ExecutionProofEntry::Dependency => Some(required),
            };

            let Some(selected) = selected else {
                return Ok(None);
            };

            return Ok(Some((ExecutionProofOwner::Imported(callable), selected, None)));
        };

        let declaration = self.execution_declaration(anchor)?;

        diagnostics.add_range(declaration.diagnostics().iter().cloned());

        if declaration.diagnostics().has_errors() {
            return Ok(None);
        }

        let body = self.callable_body_key(callable.definition())?;

        let selected = match entry {
            ExecutionProofEntry::Invocation(evidence) => self.select_source_execution_obligation(
                body.as_ref(),
                Some(callable),
                declaration.value(),
                required,
                evidence,
                diagnostics,
                cancellation,
            )?,
            ExecutionProofEntry::Dependency => Some(required),
        };

        let Some(selected) = selected else {
            return Ok(None);
        };

        if body.is_none() {
            if let ExecutionObligation::Property(property, _) = selected {
                assertions.insert((anchor, property));
            }

            graph.insert((ExecutionProofOwner::Source(anchor, None), selected), BTreeSet::new());
        }

        let owner = ExecutionProofOwner::Source(anchor, body.as_ref().map(|_| callable));

        Ok(Some((owner, selected, body)))
    }
}
