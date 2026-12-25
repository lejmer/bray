use std::collections::{BTreeMap, BTreeSet};

use bray_binder::BindingQueryContext;
use bray_bound_tree::BoundUnitKey;
use bray_checker::ConstantReferenceResolution;
use bray_diagnostics::DiagnosticBag;
use bray_symbols::{
    AnyConstantDefinitionId, AnySymbolId, ConstantDefinitionState, ConstantInstanceKey, ConstantTermData,
    ConstantTermId, GenericConstParameterSymbolId, SemanticReference, SemanticValue,
};

use crate::compilation::Compilation;
use crate::compilation::binder::{binding_query_error, has_visible_generic_parameters};
use crate::compilation::trait_predicate::own_requirement;
use crate::compilation::trait_refinement::{naming_refinement, type_inside_refinement};
use crate::fact::{CancellationToken, FactQueryError};

use super::instance::target_constant;

impl Compilation {
    /// Replaces each constant in an open term by its initializer when that needs no generic argument, so that
    /// `const SIZE: usize = 3` has the same value in every instance of a generic declaration. A constant that depends on
    /// generic parameters stays as it is.
    pub(in crate::compilation) fn with_fixed_constants(
        &self,
        term: ConstantTermId,
        cancellation: &CancellationToken,
    ) -> Result<ConstantTermId, FactQueryError> {
        let values = self.semantic_value_store()?;

        if values.constant_term_is_closed(term) {
            return Ok(term);
        }

        let mut fixed = BTreeMap::new();
        let mut seen = BTreeSet::new();
        let mut pending = vec![(term, None)];

        while let Some((current, initializer)) = pending.pop() {
            if let Some(initializer) = initializer {
                let initializer = values
                    .replace_term_constants(initializer, &fixed)
                    .map_err(FactQueryError::SemanticValueStore)?;

                if values.constant_term_is_closed(initializer) {
                    fixed.insert(current, initializer);
                }

                continue;
            }

            if !seen.insert(current) || values.constant_term_is_closed(current) {
                continue;
            }

            let data = values.constant_term_data(current);

            let ConstantTermData::DefinitionApplication { definition, selected_implementation, .. } = data else {
                data.references(|reference| {
                    if let SemanticReference::ConstantTerm(part) = reference {
                        pending.push((part, None));
                    }
                });

                continue;
            };

            let mut definition = *definition;

            if let AnyConstantDefinitionId::TraitMember(member) = definition {
                // Without a selected implementation, nothing says whether the default of the trait counts.
                let Some(witness) = *selected_implementation else {
                    continue;
                };

                let context = self.binding_context(cancellation)?;

                let requirement =
                    crate::compilation::implementation::implementation_instance_requirement(&context, witness)?;

                // The check of the implementation reports what is wrong with its constants.
                let Some(selected) = self.selected_trait_constant_instance(
                    &context,
                    requirement,
                    member,
                    Some(witness),
                    &mut DiagnosticBag::new(),
                )?
                else {
                    continue;
                };

                definition = selected.definition();
            }

            let definition = match self.constant_definition_with_cancellation(definition, cancellation) {
                Ok(definition) => definition,
                // The initializer needs the type that asks for its value.
                Err(FactQueryError::Cycle(_)) => continue,
                Err(error) => return Err(error),
            };

            // An initializer with an error is reported where it is written.
            if let ConstantDefinitionState::Defined(definition) = definition.value()
                && let Some(initializer) = definition.term()
            {
                pending.push((current, Some(initializer)));
                pending.push((initializer, None));
            }
        }

        if fixed.is_empty() {
            return Ok(term);
        }

        values
            .replace_term_constants(term, &fixed)
            .map_err(FactQueryError::SemanticValueStore)
    }

    pub(in crate::compilation) fn selected_trait_constant_instance(
        &self,
        context: &crate::compilation::binder::CompilationBindingContext<'_>,
        requirement: bray_symbols::ImplementationRequirementKey,
        member: bray_symbols::TraitConstantMemberSymbolId,
        hint: Option<bray_symbols::ImplementationInstanceId>,
        diagnostics: &mut DiagnosticBag,
    ) -> Result<Option<ConstantInstanceKey>, FactQueryError> {
        let values = context.semantic_values();

        let hint = hint
            .map(|witness| {
                crate::compilation::implementation::implementation_instance_requirement(context, witness)
                    .map(|selected| (witness, selected))
            })
            .transpose()?;

        let hint = hint
            .map(|(witness, selected)| {
                if selected == requirement {
                    return Ok(Some(witness));
                }

                let checker = crate::compilation::checker::CompilationCheckerContext::new(*context);
                let mut normalizer = bray_checker::TypeNormalizer::new(&checker, None);

                let selected_subject = normalizer.normalize_type(selected.subject()).map_err(FactQueryError::from)?;

                let subject = normalizer.normalize_type(requirement.subject()).map_err(FactQueryError::from)?;

                let selected_application = normalizer
                    .normalize_trait_application(selected.trait_application())
                    .map_err(FactQueryError::from)?;

                let application = normalizer
                    .normalize_trait_application(requirement.trait_application())
                    .map_err(FactQueryError::from)?;

                diagnostics.extend(normalizer.take_diagnostics());

                Ok::<_, FactQueryError>(
                    (selected_subject == subject && selected_application == application).then_some(witness),
                )
            })
            .transpose()?
            .flatten();

        let witness = if let Some(witness) = hint {
            witness
        } else {
            let selected =
                self.implementation_selection_result_with_cancellation(requirement, context.cancellation())?;

            *diagnostics = diagnostics.merged(selected.diagnostics());

            let bray_symbols::ImplementationSelection::Selected(witness) = selected.value() else {
                return Ok(None);
            };

            *witness
        };

        let implementation = values.implementation_instance_data(witness);

        let fulfillments =
            crate::compilation::implementation::implementation_fulfillments(context, implementation.definition())?;

        let application = values.trait_application_data(requirement.trait_application());

        crate::compilation::implementation::implementation_constant_instance(
            context,
            fulfillments.constants,
            member,
            application.substitution(),
            witness,
            diagnostics,
        )
    }

    pub(in crate::compilation) fn resolve_constant_term_reference(
        &self,
        term: ConstantTermId,
        hint: Option<bray_symbols::ImplementationInstanceId>,
        call_depth: u32,
        cancellation: &CancellationToken,
        diagnostics: &mut DiagnosticBag,
    ) -> Result<ConstantReferenceResolution, FactQueryError> {
        let values = self.semantic_value_store()?;

        match values.constant_term_data(term) {
            ConstantTermData::DefinitionApplication { definition, substitution, selected_implementation } => {
                let witness = selected_implementation.or_else(|| {
                    matches!(definition, AnyConstantDefinitionId::TraitMember(_))
                        .then_some(hint)
                        .flatten()
                });

                self.resolve_constant_instance_reference(
                    ConstantInstanceKey::new(*definition, *substitution, witness),
                    call_depth,
                    cancellation,
                    diagnostics,
                )
            }
            ConstantTermData::TraitConstant { requirement, member } => {
                let context = self.binding_context(cancellation)?;
                let mut requirement = *requirement;

                if let Some(witness) = hint
                    && matches!(
                        values.type_data(requirement.subject()),
                        bray_symbols::TypeData::ContextualSelf(_)
                    )
                {
                    let selected =
                        crate::compilation::implementation::implementation_instance_requirement(&context, witness)?;

                    requirement = bray_symbols::ImplementationRequirementKey::new(
                        selected.subject(),
                        requirement.trait_application(),
                    );
                }

                let checker = self.checker_context(cancellation)?;
                let mut normalizer = bray_checker::TypeNormalizer::new(&checker, None);

                requirement = bray_symbols::ImplementationRequirementKey::new(
                    normalizer.normalize_type(requirement.subject()).map_err(FactQueryError::from)?,
                    normalizer
                        .normalize_trait_application(requirement.trait_application())
                        .map_err(FactQueryError::from)?,
                );

                diagnostics.extend(normalizer.take_diagnostics());

                let application = values.trait_application_data(requirement.trait_application());

                if !values.type_is_concrete(requirement.subject())
                    || !values.substitution_is_concrete(application.substitution())
                {
                    return Ok(ConstantReferenceResolution::Term(term));
                }

                let Some(instance) =
                    self.selected_trait_constant_instance(&context, requirement, *member, hint, diagnostics)?
                else {
                    return Ok(ConstantReferenceResolution::Invalid);
                };

                self.resolve_constant_instance_reference(instance, call_depth, cancellation, diagnostics)
            }
            _ => panic!("selected constant reference {term:?} must retain its definition or trait requirement"),
        }
    }

    pub(in crate::compilation) fn resolve_constant_instance_reference(
        &self,
        instance: ConstantInstanceKey,
        call_depth: u32,
        cancellation: &CancellationToken,
        diagnostics: &mut DiagnosticBag,
    ) -> Result<ConstantReferenceResolution, FactQueryError> {
        let values = self.semantic_value_store()?;

        let checker = self.checker_context(cancellation)?;
        let mut normalizer = bray_checker::TypeNormalizer::new(&checker, None);

        let substitution = normalizer
            .normalize_substitution(instance.substitution())
            .map_err(FactQueryError::from)?;

        let witness = instance
            .selected_implementation()
            .map(|witness| {
                let witness = values.implementation_instance_data(witness);

                let substitution = normalizer
                    .normalize_substitution(witness.substitution())
                    .map_err(FactQueryError::from)?;

                values
                    .intern_implementation_instance(bray_symbols::ImplementationInstanceData::new(
                        witness.definition(),
                        substitution,
                    ))
                    .map_err(FactQueryError::SemanticValueStore)
            })
            .transpose()?;

        diagnostics.extend(normalizer.take_diagnostics());

        let instance = ConstantInstanceKey::new(instance.definition(), substitution, witness);

        let witness_is_open = instance.selected_implementation().is_some_and(|witness| {
            let witness = values.implementation_instance_data(witness);

            !values.substitution_is_concrete(witness.substitution())
        });

        if !values.substitution_is_concrete(instance.substitution())
            || witness_is_open
            || (matches!(instance.definition(), AnyConstantDefinitionId::TraitMember(_))
                && instance.selected_implementation().is_none())
        {
            let term = values
                .intern_constant_term(ConstantTermData::DefinitionApplication {
                    definition: instance.definition(),
                    substitution: instance.substitution(),
                    selected_implementation: instance.selected_implementation(),
                })
                .map_err(FactQueryError::SemanticValueStore)?;

            return Ok(ConstantReferenceResolution::Term(term));
        }

        match self.constant_instance_with_call_depth(instance, call_depth, cancellation) {
            Ok(result) => {
                *diagnostics = diagnostics.merged(result.diagnostics());

                Ok(ConstantReferenceResolution::Evaluated(result.value().clone()))
            }
            Err(FactQueryError::Cycle(_)) => Ok(ConstantReferenceResolution::Cycle {
                definition: self.constant_definition_span(instance.definition())?,
            }),
            Err(error) => Err(error),
        }
    }

    pub(in crate::compilation) fn resolve_surface_constant(
        &self,
        (unit, symbol): (&BoundUnitKey, AnySymbolId),
        cancellation: &CancellationToken,
        diagnostics: &mut DiagnosticBag,
    ) -> Result<Option<(bray_symbols::TypeId, ConstantReferenceResolution)>, FactQueryError> {
        let Some(definition) = AnyConstantDefinitionId::try_from_any(symbol) else {
            return Ok(None);
        };

        let definition_result = match self.constant_definition_with_cancellation(definition, cancellation) {
            // The value depends on what is being worked out here, as when the guard of a function reads a constant that
            // the function computes.
            Err(FactQueryError::Cycle(_)) => {
                let span = self
                    .constant_definition_span(definition)?
                    .expect("only a constant with source code depends on what this compilation works out");

                diagnostics.add(bray_checker::constant_cycle_diagnostic(span));

                return Ok(None);
            }
            result => result?,
        };

        *diagnostics = diagnostics.merged(definition_result.diagnostics());

        let ConstantDefinitionState::Defined(definition_data) = definition_result.value() else {
            return Ok(None);
        };

        let context = self.binding_context(cancellation)?;

        let ty = match naming_refinement(&context, unit).map_err(binding_query_error)? {
            Some(refinement) => type_inside_refinement(context.semantic_values(), refinement, definition_data.ty())?,
            None => definition_data.ty(),
        };

        let term = definition_data.term();

        if !self.constant_can_evaluate_without_context(definition)? {
            return Ok(Some((
                ty,
                ConstantReferenceResolution::Term(self.constant_reference_term(unit, symbol, cancellation)?),
            )));
        }

        if let Some(value) = self.target_constant_value(definition)? {
            return Ok(Some((
                ty,
                ConstantReferenceResolution::Evaluated(target_constant(definition, value)),
            )));
        }

        let values = self.semantic_value_store()?;

        if let Some(ConstantTermData::Value(value)) = term.map(|term| values.constant_term_data(term)) {
            return Ok(Some((ty, ConstantReferenceResolution::Value(*value))));
        }

        let substitution =
            crate::compilation::substitution::empty_substitution(self.semantic_value_store()?, definition.into_any())?;

        let instance = ConstantInstanceKey::new(definition, substitution, None);

        let resolution = match self.constant_instance_with_cancellation(instance, cancellation) {
            Ok(result) => {
                *diagnostics = diagnostics.merged(result.diagnostics());

                ConstantReferenceResolution::Evaluated(result.value().clone())
            }
            Err(FactQueryError::Cycle(_)) => ConstantReferenceResolution::Cycle {
                definition: self.constant_definition_span(definition)?,
            },
            Err(error) => return Err(error),
        };

        Ok(Some((ty, resolution)))
    }

    pub(in crate::compilation) fn constant_can_evaluate_without_context(
        &self,
        definition: AnyConstantDefinitionId,
    ) -> Result<bool, FactQueryError> {
        let symbols = self.symbol_graph()?;

        Ok(!matches!(definition, AnyConstantDefinitionId::TraitMember(_))
            && !has_visible_generic_parameters(symbols, definition.into_any()))
    }

    /// Returns the constant that a const parameter stands for where `unit` names it. A parameter of a refined trait
    /// stands for its argument in the application that the refinement refines.
    pub(in crate::compilation) fn const_parameter_term(
        &self,
        unit: &BoundUnitKey,
        parameter: GenericConstParameterSymbolId,
        cancellation: &CancellationToken,
    ) -> Result<ConstantTermId, FactQueryError> {
        let context = self.binding_context(cancellation)?;
        let values = context.semantic_values();
        let term = values.intern_constant_term(ConstantTermData::Parameter(parameter))?;

        match naming_refinement(&context, unit).map_err(binding_query_error)? {
            Some((_, refined)) => {
                Ok(values.substitute_constant_term(term, values.trait_application_data(refined).substitution())?)
            }
            None => Ok(term),
        }
    }

    /// Returns the term of the constant `symbol` where `unit` names it. A member of a refinement names the constants of
    /// the trait that the refinement refines.
    pub(in crate::compilation) fn constant_reference_term(
        &self,
        unit: &BoundUnitKey,
        symbol: AnySymbolId,
        cancellation: &CancellationToken,
    ) -> Result<ConstantTermId, FactQueryError> {
        let values = self.semantic_value_store()?;

        let definition =
            AnyConstantDefinitionId::try_from_any(symbol).expect("constant reference retains its definition");

        if let AnyConstantDefinitionId::TraitMember(member) = definition {
            let context = self.binding_context(cancellation)?;

            let declaring = match naming_refinement(&context, unit).map_err(binding_query_error)? {
                Some((refinement, _)) => refinement,
                None => match context.symbols().containing_symbol(symbol) {
                    Some(AnySymbolId::Trait(declaring)) => declaring,
                    declaring => panic!("a trait constant belongs to a trait: {declaring:?}"),
                },
            };

            let requirement = own_requirement(&context, declaring)?;

            return Ok(values.intern_constant_term(ConstantTermData::TraitConstant { requirement, member })?);
        }

        let symbols = self.symbol_graph()?;
        let parameters = crate::compilation::binder::visible_generic_parameters(symbols, symbol);

        let substitution = crate::compilation::substitution::identity_substitution(
            values,
            bray_symbols::GenericOwnerId::try_new(symbol).expect("constant owns a generic environment"),
            &parameters,
        )?;

        let data = ConstantTermData::from(ConstantInstanceKey::new(definition, substitution, None));

        values.intern_constant_term(data).map_err(FactQueryError::SemanticValueStore)
    }
}
