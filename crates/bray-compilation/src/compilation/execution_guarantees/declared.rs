use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use bray_binder::SymbolQueryProvider;
use bray_bound_tree::{BoundReferenceTarget, BoundUnitKey, BoundUnitKind};
use bray_checker::{ExecutionCondition, ExecutionDomain, execution_condition_term};
use bray_declarations::SyntaxAnchor;
use bray_diagnostics::{DiagnosticBag, DiagnosticResult};
use bray_source::SourceSpan;
use bray_symbols::{
    AccessClauses, AnySymbolId, CallableConstness, CallableContractClause, CallableContractsQuery,
    CallableDefinitionId, CallableExecutionContract, CallableExecutionDomain, CallableInstanceData,
    CallableSignatureQuery, CallableSymbolId, ConditionalExecutionContract, ConstantBinaryOperation, ConstantTermData,
    ConstantTermId, ProofOutcome, SymbolOrdinal, SymbolOrigin, SymbolQueryRequest, TypeData,
};

use crate::compilation::binder::{
    ContractOwner, binding_query_error, guarded_access_clauses, static_group_predicate_clauses, static_guard_groups,
    type_group_clauses,
};
use crate::compilation::generic_constraint::KnownConditions;
use crate::compilation::implementation::FulfilledMember;
use crate::compilation::{
    Compilation, SemanticDataKind, SemanticQueryContext, SemanticQueryFailure, SemanticQueryViolation,
};
use crate::fact::{CancellationToken, FactQueryError};

/// The conditions of one entry domain as constant terms over the callable's inputs.
pub(in crate::compilation) struct DomainConditions {
    /// What must hold when the callable starts.
    pub(in crate::compilation) entry: Vec<ConstantTermId>,
    /// What holds when it completes, by the clause that states it.
    pub(super) postconditions: BTreeMap<SourceSpan, ConstantTermId>,
}

impl Compilation {
    /// Returns the execution promises that a callable's declaration makes, for its generic arguments, where some
    /// conditions are known. Whether the callable keeps them is for the check of its own body.
    pub(in crate::compilation) fn declared_execution_contract(
        &self,
        callable: CallableInstanceData,
        known: &KnownConditions,
        cancellation: &CancellationToken,
    ) -> Result<CallableExecutionContract, FactQueryError> {
        let symbol = callable.definition().symbol();
        let mut contract = self.common_execution_contract(callable, cancellation)?;
        let mut domains = contract.domains.to_vec();

        let values = self.semantic_value_store()?;
        let mut completions = domains.iter().map(|domain| domain.postconditions.len()).sum::<usize>();

        for held in self.holding_contracts(callable, known, cancellation)? {
            for domain in held.domains.iter() {
                let postconditions = domain
                    .postconditions
                    .iter()
                    .enumerate()
                    .map(|(index, (_, term))| Ok((contract_ordinal(symbol, completions + index)?, *term)))
                    .collect::<Result<_, FactQueryError>>()?;

                completions += domain.postconditions.len();

                let domain = CallableExecutionDomain {
                    ordinal: contract_ordinal(symbol, domains.len())?,
                    postconditions,
                    ..domain.clone()
                };

                domains.push(
                    values
                        .substitute_value(&domain, callable.substitution())
                        .map_err(FactQueryError::SemanticValueStore)?,
                );
            }
        }

        contract.domains = domains.into();

        Ok(contract)
    }

    /// Returns the execution promises that a callable's declaration makes for its generic arguments outside of the
    /// `when(...)` groups with static guards.
    pub(in crate::compilation) fn common_execution_contract(
        &self,
        callable: CallableInstanceData,
        cancellation: &CancellationToken,
    ) -> Result<CallableExecutionContract, FactQueryError> {
        let symbol = callable.definition().symbol();

        let mut contract = match self.execution_contract_owner(symbol)? {
            Some(owner) => {
                let domains = self.declared_domains(symbol, &owner, cancellation)?.into_parts().0;
                let contract = CallableExecutionContract { domains: domains.into(), ..Default::default() };

                self.semantic_value_store()?
                    .substitute_value(&contract, callable.substitution())
                    .map_err(FactQueryError::SemanticValueStore)?
            }
            // The package that declares the callable reports the problems of its contract.
            None => self.imported_execution_contract(callable, &mut DiagnosticBag::new(), cancellation)?,
        };

        // A built-in comparison of a type form promises only what its part promises.
        let binding_context = self.binding_context(cancellation)?;

        contract.conditional = Arc::from([]);

        let mut domains = Vec::with_capacity(contract.domains.len());

        for domain in contract.domains.iter() {
            let Some(kept) = self.type_form_promises(&binding_context, callable, &domain.properties)? else {
                return Ok(contract);
            };

            domains.push(CallableExecutionDomain { properties: kept.into(), ..domain.clone() });
        }

        contract.domains = domains.into();

        Ok(contract)
    }

    /// Returns the execution promises of the declarations that a package exports. A declaration that promises
    /// nothing has no entry.
    pub(in crate::compilation) fn export_execution_contracts(
        &self,
        selected: &BTreeSet<AnySymbolId>,
        cancellation: &CancellationToken,
    ) -> Result<DiagnosticResult<BTreeMap<AnySymbolId, CallableExecutionContract>>, FactQueryError> {
        let mut contracts = BTreeMap::new();
        let mut diagnostics = DiagnosticBag::new();

        for symbol in selected.iter().copied() {
            let Some(owner) = self.execution_contract_owner(symbol)? else {
                continue;
            };

            let (domains, domain_diagnostics) = self.declared_domains(symbol, &owner, cancellation)?.into_parts();

            diagnostics.add_range(domain_diagnostics);

            let callable = CallableSymbolId::try_from_any(symbol);

            let conditional = match callable {
                Some(callable) => self.exported_conditional_contracts(callable, cancellation)?,
                None => Arc::from([]),
            };

            if !domains.is_empty() || !conditional.is_empty() {
                let calls = callable
                    .map(|callable| self.constraint_calls(callable, cancellation))
                    .transpose()?;

                let contract = CallableExecutionContract {
                    domains: domains.into(),
                    conditional,
                    constraint_calls: calls.flatten().map(Into::into),
                };

                contracts.insert(symbol, contract);
            }
        }

        Ok(DiagnosticResult::new(contracts, diagnostics))
    }

    /// Returns what a declaration that a package exports promises under static guards. Another package can't rely on an
    /// assertion there: only the body evaluates it, for the types of its own package.
    fn exported_conditional_contracts(
        &self,
        callable: CallableSymbolId,
        cancellation: &CancellationToken,
    ) -> Result<Arc<[ConditionalExecutionContract]>, FactQueryError> {
        let contracts = self.conditional_contracts(callable, cancellation)?;

        let is_proven = |clause: &&CallableContractClause| {
            clause.predicate().is_some_and(|predicate| predicate.assertion().is_none())
        };

        Ok(contracts
            .iter()
            .map(|contract| ConditionalExecutionContract {
                postconditions: contract.postconditions.iter().filter(is_proven).cloned().collect(),
                ..contract.clone()
            })
            .collect())
    }

    /// Returns what a callable's declaration promises in each `when(...)` group with a static guard. A built-in declaration
    /// has none here: its guards are decided where its promises are.
    pub(in crate::compilation) fn conditional_contracts(
        &self,
        callable: CallableSymbolId,
        cancellation: &CancellationToken,
    ) -> Result<Arc<[ConditionalExecutionContract]>, FactQueryError> {
        let symbol = callable.into_any();
        let context = self.binding_context(cancellation)?;
        let origin = self.symbol_graph()?.symbol_origin(symbol);

        if origin == Some(SymbolOrigin::CompilerKnown) {
            return Ok(Arc::from([]));
        }

        if origin != Some(SymbolOrigin::Source) {
            let contract = context
                .resolve_symbol_query(SymbolQueryRequest::<CallableContractsQuery>::new(callable))
                .map_err(binding_query_error)?;

            return Ok(Arc::clone(&contract.value().execution_contract().conditional));
        }

        let Some(owner) = self.execution_contract_owner(symbol)? else {
            return Ok(Arc::from([]));
        };

        let declaration = self.execution_declaration(&owner, cancellation)?;
        let static_domains = declaration.value().static_domains();

        if static_domains.is_empty() {
            return Ok(Arc::from([]));
        }

        let inputs = self.execution_callable_inputs(symbol, cancellation)?;
        let mut contracts = Vec::new();

        for chain in static_guard_groups(&context, ContractOwner::declaration(symbol)).map_err(binding_query_error)? {
            let (group, _) = *chain.last().expect("a group with a static guard is on its own way");

            let mut domains = Vec::new();

            for domain in static_domains
                .iter()
                .filter(|domain| domain.static_guards.last() == Some(&group) && domain.states_something())
            {
                let conditions = self.domain_conditions(
                    &owner,
                    &inputs,
                    &domain.guards,
                    &domain.postconditions,
                    &|_| true,
                    cancellation,
                )?;

                // The check of the declaration reports what is wrong with the conditions.
                if conditions.diagnostics().has_errors() {
                    continue;
                }

                let conditions = conditions.into_parts().0;

                let postconditions = conditions
                    .postconditions
                    .into_values()
                    .enumerate()
                    .map(|(index, term)| Ok((contract_ordinal(symbol, index)?, term)))
                    .collect::<Result<_, FactQueryError>>()?;

                domains.push(CallableExecutionDomain {
                    ordinal: contract_ordinal(symbol, domains.len())?,
                    entry: conditions.entry.into(),
                    properties: domain.properties.iter().map(|property| property.property).collect(),
                    postconditions,
                    clauses: self.domain_access_clauses(symbol, domain, cancellation)?,
                });
            }

            let postconditions =
                static_group_predicate_clauses(&context, callable, group).map_err(binding_query_error)?;

            contracts.push(ConditionalExecutionContract {
                conditions: chain.iter().map(|&(_, condition)| condition).collect(),
                postconditions: postconditions.into_parts().0.into(),
                domains: domains.into(),
            });
        }

        Ok(contracts.into())
    }

    /// Returns what the callers of a callable rely on in each `when(...)` group with a static guard: what its declaration
    /// promises there, and what the trait member that it fulfills does.
    pub(in crate::compilation) fn reliable_contracts(
        &self,
        callable: CallableSymbolId,
        cancellation: &CancellationToken,
    ) -> Result<Arc<[ConditionalExecutionContract]>, FactQueryError> {
        let own = self.conditional_contracts(callable, cancellation)?;
        let inherited = self.inherited_contracts(callable, cancellation)?;

        if inherited.is_empty() {
            return Ok(own);
        }

        Ok(own.iter().cloned().chain(inherited).collect())
    }

    /// Returns what the trait member that a callable fulfills promises in each `when(...)` group with a static guard,
    /// written for the callable. Any other callable has none.
    pub(in crate::compilation) fn inherited_contracts(
        &self,
        callable: CallableSymbolId,
        cancellation: &CancellationToken,
    ) -> Result<Vec<ConditionalExecutionContract>, FactQueryError> {
        let context = self.binding_context(cancellation)?;

        let Some(fulfilled) = FulfilledMember::of(&context, callable).map_err(binding_query_error)? else {
            return Ok(Vec::new());
        };

        self.conditional_contracts(fulfilled.requirement(), cancellation)?
            .iter()
            .map(|contract| {
                let mut contract = fulfilled.apply(&context, contract).map_err(binding_query_error)?;

                contract.domains = contract
                    .domains
                    .iter()
                    .cloned()
                    .map(|mut domain| {
                        domain.clauses = self.normalized_clauses(&domain.clauses, cancellation)?;

                        Ok(domain)
                    })
                    .collect::<Result<_, FactQueryError>>()?;

                Ok(contract)
            })
            .collect()
    }

    /// Returns what a callable's declaration, and the trait member that it fulfills, promise in the `when(...)` groups whose
    /// static guards hold for an instance where some conditions are known, in terms of the generic parameters of the
    /// declaration.
    pub(in crate::compilation) fn holding_contracts(
        &self,
        callable: CallableInstanceData,
        known: &KnownConditions,
        cancellation: &CancellationToken,
    ) -> Result<Vec<ConditionalExecutionContract>, FactQueryError> {
        let contracts = self.reliable_contracts(callable.definition().callable_symbol(), cancellation)?;
        let mut holding = Vec::new();

        for contract in contracts.iter() {
            let mut holds = true;

            for condition in contract.conditions.iter() {
                holds =
                    holds && self.static_condition_holds(*condition, callable.substitution(), known, cancellation)?;
            }

            if holds {
                holding.push(contract.clone());
            }
        }

        Ok(holding)
    }

    /// Returns what a callable's declaration, and the trait member that it fulfills, promise in the `when(...)` groups whose
    /// static guards can hold for an instance: nothing shows that one of them doesn't.
    pub(in crate::compilation) fn possible_contracts(
        &self,
        callable: CallableInstanceData,
        cancellation: &CancellationToken,
    ) -> Result<Vec<ConditionalExecutionContract>, FactQueryError> {
        let contracts = self.reliable_contracts(callable.definition().callable_symbol(), cancellation)?;
        let known = KnownConditions::default();
        let mut possible = Vec::new();

        for contract in contracts.iter() {
            let mut is_possible = true;

            for condition in contract.conditions.iter() {
                let condition = self.applied_condition(*condition, callable.substitution(), cancellation)?;

                is_possible = is_possible
                    && self.static_condition_outcome(condition, &known, cancellation)? != ProofOutcome::Disproven;
            }

            if is_possible {
                possible.push(contract.clone());
            }
        }

        Ok(possible)
    }

    /// Returns the entry domains that a declaration states, without the ones whose conditions have no term. Those
    /// promise nothing that a caller could rely on, and the diagnostics say why.
    fn declared_domains(
        &self,
        symbol: AnySymbolId,
        owner: &BoundUnitKey,
        cancellation: &CancellationToken,
    ) -> Result<DiagnosticResult<Vec<CallableExecutionDomain>>, FactQueryError> {
        let declaration = self.execution_declaration(owner, cancellation)?;
        let inputs = self.execution_callable_inputs(symbol, cancellation)?;

        // A `const` callable is pure and total wherever it can be called.
        let constant = match CallableDefinitionId::try_new(symbol) {
            Some(definition) => self.declares_constant_callable(definition, cancellation)?,
            None => false,
        };

        let mut domains = Vec::new();
        let mut diagnostics = DiagnosticBag::new();
        let mut postconditions = 0;

        diagnostics.add_range(declaration.diagnostics().iter().cloned());

        for domain in declaration.value().domains() {
            let mut properties = domain
                .properties
                .iter()
                .map(|property| property.property)
                .collect::<BTreeSet<_>>();

            if constant && domain.guards.is_empty() {
                properties.extend(CallableConstness::Constant.execution_properties());
            }

            // A domain without properties, postconditions or clauses promises nothing.
            if properties.is_empty() && !domain.states_something() {
                continue;
            }

            let anchors = declaration
                .value()
                .requirements()
                .iter()
                .chain(&domain.guards)
                .copied()
                .collect::<Vec<_>>();

            let (conditions, domain_diagnostics) = self
                .domain_conditions(owner, &inputs, &anchors, &domain.postconditions, &|_| true, cancellation)?
                .into_parts();

            if domain_diagnostics.has_errors() {
                diagnostics.add_range(domain_diagnostics);

                continue;
            }

            let posts = conditions
                .postconditions
                .into_values()
                .map(|term| {
                    let ordinal = contract_ordinal(symbol, postconditions)?;

                    postconditions += 1;

                    Ok((ordinal, term))
                })
                .collect::<Result<Vec<_>, FactQueryError>>()?;

            domains.push(CallableExecutionDomain {
                ordinal: contract_ordinal(symbol, domains.len())?,
                entry: conditions.entry.into(),
                properties: properties.into_iter().collect(),
                postconditions: posts.into(),
                clauses: self.domain_access_clauses(symbol, domain, cancellation)?,
            });
        }

        Ok(DiagnosticResult::new(domains, diagnostics))
    }

    /// Returns what a call can keep and change on an entry domain whose guards limit it, and no clauses for any other.
    pub(in crate::compilation) fn domain_access_clauses(
        &self,
        symbol: AnySymbolId,
        domain: &ExecutionDomain,
        cancellation: &CancellationToken,
    ) -> Result<AccessClauses, FactQueryError> {
        let (Some(_), Some(group), Some(callable)) =
            (domain.access_clause, domain.group(), CallableSymbolId::try_from_any(symbol))
        else {
            return Ok(AccessClauses::default());
        };

        guarded_access_clauses(&self.binding_context(cancellation)?, callable, group)
            .map(AccessClauses::without_isolated)
            .map_err(binding_query_error)
    }

    /// Returns what a call can keep and change on an entry domain of a declaration or a lambda whose guards limit it.
    pub(in crate::compilation) fn unit_access_clauses(
        &self,
        key: &BoundUnitKey,
        domain: &ExecutionDomain,
        cancellation: &CancellationToken,
    ) -> Result<AccessClauses, FactQueryError> {
        let owner = self
            .symbol_graph()?
            .symbol_for_key(key.declared_owner())
            .expect("a checked unit retains its declaration owner");

        let (Some(group), true) = (domain.group(), key.kind() == BoundUnitKind::AnonymousCallable) else {
            return self.domain_access_clauses(owner, domain, cancellation);
        };

        let ty = self.anonymous_callable_type(key, cancellation)?;

        let TypeData::Callable(callable) = self.semantic_value_store()?.type_data(ty) else {
            panic!("a lambda has a callable type: {ty:?}");
        };

        type_group_clauses(
            &self.binding_context(cancellation)?,
            owner,
            self.execution_declaration_node(key.source().syntax())?,
            callable,
            callable.phase_behaviors().body().clauses(),
            group,
            &mut DiagnosticBag::new(),
        )
        .map_err(binding_query_error)
    }

    /// Returns the entry domains that a declaration states about what a call can keep and change, for its own generic
    /// parameters.
    pub(in crate::compilation) fn stated_access_domains(
        &self,
        callable: CallableSymbolId,
        cancellation: &CancellationToken,
    ) -> Result<Vec<CallableExecutionDomain>, FactQueryError> {
        let mut domains = match self.execution_contract_owner(callable.into_any())? {
            Some(owner) => {
                let declaration = self.execution_declaration(&owner, cancellation)?;

                if declaration
                    .value()
                    .domains()
                    .iter()
                    .all(|domain| domain.access_clause.is_none())
                {
                    return Ok(Vec::new());
                }

                self.declared_domains(callable.into_any(), &owner, cancellation)?.into_parts().0
            }
            None => {
                let contract = self
                    .binding_context(cancellation)?
                    .resolve_symbol_query(SymbolQueryRequest::<CallableContractsQuery>::new(callable))
                    .map_err(binding_query_error)?;

                contract.value().execution_contract().domains.to_vec()
            }
        };

        domains.retain(|domain| !domain.clauses.is_empty());

        Ok(domains)
    }

    /// Returns the inputs of a callable or predicate, in the order that its conditions number them.
    pub(in crate::compilation) fn execution_callable_inputs(
        &self,
        symbol: AnySymbolId,
        cancellation: &CancellationToken,
    ) -> Result<Vec<BoundReferenceTarget>, FactQueryError> {
        if let Some(predicate) = bray_symbols::PredicateDefinitionSymbolId::try_from_any(symbol) {
            let context = self.binding_context(cancellation)?;

            let signature = context
                .resolve_symbol_query(SymbolQueryRequest::<bray_symbols::PredicateSignatureTemplateQuery>::new(
                    predicate,
                ))
                .map_err(binding_query_error)?;

            return Ok(signature
                .value()
                .parameters()
                .iter()
                .map(|parameter| BoundReferenceTarget::Surface(parameter.parameter().into()))
                .collect());
        }

        let Some(callable) = CallableSymbolId::try_from_any(symbol) else {
            return Ok(Vec::new());
        };

        let context = self.binding_context(cancellation)?;

        let signature = context
            .resolve_symbol_query(SymbolQueryRequest::<CallableSignatureQuery>::new(callable))
            .map_err(binding_query_error)?;

        Ok(signature
            .value()
            .receiver()
            .map(|receiver| BoundReferenceTarget::Surface(receiver.parameter().into()))
            .into_iter()
            .chain(
                signature
                    .value()
                    .parameters()
                    .iter()
                    .map(|parameter| BoundReferenceTarget::Surface((*parameter).into())),
            )
            .collect())
    }

    /// Returns the conditions of one entry domain. `retained` selects the postconditions to keep by their source: a
    /// clause's own, or that of one of its asserted entries.
    pub(in crate::compilation) fn domain_conditions(
        &self,
        owner: &BoundUnitKey,
        inputs: &[BoundReferenceTarget],
        entry: &[SyntaxAnchor],
        postconditions: &[SyntaxAnchor],
        retained: &dyn Fn(SourceSpan) -> bool,
        cancellation: &CancellationToken,
    ) -> Result<DiagnosticResult<DomainConditions>, FactQueryError> {
        let boolean = self.target_property_type(bray_target::TargetPropertyKind::ScalarBool)?;
        let values = self.semantic_value_store()?;

        let (entry, mut diagnostics) = self.execution_condition_inputs(owner, entry, cancellation)?.into_parts();

        let clauses = postconditions
            .iter()
            .copied()
            .filter(|clause| retained(SourceSpan::new(clause.source_id(), clause.range())))
            .collect::<Vec<_>>();

        let (posts, post_diagnostics) = self.execution_condition_inputs(owner, &clauses, cancellation)?.into_parts();

        diagnostics.add_range(post_diagnostics);

        let mut term = |condition: &ExecutionCondition, source| {
            let term = execution_condition_term(values, condition, inputs, boolean)
                .map_err(FactQueryError::SemanticValueStore)?;

            if term.is_none() {
                diagnostics.add(super::failure::unrepresentable_condition_diagnostic(source));
            }

            Ok::<_, FactQueryError>(term)
        };

        let mut conditions = DomainConditions { entry: Vec::new(), postconditions: BTreeMap::new() };

        for (condition, source) in entry {
            conditions.entry.extend(term(&condition, source)?);
        }

        // An asserted entry that the body doesn't prove is checked at runtime. It has no proof to keep.
        for (condition, source) in posts.into_iter().filter(|(_, source)| retained(*source)) {
            let Some(right) = term(&condition, source)? else {
                continue;
            };

            let joined = match conditions.postconditions.get(&source) {
                Some(left) => values
                    .intern_constant_term(ConstantTermData::Binary {
                        operation: ConstantBinaryOperation::LogicalAnd,
                        left: *left,
                        right,
                    })
                    .map_err(FactQueryError::SemanticValueStore)?,
                None => right,
            };

            conditions.postconditions.insert(source, joined);
        }

        // Asserted entries have their own sources. A clause of only asserted entries holds trivially.
        for clause in clauses {
            let source = SourceSpan::new(clause.source_id(), clause.range());

            if let std::collections::btree_map::Entry::Vacant(entry) = conditions.postconditions.entry(source) {
                let holds = execution_condition_term(values, &ExecutionCondition::boolean(true), inputs, boolean)
                    .map_err(FactQueryError::SemanticValueStore)?
                    .expect("a Boolean literal is a portable completion condition");

                entry.insert(holds);
            }
        }

        Ok(DiagnosticResult::new(conditions, diagnostics))
    }
}

fn contract_ordinal(symbol: AnySymbolId, index: usize) -> Result<SymbolOrdinal, FactQueryError> {
    u32::try_from(index).map(SymbolOrdinal::new).map_err(|_| {
        SemanticQueryFailure::contract(
            SemanticQueryContext::Symbol(symbol),
            SemanticQueryViolation::CapacityExceeded {
                data: SemanticDataKind::ExecutionEvidence,
                value: index,
            },
        )
        .into()
    })
}
