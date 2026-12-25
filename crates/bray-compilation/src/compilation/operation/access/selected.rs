use bray_binder::{BindingQueryContext, SymbolQueryProvider};
use bray_bound_tree::{
    BoundExpression, BoundExpressionId, BoundMemberSelector, MemberTarget, SelectedImplementationWitness,
    SelectedOperation,
};
use bray_checker::{ImplementationSelectionEvidence, OperationCandidate, OperationCandidateState};
use bray_diagnostics::{DiagnosticBag, DiagnosticKind};
use bray_symbols::{
    AnySymbolId, BorrowKind, CallableSignatureQuery, ExactSymbolId, ImplementationInstanceId,
    ImplementationRequirementKey, ImplementationSelection, MemberLookupResult, NamedTypeSymbolId, ReceiverMode,
    SelfTypeContext, SymbolName, SymbolQueryRequest, TraitApplicationId, TraitCallableMemberSymbolId, TypeData, TypeId,
};
use bray_syntax::GenericArgumentListSyntax;

use crate::compilation::Compilation;
use crate::compilation::binder::{CompilationBindingContext, binding_query_error, type_binder};
use crate::compilation::checker::CompilationCheckerContext;
use crate::compilation::implementation::{implementation_callable_instance, implementation_fulfillments};
use crate::compilation::operation::OperationSubject;
use crate::compilation::{SemanticDataKind, SemanticQueryViolation};
use crate::fact::FactQueryError;

use super::super::constraint::{constraint_evidence, unit_generic_constraints};
use super::super::model::SemanticResolution;
use super::super::query::{expression_contract_failure, symbol_contract_failure, unit_contract_failure};
use super::super::signature::{
    member_callable_signature, normalize_callable_type_valued_members, substitute_callable_self,
};

use super::super::model::OperationSite;
use super::member::{member_is_type_qualifier_use, payload_fields};

/// The type that an implementation is selected for, its trait and member, and the selection.
type ParticipatingMember = (
    TypeId,
    TraitApplicationId,
    TraitCallableMemberSymbolId,
    ImplementationRequirementKey,
    ImplementationInstanceId,
);

impl Compilation {
    #[expect(
        clippy::too_many_arguments,
        reason = "trait member selection retains raw and normalized receiver types, source identities, name, and diagnostics"
    )]
    pub(super) fn resolve_participating_trait_member_operation(
        &self,
        site: &OperationSite<'_, '_>,
        semantics: &bray_bound_tree::CheckedExpressionSemantics,
        receiver: BoundExpressionId,
        raw_receiver_type: TypeId,
        receiver_type: TypeId,
        name: &SymbolName,
        diagnostics: &mut DiagnosticBag,
    ) -> Result<Option<SemanticResolution>, FactQueryError> {
        let binding_context = site.binding_context;
        let unit = site.unit;
        let expression = site.expression;

        let index = self.implementation_header_index(binding_context.cancellation())?;

        *diagnostics = diagnostics.merged(index.diagnostics());

        let constraints = unit_generic_constraints(binding_context, unit.key(), diagnostics)?;
        let evidence = constraint_evidence(&constraints);

        let values = binding_context.semantic_values();
        let mut candidates = Vec::<ParticipatingMember>::new();
        let mut inaccessible = DiagnosticBag::new();
        let mut undetermined = None;

        for subject_type in [raw_receiver_type, receiver_type]
            .into_iter()
            .enumerate()
            .filter_map(|(index, ty)| (index == 0 || ty != raw_receiver_type).then_some(ty))
        {
            for header in index.value().headers() {
                let application = values.trait_application_data(header.trait_application());
                let definition = application.definition();

                let MemberLookupResult::Found(member) = binding_context
                    .lookup_member(definition.into(), name.as_str())
                    .map_err(binding_query_error)?
                else {
                    continue;
                };

                let Some(member) = TraitCallableMemberSymbolId::try_from_any(member) else {
                    continue;
                };

                let Some(substitution) = self.match_implementation_subject(
                    header.implementation(),
                    header.parameters(),
                    header.subject(),
                    subject_type,
                    binding_context.cancellation(),
                )?
                else {
                    continue;
                };

                let application = values
                    .substitute_trait_application(header.trait_application(), substitution)
                    .map_err(FactQueryError::SemanticValueStore)?;

                let requirement = ImplementationRequirementKey::new(subject_type, application);

                let selected = self.implementation_selection_with_constraint_evidence(
                    requirement,
                    &evidence,
                    binding_context.cancellation(),
                )?;

                *diagnostics = diagnostics.merged(selected.diagnostics());

                if !bray_binder::check_member_access(
                    binding_context,
                    unit.view(),
                    expression.into(),
                    definition.into(),
                    member.into(),
                    &mut inaccessible,
                )
                .map_err(binding_query_error)?
                {
                    continue;
                }

                let ImplementationSelection::Selected(witness) = selected.value() else {
                    // A constraint on a parameter that nothing determines can't hold.
                    if undetermined.is_none() {
                        undetermined = self.undetermined_parameter_diagnostic(
                            site,
                            name,
                            (header.implementation(), substitution),
                        )?;
                    }

                    continue;
                };

                let candidate = (subject_type, application, member, requirement, *witness);

                if !candidates.contains(&candidate) {
                    candidates.push(candidate);
                }
            }
        }

        if candidates.is_empty() {
            if let TypeData::Named {
                definition: NamedTypeSymbolId::Union(union),
                substitution,
            } = values.type_data(receiver_type)
                && let fields = payload_fields(binding_context, *union, name.as_str())?
                && !fields.is_empty()
            {
                return self.resolve_payload_field(
                    site,
                    (*union, &fields),
                    name,
                    *substitution,
                    unit.view().is_compile_time_qualifier(receiver, Some(semantics.selections())),
                    diagnostics,
                );
            }

            *diagnostics = diagnostics.merged(&inaccessible);
            diagnostics.add_range(undetermined);

            return Ok(None);
        }

        if receiver_type != raw_receiver_type {
            keep_matching_arms(binding_context, &mut candidates, raw_receiver_type, receiver_type)?;
        }

        if let [(subject_type, application, member, requirement, witness)] = candidates.as_slice() {
            let selected = values.implementation_instance_data(*witness);
            let selected = (selected.definition(), selected.substitution());

            if let Some(undetermined) = self.undetermined_parameter_diagnostic(site, name, selected)? {
                diagnostics.add(undetermined);

                return Ok(None);
            }

            return self.resolve_selected_trait_member_operation(
                site,
                *subject_type,
                *application,
                *member,
                *requirement,
                *witness,
                diagnostics,
            );
        }

        let mut operation_candidates = Vec::with_capacity(candidates.len());

        for (subject_type, application, member, requirement, witness) in candidates {
            let resolution = self.resolve_selected_trait_member_operation(
                site,
                subject_type,
                application,
                member,
                requirement,
                witness,
                diagnostics,
            )?;

            let Some(bray_bound_tree::SemanticSelection::Operation(operation)) =
                resolution.and_then(|resolution| resolution.selection().cloned())
            else {
                continue;
            };

            let implementation = binding_context.semantic_values().implementation_instance_data(witness);

            let key = binding_context
                .symbol_key(implementation.definition().into_any())
                .map_err(binding_query_error)?
                .ok_or_else(|| {
                    symbol_contract_failure(
                        implementation.definition().into_any(),
                        SemanticQueryViolation::Missing(SemanticDataKind::SymbolKey),
                    )
                })?;

            let candidate = OperationCandidate::symbol(
                key.clone(),
                operation,
                [raw_receiver_type],
                OperationCandidateState::Available,
            )
            .with_implementation_selections([ImplementationSelectionEvidence::new(
                requirement,
                ImplementationSelection::Selected(witness),
            )]);

            operation_candidates.push(candidate);
        }

        let key = OperationSubject::new(unit.key().clone(), expression);

        self.select_operation(
            &key,
            binding_context,
            unit,
            semantics.types(),
            [receiver],
            operation_candidates,
            binding_context.cancellation(),
            diagnostics,
        )
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "selected trait methods retain the exact subject, application, member, and witness"
    )]
    pub(in crate::compilation::operation) fn resolve_selected_trait_member_operation(
        &self,
        site: &OperationSite<'_, '_>,
        subject_type: TypeId,
        application: TraitApplicationId,
        trait_member: TraitCallableMemberSymbolId,
        requirement: ImplementationRequirementKey,
        witness: ImplementationInstanceId,
        diagnostics: &mut DiagnosticBag,
    ) -> Result<Option<SemanticResolution>, FactQueryError> {
        let binding_context = site.binding_context;
        let expression = site.expression;

        let values = binding_context.semantic_values();

        let application_data = values.trait_application_data(application);

        let implementation = values.implementation_instance_data(witness);

        let fulfillments = implementation_fulfillments(binding_context, implementation.definition())?;

        let Some(selected) = implementation_callable_instance(
            binding_context,
            fulfillments.callables,
            trait_member,
            application_data.substitution(),
            implementation.substitution(),
        )?
        else {
            return Ok(None);
        };

        let uses_trait_default = selected.uses_trait_default();
        let selected = selected.instance();

        let callable = self.resolved_callable_instance_member(binding_context, selected, diagnostics)?;

        let Some(mut callable) = callable else {
            return Ok(None);
        };

        let inherited_substitution = if uses_trait_default {
            application_data.substitution()
        } else {
            implementation.substitution()
        };

        callable.template = self.bind_trait_callable_member_template(
            site,
            selected.definition().symbol(),
            inherited_substitution,
            diagnostics,
        )?;

        let signature = if uses_trait_default {
            substitute_callable_self(
                binding_context,
                callable.signature,
                SelfTypeContext::Trait(application_data.definition()),
                subject_type,
            )?
        } else {
            substitute_callable_self(
                binding_context,
                callable.signature,
                SelfTypeContext::Implementation(implementation.definition()),
                subject_type,
            )?
        };

        let signature = if uses_trait_default {
            normalize_callable_type_valued_members(binding_context, signature, witness, diagnostics)?
        } else {
            signature
        };

        let signature = member_callable_signature(signature, subject_type);
        let result_type = signature.callable_type();
        let defaults = self.resolve_callable_defaults(binding_context, &signature, diagnostics)?;

        let mut target = MemberTarget::new(
            selected.definition().symbol(),
            result_type,
            [SelectedImplementationWitness::new(requirement, witness)],
        )
        .with_callable(callable.instance, signature, defaults);

        if let Some(template) = callable.template {
            target = target.with_callable_template(template);
        }

        if uses_trait_default {
            target = target.with_trait_dispatch(requirement);
        }

        Ok(Some(SemanticResolution::new(
            expression,
            result_type,
            [],
            Some(SelectedOperation::Member(target)),
        )))
    }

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

        let anchor = reference.origin().source_anchor();

        let source = self.anchor_source(anchor);

        let arguments = reference
            .generic_argument_list()
            .map(|anchor| {
                anchor
                    .find_descendant::<GenericArgumentListSyntax>(|anchor| binding_context.syntax(anchor))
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
            .bind_trait_reference(definition, source, anchor.text_range(source), arguments.as_ref())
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
        site: &OperationSite<'_, '_>,
        semantics: &bray_bound_tree::CheckedExpressionSemantics,
        member: &bray_bound_tree::BoundTraitQualifiedMemberExpression,
        diagnostics: &mut DiagnosticBag,
    ) -> Result<Option<SemanticResolution>, FactQueryError> {
        let binding_context = site.binding_context;
        let unit = site.unit;
        let expression = site.expression;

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
                    name,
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
                    name,
                    DiagnosticKind::CheckingNoApplicableCandidate,
                ));

                return Ok(None);
            }

            return self.resolve_trait_constant_member_operation(
                site,
                receiver_type,
                application,
                member,
                name,
                diagnostics,
            );
        }

        if let AnySymbolId::TraitPredicateMember(predicate) = trait_member {
            if !unit
                .view()
                .is_compile_time_qualifier(member_receiver, Some(semantics.selections()))
            {
                diagnostics.add(super::super::query::member_selection_diagnostic(
                    unit,
                    expression,
                    name,
                    DiagnosticKind::CheckingNoApplicableCandidate,
                ));

                return Ok(None);
            }

            let subject = bray_checker::normalize_type_valued_members(
                &CompilationCheckerContext::new(*binding_context),
                receiver_type,
                diagnostics,
            )
            .map_err(FactQueryError::from)?;

            let requirement = ImplementationRequirementKey::new(subject, application);

            return self.resolve_trait_predicate_operation(site, requirement, predicate, name, diagnostics);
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
                    name,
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

        let constraints = unit_generic_constraints(binding_context, unit.key(), diagnostics)?;
        let evidence = constraint_evidence(&constraints);

        let dereferenced_type = self.resolve_access_subject_type(binding_context, receiver_type, diagnostics)?;

        let mut selected_implementation = None;
        let mut is_missing = true;

        for subject_type in [receiver_type, dereferenced_type]
            .into_iter()
            .enumerate()
            .filter_map(|(index, ty)| (index == 0 || ty != receiver_type).then_some(ty))
        {
            let requirement = ImplementationRequirementKey::new(subject_type, application);

            if super::constrained::is_constrained(&constraints, requirement) {
                return self.resolve_constrained_trait_member_operation(
                    site,
                    subject_type,
                    application,
                    trait_member,
                    &constraints,
                    diagnostics,
                );
            }

            let selected = self.implementation_selection_with_constraint_evidence(
                requirement,
                &evidence,
                binding_context.cancellation(),
            )?;

            *diagnostics = diagnostics.merged(selected.diagnostics());

            if let ImplementationSelection::Selected(witness) = selected.value() {
                selected_implementation = Some((subject_type, requirement, *witness));

                break;
            }

            is_missing &= *selected.value() == ImplementationSelection::Unavailable
                && !selected.diagnostics().has_errors()
                && !super::super::trait_view::is_unresolved(binding_context.semantic_values(), subject_type);
        }

        let Some((subject_type, requirement, witness)) = selected_implementation else {
            if is_missing {
                let subjects = [receiver_type, dereferenced_type];

                diagnostics.add(self.missing_implementation_diagnostic(site, &subjects, application)?);
            } else if !diagnostics.has_errors() {
                diagnostics.add(super::super::query::member_selection_diagnostic(
                    unit,
                    expression,
                    name,
                    DiagnosticKind::CheckingNoApplicableCandidate,
                ));
            }

            return super::callable::recovered_member(site).map(Some);
        };

        self.resolve_selected_trait_member_operation(
            site,
            subject_type,
            application,
            trait_member,
            requirement,
            witness,
            diagnostics,
        )
    }
}

/// Keeps the members that receiver matching accepts, each implementation once, when a receiver borrows or boxes a value.
fn keep_matching_arms(
    context: &CompilationBindingContext<'_>,
    candidates: &mut Vec<ParticipatingMember>,
    receiver: TypeId,
    inner: TypeId,
) -> Result<(), FactQueryError> {
    let values = context.semantic_values();

    // A borrow lends the value it reaches. Where another implementation fits, one that needs more authority over that
    // value doesn't participate. A single one stays, so that the call can say what is wrong.
    if candidates.len() > 1
        && let Some(Some(borrow)) = values.implicit_projection(receiver, inner)
    {
        let mut fitting = Vec::with_capacity(candidates.len());

        for candidate in candidates.iter() {
            let signature = context
                .resolve_symbol_query(SymbolQueryRequest::<CallableSignatureQuery>::new(candidate.2.into()))
                .map_err(binding_query_error)?;

            let accepts = signature.value().receiver().is_none_or(|receiver| match receiver.mode() {
                ReceiverMode::Shared => true,
                ReceiverMode::Mutable => borrow == BorrowKind::Mutable,
                ReceiverMode::Consuming | ReceiverMode::ConsumingMutable => false,
            });

            if candidate.0 == receiver || accepts {
                fitting.push(*candidate);
            }
        }

        if !fitting.is_empty() {
            *candidates = fitting;
        }
    }

    // One implementation that fits both types is one arm. The call uses it for the inner one.
    let implementation =
        |candidate: &ParticipatingMember| values.implementation_instance_data(candidate.4).definition();

    let inner_arms = candidates
        .iter()
        .filter(|candidate| candidate.0 == inner)
        .map(implementation)
        .collect::<Vec<_>>();

    candidates.retain(|candidate| candidate.0 == inner || !inner_arms.contains(&implementation(candidate)));

    Ok(())
}
