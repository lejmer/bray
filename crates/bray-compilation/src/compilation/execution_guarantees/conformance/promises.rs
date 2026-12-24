use bray_binder::SymbolQueryProvider;
use bray_bound_tree::BoundUnitKey;
use bray_diagnostics::DiagnosticBag;
use bray_symbols::{
    AnySymbolId, CallableExecutionPromise, CallableSymbolId, PredicateDomain, PredicateSemanticSummary,
    SymbolQueryRequest,
};

use crate::compilation::Compilation;
use crate::compilation::binder::binding_query_error;
use crate::fact::{CancellationToken, FactQueryError};

impl Compilation {
    pub(in crate::compilation) fn execution_contract_owner(
        &self,
        symbol: AnySymbolId,
    ) -> Result<Option<BoundUnitKey>, FactQueryError> {
        if CallableSymbolId::try_from_any(symbol).is_none() {
            return Ok(None);
        }

        let symbols = self.symbol_graph()?;

        let Some(anchor) = symbols.declaration_syntax_anchor(symbol) else {
            return Ok(None);
        };

        let Some(owner) = symbols.symbol_key(symbol) else {
            return Ok(None);
        };

        // The clause key retains the declaration's shared identity independently of the graph.
        Ok(BoundUnitKey::contract_clause(owner.clone(), anchor))
    }

    pub(in crate::compilation) fn callable_declared_execution_promises(
        &self,
        symbol: AnySymbolId,
        diagnostics: &mut DiagnosticBag,
        cancellation: &CancellationToken,
    ) -> Result<Vec<CallableExecutionPromise>, FactQueryError> {
        let values = self.semantic_value_store()?;
        let mut promises = Vec::new();

        if let Some(owner) = self.execution_contract_owner(symbol)? {
            let declared = self.execution_declaration(&owner, cancellation)?;

            if declared.value().domains().iter().all(|domain| {
                domain.guards.is_empty() || domain.properties.is_empty() && domain.access_clause.is_none()
            }) {
                diagnostics.add_range(declared.diagnostics().iter().cloned());

                return Ok(promises);
            }

            let inputs = self.execution_callable_inputs(symbol, cancellation)?;
            let boolean = self.target_property_type(bray_target::TargetPropertyKind::ScalarBool)?;

            diagnostics.add_range(declared.diagnostics().iter().cloned());

            for domain in declared
                .value()
                .domains()
                .iter()
                .filter(|domain| !domain.guards.is_empty())
                .filter(|domain| !domain.properties.is_empty() || domain.access_clause.is_some())
            {
                let checked = self.predicate_condition_inputs(&owner, &domain.guards, cancellation)?;

                diagnostics.add_range(checked.diagnostics().iter().cloned());

                let entry = checked
                    .into_parts()
                    .0
                    .into_iter()
                    .map(|(condition, domain, _)| {
                        let term = bray_checker::execution_condition_term(values, &condition, &inputs, boolean)?;

                        Ok::<_, FactQueryError>(PredicateSemanticSummary::new().with_condition(term, domain))
                    })
                    .collect::<Result<Vec<_>, _>>()?;

                let promise =
                    CallableExecutionPromise::new(entry, domain.properties.iter().map(|property| property.property));

                promises.push(promise.with_clauses(self.domain_access_clauses(symbol, domain, cancellation)?));
            }
        } else if let Some(callable) = CallableSymbolId::try_from_any(symbol) {
            let context = self.binding_context(cancellation)?;

            if context
                .imported_semantic_address(symbol)
                .map_err(binding_query_error)?
                .is_none()
            {
                return Ok(promises);
            }

            let contract = context
                .resolve_symbol_query(SymbolQueryRequest::<bray_symbols::CallableContractsQuery>::new(callable))
                .map_err(binding_query_error)?;

            diagnostics.add_range(contract.diagnostics().iter().cloned());

            promises.extend_from_slice(
                contract
                    .value()
                    .deferred_execution_behavior()
                    .unwrap_or_else(|| contract.value().invocation_behavior())
                    .execution_promises(),
            );
        }

        Ok(promises)
    }

    /// Returns what a callable promises as a value in each `when(...)` group with a static guard.
    pub(in crate::compilation) fn conditional_execution_promises(
        &self,
        callable: CallableSymbolId,
        cancellation: &CancellationToken,
    ) -> Result<Vec<CallableExecutionPromise>, FactQueryError> {
        let mut promises = Vec::new();

        for contract in self.reliable_contracts(callable, cancellation)?.iter() {
            let guarantees = contract.postconditions.iter().filter_map(|clause| clause.predicate());
            let completion = CallableExecutionPromise::new([], []).with_guarantees(guarantees);

            let domains = contract.domains.iter().map(|domain| {
                let entry = domain.entry.iter().map(|condition| {
                    PredicateSemanticSummary::new().with_condition(Some(*condition), PredicateDomain::Value)
                });

                CallableExecutionPromise::new(entry, domain.properties.iter().copied())
                    .with_clauses(domain.clauses.clone())
            });

            promises.extend(
                std::iter::once(completion)
                    .chain(domains)
                    .map(|promise| promise.with_conditions(contract.conditions.iter().copied())),
            );
        }

        promises.retain(|promise| !promise.is_empty());

        Ok(promises)
    }
}
