use std::collections::{BTreeMap, BTreeSet};

use bray_binder::SymbolQueryProvider;
use bray_bound_tree::BoundReferenceTarget;
use bray_checker::{
    ExecutionCondition, ExecutionObligation, execution_condition_follows, remap_execution_condition_inputs,
};
use bray_diagnostics::{DiagnosticBag, DiagnosticResult};
use bray_symbols::{
    AccessClauses, AccessPath, AnySymbolId, CallableDefinitionId, CallableSignatureQuery, CallableSymbolId,
    CheckedConstraintKind, GenericSubstitutionId, ProofOutcome, SymbolQueryRequest, TypeId,
};

use crate::compilation::Compilation;
use crate::compilation::binder::binding_query_error;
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
    /// Whether the declaration is the member of a trait refinement that restates the trait member. It has no body.
    pub(in crate::compilation) restated: bool,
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
            self.conformance_execution_domains(requirement, comparison.member, false, compares_clauses, cancellation)?;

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
            comparison.restated,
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
                if self.conditions_are_implied(
                    &candidate.entry,
                    &domain.entry,
                    inputs.value(),
                    comparison.known,
                    cancellation,
                )? && self.conditions_follow(&candidate.conditions, &given, comparison, cancellation)?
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

            if !self.conditions_are_implied(
                present_result.as_slice(),
                &postconditions,
                &identity,
                comparison.known,
                cancellation,
            )? {
                valid = false;
            }

            let mut missing_posts = Vec::new();

            for (condition, clause) in &domain.postconditions {
                if !self.conditions_are_implied(
                    std::slice::from_ref(condition),
                    &postconditions,
                    &identity,
                    comparison.known,
                    cancellation,
                )? {
                    missing_posts.push(ExecutionObligation::Postcondition(*clause));
                }
            }

            for obligation in missing_properties.chain(missing_posts) {
                valid = false;

                if let Some(source) = source {
                    diagnostics.add(super::super::failure::hinted_guarantee_diagnostic(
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
    /// the constants, the predicates and the functions of traits mean on the types that both name counts too, where
    /// `constraints` hold.
    fn conditions_are_implied(
        &self,
        conditions: &[ExecutionCondition],
        assumptions: &[ExecutionCondition],
        inputs: &BTreeMap<BoundReferenceTarget, BoundReferenceTarget>,
        constraints: &[CheckedConstraintKind],
        cancellation: &CancellationToken,
    ) -> Result<bool, FactQueryError> {
        for condition in conditions {
            let condition = remap_execution_condition_inputs(condition, inputs);

            if execution_condition_follows(&condition, assumptions) {
                continue;
            }

            let mut known = assumptions.to_vec();

            known.push(condition.clone());

            let facts = self.named_facts(&known, constraints, cancellation)?;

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
