//! Trait refinements: named trait applications with stronger contracts for some of their callable members.

use std::sync::Arc;

use bray_binder::{BindingQueryContext, BindingQueryError, SymbolQueryProvider};
use bray_bound_tree::BoundUnitKey;
use bray_source::SourceSpan;
use bray_symbols::{
    AccessClauses, AnySymbolId, CallableSignatureQuery, CallableSymbolId, CheckedConstraint, CheckedConstraintKind,
    ImplementationInstanceId, RefinedTraitApplicationQuery, SelfTypeContext, SemanticValueStore,
    SemanticValueStoreError, SymbolQueryRequest, TraitApplicationId, TraitCallableMemberSymbolId, TraitSymbolId,
    TypeData, TypeId,
};
use bray_syntax::{SourceSyntaxNode, TraitDeclarationSyntax};

use super::Compilation;
use crate::compilation::binder::{
    BindingQueryResult, CompilationBindingContext, binder_error, binding_query_error, with_declaration_root,
};
use crate::compilation::execution_guarantees::ContractComparison;
use crate::compilation::generic_constraint::KnownConditions;
use crate::compilation::implementation::FulfilledMember;
use crate::compilation::operation::{trait_declaration, view_member};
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

    let constants = context
        .compilation()
        .checked_constant_terms_for_occurrences(template.constant_expressions(), context.cancellation())
        .map_err(BindingQueryError::Upstream)?;

    Ok(bray_checker::resolve_trait_application_template(
        context.semantic_values(),
        template,
        constants.value(),
    ))
}

/// Returns where a trait of this package names the trait that it refines, or nothing when it is an ordinary trait.
pub(in crate::compilation) fn refined_trait_span(
    context: &CompilationBindingContext<'_>,
    refinement: TraitSymbolId,
) -> BindingQueryResult<Option<SourceSpan>> {
    with_declaration_root(context, refinement.into(), |root| {
        Ok(root
            .cast::<TraitDeclarationSyntax>()
            .and_then(|declaration| declaration.refined_trait_application())
            .map(|application| application.source().span(application.range())))
    })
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

/// Returns the refinement around a declaration, with the trait application that it refines.
pub(in crate::compilation) fn enclosing_refinement(
    context: &CompilationBindingContext<'_>,
    declaration: AnySymbolId,
) -> BindingQueryResult<Option<(TraitSymbolId, TraitApplicationId)>> {
    let Some(SelfTypeContext::Trait(refinement)) = context.symbols().enclosing_self_type_context(declaration) else {
        return Ok(None);
    };

    Ok(refined_trait_application(context, refinement)?.map(|refined| (refinement, refined)))
}

/// Returns the refinement around the declaration that `unit` belongs to, with the trait application that it refines.
pub(in crate::compilation) fn naming_refinement(
    context: &CompilationBindingContext<'_>,
    unit: &BoundUnitKey,
) -> BindingQueryResult<Option<(TraitSymbolId, TraitApplicationId)>> {
    match context.symbols().symbol_for_key(unit.declared_owner()) {
        Some(owner) => enclosing_refinement(context, owner),
        None => Ok(None),
    }
}

/// Writes a type that a member of the refined trait declares for use inside the refinement.
pub(in crate::compilation) fn type_inside_refinement(
    values: &SemanticValueStore,
    (refinement, refined): (TraitSymbolId, TraitApplicationId),
    ty: TypeId,
) -> Result<TypeId, SemanticValueStoreError> {
    let application = values.trait_application_data(refined);
    let subject = values.intern_type(TypeData::ContextualSelf(SelfTypeContext::Trait(refinement)))?;
    let ty = values.substitute_type(ty, application.substitution())?;

    values.substitute_contextual_self(ty, SelfTypeContext::Trait(application.definition()), subject)
}

/// Returns the type and the trait application of each constraint that `constraints` establish because they ask for trait
/// refinements: a type that meets a refinement implements the application that the refinement refines.
pub(in crate::compilation) fn refined_requirements(
    context: &CompilationBindingContext<'_>,
    constraints: &[CheckedConstraint],
) -> BindingQueryResult<Vec<(TypeId, TraitApplicationId)>> {
    let mut refined = Vec::new();

    for constraint in constraints {
        let Some((subject, application)) = constraint.trait_satisfaction_requirement() else {
            continue;
        };

        if let Some(application) = applied_refined_trait_application(context, application)? {
            refined.push((subject, application));
        }
    }

    Ok(refined)
}

impl Compilation {
    /// Whether a `when(...)` group of the built-in `declaration` promises `ensures(result matches ?_)` under static
    /// guards that hold for `implementation`. A guard of a built-in implementation for tuples holds when it holds
    /// for each element.
    fn guards_promise_present_result(
        &self,
        declaration: CallableSymbolId,
        implementation: ImplementationInstanceId,
        known: &[CheckedConstraintKind],
        cancellation: &CancellationToken,
    ) -> Result<bool, FactQueryError> {
        let binding_context = self.binding_context(cancellation)?;

        let known = KnownConditions::default().with_guards(known.iter().copied());

        let groups = crate::compilation::binder::present_result_guards(&binding_context, declaration.into_any())
            .map_err(binding_query_error)?;

        let values = self.semantic_value_store()?;
        let instance = values.implementation_instance_data(implementation);
        let substitutions = self.element_substitutions(instance.definition().into_any(), instance.substitution())?;

        for group in groups {
            let mut holds = true;

            for (_, condition) in &group {
                for substitution in &substitutions {
                    holds = holds && self.static_condition_holds(*condition, *substitution, &known, cancellation)?;
                }
            }

            if holds {
                return Ok(true);
            }
        }

        Ok(false)
    }
}

/// Returns the name of a callable member of a trait, unless its declaration is unfinished and has none.
fn trait_member_name(
    context: &CompilationBindingContext<'_>,
    member: TraitCallableMemberSymbolId,
) -> Result<Option<bray_symbols::SymbolName>, FactQueryError> {
    Ok(context.symbols().member_name(member.into()).cloned().or(context
        .imported_symbols()
        .map_err(binding_query_error)?
        .and_then(|symbols| symbols.member_name(member.into()).cloned())))
}

/// Returns the member of the refined trait that `member` restates, or `member` itself when it restates nothing: its
/// trait refines nothing, or the check of the refinement reports that the refined trait has no such member.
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

    let Some(name) = trait_member_name(context, member)? else {
        return Ok(member);
    };

    let definition = context.semantic_values().trait_application_data(refined).definition();

    match context
        .lookup_member(definition.into(), name.as_str())
        .map_err(binding_query_error)?
    {
        bray_symbols::MemberLookupResult::Found(AnySymbolId::TraitCallableMember(restated)) => Ok(restated),
        _ => Ok(member),
    }
}

/// Returns the member of the refined trait that `member` restates, for what speaks only of the inputs. A member that
/// restates nothing, or whose generic parameters don't line up, has none. The check of the refinement reports the latter.
pub(in crate::compilation) fn restated_from(
    context: &CompilationBindingContext<'_>,
    member: TraitCallableMemberSymbolId,
) -> BindingQueryResult<Option<FulfilledMember>> {
    let refined = refined_trait_member(context, member).map_err(binder_error)?;

    if refined == member {
        return Ok(None);
    }

    let Some(AnySymbolId::Trait(refinement)) = context.containing_symbol(member.into())? else {
        panic!("a restated member belongs to a trait refinement");
    };

    let application = refined_trait_application(context, refinement)?.expect("a refinement refines a trait");
    let values = context.semantic_values();
    let application = values.trait_application_data(application);

    // The check of the refinement rejects one that refines another refinement. Such refinements can form a cycle.
    if refined_trait_application(context, application.definition())?.is_some() {
        return Ok(None);
    }

    let own_self = values
        .intern_type(TypeData::ContextualSelf(SelfTypeContext::Trait(refinement)))
        .map_err(BindingQueryError::SemanticValue)?;

    FulfilledMember::of_inputs(context, refined.into(), member.into(), (own_self, application))
}

/// Returns the access clauses of a trait member, where one that a refinement restates without a `borrows(...)` or a
/// `writes(...)` clause has that of the member it restates.
pub(in crate::compilation) fn restated_access_clauses(
    context: &CompilationBindingContext<'_>,
    member: TraitCallableMemberSymbolId,
    clauses: AccessClauses,
) -> BindingQueryResult<AccessClauses> {
    if clauses.borrows().is_some() && clauses.writes().is_some() {
        return Ok(clauses);
    }

    let Some(related) = restated_from(context, member)? else {
        return Ok(clauses);
    };

    let refined =
        context.resolve_symbol_query(SymbolQueryRequest::<CallableSignatureQuery>::new(related.requirement()))?;

    let inherited = related.apply(context, refined.value().clauses())?;

    Ok(clauses.with_entries(
        clauses.borrows().or(inherited.borrows()).map(Arc::from),
        clauses.writes().or(inherited.writes()).map(Arc::from),
        clauses.required().iter().cloned(),
        clauses.isolated().iter().cloned(),
    ))
}

/// The methods of a trait view.
pub(in crate::compilation) struct ViewedTrait {
    /// The trait application that the values of the view implement: what the view names, or what the refinement that it
    /// names refines. The table of the view has a slot for each callable member of this trait.
    pub(in crate::compilation) implemented: TraitApplicationId,
    /// The methods, by slot.
    pub(in crate::compilation) methods: Vec<ViewedMethod>,
}

impl ViewedTrait {
    /// Returns the slot of the default value of a method's parameter. These slots follow those of the methods, with one for
    /// each parameter in declaration order.
    pub(in crate::compilation) fn default_slot(
        &self,
        context: &CompilationBindingContext<'_>,
        method: usize,
        parameter: u32,
    ) -> Result<bray_symbols::SymbolOrdinal, FactQueryError> {
        let mut slot = self.methods.len();

        for prior in &self.methods[..method] {
            slot += view_member(context, prior.followed)?.parameters().len();
        }

        let slot = u32::try_from(slot)
            .ok()
            .and_then(|slot| slot.checked_add(parameter))
            .expect("view default ordinal fits its declaration table");

        Ok(bray_symbols::SymbolOrdinal::new(slot))
    }
}

/// A method of a trait view.
pub(in crate::compilation) struct ViewedMethod {
    /// The member of the implemented trait.
    pub(in crate::compilation) member: TraitCallableMemberSymbolId,
    /// The declaration whose contract a call follows: what a refinement restates for the member, or the member itself.
    pub(in crate::compilation) followed: TraitCallableMemberSymbolId,
    /// The application of the trait that declares `followed`.
    pub(in crate::compilation) application: TraitApplicationId,
}

/// Returns the methods of a view of `application`.
pub(in crate::compilation) fn viewed_trait(
    context: &CompilationBindingContext<'_>,
    application: TraitApplicationId,
) -> Result<ViewedTrait, FactQueryError> {
    let values = context.semantic_values();
    let refined = applied_refined_trait_application(context, application).map_err(binding_query_error)?;
    let implemented = refined.unwrap_or(application);
    let declaration = trait_declaration(context, values.trait_application_data(implemented).definition())?;
    let refinement = refined.map(|_| values.trait_application_data(application).definition());

    let methods = declaration
        .callable_members()
        .iter()
        .map(|&member| {
            let restated = match refinement {
                Some(refinement) => restated_trait_member(context, refinement, member)?,
                None => None,
            };

            Ok(match restated {
                Some(followed) => ViewedMethod { member, followed, application },
                None => ViewedMethod { member, followed: member, application: implemented },
            })
        })
        .collect::<Result<_, FactQueryError>>()?;

    Ok(ViewedTrait { implemented, methods })
}

/// Returns the declaration that restates `member` in `refinement`, or nothing when the refinement leaves it as it is.
pub(in crate::compilation) fn restated_trait_member(
    context: &CompilationBindingContext<'_>,
    refinement: TraitSymbolId,
    member: TraitCallableMemberSymbolId,
) -> Result<Option<TraitCallableMemberSymbolId>, FactQueryError> {
    let Some(name) = trait_member_name(context, member)? else {
        return Ok(None);
    };

    Ok(
        match context
            .lookup_member(refinement.into(), name.as_str())
            .map_err(binding_query_error)?
        {
            bray_symbols::MemberLookupResult::Found(AnySymbolId::TraitCallableMember(restated)) => Some(restated),
            _ => None,
        },
    )
}

impl Compilation {
    /// Whether the declarations of `implementation`, which `subject` selects for the refined application,
    /// promise at least what the applied refinement `refinement` restates. Only declarations count, never bodies.
    pub(in crate::compilation) fn implementation_meets_refinement(
        &self,
        (subject, refinement): (TypeId, TraitApplicationId),
        implementation: ImplementationInstanceId,
        known: &[CheckedConstraintKind],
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
                bray_symbols::MemberLookupResult::Found(AnySymbolId::TraitCallableMember(member)) => member,
                // The check of the refinement reports a member that restates nothing.
                _ => continue,
            };

            // The implementation's own declaration of the member, or the trait member's default.
            let declaration = match binding_context
                .lookup_member(implementation.into_any(), name.as_str())
                .map_err(binding_query_error)?
            {
                bray_symbols::MemberLookupResult::Found(found) => found,
                _ => member.into(),
            };

            let restated = (subject, refinement, restated.into());

            if !self.declaration_promises_restated(
                restated,
                (member.into(), declaration),
                instance,
                known,
                cancellation,
            )? {
                return Ok(false);
            }
        }

        Ok(true)
    }

    /// Whether `declaration`, which fulfills the trait member `member` in `implementation`, promises what `restated`
    /// restates for it in a refinement that the subject meets.
    fn declaration_promises_restated(
        &self,
        (subject, refinement, restated): (TypeId, TraitApplicationId, CallableSymbolId),
        (member, declaration): (CallableSymbolId, AnySymbolId),
        implementation: ImplementationInstanceId,
        known: &[CheckedConstraintKind],
        cancellation: &CancellationToken,
    ) -> Result<bool, FactQueryError> {
        let declaration =
            CallableSymbolId::try_from_any(declaration).expect("a callable trait member has callable fulfillments");

        let binding_context = self.binding_context(cancellation)?;

        let member_signature = binding_context
            .resolve_symbol_query(SymbolQueryRequest::<CallableSignatureQuery>::new(member))
            .map_err(binding_query_error)?;

        let values = self.semantic_value_store()?;

        let implemented = values.trait_application_data(
            crate::compilation::implementation::implementation_instance_requirement(&binding_context, implementation)?
                .trait_application(),
        );

        let presents =
            |callable| crate::compilation::implementation::presents_optional_trait_result(&binding_context, callable);

        // A restated result `T` where the trait member returns `T?` promises a value at every normal completion.
        let needs_present_result = presents(restated)? && !presents(declaration)?;

        // The clauses of a built-in declaration have no units, so its conditions can't be compared.
        let is_built_in = matches!(
            self.symbol_graph()?.symbol_origin(declaration.into_any()),
            Some(bray_symbols::SymbolOrigin::CompilerKnown | bray_symbols::SymbolOrigin::CompilerProvided)
        );

        if needs_present_result
            && is_built_in
            && !self.guards_promise_present_result(declaration, implementation, known, cancellation)?
        {
            return Ok(false);
        }

        let fulfilled = FulfilledMember::of_application(
            &binding_context,
            restated,
            declaration,
            (subject, values.trait_application_data(refinement)),
        )
        .map_err(binding_query_error)?;

        let implemented_member =
            FulfilledMember::of_application(&binding_context, member, declaration, (subject, implemented))
                .map_err(binding_query_error)?;

        let stated = match &implemented_member {
            Some(implemented) => implemented
                .apply(&binding_context, member_signature.value().clauses())
                .map_err(binding_query_error)?,
            None => member_signature.value().clauses().clone(),
        };

        let stated = self.normalized_clauses(&stated, cancellation)?;

        // The trait member's default is about the trait's parameters, not about those of the implementation.
        let provided = if declaration == member {
            implemented_member
        } else {
            Some(FulfilledMember::of_instance(
                &binding_context,
                declaration,
                implementation,
                subject,
            ))
        };

        let comparison = ContractComparison {
            member: fulfilled.as_ref(),
            instance: provided.as_ref(),
            known,
            stated: Some(&stated),
            needs_present_result: needs_present_result && !is_built_in,
            restated: false,
        };

        let execution =
            self.execution_contract_conformance(restated.into_any(), declaration.into_any(), comparison, cancellation)?;

        Ok(*execution.value())
    }
}
