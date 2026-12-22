//! Trait refinements: named trait applications with stronger contracts for some of their callable members.

use std::collections::BTreeMap;

use bray_binder::{BindingQueryContext, BindingQueryError, SymbolQueryProvider};
use bray_symbols::{
    AccessClauses, AnySymbolId, CallableSignatureQuery, CallableSymbolId, CheckedConstraint, CheckedConstraintKind,
    ExactSymbolId, ImplementationInstanceId, RefinedTraitApplicationQuery, SymbolOrdinal, SymbolQueryRequest,
    TraitApplicationId, TraitCallableMemberSymbolId, TraitSymbolId,
};

use super::Compilation;
use crate::compilation::binder::{BindingQueryResult, CompilationBindingContext, binding_query_error};
use crate::fact::{CancellationToken, FactQueryError};

/// Returns the trait application that `refinement` refines, or nothing when it is an ordinary trait.
pub(in crate::compilation) fn refined_trait_application(
    context: &CompilationBindingContext<'_>,
    refinement: TraitSymbolId,
) -> BindingQueryResult<Option<TraitApplicationId>> {
    let template = context.resolve_symbol_query(SymbolQueryRequest::<RefinedTraitApplicationQuery>::new(refinement))?;

    let Some(template) = template.value() else {
        return Ok(None);
    };

    let mut terms = BTreeMap::new();

    for occurrence in template.constant_expressions() {
        let result = context
            .compilation()
            .embedded_constant_term_with_cancellation(occurrence, context.cancellation())
            .map_err(BindingQueryError::Upstream)?;

        terms.insert(occurrence.key(), *result.value());
    }

    let constants = bray_checker::CheckedConstantTerms::try_from_terms(terms)
        .unwrap_or_else(|cause| panic!("checked constant terms must have unique occurrences: {cause:?}"));

    Ok(bray_checker::resolve_trait_application_template(
        context.semantic_values(),
        template,
        &constants,
    ))
}

/// Returns the refined application of an applied trait refinement, or nothing when `application` names an ordinary
/// trait.
pub(in crate::compilation) fn applied_refined_trait_application(
    context: &CompilationBindingContext<'_>,
    application: TraitApplicationId,
) -> BindingQueryResult<Option<TraitApplicationId>> {
    let values = context.semantic_values();
    let data = values.trait_application_data(application);

    let Some(refined) = refined_trait_application(context, data.definition())? else {
        return Ok(None);
    };

    values
        .substitute_trait_application(refined, data.substitution())
        .map(Some)
        .map_err(|error| BindingQueryError::Upstream(crate::fact::FactQueryError::SemanticValueStore(error)))
}

/// Returns the constraints that `constraints` establish because they ask for trait refinements: a type that meets a
/// refinement implements the application that the refinement refines.
///
/// The established constraints take ordinals from `first_ordinal` on, after every declared constraint.
pub(in crate::compilation) fn refined_constraints(
    context: &CompilationBindingContext<'_>,
    constraints: &[CheckedConstraint],
    first_ordinal: u32,
) -> BindingQueryResult<Vec<CheckedConstraint>> {
    let mut refined = Vec::new();

    for constraint in constraints {
        let CheckedConstraintKind::TraitSatisfaction { subject, application } = constraint.kind() else {
            continue;
        };

        let Some(application) = applied_refined_trait_application(context, application)? else {
            continue;
        };

        let ordinal = first_ordinal
            .checked_add(u32::try_from(refined.len()).expect("a declaration has fewer than 2^32 constraints"))
            .expect("a declaration has fewer than 2^32 constraints");

        refined.push(CheckedConstraint::trait_satisfaction(
            SymbolOrdinal::new(ordinal),
            subject,
            application,
        ));
    }

    Ok(refined)
}

impl Compilation {
    /// Whether a `when(...)` group of `declaration` promises `ensures(result matches ?_)` under static guards that hold
    /// for `implementation`. A guard of a built-in implementation for tuples holds when it holds for each element.
    fn guards_promise_present_result(
        &self,
        declaration: CallableSymbolId,
        implementation: ImplementationInstanceId,
        cancellation: &CancellationToken,
    ) -> Result<bool, FactQueryError> {
        let binding_context = self.binding_context(cancellation)?;

        let groups = crate::compilation::binder::present_result_guards(&binding_context, declaration)
            .map_err(binding_query_error)?;

        let values = self.semantic_value_store()?;
        let instance = values.implementation_instance_data(implementation);
        let substitutions = self.element_substitutions(instance.definition().into_any(), instance.substitution())?;

        for group in groups {
            let mut holds = true;

            for (subject, application) in &group {
                for substitution in &substitutions {
                    holds = holds && self.trait_condition_holds(subject, application, *substitution, cancellation)?;
                }
            }

            if holds {
                return Ok(true);
            }
        }

        Ok(false)
    }
}

/// Returns the name of a callable member of a trait.
pub(in crate::compilation) fn trait_member_name(
    context: &CompilationBindingContext<'_>,
    member: TraitCallableMemberSymbolId,
) -> Result<bray_symbols::SymbolName, FactQueryError> {
    Ok(context
        .symbols()
        .member_name(member.into())
        .cloned()
        .or(context
            .imported_symbols()
            .map_err(binding_query_error)?
            .and_then(|symbols| symbols.member_name(member.into()).cloned()))
        .expect("a trait callable member has a name"))
}

/// Returns the member of the refined trait that `member` restates, or `member` itself when its trait refines nothing.
pub(in crate::compilation) fn refined_trait_member(
    context: &CompilationBindingContext<'_>,
    member: TraitCallableMemberSymbolId,
) -> Result<TraitCallableMemberSymbolId, FactQueryError> {
    let owner = context
        .containing_symbol(member.into())
        .map_err(binding_query_error)?
        .and_then(|owner| match owner {
            AnySymbolId::Trait(owner) => Some(owner),
            _ => None,
        })
        .expect("a trait callable member belongs to a trait");

    let Some(refined) = refined_trait_application(context, owner).map_err(binding_query_error)? else {
        return Ok(member);
    };

    let name = trait_member_name(context, member)?;

    let definition = context.semantic_values().trait_application_data(refined).definition();

    match context
        .lookup_member(definition.into(), name.as_str())
        .map_err(binding_query_error)?
    {
        bray_symbols::MemberLookupResult::Found(found) => Ok(TraitCallableMemberSymbolId::try_from_any(found)
            .expect("a restated member restates a callable member of the refined trait")),
        _ => panic!("a restated member restates a member of the refined trait"),
    }
}

impl Compilation {
    /// Whether the declarations of `implementation`, the implementation that a type selects for the refined application,
    /// promise at least what the applied refinement `refinement` restates. Only declarations count, never bodies.
    pub(in crate::compilation) fn implementation_meets_refinement(
        &self,
        refinement: TraitApplicationId,
        implementation: ImplementationInstanceId,
        cancellation: &CancellationToken,
    ) -> Result<bool, FactQueryError> {
        let symbols = self.symbol_graph()?;
        let values = self.semantic_value_store()?;
        let imported = self.imported_symbol_skeleton_result_with_cancellation(cancellation)?;
        let imported = imported.value().as_deref();

        let definition = values.trait_application_data(refinement).definition();

        let restated = symbols
            .trait_symbol(definition)
            .or_else(|| imported.and_then(|symbols| symbols.trait_symbol(definition)))
            .expect("an applied trait refinement retains its trait record")
            .callable_members()
            .to_vec();

        let instance = implementation;
        let implementation = values.implementation_instance_data(implementation).definition();
        let binding_context = self.binding_context(cancellation)?;

        let refined = crate::compilation::trait_refinement::refined_trait_application(&binding_context, definition)
            .map_err(binding_query_error)?
            .expect("an applied trait refinement refines a trait application");

        let refined_trait = values.trait_application_data(refined).definition();

        for restated in restated {
            let name = symbols
                .member_name(restated.into())
                .or_else(|| imported.and_then(|symbols| symbols.member_name(restated.into())))
                .cloned()
                .expect("a restated member has a name");

            let member = match binding_context
                .lookup_member(refined_trait.into(), name.as_str())
                .map_err(binding_query_error)?
            {
                bray_symbols::MemberLookupResult::Found(found) => found,
                _ => panic!("a checked restated member restates a member of the refined trait"),
            };

            // The implementation's own declaration of the member, or the trait member's default.
            let declaration = match binding_context
                .lookup_member(implementation.into_any(), name.as_str())
                .map_err(binding_query_error)?
            {
                bray_symbols::MemberLookupResult::Found(found) => found,
                _ => member,
            };

            let member = CallableSymbolId::try_from_any(member).expect("a restated member restates a callable member");

            if !self.declaration_promises_restated(restated.into(), member, declaration, instance, cancellation)? {
                return Ok(false);
            }
        }

        Ok(true)
    }

    /// Whether `declaration`, which fulfills the trait member `member` in `implementation`, promises what `restated`
    /// restates for it.
    fn declaration_promises_restated(
        &self,
        restated: CallableSymbolId,
        member: CallableSymbolId,
        declaration: AnySymbolId,
        implementation: ImplementationInstanceId,
        cancellation: &CancellationToken,
    ) -> Result<bool, FactQueryError> {
        let declaration =
            CallableSymbolId::try_from_any(declaration).expect("a callable trait member has callable fulfillments");

        let binding_context = self.binding_context(cancellation)?;

        let signature = |callable: CallableSymbolId| {
            binding_context
                .resolve_symbol_query(SymbolQueryRequest::<CallableSignatureQuery>::new(callable))
                .map_err(binding_query_error)
        };

        let restated_signature = signature(restated)?;
        let member_signature = signature(member)?;
        let declaration_signature = signature(declaration)?;

        let values = self.semantic_value_store()?;

        // A restated result `T` where the trait member returns `T?` promises a value at every normal completion.
        if crate::compilation::implementation::is_nullable_template(values, member_signature.value().result())
            && !crate::compilation::implementation::is_nullable_template(values, restated_signature.value().result())
            && crate::compilation::implementation::is_nullable_template(values, declaration_signature.value().result())
            && !self.guards_promise_present_result(declaration, implementation, cancellation)?
        {
            return Ok(false);
        }

        // A `when(...)` group of a declaration with a body counts where its static guards hold for the implementation.
        // A built-in declaration's guards are decided for each element of a tuple above.
        let substitution = values.implementation_instance_data(implementation).substitution();
        let mut holding = Vec::new();

        let groups =
            if self.symbol_graph()?.symbol_origin(declaration.into_any()) == Some(bray_symbols::SymbolOrigin::Source) {
                crate::compilation::binder::static_guard_groups(&binding_context, declaration)
                    .map_err(binding_query_error)?
            } else {
                Vec::new()
            };

        for chain in groups {
            let mut holds = true;

            for &(_, subject, application) in &chain {
                holds =
                    holds && self.resolved_trait_condition_holds(subject, application, substitution, cancellation)?;
            }

            if holds {
                holding.push(chain.last().expect("a guarded group is on its own way").0);
            }
        }

        // What a result can borrow and what a call can change narrow from the trait member to the restated member.
        for named in [AccessClauses::borrows, AccessClauses::writes] {
            let Some(restated) = named(restated_signature.value().clauses()) else {
                continue;
            };

            let covered = |declared: &AccessClauses| {
                named(declared)
                    .or_else(|| named(member_signature.value().clauses()))
                    .is_some_and(|declared| {
                        declared
                            .iter()
                            .all(|path| restated.iter().any(|restated| restated.covers(path)))
                    })
            };

            let mut promised = covered(declaration_signature.value().clauses());

            for group in &holding {
                if promised {
                    break;
                }

                let clauses = crate::compilation::binder::guarded_access_clauses(&binding_context, declaration, *group)
                    .map_err(binding_query_error)?;

                promised = covered(&clauses);
            }

            if !promised {
                return Ok(false);
            }
        }

        let execution =
            self.execution_contract_conformance(restated.into_any(), declaration.into_any(), &holding, cancellation)?;

        Ok(*execution.value())
    }
}
