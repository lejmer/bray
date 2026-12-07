use bray_bound_tree::BoundUnitKey;
use bray_checker::ExecutionCondition;
use bray_diagnostics::{DiagnosticBag, DiagnosticResult};
use bray_source::SourceSpan;

use crate::compilation::Compilation;
use crate::fact::{CancellationToken, FactQueryError};

impl Compilation {
    pub(in super::super) fn applicable_execution_obligation(
        &self,
        body: &BoundUnitKey,
        callable: Option<bray_symbols::CallableInstanceData>,
        declaration: &bray_checker::ExecutionDeclaration,
        required: bray_checker::ExecutionObligation,
        evidence: Option<&bray_checker::ExecutionCallEvidence>,
        cancellation: &CancellationToken,
    ) -> Result<Option<Option<SourceSpan>>, FactQueryError> {
        let bray_checker::ExecutionObligation::Property(property, selected) = required else {
            panic!("execution-domain selection requires a property obligation");
        };

        let mut diagnostics = DiagnosticBag::new();

        let evidence = self.instantiate_execution_proof(evidence, cancellation, &mut diagnostics)?;

        if diagnostics.has_errors() {
            return Ok(None);
        }

        let requirements = self.instance_execution_condition_inputs(
            body,
            callable,
            evidence.implementation_witnesses(),
            declaration.requirements(),
            cancellation,
        )?;

        if requirements.diagnostics().has_errors() {
            return Ok(None);
        }

        let inputs = self.execution_unit_inputs(body, cancellation)?;

        let proves =
            |conditions: &[ExecutionCondition]| evidence.prove_trusted_with_inputs(conditions, &inputs).is_ok();

        let requirements = requirements
            .into_parts()
            .0
            .into_iter()
            .map(|(condition, _)| condition)
            .collect::<Vec<_>>();

        for domain in declaration.domains() {
            let Some(obligation) = domain.properties.iter().find(|obligation| obligation.property == property) else {
                continue;
            };

            let clause = (!domain.guards.is_empty()).then_some(obligation.source.into());

            if selected.is_some() && selected != clause {
                continue;
            }

            let guards = self.instance_execution_condition_inputs(
                body,
                callable,
                evidence.implementation_witnesses(),
                &domain.guards,
                cancellation,
            )?;

            if guards.diagnostics().has_errors() {
                continue;
            }

            // Domains own their conjunction of shared immutable condition terms.
            let mut conditions = requirements.clone();

            conditions.extend(guards.into_parts().0.into_iter().map(|(condition, _)| condition));

            if proves(&conditions) {
                return Ok(Some((!domain.guards.is_empty()).then_some(obligation.source)));
            }
        }

        if selected.is_none()
            && match callable {
                Some(callable) => self.is_constant_callable(callable, cancellation)?,
                None => self.unit_requires_constant_evaluation(body, cancellation)?,
            }
            && proves(&requirements)
        {
            return Ok(Some(None));
        }

        Ok(None)
    }
}

impl Compilation {
    pub(in super::super) fn execution_call_contracts(
        &self,
        bound: &bray_bound_tree::BoundUnit,
        semantics: &bray_bound_tree::CheckedExpressionSemantics,
        cancellation: &CancellationToken,
    ) -> Result<
        DiagnosticResult<
            std::collections::BTreeMap<
                bray_bound_tree::BoundExpressionId,
                Vec<bray_checker::ExecutionCompletionContract>,
            >,
        >,
        FactQueryError,
    > {
        let mut calls = std::collections::BTreeMap::new();
        let mut diagnostics = DiagnosticBag::new();

        for (expression, _) in bound.tree().expressions() {
            let Some(bray_bound_tree::SemanticSelection::Call(call)) = semantics.selections().expression(expression)
            else {
                continue;
            };

            let bray_bound_tree::BoundCallableTarget::Declaration(callable) = call.target() else {
                continue;
            };

            let contracts = self.callable_completion_contracts(
                callable,
                call.resolution().implementation_witnesses(),
                cancellation,
            )?;

            diagnostics.add_range(contracts.diagnostics().iter().cloned());

            let contracts = contracts.into_parts().0;

            calls.insert(expression, contracts);
        }

        Ok(DiagnosticResult::new(calls, diagnostics))
    }

    pub(in super::super) fn callable_completion_contracts(
        &self,
        callable: bray_symbols::CallableInstanceData,
        witnesses: &[bray_symbols::ImplementationInstanceId],
        cancellation: &CancellationToken,
    ) -> Result<DiagnosticResult<Vec<bray_checker::ExecutionCompletionContract>>, FactQueryError> {
        let mut diagnostics = DiagnosticBag::new();

        let body = match self.callable_body_key(callable.definition())? {
            Some(body) => Some(body),
            None => match callable.definition().callable_symbol() {
                bray_symbols::CallableSymbolId::Function(function)
                    if self.symbol_graph()?.declaration_syntax_anchor(function.into()).is_some() =>
                {
                    let foreign = self.foreign_callable_contract_with_cancellation(function, cancellation)?;

                    diagnostics.add_range(foreign.diagnostics().iter().cloned());

                    if foreign.value().is_some() && !foreign.diagnostics().has_errors() {
                        self.execution_contract_owner(function.into())?
                    } else {
                        return Ok(DiagnosticResult::new(Vec::new(), diagnostics));
                    }
                }
                _ if self
                    .symbol_graph()?
                    .declaration_syntax_anchor(callable.definition().symbol())
                    .is_some() =>
                {
                    return Ok(DiagnosticResult::new(Vec::new(), diagnostics));
                }
                _ => None,
            },
        };

        let Some(body) = body else {
            let contract = self.imported_execution_contract(callable, &mut diagnostics, cancellation)?;

            let mut completion = Vec::new();

            for domain in &*contract.domains {
                let entry = self.imported_execution_conditions(
                    callable,
                    domain.entry.iter().copied(),
                    witnesses,
                    cancellation,
                    &mut diagnostics,
                )?;

                let mut postconditions = Vec::new();

                for (ordinal, term) in &*domain.postconditions {
                    let conditions = self.imported_execution_conditions(
                        callable,
                        [*term],
                        witnesses,
                        cancellation,
                        &mut diagnostics,
                    )?;

                    postconditions.extend(
                        conditions
                            .into_iter()
                            .map(|condition| (condition, bray_checker::ExecutionClauseId::Imported(*ordinal))),
                    );
                }

                completion.push(bray_checker::ExecutionCompletionContract { entry, postconditions });
            }

            return Ok(DiagnosticResult::new(completion, diagnostics));
        };

        let declaration = self.execution_declaration(body.source().syntax())?;
        let mut contracts = Vec::new();

        for domain in declaration
            .value()
            .domains()
            .iter()
            .filter(|domain| !domain.postconditions.is_empty())
        {
            let anchors = declaration
                .value()
                .requirements()
                .iter()
                .chain(&domain.guards)
                .copied()
                .collect::<Vec<_>>();

            let entry =
                self.instance_execution_condition_inputs(&body, Some(callable), witnesses, &anchors, cancellation)?;

            let posts = self.instance_execution_condition_inputs(
                &body,
                Some(callable),
                witnesses,
                &domain.postconditions,
                cancellation,
            )?;

            diagnostics.add_range(entry.diagnostics().iter().cloned());
            diagnostics.add_range(posts.diagnostics().iter().cloned());

            contracts.push(bray_checker::ExecutionCompletionContract {
                entry: entry.into_parts().0.into_iter().map(|(condition, _)| condition).collect(),
                postconditions: posts
                    .into_parts()
                    .0
                    .into_iter()
                    .map(|(condition, source)| (condition, source.into()))
                    .collect(),
            });
        }

        Ok(DiagnosticResult::new(contracts, diagnostics))
    }
}
