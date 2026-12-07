use bray_binder::BindingQueryContext;
use bray_bound_tree::{BoundExpressionId, MemberTarget, SelectedImplementationWitness, SelectedOperation};
use bray_checker::{ImplementationSelectionEvidence, OperationCandidate, OperationCandidateState};
use bray_diagnostics::DiagnosticBag;
use bray_symbols::{
    ExactSymbolId, ImplementationSelection, MemberLookupResult, NamedTypeSymbolId, SelfTypeContext, TraitApplicationId,
    TraitCallableMemberSymbolId, TraitConstraintDispatch, TypeData, TypeId,
};

use crate::compilation::Compilation;
use crate::compilation::binder::{CompilationBindingContext, binding_query_error};
use crate::compilation::implementation::{
    implementation_callable_instance, implementation_fulfillments, implementation_match_query_error,
    match_implementation_subject,
};
use crate::compilation::operation::OperationSubject;
use crate::compilation::{SemanticDataKind, SemanticQueryViolation};
use crate::fact::FactQueryError;

use super::super::model::SemanticResolution;
use super::super::query::symbol_contract_failure;
use super::super::signature::{
    member_callable_signature, normalize_callable_type_valued_members, substitute_callable_self,
};

use super::member::payload_fields;

impl Compilation {
    #[expect(
        clippy::too_many_arguments,
        reason = "trait member selection retains raw and normalized receiver types, source identities, name, and diagnostics"
    )]
    pub(super) fn resolve_participating_trait_member_operation(
        &self,
        binding_context: &CompilationBindingContext<'_>,
        unit: &bray_bound_tree::BoundUnit,
        semantics: &bray_bound_tree::CheckedExpressionSemantics,
        expression: BoundExpressionId,
        receiver: BoundExpressionId,
        raw_receiver_type: TypeId,
        receiver_type: TypeId,
        name: &str,
        diagnostics: &mut DiagnosticBag,
    ) -> Result<Option<SemanticResolution>, FactQueryError> {
        let index = self.implementation_header_index(binding_context.cancellation())?;

        *diagnostics = diagnostics.merged(index.diagnostics());

        let values = binding_context.semantic_values();
        let mut candidates = Vec::new();
        let mut inaccessible = DiagnosticBag::new();

        for subject_type in [raw_receiver_type, receiver_type]
            .into_iter()
            .enumerate()
            .filter_map(|(index, ty)| (index == 0 || ty != raw_receiver_type).then_some(ty))
        {
            for header in index.value().headers() {
                let application = values.trait_application_data(header.trait_application());
                let definition = application.definition();

                let MemberLookupResult::Found(member) = binding_context
                    .lookup_member(definition.into(), name)
                    .map_err(binding_query_error)?
                else {
                    continue;
                };

                let Some(member) = TraitCallableMemberSymbolId::try_from_any(member) else {
                    continue;
                };

                let substitution = match match_implementation_subject(
                    header.implementation(),
                    header.parameters(),
                    header.subject(),
                    subject_type,
                    values,
                ) {
                    Ok(Some(substitution)) => substitution,
                    Ok(None) => continue,
                    Err(error) => {
                        return Err(implementation_match_query_error(header.implementation(), error));
                    }
                };

                let application = values
                    .substitute_trait_application(header.trait_application(), substitution)
                    .map_err(FactQueryError::SemanticValueStore)?;

                let requirement = bray_symbols::ImplementationRequirementKey::new(subject_type, application);

                let selected = self
                    .implementation_selection_result_with_cancellation(requirement, binding_context.cancellation())?;

                *diagnostics = diagnostics.merged(selected.diagnostics());

                let ImplementationSelection::Selected(witness) = selected.value() else {
                    continue;
                };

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
                && let fields = payload_fields(binding_context, *union, name)?
                && !fields.is_empty()
            {
                return self.resolve_payload_field(
                    binding_context,
                    unit,
                    expression,
                    (*union, &fields),
                    *substitution,
                    unit.view().is_compile_time_qualifier(receiver, Some(semantics.selections())),
                    diagnostics,
                );
            }

            *diagnostics = diagnostics.merged(&inaccessible);
        }

        if let [(subject_type, application, member, requirement, witness)] = candidates.as_slice() {
            return self.resolve_selected_trait_member_operation(
                binding_context,
                unit,
                expression,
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
                binding_context,
                unit,
                expression,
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
        binding_context: &CompilationBindingContext<'_>,
        unit: &bray_bound_tree::BoundUnit,
        expression: BoundExpressionId,
        subject_type: TypeId,
        application: TraitApplicationId,
        trait_member: TraitCallableMemberSymbolId,
        requirement: bray_symbols::ImplementationRequirementKey,
        witness: bray_symbols::ImplementationInstanceId,
        diagnostics: &mut DiagnosticBag,
    ) -> Result<Option<SemanticResolution>, FactQueryError> {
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
            binding_context,
            unit,
            expression,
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
            target = target.with_trait_dispatch(TraitConstraintDispatch::trait_default(requirement));
        }

        Ok(Some(SemanticResolution::new(
            expression,
            result_type,
            [],
            Some(SelectedOperation::Member(target)),
        )))
    }
}
