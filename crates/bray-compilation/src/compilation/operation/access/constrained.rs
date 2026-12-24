use bray_binder::BindingQueryContext;
use bray_symbols::{
    AnySymbolId, CallableSymbolId, CheckedConstraintKind, ExactSymbolId, GenericOwnerId, ImplementationRequirementKey,
    MemberLookupResult, SelfTypeContext, SymbolName, TraitApplicationId, TraitCallableMemberSymbolId, TypeData, TypeId,
};

use bray_bound_tree::{BoundExpression, BoundExpressionId, MemberTarget, SelectedOperation};
use bray_diagnostics::DiagnosticBag;
use bray_lowering::TraitMemberCall;

use crate::compilation::Compilation;
use crate::compilation::binder::{CompilationBindingContext, binding_query_error, visible_generic_parameters};
use crate::compilation::implementation::{
    callable_instance, instantiate_implementation_member, presents_optional_trait_result,
};
use crate::compilation::substitution::identity_substitution;
use crate::compilation::trait_refinement::{
    applied_refined_trait_application, refined_trait_application, refined_trait_member, restated_trait_member,
};
use crate::compilation::{SemanticQueryViolation, SemanticSymbolCategory};
use crate::fact::FactQueryError;

use super::super::model::OperationSite;
use super::super::model::SemanticResolution;
use super::super::query::symbol_contract_failure;
use super::super::signature::{
    member_callable_signature, normalize_callable_type_equalities, substitute_callable_self,
};

impl Compilation {
    /// Selects a member of a type that only the surrounding declarations describe, such as a type parameter.
    pub(super) fn resolve_abstract_member_operation(
        &self,
        site: &OperationSite<'_, '_>,
        semantics: &bray_bound_tree::CheckedExpressionSemantics,
        receiver: BoundExpressionId,
        receiver_type: TypeId,
        name: &SymbolName,
        diagnostics: &mut DiagnosticBag,
    ) -> Result<Option<SemanticResolution>, FactQueryError> {
        let data = site.binding_context.semantic_values().type_data(receiver_type);

        if let TypeData::ContextualSelf(SelfTypeContext::Trait(definition)) = *data {
            let previous_diagnostics = diagnostics.len();

            let resolution = self.resolve_trait_default_body_member_operation(
                site,
                receiver_type,
                definition,
                name.as_str(),
                diagnostics,
            )?;

            if resolution.is_some() || diagnostics.len() != previous_diagnostics {
                return Ok(resolution);
            }
        }

        // A constraint can say what a type parameter implements, and which other traits `Self` implements.
        self.resolve_constrained_member_operation(site, semantics, receiver, receiver_type, name, diagnostics)
    }

    fn resolve_trait_default_body_member_operation(
        &self,
        site: &OperationSite<'_, '_>,
        receiver_type: TypeId,
        trait_definition: bray_symbols::TraitSymbolId,
        name: &str,
        diagnostics: &mut DiagnosticBag,
    ) -> Result<Option<SemanticResolution>, FactQueryError> {
        let binding_context = site.binding_context;
        let unit = site.unit;
        let expression = site.expression;

        let owner = GenericOwnerId::try_new(trait_definition.into()).ok_or_else(|| {
            symbol_contract_failure(
                trait_definition.into(),
                SemanticQueryViolation::UnexpectedSymbolKind {
                    expected: SemanticSymbolCategory::GenericOwner,
                    actual: trait_definition.kind(),
                },
            )
        })?;

        let parameters = visible_generic_parameters(binding_context.symbols(), trait_definition.into());

        let substitution = identity_substitution(binding_context.semantic_values(), owner, &parameters)?;

        let application = binding_context
            .semantic_values()
            .intern_trait_application(bray_symbols::TraitApplicationData::new(trait_definition, substitution))
            .map_err(FactQueryError::SemanticValueStore)?;

        let own = binding_context
            .lookup_member(trait_definition.into(), name)
            .map_err(binding_query_error)?;

        // Inside a refinement, a name that it doesn't restate means what it means in the refined trait.
        let (application, found) = match own {
            MemberLookupResult::NotFound => {
                let Some(refined) =
                    refined_trait_application(binding_context, trait_definition).map_err(binding_query_error)?
                else {
                    return Ok(None);
                };

                let definition = binding_context.semantic_values().trait_application_data(refined).definition();

                let member = binding_context
                    .lookup_member(definition.into(), name)
                    .map_err(binding_query_error)?;

                (refined, member)
            }
            own => (application, own),
        };

        let MemberLookupResult::Found(member) = found else {
            return Ok(None);
        };

        let application_data = binding_context.semantic_values().trait_application_data(application);

        if !bray_binder::check_member_access(
            binding_context,
            unit.view(),
            expression.into(),
            application_data.definition().into(),
            member,
            diagnostics,
        )
        .map_err(binding_query_error)?
        {
            return Ok(None);
        }

        if let AnySymbolId::TraitConstantMember(member) = member {
            let Some(BoundExpression::MemberAccess(access)) = unit.view().expression(expression) else {
                unreachable!("default member lookup receives a member access");
            };

            if !unit.view().is_compile_time_qualifier(access.receiver(), None) {
                return Ok(None);
            }

            let Some(target) = self.resolve_constant_member(
                binding_context,
                member.into(),
                application_data.substitution(),
                diagnostics,
            )?
            else {
                return Ok(None);
            };

            let term = binding_context
                .semantic_values()
                .intern_constant_term(bray_symbols::ConstantTermData::TraitConstant {
                    requirement: bray_symbols::ImplementationRequirementKey::new(receiver_type, application),
                    member,
                })
                .map_err(FactQueryError::SemanticValueStore)?;

            let ty = target.result_type().expect("a selected constant has a type");
            let target = MemberTarget::new(member.into(), ty, []).with_constant_reference(term);

            return Ok(Some(SemanticResolution::new(
                expression,
                ty,
                [],
                Some(SelectedOperation::Member(target)),
            )));
        }

        let Some(member) = TraitCallableMemberSymbolId::try_from_any(member) else {
            return Ok(None);
        };

        self.resolve_constrained_trait_member_operation(site, receiver_type, application, member, &[], diagnostics)
    }

    pub(super) fn resolve_constrained_member_operation(
        &self,
        site: &OperationSite<'_, '_>,
        semantics: &bray_bound_tree::CheckedExpressionSemantics,
        receiver: BoundExpressionId,
        receiver_type: TypeId,
        name: &SymbolName,
        diagnostics: &mut DiagnosticBag,
    ) -> Result<Option<SemanticResolution>, FactQueryError> {
        let binding_context = site.binding_context;
        let unit = site.unit;
        let expression = site.expression;

        let constraints = super::super::constraint::unit_generic_constraints(binding_context, unit.key(), diagnostics)?;

        let requirements = constraints
            .iter()
            .filter_map(|constraint| match constraint.kind() {
                CheckedConstraintKind::TraitSatisfaction { subject, application } if subject == receiver_type => {
                    Some(application)
                }
                _ => None,
            })
            .collect::<Vec<_>>();

        // A constant belongs to the type, so a value can't select it.
        let selects_constants = unit.view().is_compile_time_qualifier(receiver, Some(semantics.selections()));

        let mut matches = Vec::new();
        let mut inaccessible = DiagnosticBag::new();

        for application in requirements {
            let application_data = binding_context.semantic_values().trait_application_data(application);

            let MemberLookupResult::Found(member) = binding_context
                .lookup_member(application_data.definition().into(), name.as_str())
                .map_err(binding_query_error)?
            else {
                continue;
            };

            if TraitCallableMemberSymbolId::try_from_any(member).is_none()
                && !(selects_constants && matches!(member, AnySymbolId::TraitConstantMember(_)))
            {
                continue;
            }

            if !bray_binder::check_member_access(
                binding_context,
                unit.view(),
                expression.into(),
                application_data.definition().into(),
                member,
                &mut inaccessible,
            )
            .map_err(binding_query_error)?
            {
                continue;
            }

            matches.push((application, member));
        }

        if matches.is_empty() {
            *diagnostics = diagnostics.merged(&inaccessible);
        }

        let Some((application, member)) = narrowest_match(binding_context, &matches)? else {
            return Ok(None);
        };

        let member = match member {
            AnySymbolId::TraitConstantMember(member) => {
                return self.resolve_trait_constant_member_operation(
                    site,
                    receiver_type,
                    application,
                    member,
                    name,
                    diagnostics,
                );
            }
            member => TraitCallableMemberSymbolId::try_from_any(member)
                .expect("selected trait members are constants or callables"),
        };

        self.resolve_constrained_trait_member_operation(
            site,
            receiver_type,
            application,
            member,
            &constraints,
            diagnostics,
        )
    }

    pub(in crate::compilation::operation) fn resolve_constrained_trait_member_operation(
        &self,
        site: &OperationSite<'_, '_>,
        subject_type: TypeId,
        application: TraitApplicationId,
        member: TraitCallableMemberSymbolId,
        constraints: &[bray_symbols::CheckedConstraint],
        diagnostics: &mut DiagnosticBag,
    ) -> Result<Option<SemanticResolution>, FactQueryError> {
        let binding_context = site.binding_context;
        let expression = site.expression;

        let requirement = ImplementationRequirementKey::new(subject_type, application);
        let application = binding_context.semantic_values().trait_application_data(application);

        let callable =
            self.resolve_callable_signature(binding_context, member.into(), [application.substitution()], diagnostics)?;

        let Some(mut callable) = callable else {
            return Ok(None);
        };

        callable.template =
            self.bind_trait_callable_member_template(site, member.into(), application.substitution(), diagnostics)?;

        let trait_context = SelfTypeContext::Trait(application.definition());

        let signature = substitute_callable_self(binding_context, callable.signature, trait_context, subject_type)?;

        let signature = normalize_callable_type_equalities(binding_context, signature, constraints, diagnostics)?;

        let result_type = signature.callable_type();
        let defaults = self.resolve_callable_defaults(binding_context, &signature, diagnostics)?;

        let signature = member_callable_signature(signature, subject_type);

        let mut target = MemberTarget::new(member.into(), result_type, [])
            .with_callable(callable.instance, signature, defaults)
            .with_trait_dispatch(requirement);

        if let Some(template) = callable.template {
            target = target.with_callable_template(template);
        }

        Ok(Some(SemanticResolution::new(
            expression,
            result_type,
            [],
            Some(SelectedOperation::Member(target)),
        )))
    }
}

/// Returns the member that a call selects among the members with its name that the constraints of its receiver provide,
/// or nothing when they belong to different traits.
///
/// A trait refinement restates the member of the application that it refines. The call follows all of the refinements, so
/// it selects the member whose result is present, when there is one, and then one that a refinement restates. The check of
/// the body adds what the others promise.
fn narrowest_match(
    context: &CompilationBindingContext<'_>,
    matches: &[(TraitApplicationId, AnySymbolId)],
) -> Result<Option<(TraitApplicationId, AnySymbolId)>, FactQueryError> {
    let mut refined = None;
    let mut narrowest = None;

    for &(application, member) in matches {
        let refinement = applied_refined_trait_application(context, application).map_err(binding_query_error)?;
        let provided = refinement.unwrap_or(application);

        if *refined.get_or_insert(provided) != provided {
            return Ok(None);
        }

        let rank = match CallableSymbolId::try_from_any(member).filter(|_| matches.len() > 1) {
            Some(callable) => (!presents_optional_trait_result(context, callable)?, refinement.is_none()),
            None => (false, false),
        };

        if narrowest.as_ref().is_none_or(|(least, _)| rank < *least) {
            narrowest = Some((rank, (application, member)));
        }
    }

    Ok(narrowest.map(|(_, selected)| selected))
}

/// Returns the members of trait refinements that a call of a trait member for a generic type follows: what each refinement
/// restates that a constraint states. There are none when no refinement restates the member.
pub(in crate::compilation) fn restated_calls(
    context: &CompilationBindingContext<'_>,
    constraints: &[bray_symbols::CheckedConstraint],
    called: TraitMemberCall,
) -> Result<Vec<TraitMemberCall>, FactQueryError> {
    let TraitMemberCall { dispatch, member } = called;

    let CallableSymbolId::TraitMember(declaration) = member.definition().callable_symbol() else {
        panic!("a generic type selects the implementation of a trait member: {member:?}");
    };

    // A call by name can select the member of a refinement itself.
    let declaration = refined_trait_member(context, declaration)?;

    let refined = applied_refined_trait_application(context, dispatch.trait_application())
        .map_err(binding_query_error)?
        .unwrap_or(dispatch.trait_application());

    let mut followed = Vec::new();

    for constraint in constraints {
        let CheckedConstraintKind::TraitSatisfaction { subject, application } = constraint.kind() else {
            continue;
        };

        if subject != dispatch.subject()
            || applied_refined_trait_application(context, application).map_err(binding_query_error)? != Some(refined)
        {
            continue;
        }

        let refinement = context.semantic_values().trait_application_data(application);

        let Some(restated) = restated_trait_member(context, refinement.definition(), declaration)? else {
            continue;
        };

        let restated = callable_instance(context.semantic_values(), restated.into(), [refinement.substitution()])?;

        let call = TraitMemberCall {
            dispatch: ImplementationRequirementKey::new(subject, application),
            member: instantiate_implementation_member(context, restated, member)?,
        };

        if !followed.contains(&call) {
            followed.push(call);
        }
    }

    Ok(followed)
}

/// Whether a constraint states a requirement, so the generic arguments select its implementation.
pub(in crate::compilation::operation) fn is_constrained(
    constraints: &[bray_symbols::CheckedConstraint],
    requirement: ImplementationRequirementKey,
) -> bool {
    constraints.iter().any(|constraint| {
        matches!(
            constraint.kind(),
            CheckedConstraintKind::TraitSatisfaction { subject, application }
                if ImplementationRequirementKey::new(subject, application) == requirement
        )
    })
}
