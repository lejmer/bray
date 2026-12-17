use std::collections::{BTreeMap, BTreeSet};

use bray_binder::SymbolQueryProvider;
use bray_checker::{
    ExecutionCallEvidence, ExecutionClauseId, ExecutionCondition, ExecutionObligation, execution_condition_from_term,
};
use bray_declarations::SyntaxAnchor;
use bray_diagnostics::DiagnosticBag;
use bray_symbols::{
    CallableContractsQuery, CallableExecutionContract, CallableExecutionObligation, CallableInstanceData,
    SymbolOrdinal, SymbolQueryRequest,
};

use crate::compilation::Compilation;
use crate::fact::{CancellationToken, FactQueryError};

/// Proof identity retains source ownership or an exact separately compiled instantiation.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub(super) enum ExecutionProofOwner {
    Source(SyntaxAnchor, Option<CallableInstanceData>),
    Premise(bray_symbols::CallableInstanceId, bray_symbols::ImplementationRequirementKey),
    Indirect(bray_symbols::TypeId),
    Imported(CallableInstanceData),
}

pub(super) type ExecutionProofGraph =
    BTreeMap<(ExecutionProofOwner, ExecutionObligation), BTreeSet<(ExecutionProofOwner, ExecutionObligation)>>;

impl Compilation {
    pub(super) fn imported_default_proves_execution(
        &self,
        provider: bray_symbols::DefaultValueProvider,
        required: ExecutionObligation,
        predicate: bool,
        diagnostics: &mut DiagnosticBag,
        cancellation: &CancellationToken,
    ) -> Result<bool, FactQueryError> {
        let imported = self.checked_default_template(provider, cancellation)?;

        diagnostics.add_range(imported.diagnostics().iter().cloned());

        let context = self.binding_context(cancellation)?;

        let facts = match context
            .imported_semantic_address(provider.symbol())
            .map_err(crate::compilation::binder::binding_query_error)?
        {
            Some(address) => crate::compilation::binder::imported_call_facts(&context, address)
                .map_err(crate::compilation::binder::binding_query_error)?,
            None => None,
        };

        Ok(!imported.diagnostics().has_errors()
            && imported.value().as_ref().is_some_and(|template| {
                (!predicate || template.behavior().execution().constant_eligible())
                    && required
                        .property()
                        .is_some_and(|property| facts.as_ref().is_some_and(|facts| facts.keeps(property)))
            }))
    }

    pub(in crate::compilation) fn imported_execution_contract(
        &self,
        callable: CallableInstanceData,
        diagnostics: &mut DiagnosticBag,
        cancellation: &CancellationToken,
    ) -> Result<CallableExecutionContract, FactQueryError> {
        let context = self.binding_context(cancellation)?;

        let contract = context
            .resolve_symbol_query(SymbolQueryRequest::<CallableContractsQuery>::new(
                callable.definition().callable_symbol(),
            ))
            .map_err(crate::compilation::binder::binding_query_error)?;

        diagnostics.add_range(contract.diagnostics().iter().cloned());

        let values = self.semantic_value_store()?;

        values
            .substitute_value(contract.value().execution_contract(), callable.substitution())
            .map_err(FactQueryError::SemanticValueStore)
    }

    pub(super) fn imported_execution_conditions(
        &self,
        callable: CallableInstanceData,
        terms: impl IntoIterator<Item = bray_symbols::ConstantTermId>,
        witnesses: &[bray_symbols::ImplementationInstanceId],
        cancellation: &CancellationToken,
        diagnostics: &mut DiagnosticBag,
    ) -> Result<Vec<ExecutionCondition>, FactQueryError> {
        let inputs = self.execution_callable_inputs(callable.definition().symbol(), cancellation)?;

        let values = self.semantic_value_store()?;

        terms
            .into_iter()
            .map(|term| {
                let condition = execution_condition_from_term(values, term, &inputs)?;

                self.instantiate_execution_condition_calls(&condition, witnesses, cancellation, diagnostics)
            })
            .collect()
    }

    pub(in crate::compilation) fn select_imported_execution_obligation(
        &self,
        callable: CallableInstanceData,
        required: ExecutionObligation,
        evidence: Option<&ExecutionCallEvidence>,
        collected: &mut DiagnosticBag,
        cancellation: &CancellationToken,
    ) -> Result<Option<ExecutionObligation>, FactQueryError> {
        if self.intrinsic_projection_obligation(callable, required, cancellation)? {
            return Ok(Some(required));
        }

        let mut diagnostics = DiagnosticBag::new();

        let evidence = self.instantiate_execution_proof(evidence, cancellation, &mut diagnostics)?;

        let contract = self.imported_execution_contract(callable, &mut diagnostics, cancellation)?;

        let inputs = self.execution_callable_inputs(callable.definition().symbol(), cancellation)?;

        let selected = match required {
            ExecutionObligation::FiniteIteration => Ok(None),
            ExecutionObligation::Observation
            | ExecutionObligation::Termination
            | ExecutionObligation::Property(_, _) => {
                // A checked total entry domain also proves termination. Finite cursor
                // progress remains a separate obligation with its own evidence.
                let (property, selected) = match required {
                    ExecutionObligation::Observation => (bray_checker::ExecutionProperty::Pure, None),
                    ExecutionObligation::Termination => (bray_checker::ExecutionProperty::Total, None),
                    ExecutionObligation::Property(property, selected) => (property, selected),
                    _ => unreachable!("property selection retains its requested property"),
                };

                for domain in &*contract.domains {
                    if !domain.properties.contains(&property)
                        || selected.is_some_and(|selected| selected != ExecutionClauseId::Imported(domain.ordinal))
                    {
                        continue;
                    }

                    let entry = self.imported_execution_conditions(
                        callable,
                        domain.entry.iter().copied(),
                        evidence.implementation_witnesses(),
                        cancellation,
                        &mut diagnostics,
                    )?;

                    if !diagnostics.has_errors() && evidence.prove_trusted_with_inputs(&entry, &inputs).is_ok() {
                        collected.add_range(diagnostics);

                        return Ok(Some(ExecutionObligation::Property(
                            property,
                            Some(ExecutionClauseId::Imported(domain.ordinal)),
                        )));
                    }
                }

                Ok(None)
            }
            ExecutionObligation::Postcondition(ExecutionClauseId::Imported(_)) => Ok(Some(required)),
            ExecutionObligation::Postcondition(ExecutionClauseId::Source(_)) => Ok(None),
        };

        collected.add_range(diagnostics);

        selected
    }
}

pub(super) fn portable_imported_obligation(
    obligation: ExecutionObligation,
) -> Option<CallableExecutionObligation<SymbolOrdinal>> {
    match obligation {
        ExecutionObligation::Observation => Some(CallableExecutionObligation::Observation),
        ExecutionObligation::Termination => Some(CallableExecutionObligation::Termination),
        ExecutionObligation::FiniteIteration => Some(CallableExecutionObligation::FiniteIteration),
        ExecutionObligation::Property(property, Some(ExecutionClauseId::Imported(guard))) => {
            Some(CallableExecutionObligation::Property(property, Some(guard)))
        }
        ExecutionObligation::Property(property, None) => Some(CallableExecutionObligation::Property(property, None)),
        ExecutionObligation::Postcondition(ExecutionClauseId::Imported(post)) => {
            Some(CallableExecutionObligation::Postcondition(post))
        }
        _ => None,
    }
}
