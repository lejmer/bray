use std::collections::{BTreeMap, BTreeSet};

use bray_binder::SymbolQueryProvider;
use bray_bound_tree::{BoundReferenceTarget, BoundUnitKey};
use bray_checker::{
    ExecutionCondition, ExecutionObligation, execution_condition_follows, remap_execution_condition_inputs,
};
use bray_diagnostics::{DiagnosticBag, DiagnosticResult};
use bray_symbols::{
    AccessClauses, AccessPath, AnySymbolId, CallableDefinitionId, CallableExecutionPromise, CallableSignatureQuery,
    CallableSymbolId, CheckedConstraintKind, GenericArgument, GenericSubstitutionId, PredicateDomain,
    PredicateSemanticSummary, ProofOutcome, SymbolQueryRequest, TypeId,
};

use crate::compilation::Compilation;
use crate::compilation::binder::{
    ContractOwner, binding_query_error, states_guarded_postcondition, static_guard_groups,
};
use crate::compilation::generic_constraint::KnownConditions;
use crate::compilation::implementation::FulfilledMember;
use crate::fact::{CancellationToken, FactQueryError};

/// How a declaration is compared with the trait member that it stands for.
#[derive(Clone, Copy, Default)]
pub(in crate::compilation) struct ContractComparison<'a> {
    /// What writes the conditions of the trait member for the declaration.
    pub(in crate::compilation) member: Option<&'a FulfilledMember>,
    /// What writes the conditions of the declaration for one instance of the implementation that has it, when the
    /// comparison is about one.
    pub(in crate::compilation) instance: Option<&'a FulfilledMember>,
    /// The conditions that hold where the comparison is made, which can be about the arguments of `instance`.
    pub(in crate::compilation) known: &'a [CheckedConstraintKind],
    /// What a call can keep and change when the declaration doesn't say so. Without it, the check of the body holds the
    /// declaration to the `borrows(...)` and `writes(...)` clauses of the trait member.
    pub(in crate::compilation) stated: Option<&'a AccessClauses>,
    /// Whether the declaration returns `T?` where the trait member returns `T`, so that it has to promise a value.
    pub(in crate::compilation) needs_present_result: bool,
}

struct ConformanceExecutionDomain {
    /// The static guards that limit the domain.
    conditions: Vec<CheckedConstraintKind>,
    /// Whether the domain belongs to a `when(...)` group with a guard on the inputs. The domains of another package's
    /// callable only show that for the callable as a whole when a guard repeats a requirement.
    guarded: bool,
    entry: Vec<bray_checker::ExecutionCondition>,
    properties: Vec<bray_checker::ExecutionProperty>,
    postconditions: Vec<(bray_checker::ExecutionCondition, bray_checker::ExecutionClauseId)>,
    clauses: AccessClauses,
}

impl Compilation {
    /// Whether a declaration promises what the trait member that it stands for promises.
    pub(in crate::compilation) fn execution_contract_conformance(
        &self,
        requirement: AnySymbolId,
        fulfillment: AnySymbolId,
        comparison: ContractComparison<'_>,
        cancellation: &CancellationToken,
    ) -> Result<DiagnosticResult<bool>, FactQueryError> {
        let compares_clauses = comparison.stated.is_some();

        let required =
            self.conformance_execution_domains(requirement, comparison.member, compares_clauses, cancellation)?;

        let inputs = self.execution_contract_input_mapping(fulfillment, requirement, cancellation)?;

        let identity = inputs.value().values().map(|input| (*input, *input)).collect();

        let graph = self.symbol_graph()?;

        let source = graph
            .declaration_syntax_anchor(fulfillment)
            .or_else(|| graph.declaration_syntax_anchor(requirement))
            .map(|anchor| anchor.span());

        // A fulfillment of a `const` member is `const` too, which the comparison of the signatures checks. Its result can
        // still hold an owner that needs cleanup capacity, and then `const` implies less for it than for the member.
        let implied = match (
            CallableDefinitionId::try_new(requirement),
            CallableDefinitionId::try_new(fulfillment),
        ) {
            (_, Some(fulfillment)) if self.declares_constant_callable(fulfillment, cancellation)? => {
                self.implied_execution_properties(fulfillment, cancellation)?
            }
            (Some(requirement), _) => self.implied_execution_properties(requirement, cancellation)?,
            _ => &[],
        };

        // Without guards or properties beyond what `const` implies, the requirement's postconditions are for the body
        // check of the fulfillment, like its ordinary contract clauses.
        let is_for_body = required.value().iter().all(|domain| {
            !domain.guarded
                && domain.conditions.is_empty()
                && domain
                    .properties
                    .iter()
                    .all(|property| implied.iter().any(|provided| provided.implies(*property)))
        });

        let provided = self.conformance_execution_domains(
            fulfillment,
            comparison.instance,
            compares_clauses || !is_for_body,
            cancellation,
        )?;

        let mut diagnostics = DiagnosticBag::merged_all([
            required.diagnostics(),
            provided.diagnostics(),
            inputs.diagnostics(),
        ]);

        let mut valid = !diagnostics.has_errors();

        if is_for_body && !compares_clauses {
            return Ok(DiagnosticResult::new(valid, diagnostics));
        }

        let present_result = if comparison.needs_present_result {
            let arguments = comparison.instance.map(FulfilledMember::arguments);

            let ty = self
                .declared_result(fulfillment, arguments, cancellation)?
                .expect("a declaration that returns `T?` has a result type");

            Some(bray_checker::present_result_condition(self.semantic_value_store()?, ty))
        } else {
            None
        };

        for domain in required.value() {
            let Some(given) = self.given_conditions(&domain.conditions, comparison, cancellation)? else {
                continue;
            };

            let mut properties = BTreeSet::new();
            let mut postconditions = Vec::new();

            let mut applicable = Vec::new();

            for candidate in provided.value() {
                if self.conditions_are_implied(&candidate.entry, &domain.entry, inputs.value(), cancellation)?
                    && self.conditions_follow(&candidate.conditions, &given, comparison, cancellation)?
                {
                    applicable.push(&candidate.clauses);
                    properties.extend(candidate.properties.iter().copied());

                    postconditions.extend(
                        candidate
                            .postconditions
                            .iter()
                            .map(|(condition, _)| remap_execution_condition_inputs(condition, inputs.value())),
                    );
                }
            }

            if let Some(stated) = comparison.stated
                && (!clauses_are_covered(&domain.clauses, &applicable, stated)
                    || self.leads_to_unnamed_storage(
                        (&domain.clauses, &applicable, stated),
                        (fulfillment, comparison.instance.map(FulfilledMember::arguments)),
                        cancellation,
                    )?)
            {
                valid = false;
            }

            let missing_properties = domain
                .properties
                .iter()
                .filter(|property| !implied.iter().chain(&properties).any(|provided| provided.implies(**property)))
                .map(|property| ExecutionObligation::Property(*property, None));

            if !self.conditions_are_implied(present_result.as_slice(), &postconditions, &identity, cancellation)? {
                valid = false;
            }

            let mut missing_posts = Vec::new();

            for (condition, clause) in &domain.postconditions {
                if !self.conditions_are_implied(
                    std::slice::from_ref(condition),
                    &postconditions,
                    &identity,
                    cancellation,
                )? {
                    missing_posts.push(ExecutionObligation::Postcondition(*clause));
                }
            }

            for obligation in missing_properties.chain(missing_posts) {
                valid = false;

                if let Some(source) = source {
                    diagnostics.add(super::failure::hinted_guarantee_diagnostic(
                        obligation,
                        source,
                        bray_checker::ExecutionVerificationFailure {
                            condition: None,
                            source,
                            cause: bray_diagnostics::DiagnosticExecutionProofFailure::ContractMismatch,
                        },
                        Some(bray_diagnostics::DiagnosticNoteKind::PromiseWhatTraitPromises),
                    ));
                }
            }
        }

        Ok(DiagnosticResult::new(valid, diagnostics))
    }

    /// Whether assumptions establish conditions after matching the inputs of the callable that has the conditions. What
    /// the constants and the predicates of traits mean on the types that both name counts too.
    fn conditions_are_implied(
        &self,
        conditions: &[ExecutionCondition],
        assumptions: &[ExecutionCondition],
        inputs: &BTreeMap<BoundReferenceTarget, BoundReferenceTarget>,
        cancellation: &CancellationToken,
    ) -> Result<bool, FactQueryError> {
        for condition in conditions {
            let condition = remap_execution_condition_inputs(condition, inputs);

            if execution_condition_follows(&condition, assumptions) {
                continue;
            }

            let mut known = assumptions.to_vec();

            known.push(condition.clone());

            let facts = self.named_facts(&known, cancellation)?;

            // The condition itself is what the assumptions have to establish.
            known.pop();
            known.extend(facts);

            if !execution_condition_follows(&condition, &known) {
                return Ok(false);
            }
        }

        Ok(true)
    }

    /// Writes the static guards of a trait member's domain for the declaration that it is compared with. There are none
    /// when no call can meet them.
    fn given_conditions(
        &self,
        conditions: &[CheckedConstraintKind],
        comparison: ContractComparison<'_>,
        cancellation: &CancellationToken,
    ) -> Result<Option<KnownConditions>, FactQueryError> {
        let context = self.binding_context(cancellation)?;
        let mut given = Vec::with_capacity(conditions.len());

        for condition in conditions {
            let condition = match comparison.member {
                Some(member) => member.apply(&context, condition).map_err(binding_query_error)?,
                None => *condition,
            };

            if self.static_condition_outcome(condition, &KnownConditions::default(), cancellation)?
                == ProofOutcome::Disproven
            {
                return Ok(None);
            }

            given.push(condition);
        }

        given.extend_from_slice(comparison.known);

        Ok(Some(KnownConditions::default().with_guards(given)))
    }

    /// Whether the static guards of a declaration's domain hold wherever the `given` ones do.
    fn conditions_follow(
        &self,
        conditions: &[CheckedConstraintKind],
        given: &KnownConditions,
        comparison: ContractComparison<'_>,
        cancellation: &CancellationToken,
    ) -> Result<bool, FactQueryError> {
        let context = self.binding_context(cancellation)?;

        for condition in conditions {
            let condition = match comparison.instance {
                Some(instance) => instance.apply(&context, condition).map_err(binding_query_error)?,
                None => *condition,
            };

            if self.static_condition_outcome(condition, given, cancellation)? != ProofOutcome::Proven {
                return Ok(false);
            }
        }

        Ok(true)
    }

    /// Returns whether code can change storage that no input leads to through the result of a declaration although the clauses
    /// of a trait member don't name it. Each of the `applicable` clauses limits the same calls, and where none of them says
    /// what the result depends on, what is `stated` for the declaration holds.
    fn leads_to_unnamed_storage(
        &self,
        (required, applicable, stated): (&AccessClauses, &[&AccessClauses], &AccessClauses),
        (declaration, arguments): (AnySymbolId, Option<GenericSubstitutionId>),
        cancellation: &CancellationToken,
    ) -> Result<bool, FactQueryError> {
        let is_covered = |entry: &AccessPath, by: &AccessClauses| {
            by.borrows().is_some_and(|by| by.iter().any(|by| by.covers(entry)))
        };

        let limits = applicable.iter().filter(|clauses| clauses.borrows().is_some());

        let mut unnamed = stated
            .outside_borrows()
            .filter(|entry| limits.clone().all(|clauses| is_covered(entry, clauses)) && !is_covered(entry, required))
            .peekable();

        if unnamed.peek().is_none() {
            return Ok(false);
        }

        let Some(result) = self.declared_result(declaration, arguments, cancellation)? else {
            return Ok(false);
        };

        for entry in unnamed {
            if self.changes_outside(&entry, result, cancellation)? {
                return Ok(true);
            }
        }

        Ok(false)
    }

    /// Returns the type of what a callable declaration returns, with the generic arguments that are given.
    fn declared_result(
        &self,
        declaration: AnySymbolId,
        arguments: Option<GenericSubstitutionId>,
        cancellation: &CancellationToken,
    ) -> Result<Option<TypeId>, FactQueryError> {
        let Some(callable) = CallableSymbolId::try_from_any(declaration) else {
            return Ok(None);
        };

        let signature = self
            .binding_context(cancellation)?
            .resolve_symbol_query(SymbolQueryRequest::<CallableSignatureQuery>::new(callable))
            .map_err(binding_query_error)?;

        match arguments {
            Some(arguments) => self
                .resolve_codegen_type(signature.value().result(), arguments, cancellation)
                .map(Some),
            None => self.resolve_declared_type(signature.value().result(), cancellation),
        }
    }

    /// Returns the execution domains of a declaration. A declaration without execution clauses promises nothing beyond
    /// its ordinary contract, so its domains are left out unless `all` asks for them. Their conditions and clauses are
    /// written with `written`.
    fn conformance_execution_domains(
        &self,
        symbol: AnySymbolId,
        written: Option<&FulfilledMember>,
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

            for domain in declared.value().domains().iter().chain(guarded) {
                let anchors = declared
                    .value()
                    .requirements()
                    .iter()
                    .chain(&domain.guards)
                    .copied()
                    .collect::<Vec<_>>();

                let entry = self.execution_condition_inputs(&owner, &anchors, cancellation)?;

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
                    entry: entry.into_parts().0.into_iter().map(|(condition, _)| condition).collect(),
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

    fn execution_contract_input_mapping(
        &self,
        source: AnySymbolId,
        target: AnySymbolId,
        cancellation: &CancellationToken,
    ) -> Result<DiagnosticResult<BTreeMap<BoundReferenceTarget, BoundReferenceTarget>>, FactQueryError> {
        let mut mapping = BTreeMap::new();

        let (Some(source), Some(target)) =
            (CallableSymbolId::try_from_any(source), CallableSymbolId::try_from_any(target))
        else {
            return Ok(DiagnosticResult::new(mapping, DiagnosticBag::new()));
        };

        let context = self.binding_context(cancellation)?;

        let source = context
            .resolve_symbol_query(SymbolQueryRequest::<CallableSignatureQuery>::new(source))
            .map_err(binding_query_error)?;

        let target = context
            .resolve_symbol_query(SymbolQueryRequest::<CallableSignatureQuery>::new(target))
            .map_err(binding_query_error)?;

        let diagnostics = source.diagnostics().merged(target.diagnostics());

        for (source, target) in source.value().parameters().iter().zip(target.value().parameters()) {
            mapping.insert(
                BoundReferenceTarget::Surface((*source).into()),
                BoundReferenceTarget::Surface((*target).into()),
            );
        }

        if let (Some(source), Some(target)) = (source.value().receiver(), target.value().receiver()) {
            mapping.insert(
                BoundReferenceTarget::Surface(source.parameter().into()),
                BoundReferenceTarget::Surface(target.parameter().into()),
            );
        }

        Ok(DiagnosticResult::new(mapping, diagnostics))
    }
}

/// Whether the clauses of a trait member cover those of a declaration. Each of the `applicable` clauses limits the same
/// calls. The first holds for every call, and where it says nothing, what is `stated` for the declaration holds.
fn clauses_are_covered(required: &AccessClauses, applicable: &[&AccessClauses], stated: &AccessClauses) -> bool {
    let is_promised = |isolation| {
        applicable
            .iter()
            .copied()
            .chain([stated])
            .any(|clauses| clauses.isolated().contains(isolation))
    };

    let limits_are_covered = [AccessClauses::borrows, AccessClauses::writes].into_iter().all(|named| {
        let Some(required) = named(required) else {
            return true;
        };

        let covers = |declared: &[AccessPath]| {
            declared
                .iter()
                .all(|path| required.iter().any(|required| required.covers(path)))
        };

        applicable
            .iter()
            .copied()
            .filter_map(named)
            .chain(named(stated).filter(|_| applicable.first().is_none_or(|first| named(first).is_none())))
            .any(covers)
    });

    limits_are_covered && required.isolated().iter().all(is_promised)
}

#[cfg(test)]
mod tests {
    use bray_diagnostics::DiagnosticKind;

    use crate::test_support::compilation;

    #[test]
    fn unreachable_storage_projections_do_not_create_proof_cycles() {
        for (condition, valid) in [("false", true), ("true", false)] {
            let source = r#"
                trusted module app;

                struct Policy
                {
                    mut value: box i32;
                    nested: &box[Policy] i32;
                }

                impl Policy(Storage<i32>)
                {
                    trusted static func create(pos value: i32) -> Self { loop {} }

                    static func borrow(pos storage: &Self) -> &i32 executes(pure, total)
                    {
                        if CONDITION
                        {
                            let unused = match storage.nested
                            {
                                case box(inner) { yield inner; }
                            };
                        }

                        return match &storage.value
                        {
                            case box(inner) { yield &inner; }
                        };
                    }

                    static func borrow_mut(pos storage: &mut Self) -> &mut i32 executes(pure, total)
                    {
                        if CONDITION
                        {
                            let unused = match storage.nested
                            {
                                case box(inner) { yield inner; }
                            };
                        }

                        return match &mut storage.value
                        {
                            case box(mut inner) { yield &mut inner; }
                        };
                    }

                    trusted static func release(pos storage: Self) {}
                }
            "#
            .replace("CONDITION", condition);

            bray_testing::assert_error_free(compilation(&source).check_diagnostics(), valid, "");
        }
    }

    #[test]
    fn storage_projections_require_checked_pure_total_bodies() {
        for (contract, shared, mutable, valid) in [
            (
                "executes(pure, total)",
                "return &storage.value;",
                "return &mut storage.value;",
                true,
            ),
            ("", "return &storage.value;", "return &mut storage.value;", false),
            ("executes(pure)", "return &storage.value;", "return &mut storage.value;", false),
            ("executes(total)", "return &storage.value;", "return &mut storage.value;", false),
            (
                "when(storage.value == 0) { executes(pure, total) }",
                "return &storage.value;",
                "return &mut storage.value;",
                false,
            ),
            (
                "when(true) { executes(pure, total) }",
                "return &storage.value;",
                "return &mut storage.value;",
                true,
            ),
            (
                "executes(pure, total)",
                r#"panic("failure");"#,
                "return &mut storage.value;",
                false,
            ),
            ("executes(pure, total)", "return &storage.value;", "loop {}", false),
            (
                "executes(pure, total)",
                "return &storage.value;",
                "storage.value = 1; return &mut storage.value;",
                false,
            ),
        ] {
            let source = format!(
                r#"
                trusted module app;

                struct Policy {{ mut value: i32; }}

                impl Policy(Storage<i32>)
                {{
                    trusted static func create(pos value: i32) -> Self
                    {{ return Policy {{ value = value }}; }}

                    static func borrow(pos storage: &Self) -> &i32 {contract}
                    {{ {shared} }}

                    static func borrow_mut(pos storage: &mut Self) -> &mut i32 {contract}
                    {{ {mutable} }}

                    trusted static func release(pos storage: Self) {{}}
                }}

                func root(pos value: &box[Policy] i32) -> i32 executes(pure, total)
                {{
                    return match value {{ case box(inner) {{ yield inner; }} }};
                }}
            "#
            );

            bray_testing::assert_goal_state_diagnostic_outcome(
                compilation(&source).check_diagnostics(),
                (!valid).then_some(DiagnosticKind::CheckingExecutionGuaranteeNotProven),
                &source,
            );
        }
    }

    #[test]
    fn abstract_calls_use_only_declared_unconditional_trait_promises() {
        for (parameters, subject, constraint, promise, property, valid) in [
            ("", "Value", "", "executes(total)", "total", true),
            ("<T>", "T", "with(T: Readable)", "executes(total)", "total", true),
            ("<T>", "T", "with(T: Readable)", "", "total", false),
            ("", "view Readable", "", "executes(pure, total)", "pure", true),
            ("", "view Readable", "", "executes(pure, total)", "total", true),
            ("", "view Readable", "", "", "pure", false),
        ] {
            let source = r#"
                module app;
                trait Readable { func read() -> bool PROMISE; }
                struct Value {}
                impl Value(Readable)
                {
                    func read() -> bool executes(pure, total) { return true; }
                }
                func rootPARAMETERS(pos value: &SUBJECT) -> bool
                    CONSTRAINT
                    executes(PROPERTY)
                {
                    return value.read();
                }
            "#
            .replace("PARAMETERS", parameters)
            .replace("SUBJECT", subject)
            .replace("CONSTRAINT", constraint)
            .replace("PROMISE", promise)
            .replace("PROPERTY", property);

            let compilation = compilation(&source);

            bray_testing::assert_diagnostic_free(compilation.check_diagnostics(), valid, &source);

            if !valid {
                bray_testing::assert_goal_state_diagnostic_kind(
                    compilation.check_diagnostics(),
                    DiagnosticKind::CheckingExecutionGuaranteeNotProven,
                );
            }
        }
    }

    #[test]
    fn lifecycle_fulfillments_and_trait_defaults_keep_execution_obligations() {
        for (provided, valid) in [("executes(total)", true), ("", false)] {
            let source = r#"
                module app;
                struct Value { destruct() PROVIDED {} }
                trait Disposable { destruct() executes(total); }
                impl Value(Disposable) {}
            "#
            .replace("PROVIDED", provided);

            bray_testing::assert_diagnostic_free(compilation(&source).check_diagnostics(), valid, &source);
        }

        for (body, valid) in [("return true;", true), ("loop {}", false)] {
            let source = r#"
                module app;
                trait Readable { func read() -> bool executes(total) { BODY } }
                struct Value {}
                impl Value(Readable) {}
            "#
            .replace("BODY", body);

            bray_testing::assert_diagnostic_free(compilation(&source).check_diagnostics(), valid, &source);
        }
    }

    #[test]
    fn trait_guarded_postconditions_follow_completion_evidence() {
        for (post, body, valid) in [
            ("result", "true", true),
            ("!result", "false", false),
            ("result", "false", false),
            ("true", "true", false),
        ] {
            let source = r#"
                module app;
                trait Readable
                {
                    func read(pos flag: bool) -> bool
                        when(flag) { ensures(result) };
                }
                struct Value {}
                impl Value(Readable)
                {
                    func read(pos flag: bool) -> bool
                        when(flag) { ensures(POST) }
                    {
                        return BODY;
                    }
                }
            "#
            .replace("POST", post)
            .replace("BODY", body);

            bray_testing::assert_diagnostic_free(compilation(&source).check_diagnostics(), valid, &source);
        }
    }

    #[test]
    fn trait_fulfillments_cannot_invent_execution_properties() {
        for (provided, valid) in [
            ("executes(pure, total)", true),
            ("executes(total)", false),
            ("", false),
        ] {
            let source = r#"
                module app;

                trait Readable
                {
                    func read() -> bool
                        executes(pure, total);
                }

                struct Value {}

                impl Value(Readable)
                {
                    func read() -> bool
                        PROVIDED
                    {
                        return true;
                    }
                }
            "#
            .replace("PROVIDED", provided);

            let compilation = compilation(&source);
            let diagnostics = compilation.check_diagnostics();

            bray_testing::assert_diagnostic_free(diagnostics, valid, &source);

            if !valid {
                bray_testing::assert_goal_state_diagnostic_kind(
                    diagnostics,
                    DiagnosticKind::CheckingExecutionGuaranteeNotProven,
                );
            }
        }
    }

    #[test]
    fn trait_guard_implication_maps_the_fulfillment_inputs() {
        for (guard, valid) in [("true", true), ("flag", true), ("!flag", false)] {
            let source = r#"
                module app;

                trait Readable
                {
                    func read(pos flag: bool) -> bool
                        when(flag)
                        {
                            executes(total)
                        };
                }

                struct Value {}

                impl Value(Readable)
                {
                    func read(pos flag: bool) -> bool
                        when(GUARD)
                        {
                            executes(total)
                        }
                    {
                        return flag;
                    }
                }
            "#
            .replace("GUARD", guard);

            bray_testing::assert_diagnostic_free(compilation(&source).check_diagnostics(), valid, &source);
        }
    }
}
