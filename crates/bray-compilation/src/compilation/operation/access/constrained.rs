use bray_binder::BindingQueryContext;
use bray_symbols::{
    AnySymbolId, CheckedConstraintKind, ExactSymbolId, GenericOwnerId, ImplementationRequirementKey,
    MemberLookupResult, SelfTypeContext, SymbolName, TraitApplicationId, TraitCallableMemberSymbolId, TypeId,
};
use std::collections::BTreeSet;

use bray_bound_tree::{BoundExpression, BoundExpressionId, MemberTarget, SelectedOperation};
use bray_diagnostics::DiagnosticBag;

use crate::compilation::Compilation;
use crate::compilation::binder::{binding_query_error, visible_generic_parameters};
use crate::compilation::substitution::identity_substitution;
use crate::compilation::{SemanticDataKind, SemanticQueryViolation, SemanticSymbolCategory};
use crate::fact::FactQueryError;

use super::super::model::OperationSite;
use super::super::model::SemanticResolution;
use super::super::query::{symbol_contract_failure, unit_contract_failure};
use super::super::signature::{
    member_callable_signature, normalize_callable_type_equalities, substitute_callable_self,
};

impl Compilation {
    pub(super) fn resolve_trait_default_body_member_operation(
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

        let MemberLookupResult::Found(member) = binding_context
            .lookup_member(trait_definition.into(), name)
            .map_err(binding_query_error)?
        else {
            return Ok(None);
        };

        if !bray_binder::check_member_access(
            binding_context,
            unit.view(),
            expression.into(),
            trait_definition.into(),
            member,
            diagnostics,
        )
        .map_err(binding_query_error)?
        {
            return Ok(None);
        }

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

        if let AnySymbolId::TraitConstantMember(member) = member {
            let Some(BoundExpression::MemberAccess(access)) = unit.view().expression(expression) else {
                unreachable!("default member lookup receives a member access");
            };

            if !unit.view().is_compile_time_qualifier(access.receiver(), None) {
                return Ok(None);
            }

            let Some(target) =
                self.resolve_constant_member(binding_context, member.into(), substitution, diagnostics)?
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

            let ty = target.result_type();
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

        let owner = binding_context
            .symbols()
            .symbol_for_key(unit.key().declared_owner())
            .ok_or_else(|| {
                unit_contract_failure(unit.key(), SemanticQueryViolation::Missing(SemanticDataKind::Symbol))
            })?;

        let constraints = super::super::constraint::enclosing_generic_constraints(binding_context, owner, diagnostics)?;

        let requirements = constraints
            .iter()
            .filter_map(|constraint| match constraint.kind() {
                CheckedConstraintKind::TraitSatisfaction { subject, application } if subject == receiver_type => {
                    Some(application)
                }
                _ => None,
            })
            .collect::<BTreeSet<_>>();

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

        // A refinement restates the member of the application it refines, and a call follows the restated contract.
        let refined = matches
            .iter()
            .map(|(application, _)| {
                crate::compilation::trait_refinement::applied_refined_trait_application(binding_context, *application)
            })
            .collect::<Result<BTreeSet<_>, _>>()
            .map_err(binding_query_error)?;

        matches.retain(|(application, _)| !refined.contains(&Some(*application)));

        let [(application, member)] = matches.as_slice() else {
            return Ok(None);
        };

        let member = match *member {
            AnySymbolId::TraitConstantMember(member) => {
                return self.resolve_trait_constant_member_operation(
                    site,
                    receiver_type,
                    *application,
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
            *application,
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
