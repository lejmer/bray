use bray_binder::BindingQueryContext;
use bray_bound_tree::{BoundExpression, BoundExpressionId, BoundMemberSelector, MemberTarget, SelectedOperation};
use bray_diagnostics::{DiagnosticBag, DiagnosticKind};
use bray_symbols::{
    AnySymbolId, ExactSymbolId, ImplementationSelection, MemberLookupResult, TraitApplicationId,
    TraitCallableMemberSymbolId, TypeData,
};
use bray_syntax::GenericArgumentListSyntax;

use crate::compilation::Compilation;
use crate::compilation::binder::{CompilationBindingContext, binding_query_error, type_binder};
use crate::compilation::checker::CompilationCheckerContext;
use crate::compilation::{SemanticDataKind, SemanticQueryViolation};
use crate::fact::FactQueryError;

use super::super::model::SemanticResolution;
use super::super::query::{expression_contract_failure, unit_contract_failure};

use super::member::member_is_type_qualifier_use;

impl Compilation {
    fn qualified_member_trait_application(
        &self,
        binding_context: &CompilationBindingContext<'_>,
        unit: &bray_bound_tree::BoundUnit,
        member: &bray_bound_tree::BoundTraitQualifiedMemberExpression,
        owner: AnySymbolId,
        diagnostics: &mut DiagnosticBag,
    ) -> Result<Option<TraitApplicationId>, FactQueryError> {
        let reference = unit.view().expression(member.trait_reference()).ok_or_else(|| {
            expression_contract_failure(
                unit.key(),
                member.trait_reference(),
                SemanticQueryViolation::Missing(SemanticDataKind::BoundExpression),
            )
        })?;

        let BoundExpression::Name(reference) = reference else {
            return Err(expression_contract_failure(
                unit.key(),
                member.trait_reference(),
                SemanticQueryViolation::Unsupported(SemanticDataKind::BoundExpression),
            ));
        };

        let bray_bound_tree::BoundReferenceTarget::Surface(AnySymbolId::Trait(definition)) = reference.target() else {
            return Err(expression_contract_failure(
                unit.key(),
                member.trait_reference(),
                SemanticQueryViolation::Unsupported(SemanticDataKind::TraitApplication),
            ));
        };

        let anchor = reference.origin().source_anchor().syntax();

        let source = self
            .source(anchor.source_id())
            .expect("bound trait qualifier belongs to a compilation source");

        let arguments = reference
            .generic_argument_list()
            .map(|anchor| {
                anchor
                    .find_descendant::<GenericArgumentListSyntax>(binding_context.syntax())
                    .ok_or_else(|| {
                        expression_contract_failure(
                            unit.key(),
                            member.trait_reference(),
                            SemanticQueryViolation::Missing(SemanticDataKind::Syntax),
                        )
                    })
            })
            .transpose()?;

        let bound = type_binder(binding_context, owner)
            .map_err(binding_query_error)?
            .bind_trait_reference(definition, source, anchor.range(), arguments.as_ref())
            .map_err(binding_query_error)?;

        *diagnostics = diagnostics.merged(bound.diagnostics());

        let Some(bound) = bound.value() else {
            return Ok(None);
        };

        let constants =
            self.checked_constant_terms_for_occurrences(bound.constant_expressions(), binding_context.cancellation())?;

        *diagnostics = diagnostics.merged(constants.diagnostics());

        let application = bray_checker::resolve_trait_application_template(
            binding_context.semantic_values(),
            bound,
            constants.value(),
        )
        .expect("checked qualified member retains its trait application");

        let checker = CompilationCheckerContext::new(*binding_context);
        let mut normalizer = bray_checker::TypeNormalizer::new(&checker, None);

        let application = normalizer
            .normalize_trait_application(application)
            .map_err(FactQueryError::from)?;

        diagnostics.extend(normalizer.take_diagnostics());

        Ok(Some(application))
    }

    pub(super) fn resolve_trait_qualified_member_operation(
        &self,
        binding_context: &CompilationBindingContext<'_>,
        unit: &bray_bound_tree::BoundUnit,
        semantics: &bray_bound_tree::CheckedExpressionSemantics,
        expression: BoundExpressionId,
        member: &bray_bound_tree::BoundTraitQualifiedMemberExpression,
        diagnostics: &mut DiagnosticBag,
    ) -> Result<Option<SemanticResolution>, FactQueryError> {
        let Some(BoundMemberSelector::Name(name)) = member.selector() else {
            return Ok(None);
        };

        let Some(receiver_type) =
            self.member_receiver_type(binding_context, unit, semantics.types(), member.receiver(), diagnostics)?
        else {
            return Ok(None);
        };

        let owner = binding_context
            .symbols()
            .symbol_for_key(unit.key().declared_owner())
            .ok_or_else(|| {
                unit_contract_failure(unit.key(), SemanticQueryViolation::Missing(SemanticDataKind::Symbol))
            })?;

        let Some(application) =
            self.qualified_member_trait_application(binding_context, unit, member, owner, diagnostics)?
        else {
            return Ok(None);
        };

        let application_data = binding_context.semantic_values().trait_application_data(application);

        let lookup = binding_context
            .lookup_member(application_data.definition().into(), name.as_str())
            .map_err(binding_query_error)?;

        let MemberLookupResult::Found(trait_member) = lookup else {
            if matches!(lookup, MemberLookupResult::NotFound) {
                diagnostics.add(super::super::query::member_selection_diagnostic(
                    unit,
                    expression,
                    DiagnosticKind::BindingUnresolvedName,
                ));
            }

            return Ok(None);
        };

        let member_receiver = member.receiver();

        if let AnySymbolId::TraitConstantMember(member) = trait_member {
            if !unit
                .view()
                .is_compile_time_qualifier(member_receiver, Some(semantics.selections()))
            {
                diagnostics.add(super::super::query::member_selection_diagnostic(
                    unit,
                    expression,
                    DiagnosticKind::CheckingNoApplicableCandidate,
                ));

                return Ok(None);
            }

            return self.resolve_trait_constant_member_operation(
                binding_context,
                unit,
                expression,
                receiver_type,
                application,
                member,
                diagnostics,
            );
        }

        if let AnySymbolId::TraitTypeMember(type_member) = trait_member {
            if !unit
                .view()
                .is_compile_time_qualifier(member_receiver, Some(semantics.selections()))
                || !member_is_type_qualifier_use(unit, expression)
            {
                diagnostics.add(super::super::query::member_selection_diagnostic(
                    unit,
                    expression,
                    DiagnosticKind::CheckingNoApplicableCandidate,
                ));

                return Ok(None);
            }

            if !bray_binder::check_member_access(
                binding_context,
                unit.view(),
                expression.into(),
                application_data.definition().into(),
                type_member.into(),
                diagnostics,
            )
            .map_err(binding_query_error)?
            {
                return Ok(None);
            }

            let ty = binding_context
                .semantic_values()
                .intern_type(TypeData::TypeValuedMemberProjection {
                    subject: receiver_type,
                    application,
                    member: type_member,
                })
                .map_err(FactQueryError::SemanticValueStore)?;

            let ty = bray_checker::normalize_type_valued_members(
                &CompilationCheckerContext::new(*binding_context),
                ty,
                diagnostics,
            )
            .map_err(FactQueryError::from)?;

            return Ok(Some(SemanticResolution::new(
                expression,
                ty,
                [],
                Some(SelectedOperation::Member(MemberTarget::new(type_member.into(), ty, []))),
            )));
        }

        let Some(trait_member) = TraitCallableMemberSymbolId::try_from_any(trait_member) else {
            return Ok(None);
        };

        if !bray_binder::check_member_access(
            binding_context,
            unit.view(),
            expression.into(),
            application_data.definition().into(),
            trait_member.into(),
            diagnostics,
        )
        .map_err(binding_query_error)?
        {
            return Ok(None);
        }

        let constraints = super::super::constraint::enclosing_generic_constraints(binding_context, owner, diagnostics)?;

        let dereferenced_type = self.resolve_access_subject_type(binding_context, receiver_type, diagnostics)?;

        let mut selected_implementation = None;

        for subject_type in [receiver_type, dereferenced_type]
            .into_iter()
            .enumerate()
            .filter_map(|(index, ty)| (index == 0 || ty != receiver_type).then_some(ty))
        {
            let requirements = Self::trait_constraint_requirements(&constraints, subject_type);

            if let Some(dispatch) = requirements.get(&application).copied() {
                return self.resolve_constrained_trait_member_operation(
                    binding_context,
                    unit,
                    expression,
                    subject_type,
                    application,
                    dispatch,
                    trait_member,
                    &constraints,
                    diagnostics,
                );
            }

            let requirement = bray_symbols::ImplementationRequirementKey::new(subject_type, application);

            let selected =
                self.implementation_selection_result_with_cancellation(requirement, binding_context.cancellation())?;

            *diagnostics = diagnostics.merged(selected.diagnostics());

            if let ImplementationSelection::Selected(witness) = selected.value() {
                selected_implementation = Some((subject_type, requirement, *witness));

                break;
            }
        }

        let Some((subject_type, requirement, witness)) = selected_implementation else {
            return Ok(None);
        };

        self.resolve_selected_trait_member_operation(
            binding_context,
            unit,
            expression,
            subject_type,
            application,
            trait_member,
            requirement,
            witness,
            diagnostics,
        )
    }
}
