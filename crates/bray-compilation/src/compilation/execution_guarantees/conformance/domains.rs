use std::collections::BTreeSet;

use bray_binder::SymbolQueryProvider;
use bray_bound_tree::BoundReferenceTarget;
use bray_checker::ExecutionCondition;
use bray_diagnostics::{DiagnosticBag, DiagnosticResult};
use bray_source::SourceSpan;
use bray_symbols::{
    AccessClauses, AnySymbolId, CallableSignatureQuery, CallableSymbolId, CheckedConstraintKind, GenericArgument,
    SymbolQueryRequest,
};

use crate::compilation::Compilation;
use crate::compilation::binder::{
    ContractOwner, binding_query_error, states_guarded_postcondition, static_guard_groups,
};
use crate::compilation::implementation::{FulfilledMember, inherited_contract_clauses};
use crate::fact::{CancellationToken, FactQueryError};

/// One set of calls that a declaration makes promises about.
pub(super) struct ConformanceExecutionDomain {
    /// The static guards that limit the domain.
    pub(super) conditions: Vec<CheckedConstraintKind>,
    /// Whether the domain belongs to a `when(...)` group with a guard on the inputs. The domains of another package's
    /// callable only show that for the callable as a whole when a guard repeats a requirement.
    pub(super) guarded: bool,
    pub(super) entry: Vec<bray_checker::ExecutionCondition>,
    pub(super) properties: Vec<bray_checker::ExecutionProperty>,
    pub(super) postconditions: Vec<(bray_checker::ExecutionCondition, bray_checker::ExecutionClauseId)>,
    pub(super) clauses: AccessClauses,
}

impl Compilation {
    /// Returns the execution domains of a declaration. A declaration without execution clauses promises nothing beyond
    /// its ordinary contract, so its domains are left out unless `all` asks for them. Their conditions and clauses are
    /// written with `written`.
    pub(super) fn conformance_execution_domains(
        &self,
        symbol: AnySymbolId,
        written: Option<&FulfilledMember>,
        restated: bool,
        all: bool,
        cancellation: &CancellationToken,
    ) -> Result<DiagnosticResult<Vec<ConformanceExecutionDomain>>, FactQueryError> {
        let mut domains = Vec::new();
        let mut diagnostics = DiagnosticBag::new();

        let Some(callable) = CallableSymbolId::try_from_any(symbol) else {
            return Ok(DiagnosticResult::new(domains, diagnostics));
        };

        if let Some(owner) = self.execution_contract_owner(symbol)? {
            let declared = self.execution_declaration(&owner, cancellation)?;

            diagnostics.add_range(declared.diagnostics().iter().cloned());

            let guarded = declared.value().static_domains();

            if !all && declared.value().clauses().is_empty() && guarded.iter().all(|domain| !domain.states_something())
            {
                return Ok(DiagnosticResult::new(domains, diagnostics));
            }

            let context = self.binding_context(cancellation)?;

            let groups = if guarded.is_empty() {
                Vec::new()
            } else {
                static_guard_groups(&context, ContractOwner::declaration(symbol)).map_err(binding_query_error)?
            };

            let signature = context
                .resolve_symbol_query(SymbolQueryRequest::<CallableSignatureQuery>::new(callable))
                .map_err(binding_query_error)?;

            // A member of a refinement that is compared with a declaration also requires what the refined trait does.
            let inherited = if restated || !matches!(callable, CallableSymbolId::TraitMember(_)) {
                Vec::new()
            } else {
                let values = self.semantic_value_store()?;
                let inputs = self.execution_callable_inputs(symbol, cancellation)?;

                inherited_contract_clauses(&context, callable)
                    .map_err(binding_query_error)?
                    .iter()
                    .filter_map(|clause| clause.predicate()?.condition())
                    .map(|condition| {
                        bray_checker::execution_condition_from_term(values, condition, &inputs)
                            .map_err(FactQueryError::SemanticValueStore)
                    })
                    .collect::<Result<_, _>>()?
            };

            for domain in declared.value().domains().iter().chain(guarded) {
                let anchors = declared
                    .value()
                    .requirements()
                    .iter()
                    .chain(&domain.guards)
                    .copied()
                    .collect::<Vec<_>>();

                let entry = self.execution_condition_inputs(&owner, &anchors, cancellation)?;

                // The source of an asserted requirement is its own entry, and that of an ordinary one is its clause. The
                // caller checks what a restated member asserts. A body relies on what it asserts, so the promises of a
                // declaration with a body cover only calls that establish it.
                let is_promised_under = |source: &SourceSpan| {
                    !restated
                        || anchors
                            .iter()
                            .any(|anchor| super::super::failure::source_span(*anchor) == *source)
                };

                let posts = self.execution_condition_inputs(&owner, &domain.postconditions, cancellation)?;

                diagnostics.add_range(entry.diagnostics().iter().cloned());
                diagnostics.add_range(posts.diagnostics().iter().cloned());

                let conditions = groups
                    .iter()
                    .find(|chain| chain.last().map(|(group, _)| group) == domain.static_guards.last())
                    .into_iter()
                    .flatten()
                    .map(|&(_, condition)| condition)
                    .collect();

                domains.push(ConformanceExecutionDomain {
                    conditions,
                    clauses: match domain.group() {
                        Some(_) => self.domain_access_clauses(symbol, domain, cancellation)?,
                        None => signature.value().clauses().clone(),
                    },
                    guarded: !domain.guards.is_empty(),
                    entry: entry
                        .into_parts()
                        .0
                        .into_iter()
                        .filter(|(_, source)| is_promised_under(source))
                        .map(|(condition, _)| condition)
                        .chain(inherited.iter().cloned())
                        .collect(),
                    properties: domain.properties.iter().map(|property| property.property).collect(),
                    postconditions: posts
                        .into_parts()
                        .0
                        .into_iter()
                        .map(|(condition, source)| (condition, source.into()))
                        .collect(),
                });
            }
        } else {
            let context = self.binding_context(cancellation)?;

            let contract = context
                .resolve_symbol_query(SymbolQueryRequest::<bray_symbols::CallableContractsQuery>::new(callable))
                .map_err(binding_query_error)?;

            diagnostics.add_range(contract.diagnostics().iter().cloned());

            if self.symbol_graph()?.symbol_origin(symbol) == Some(bray_symbols::SymbolOrigin::CompilerKnown) {
                domains.push(ConformanceExecutionDomain {
                    conditions: Vec::new(),
                    clauses: AccessClauses::default(),
                    guarded: false,
                    entry: Vec::new(),
                    properties: contract.value().invocation_behavior().execution_properties().to_vec(),
                    postconditions: Vec::new(),
                });
            }

            let inputs = self.execution_callable_inputs(symbol, cancellation)?;
            let values = self.semantic_value_store()?;

            let requirements: BTreeSet<_> = contract
                .value()
                .invocation_preconditions()
                .iter()
                .filter_map(|clause| clause.predicate()?.condition())
                .collect();

            let signature = context
                .resolve_symbol_query(SymbolQueryRequest::<CallableSignatureQuery>::new(callable))
                .map_err(binding_query_error)?;

            let condition = |term| {
                bray_checker::execution_condition_from_term(values, term, &inputs)
                    .map_err(FactQueryError::SemanticValueStore)
            };

            let required = requirements
                .iter()
                .map(|term| condition(*term))
                .collect::<Result<Vec<_>, _>>()?;

            domains.push(ConformanceExecutionDomain {
                conditions: Vec::new(),
                clauses: signature.value().clauses().clone(),
                guarded: false,
                entry: required.clone(),
                properties: Vec::new(),
                postconditions: Vec::new(),
            });

            let states_guarded_postcondition =
                states_guarded_postcondition(&context, callable).map_err(binding_query_error)?;

            let execution = contract.value().execution_contract();

            let unconditional = execution.domains.iter().map(|domain| (&[][..], domain));

            let conditional = execution
                .conditional
                .iter()
                .flat_map(|contract| contract.domains.iter().map(|domain| (&contract.conditions[..], domain)));

            for (conditions, domain) in unconditional.chain(conditional) {
                let entry = domain
                    .entry
                    .iter()
                    .map(|term| condition(*term))
                    .collect::<Result<Vec<_>, _>>()?;

                let postconditions = domain
                    .postconditions
                    .iter()
                    .map(|(ordinal, term)| Ok((condition(*term)?, bray_checker::ExecutionClauseId::Imported(*ordinal))))
                    .collect::<Result<Vec<_>, FactQueryError>>()?;

                domains.push(ConformanceExecutionDomain {
                    conditions: conditions.to_vec(),
                    clauses: domain.clauses.clone(),
                    guarded: states_guarded_postcondition
                        || !domain.clauses.is_empty()
                        || !domain.requires_only(&requirements),
                    entry: required.iter().cloned().chain(entry).collect(),
                    properties: domain.properties.to_vec(),
                    postconditions,
                });
            }
        }

        if let Some(written) = written {
            let inputs = self.execution_callable_inputs(symbol, cancellation)?;

            for domain in &mut domains {
                let postconditions = domain.postconditions.iter_mut().map(|(condition, _)| condition);

                for condition in domain.entry.iter_mut().chain(postconditions) {
                    *condition = self.written_condition(condition, written, &inputs, cancellation)?;
                }

                let context = self.binding_context(cancellation)?;
                let clauses = written.apply(&context, &domain.clauses).map_err(binding_query_error)?;

                domain.clauses = self.normalized_clauses(&clauses, cancellation)?;
            }
        }

        Ok(DiagnosticResult::new(domains, diagnostics))
    }

    /// Writes a condition of a member with `written`. A condition that has no portable form stays as it is.
    fn written_condition(
        &self,
        condition: &ExecutionCondition,
        written: &FulfilledMember,
        inputs: &[BoundReferenceTarget],
        cancellation: &CancellationToken,
    ) -> Result<ExecutionCondition, FactQueryError> {
        let values = self.semantic_value_store()?;
        let boolean = self.target_property_type(bray_target::TargetPropertyKind::ScalarBool)?;

        let Some(term) = bray_checker::execution_condition_term(values, condition, inputs, boolean)? else {
            return Ok(condition.clone());
        };

        let context = self.binding_context(cancellation)?;

        let written = written
            .apply(&context, &GenericArgument::Constant(term))
            .map_err(binding_query_error)?;

        match written {
            GenericArgument::Constant(written) if written != term => {
                Ok(bray_checker::execution_condition_from_term(values, written, inputs)?)
            }
            _ => Ok(condition.clone()),
        }
    }
}
