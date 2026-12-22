use std::collections::BTreeMap;

use bray_bound_tree::{AnyBoundNodeId, BoundExpressionId, BoundReferenceTarget, BoundUnit, CheckedSemanticSelections};
use bray_checker::{ConstantEvaluationLimits, ConstantReferenceResolution};
use bray_diagnostics::DiagnosticBag;
use bray_symbols::{
    AnyConstantDefinitionId, AnyLocalSymbolId, AnySymbolId, ConstantInstanceKey, ConstantTermData, ConstantValueId,
    GenericSubstitutionId, TypeId,
};

use super::super::support::{
    ConcreteReferenceContext, collect_constant_references, selected_implementation_for_reference,
};
use crate::compilation::Compilation;
use crate::compilation::{SemanticDataKind, SemanticQueryContext, SemanticQueryFailure, SemanticQueryViolation};
use crate::fact::{CancellationToken, FactQueryError};

impl Compilation {
    /// Resolves the constants that an expression names to their terms, with the errors of the constants around it.
    pub(in crate::compilation) fn symbolic_references(
        &self,
        bound: &BoundUnit,
        selections: &CheckedSemanticSelections,
        root: impl Into<AnyBoundNodeId>,
        cancellation: &CancellationToken,
    ) -> Result<(Vec<(BoundExpressionId, ConstantReferenceResolution)>, DiagnosticBag), FactQueryError> {
        let values = self.semantic_value_store()?;
        let mut diagnostics = DiagnosticBag::new();

        let references =
            super::super::support::collect_constant_references_from(bound, selections, root, |_, target, instance| {
                if let Some(reference) = instance {
                    return Ok(ConstantReferenceResolution::Term(reference));
                }

                match target {
                    BoundReferenceTarget::Surface(AnySymbolId::GenericConstParameter(parameter)) => values
                        .intern_constant_term(ConstantTermData::Parameter(parameter))
                        .map(ConstantReferenceResolution::Term)
                        .map_err(FactQueryError::SemanticValueStore),
                    BoundReferenceTarget::Surface(symbol) => {
                        let Some(definition) = AnyConstantDefinitionId::try_from_any(symbol) else {
                            return Ok(ConstantReferenceResolution::Invalid);
                        };

                        let term = self.constant_reference_term(definition.into_any())?;

                        Ok(ConstantReferenceResolution::Term(term))
                    }
                    BoundReferenceTarget::Local(AnyLocalSymbolId::Constant(constant)) => self
                        .block_constant_term(bound, constant, cancellation, &mut diagnostics)
                        .map(ConstantReferenceResolution::Term),
                    BoundReferenceTarget::Local(_) => Ok(ConstantReferenceResolution::Invalid),
                    BoundReferenceTarget::Entry(_) => panic!("a constant reference names a declaration, not `old`"),
                }
            })?;

        Ok((references, diagnostics))
    }

    pub(super) fn concrete_references(
        &self,
        bound: &BoundUnit,
        selections: &CheckedSemanticSelections,
        instance: ConstantInstanceKey,
        contextual_self: Option<(bray_symbols::SelfTypeContext, TypeId)>,
        limits: ConstantEvaluationLimits,
        cancellation: &CancellationToken,
    ) -> Result<(Vec<(BoundExpressionId, ConstantReferenceResolution)>, DiagnosticBag), FactQueryError> {
        self.collect_concrete_references(
            bound,
            selections,
            ConcreteReferenceContext {
                substitution: Some(instance.substitution()),
                selected_implementation: instance.selected_implementation(),
                contextual_self,
                parameters: &BTreeMap::new(),
                current_constant: Some(instance),
            },
            limits,
            cancellation,
        )
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "reference collection resolves one call under its substitution and selected implementation within the evaluation limits"
    )]
    pub(in crate::compilation) fn concrete_call_references(
        &self,
        bound: &BoundUnit,
        selections: &CheckedSemanticSelections,
        substitution: GenericSubstitutionId,
        selected_implementation: Option<bray_symbols::ImplementationInstanceId>,
        parameters: &BTreeMap<AnySymbolId, ConstantValueId>,
        limits: ConstantEvaluationLimits,
        cancellation: &CancellationToken,
    ) -> Result<(Vec<(BoundExpressionId, ConstantReferenceResolution)>, DiagnosticBag), FactQueryError> {
        self.collect_concrete_references(
            bound,
            selections,
            ConcreteReferenceContext {
                substitution: Some(substitution),
                selected_implementation,
                contextual_self: None,
                parameters,
                current_constant: None,
            },
            limits,
            cancellation,
        )
    }

    pub(in crate::compilation) fn concrete_embedded_references(
        &self,
        bound: &BoundUnit,
        selections: &CheckedSemanticSelections,
        limits: ConstantEvaluationLimits,
        cancellation: &CancellationToken,
    ) -> Result<(Vec<(BoundExpressionId, ConstantReferenceResolution)>, DiagnosticBag), FactQueryError> {
        self.collect_concrete_references(
            bound,
            selections,
            ConcreteReferenceContext {
                substitution: None,
                selected_implementation: None,
                contextual_self: None,
                parameters: &BTreeMap::new(),
                current_constant: None,
            },
            limits,
            cancellation,
        )
    }

    fn collect_concrete_references(
        &self,
        bound: &BoundUnit,
        selections: &CheckedSemanticSelections,
        context: ConcreteReferenceContext<'_>,
        limits: ConstantEvaluationLimits,
        cancellation: &CancellationToken,
    ) -> Result<(Vec<(BoundExpressionId, ConstantReferenceResolution)>, DiagnosticBag), FactQueryError> {
        let values = self.semantic_value_store()?;

        let substitution = context
            .substitution
            .map(|substitution| values.generic_substitution_data(substitution));

        let mut dependency_diagnostics = DiagnosticBag::new();
        let unit = bound.key().clone();

        let references = collect_constant_references(bound, selections, |expression, target, instance| {
            if let Some(instance) = instance {
                let term = match context.substitution {
                    Some(substitution) => values
                        .substitute_constant_term(instance, substitution)
                        .map_err(FactQueryError::SemanticValueStore)?,
                    None => instance,
                };

                let term = match context.contextual_self {
                    Some((self_context, subject)) => values
                        .substitute_contextual_self_in_constant_term(term, self_context, subject)
                        .map_err(FactQueryError::SemanticValueStore)?,
                    None => term,
                };

                return self.resolve_constant_term_reference(
                    term,
                    context.selected_implementation,
                    limits,
                    cancellation,
                    &mut dependency_diagnostics,
                );
            }

            match target {
                BoundReferenceTarget::Surface(symbol) if context.parameters.contains_key(&symbol) => context
                    .parameters
                    .get(&symbol)
                    .copied()
                    .map(ConstantReferenceResolution::Value)
                    .ok_or_else(|| {
                        SemanticQueryFailure::contract(
                            SemanticQueryContext::Expression { unit: unit.clone(), expression },
                            SemanticQueryViolation::Missing(SemanticDataKind::LiteralValue),
                        )
                        .into()
                    }),
                BoundReferenceTarget::Surface(AnySymbolId::GenericConstParameter(parameter)) => {
                    let Some(substitution) = &substitution else {
                        // A closed expression can still name a parameter where the evaluation never arrives.
                        return values
                            .intern_constant_term(ConstantTermData::Parameter(parameter))
                            .map(ConstantReferenceResolution::Term)
                            .map_err(FactQueryError::SemanticValueStore);
                    };

                    let Some(bray_symbols::GenericArgument::Constant(term)) =
                        substitution.argument_for(bray_symbols::GenericParameterSymbolId::Const(parameter))
                    else {
                        return Err(SemanticQueryFailure::contract(
                            SemanticQueryContext::Expression { unit: unit.clone(), expression },
                            SemanticQueryViolation::Missing(SemanticDataKind::ConstantTerm),
                        )
                        .into());
                    };

                    let checker = self.checker_context(cancellation)?;

                    let normalized = bray_checker::CheckerRequestContext::normalize_constant_argument(
                        &checker,
                        parameter,
                        context.substitution.expect("concrete reference retains substitution"),
                        None,
                        term,
                    )
                    .map_err(FactQueryError::from)?;

                    dependency_diagnostics = dependency_diagnostics.merged(normalized.diagnostics());

                    let term = *normalized.value();

                    Ok(match values.constant_term_data(term) {
                        ConstantTermData::Value(value) => ConstantReferenceResolution::Value(*value),
                        // The argument depends on a generic parameter around the call.
                        _ => ConstantReferenceResolution::Term(term),
                    })
                }
                BoundReferenceTarget::Surface(symbol) => {
                    let Some(definition) = AnyConstantDefinitionId::try_from_any(symbol) else {
                        return Err(SemanticQueryFailure::contract(
                            SemanticQueryContext::Symbol(symbol),
                            SemanticQueryViolation::Unsupported(SemanticDataKind::ConstantDefinition),
                        )
                        .into());
                    };

                    let dependency = if let Some(instance) =
                        context.current_constant.filter(|instance| definition == instance.definition())
                    {
                        instance
                    } else {
                        ConstantInstanceKey::new(
                            definition,
                            {
                                let parameters = crate::compilation::binder::visible_generic_parameters(
                                    self.symbol_graph()?,
                                    symbol,
                                );

                                let identity = crate::compilation::substitution::identity_substitution(
                                    values,
                                    bray_symbols::GenericOwnerId::try_new(symbol)
                                        .expect("constant owns a generic environment"),
                                    &parameters,
                                )?;

                                match context.substitution {
                                    Some(substitution) => values
                                        .substitute_generic_substitution(identity, substitution)
                                        .map_err(FactQueryError::SemanticValueStore)?,
                                    None => identity,
                                }
                            },
                            selected_implementation_for_reference(definition, context.selected_implementation),
                        )
                    };

                    match self.constant_instance_with_limits(dependency, limits, cancellation) {
                        Ok(result) => {
                            dependency_diagnostics = dependency_diagnostics.merged(result.diagnostics());

                            Ok(ConstantReferenceResolution::Evaluated(result.value().clone()))
                        }
                        Err(FactQueryError::Cycle(_)) => Ok(ConstantReferenceResolution::Cycle {
                            definition: self.constant_definition_span(definition)?,
                        }),
                        Err(error) => Err(error),
                    }
                }
                BoundReferenceTarget::Local(AnyLocalSymbolId::Constant(constant)) => match context.substitution {
                    Some(substitution) => self.instantiated_block_constant_reference(
                        bound,
                        constant,
                        substitution,
                        context.contextual_self,
                        cancellation,
                        &mut dependency_diagnostics,
                    ),
                    None => self.block_constant_reference(bound, constant, cancellation, &mut dependency_diagnostics),
                },
                BoundReferenceTarget::Entry(_) => panic!("a constant reference names a declaration, not `old`"),
                BoundReferenceTarget::Local(_) => Err(SemanticQueryFailure::contract(
                    SemanticQueryContext::Expression { unit: unit.clone(), expression },
                    SemanticQueryViolation::Unsupported(SemanticDataKind::ConstantDefinition),
                )
                .into()),
            }
        })?;

        Ok((references, dependency_diagnostics))
    }
}
