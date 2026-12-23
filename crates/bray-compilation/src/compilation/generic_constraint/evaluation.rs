use std::collections::BTreeMap;

use bray_bound_tree::{BoundSourceAnchor, BoundUnitKey};
use bray_checker::{
    CheckedConstantTerms, TypeNormalizer, closed_type_is_copyable, resolve_trait_application_template,
    resolve_type_expression_template, type_is_copyable_in_context,
};
use bray_diagnostics::{DiagnosticBag, DiagnosticResult};
use bray_source::SourceSpan;
use bray_symbols::{
    ConstantExpressionOccurrence, GenericConstraintObligationKey, GenericConstraintTemplate,
    GenericDeclarationTemplate, GenericSubstitutionId, ImplementationRequirementKey, ImplementationSelection,
    ProofOutcome, TraitApplicationId, TraitApplicationTemplate, TraitSymbolId, TypeExpressionTemplate, TypeId,
};

use super::super::Compilation;
use super::super::checker::{CompilationCheckerContext, checker_result};
use super::super::substitution::identity_substitution;

use super::context::type_template_context;
use crate::compilation::{SemanticDataKind, SemanticQueryContext, SemanticQueryFailure, SemanticQueryViolation};
use crate::fact::{CancellationToken, CompilationFactKey, FactQueryError};

impl Compilation {
    pub(in crate::compilation) fn generic_declaration_may_be_satisfied(
        &self,
        template: &GenericDeclarationTemplate,
        cancellation: &CancellationToken,
    ) -> Result<bool, FactQueryError> {
        if template.constraints().is_empty() {
            return Ok(true);
        }

        let substitution =
            identity_substitution(self.semantic_value_store()?, template.owner(), template.parameters())?;

        let obligation = GenericConstraintObligationKey::new(template.owner(), substitution);

        let outcome = self.generic_constraint_satisfaction_with_cancellation(obligation, cancellation)?;

        Ok(*outcome.value() != ProofOutcome::Disproven)
    }

    /// Returns whether a constraint of a generic declaration is disproven under a substitution that may leave some of
    /// its parameters standing for themselves. A trait constraint counts once it names only concrete types, a predicate
    /// once it reads only known arguments, and any other constraint once the whole substitution is concrete, because a constraint about an open parameter can
    /// fail without being false for every type that the parameter stands for.
    pub(in crate::compilation) fn generic_declaration_disproven(
        &self,
        template: &GenericDeclarationTemplate,
        substitution: GenericSubstitutionId,
        cancellation: &CancellationToken,
    ) -> Result<bool, FactQueryError> {
        let values = self.semantic_value_store()?;
        let concrete = values.substitution_is_concrete(substitution);

        for substitution in self.element_substitutions(template.owner().symbol(), substitution)? {
            if self.generic_constraint_disproven(template, substitution, concrete, cancellation)? {
                return Ok(true);
            }
        }

        Ok(false)
    }

    fn generic_constraint_disproven(
        &self,
        template: &GenericDeclarationTemplate,
        substitution: GenericSubstitutionId,
        concrete: bool,
        cancellation: &CancellationToken,
    ) -> Result<bool, FactQueryError> {
        let values = self.semantic_value_store()?;

        for constraint in template.constraints() {
            let trait_constraint = match constraint {
                GenericConstraintTemplate::TraitSatisfaction { subject, application, .. } => {
                    let resolved =
                        self.resolve_trait_satisfaction_constraint(subject, application, substitution, cancellation)?;

                    *resolved.value()
                }
                GenericConstraintTemplate::Resolved(resolved) => match resolved.kind() {
                    bray_symbols::CheckedConstraintKind::TraitSatisfaction { subject, application } => Some((
                        values
                            .substitute_type(subject, substitution)
                            .map_err(FactQueryError::SemanticValueStore)?,
                        values
                            .substitute_trait_application(application, substitution)
                            .map_err(FactQueryError::SemanticValueStore)?,
                    )),
                    _ => None,
                },
                _ => None,
            };

            let outcome = match trait_constraint {
                Some((subject, application))
                    if values.type_is_concrete(subject)
                        && values
                            .substitution_is_concrete(values.trait_application_data(application).substitution()) =>
                {
                    self.evaluate_resolved_trait_satisfaction(
                        None,
                        subject,
                        application,
                        substitution,
                        cancellation,
                        DiagnosticBag::new(),
                    )?
                }
                // A predicate that reads only known arguments fails, whatever the others are.
                _ if concrete || is_predicate(constraint) => {
                    self.evaluate_constraint_once(template.owner(), constraint, substitution, cancellation)?
                }
                _ => continue,
            };

            if *outcome.value() == ProofOutcome::Disproven {
                return Ok(true);
            }
        }

        Ok(false)
    }

    /// Returns whether `constraint` of `owner` holds under `substitution`. The constraint of a built-in implementation
    /// for tuples holds when it holds for each element.
    pub(super) fn evaluate_constraint(
        &self,
        owner: bray_symbols::GenericOwnerId,
        constraint: &GenericConstraintTemplate,
        substitution: GenericSubstitutionId,
        cancellation: &CancellationToken,
    ) -> Result<DiagnosticResult<ProofOutcome>, FactQueryError> {
        let mut outcome = ProofOutcome::Proven;
        let mut diagnostics = DiagnosticBag::new();

        for substitution in self.element_substitutions(owner.symbol(), substitution)? {
            let (element, element_diagnostics) = self
                .evaluate_constraint_once(owner, constraint, substitution, cancellation)?
                .into_parts();

            outcome = outcome.and(element);
            diagnostics.add_range(element_diagnostics);
        }

        Ok(DiagnosticResult::new(outcome, diagnostics))
    }

    fn evaluate_constraint_once(
        &self,
        owner: bray_symbols::GenericOwnerId,
        constraint: &GenericConstraintTemplate,
        substitution: GenericSubstitutionId,
        cancellation: &CancellationToken,
    ) -> Result<DiagnosticResult<ProofOutcome>, FactQueryError> {
        match constraint {
            GenericConstraintTemplate::Resolved(constraint) => match constraint.kind() {
                bray_symbols::CheckedConstraintKind::Predicate(predicate) => self
                    .evaluate_imported_predicate_constraint(
                        owner,
                        constraint.ordinal(),
                        predicate.condition(),
                        substitution,
                        cancellation,
                    ),
                bray_symbols::CheckedConstraintKind::TraitSatisfaction { subject, application } => {
                    let values = self.semantic_value_store()?;

                    let subject = values
                        .substitute_type(subject, substitution)
                        .map_err(FactQueryError::SemanticValueStore)?;

                    let application = values
                        .substitute_trait_application(application, substitution)
                        .map_err(FactQueryError::SemanticValueStore)?;

                    self.evaluate_resolved_trait_satisfaction(
                        None,
                        subject,
                        application,
                        substitution,
                        cancellation,
                        DiagnosticBag::new(),
                    )
                }
                bray_symbols::CheckedConstraintKind::TypeEquality { left, right } => {
                    let values = self.semantic_value_store()?;

                    let left = values
                        .substitute_type(left, substitution)
                        .map_err(FactQueryError::SemanticValueStore)?;

                    let right = values
                        .substitute_type(right, substitution)
                        .map_err(FactQueryError::SemanticValueStore)?;

                    let left = self.normalize_constraint_type(left, cancellation)?;
                    let right = self.normalize_constraint_type(right, cancellation)?;

                    let diagnostics = DiagnosticBag::merged_all([left.diagnostics(), right.diagnostics()]);

                    Ok(DiagnosticResult::new(
                        if left.value() == right.value() {
                            ProofOutcome::Proven
                        } else {
                            ProofOutcome::Disproven
                        },
                        diagnostics,
                    ))
                }
                bray_symbols::CheckedConstraintKind::Condition { condition, subject } => {
                    let subject = self
                        .semantic_value_store()?
                        .substitute_type(subject, substitution)
                        .map_err(FactQueryError::SemanticValueStore)?;

                    self.condition_outcome(condition, subject, DiagnosticBag::new(), cancellation)
                }
            },
            GenericConstraintTemplate::TraitSatisfaction { unit, subject, application, .. } => {
                self.evaluate_trait_satisfaction_constraint(*unit, subject, application, substitution, cancellation)
            }
            GenericConstraintTemplate::TypeEquality { left, right, .. } => {
                self.evaluate_type_equality_constraint(left, right, substitution, cancellation)
            }
            GenericConstraintTemplate::Condition { condition, subject, .. } => {
                let resolved = self.resolve_constraint_templates(
                    subject.constant_expressions(),
                    cancellation,
                    |values, constants| resolve_constraint_type(values, subject, constants, substitution),
                )?;

                let (resolved, diagnostics) = resolved.into_parts();

                let Some(subject) = resolved else {
                    return Ok(DiagnosticResult::new(ProofOutcome::Recovered, diagnostics));
                };

                self.condition_outcome(*condition, subject, diagnostics, cancellation)
            }
            GenericConstraintTemplate::Source { unit, expression, .. } => {
                self.evaluate_source_predicate_constraint(*unit, *expression, substitution, cancellation)
            }
        }
    }

    fn evaluate_type_equality_constraint(
        &self,
        left: &TypeExpressionTemplate,
        right: &TypeExpressionTemplate,
        substitution: GenericSubstitutionId,
        cancellation: &CancellationToken,
    ) -> Result<DiagnosticResult<ProofOutcome>, FactQueryError> {
        let resolved = self.resolve_constraint_templates(
            left.constant_expressions().into_iter().chain(right.constant_expressions()),
            cancellation,
            |values, constants| {
                Ok((
                    resolve_constraint_type(values, left, constants, substitution)?,
                    resolve_constraint_type(values, right, constants, substitution)?,
                ))
            },
        )?;

        let (resolved, mut diagnostics) = resolved.into_parts();

        let Some((left, right)) = resolved else {
            return Ok(DiagnosticResult::new(ProofOutcome::Recovered, diagnostics));
        };

        let left = self.normalize_constraint_type(left, cancellation)?;
        let right = self.normalize_constraint_type(right, cancellation)?;

        diagnostics = diagnostics.merged(left.diagnostics());
        diagnostics = diagnostics.merged(right.diagnostics());

        Ok(DiagnosticResult::new(
            if left.value() == right.value() {
                ProofOutcome::Proven
            } else {
                ProofOutcome::Disproven
            },
            diagnostics,
        ))
    }

    /// Decides a type condition that a declaration requires of its generic arguments. A caller whose own arguments are
    /// still open can't be decided here, because what its declaration states isn't known.
    fn condition_outcome(
        &self,
        condition: bray_symbols::TypeCondition,
        subject: TypeId,
        diagnostics: DiagnosticBag,
        cancellation: &CancellationToken,
    ) -> Result<DiagnosticResult<ProofOutcome>, FactQueryError> {
        let subject = self.normalize_constraint_type(subject, cancellation)?;
        let diagnostics = diagnostics.merged(subject.diagnostics());
        let subject = *subject.value();

        let outcome = if self.type_condition_holds(condition, subject, &[], cancellation)? {
            ProofOutcome::Proven
        } else if self.semantic_value_store()?.type_is_concrete(subject) {
            ProofOutcome::Disproven
        } else {
            ProofOutcome::Unknown
        };

        Ok(DiagnosticResult::new(outcome, diagnostics))
    }

    fn normalize_constraint_type(
        &self,
        ty: TypeId,
        cancellation: &CancellationToken,
    ) -> Result<DiagnosticResult<TypeId>, FactQueryError> {
        let context = CompilationCheckerContext::new(self.binding_context(cancellation)?);
        let mut diagnostics = DiagnosticBag::new();
        let ty = bray_checker::normalize_type_valued_members(&context, ty, &mut diagnostics)?;

        Ok(DiagnosticResult::new(ty, diagnostics))
    }

    fn evaluate_trait_satisfaction_constraint(
        &self,
        unit: bray_declarations::SyntaxAnchor,
        subject: &TypeExpressionTemplate,
        application: &TraitApplicationTemplate,
        substitution: GenericSubstitutionId,
        cancellation: &CancellationToken,
    ) -> Result<DiagnosticResult<ProofOutcome>, FactQueryError> {
        let resolved = self.resolve_trait_satisfaction_constraint(subject, application, substitution, cancellation)?;

        let diagnostics = resolved.diagnostics().clone();

        let Some((subject, application)) = *resolved.value() else {
            return Ok(DiagnosticResult::new(ProofOutcome::Recovered, diagnostics));
        };

        self.evaluate_resolved_trait_satisfaction(
            Some(unit),
            subject,
            application,
            substitution,
            cancellation,
            diagnostics,
        )
    }

    /// Whether `subject` meets `application` under `substitution`, where the substitution makes both concrete.
    pub(in crate::compilation) fn trait_condition_holds(
        &self,
        subject: &TypeExpressionTemplate,
        application: &TraitApplicationTemplate,
        substitution: GenericSubstitutionId,
        cancellation: &CancellationToken,
    ) -> Result<bool, FactQueryError> {
        let resolved = self.resolve_trait_satisfaction_constraint(subject, application, substitution, cancellation)?;

        let Some((subject, application)) = *resolved.value() else {
            return Ok(false);
        };

        let outcome = self.evaluate_resolved_trait_satisfaction(
            None,
            subject,
            application,
            substitution,
            cancellation,
            DiagnosticBag::new(),
        )?;

        Ok(*outcome.value() == ProofOutcome::Proven)
    }

    /// Whether `subject` implements `application`, both stated in terms of the generic parameters that `substitution`
    /// gives arguments for.
    pub(in crate::compilation) fn resolved_trait_condition_holds(
        &self,
        subject: TypeId,
        application: TraitApplicationId,
        substitution: GenericSubstitutionId,
        cancellation: &CancellationToken,
    ) -> Result<bool, FactQueryError> {
        let values = self.semantic_value_store()?;

        let subject = values
            .substitute_type(subject, substitution)
            .map_err(FactQueryError::SemanticValueStore)?;

        let application = values
            .substitute_trait_application(application, substitution)
            .map_err(FactQueryError::SemanticValueStore)?;

        let checker = self.checker_context(cancellation)?;
        let mut normalizer = TypeNormalizer::new(&checker, Some(substitution));

        // `Self` in a generic implementation depends on the arguments too.
        let subject = normalizer.normalize_type(subject).map_err(FactQueryError::from)?;

        let application = normalizer
            .normalize_trait_application(application)
            .map_err(FactQueryError::from)?;

        let outcome = self.evaluate_resolved_trait_satisfaction(
            None,
            subject,
            application,
            substitution,
            cancellation,
            DiagnosticBag::new(),
        )?;

        Ok(*outcome.value() == ProofOutcome::Proven)
    }

    /// Decides whether `subject` implements `application`. The answer is unknown while the types that they name depend on
    /// generic parameters.
    pub(in crate::compilation) fn trait_condition_outcome(
        &self,
        subject: TypeId,
        application: TraitApplicationId,
        cancellation: &CancellationToken,
    ) -> Result<ProofOutcome, FactQueryError> {
        let values = self.semantic_value_store()?;
        let arguments = values.trait_application_data(application).substitution();

        let outcome = self.evaluate_resolved_trait_satisfaction(
            None,
            subject,
            application,
            arguments,
            cancellation,
            DiagnosticBag::new(),
        )?;

        let is_concrete = values.type_is_concrete(subject) && values.substitution_is_concrete(arguments);

        Ok(match *outcome.value() {
            ProofOutcome::Disproven if !is_concrete => ProofOutcome::Unknown,
            outcome => outcome,
        })
    }

    pub(super) fn resolve_trait_satisfaction_constraint(
        &self,
        subject: &TypeExpressionTemplate,
        application: &TraitApplicationTemplate,
        substitution: GenericSubstitutionId,
        cancellation: &CancellationToken,
    ) -> Result<DiagnosticResult<Option<(TypeId, TraitApplicationId)>>, FactQueryError> {
        self.resolve_constraint_templates(
            subject
                .constant_expressions()
                .into_iter()
                .chain(application.constant_expressions()),
            cancellation,
            |values, constants| {
                Ok((
                    resolve_constraint_type(values, subject, constants, substitution)?,
                    resolve_constraint_trait_application(values, application, constants, substitution)?,
                ))
            },
        )
    }

    fn resolve_constraint_templates<T>(
        &self,
        occurrences: impl IntoIterator<Item = ConstantExpressionOccurrence>,
        cancellation: &CancellationToken,
        resolve: impl FnOnce(&bray_symbols::SemanticValueStore, &CheckedConstantTerms) -> Result<T, FactQueryError>,
    ) -> Result<DiagnosticResult<Option<T>>, FactQueryError> {
        let mut terms = BTreeMap::new();
        let mut diagnostics = DiagnosticBag::new();

        for occurrence in occurrences {
            let result = self.embedded_constant_term_with_cancellation(occurrence, cancellation)?;

            diagnostics = diagnostics.merged(result.diagnostics());
            terms.insert(occurrence.key(), *result.value());
        }

        if diagnostics.has_errors() {
            return Ok(DiagnosticResult::new(None, diagnostics));
        }

        let constants = CheckedConstantTerms::try_from_terms(terms)
            .unwrap_or_else(|cause| panic!("semantic CheckedConstantTerms construction failed: cause={:?}", cause));

        let value = resolve(self.semantic_value_store()?, &constants)?;

        Ok(DiagnosticResult::new(Some(value), diagnostics))
    }

    fn evaluate_resolved_trait_satisfaction(
        &self,
        unit: Option<bray_declarations::SyntaxAnchor>,
        subject: TypeId,
        application: TraitApplicationId,
        substitution: GenericSubstitutionId,
        cancellation: &CancellationToken,
        mut diagnostics: DiagnosticBag,
    ) -> Result<DiagnosticResult<ProofOutcome>, FactQueryError> {
        let values = self.semantic_value_store()?;

        // The subject can be a type that a trait implementation gives, such as `Source(Iterable).Cursor`.
        let subject = self.normalize_constraint_type(subject, cancellation)?;

        diagnostics = diagnostics.merged(subject.diagnostics());

        let subject = *subject.value();
        let application_data = values.trait_application_data(application);

        let binding_context = self.binding_context(cancellation)?;

        let refined =
            crate::compilation::trait_refinement::applied_refined_trait_application(&binding_context, application)
                .map_err(crate::compilation::binder::binding_query_error)?;

        let context = CompilationCheckerContext::new(binding_context);

        let outcome = if let Some(refined) = refined {
            // A type meets a refinement when the implementation of the refined application promises enough.
            let requirement = ImplementationRequirementKey::new(subject, refined);

            let selection = self.implementation_selection_result_with_cancellation(requirement, cancellation)?;

            diagnostics = diagnostics.merged(selection.diagnostics());

            match selection.value() {
                ImplementationSelection::Selected(implementation) => {
                    if self.implementation_meets_refinement((subject, application), *implementation, cancellation)? {
                        ProofOutcome::Proven
                    } else {
                        ProofOutcome::Disproven
                    }
                }
                ImplementationSelection::Deferred => ProofOutcome::Unknown,
                ImplementationSelection::Unavailable | ImplementationSelection::Ambiguous(_) => ProofOutcome::Disproven,
            }
        } else if bray_checker::is_built_in_conversion(&context, subject, application)? {
            ProofOutcome::Proven
        } else if self.is_copyable_trait(application_data.definition())? {
            self.evaluate_copyable_constraint(unit, subject, substitution, cancellation, &mut diagnostics)?
        } else {
            let requirement = ImplementationRequirementKey::new(subject, application);

            let selection = self.implementation_selection_result_with_cancellation(requirement, cancellation)?;

            diagnostics = diagnostics.merged(selection.diagnostics());

            match selection.value() {
                ImplementationSelection::Selected(_) => ProofOutcome::Proven,
                ImplementationSelection::Deferred => ProofOutcome::Unknown,
                ImplementationSelection::Unavailable | ImplementationSelection::Ambiguous(_) => ProofOutcome::Disproven,
            }
        };

        Ok(DiagnosticResult::new(outcome, diagnostics))
    }

    fn evaluate_copyable_constraint(
        &self,
        unit: Option<bray_declarations::SyntaxAnchor>,
        subject: TypeId,
        substitution: GenericSubstitutionId,
        cancellation: &CancellationToken,
        diagnostics: &mut DiagnosticBag,
    ) -> Result<ProofOutcome, FactQueryError> {
        let values = self.semantic_value_store()?;

        let result = match unit {
            Some(unit) if !values.type_is_concrete(subject) => {
                let owner = values.generic_substitution_data(substitution).owner().symbol();

                let key = self.constraint_unit_key(owner, unit)?;

                let context = CompilationCheckerContext::new(self.binding_context_for(&key, cancellation)?);

                let semantic_context = bray_checker::SemanticUnitContext::Constraint(
                    bray_checker::DeclaredUnitContext::new(key, owner, owner),
                );

                checker_result(type_is_copyable_in_context(&context, &semantic_context, subject))?
            }
            Some(_) | None => {
                let context = CompilationCheckerContext::new(self.binding_context(cancellation)?);

                checker_result(closed_type_is_copyable(&context, subject))?
            }
        };

        *diagnostics = diagnostics.merged(result.diagnostics());

        Ok(if *result.value() {
            ProofOutcome::Proven
        } else {
            ProofOutcome::Disproven
        })
    }

    pub(in crate::compilation) fn is_copyable_trait(&self, definition: TraitSymbolId) -> Result<bool, FactQueryError> {
        let key = bray_compiler_known::CompilerKnownDeclarationKey::try_new("Copyable").ok_or_else(|| {
            SemanticQueryFailure::contract(
                SemanticQueryContext::Fact(CompilationFactKey::ProductSemantics),
                SemanticQueryViolation::Missing(SemanticDataKind::Symbol),
            )
        })?;

        Ok(self
            .available_compiler_known_symbols()
            .declaration_symbol::<TraitSymbolId>(&key)
            == Some(definition))
    }

    pub(in crate::compilation) fn constraint_unit_key(
        &self,
        owner: bray_symbols::AnySymbolId,
        syntax: bray_declarations::SyntaxAnchor,
    ) -> Result<BoundUnitKey, FactQueryError> {
        let symbols = self.symbol_graph()?;

        let owner_key = symbols.symbol_key(owner).ok_or_else(|| {
            SemanticQueryFailure::contract(
                SemanticQueryContext::Symbol(owner),
                SemanticQueryViolation::Missing(SemanticDataKind::Symbol),
            )
        })?;

        let source = self.syntax_source(syntax.source_id()).ok_or_else(|| {
            SemanticQueryFailure::located_contract(
                SemanticQueryContext::Symbol(owner),
                SemanticQueryViolation::Missing(SemanticDataKind::SourceAnchor),
                SourceSpan::new(syntax.source_id(), syntax.range()),
            )
        })?;

        let source = BoundSourceAnchor::new(syntax, source.version());

        BoundUnitKey::constraint(owner_key.clone(), source).ok_or_else(|| {
            SemanticQueryFailure::located_contract(
                SemanticQueryContext::Symbol(owner),
                SemanticQueryViolation::Missing(SemanticDataKind::BoundUnit),
                SourceSpan::new(syntax.source_id(), syntax.range()),
            )
            .into()
        })
    }
}

fn resolve_constraint_type(
    values: &bray_symbols::SemanticValueStore,
    template: &TypeExpressionTemplate,
    constants: &CheckedConstantTerms,
    substitution: GenericSubstitutionId,
) -> Result<TypeId, FactQueryError> {
    let resolved = resolve_type_expression_template(values, template, constants).ok_or_else(|| {
        SemanticQueryFailure::contract(
            type_template_context(template),
            SemanticQueryViolation::Missing(SemanticDataKind::Type),
        )
    })?;

    values
        .substitute_type(resolved, substitution)
        .map_err(FactQueryError::SemanticValueStore)
}

fn is_predicate(constraint: &GenericConstraintTemplate) -> bool {
    match constraint {
        GenericConstraintTemplate::Source { .. } => true,
        GenericConstraintTemplate::Resolved(constraint) => constraint.predicate().is_some(),
        GenericConstraintTemplate::TraitSatisfaction { .. }
        | GenericConstraintTemplate::TypeEquality { .. }
        | GenericConstraintTemplate::Condition { .. } => false,
    }
}

fn resolve_constraint_trait_application(
    values: &bray_symbols::SemanticValueStore,
    template: &TraitApplicationTemplate,
    constants: &CheckedConstantTerms,
    substitution: GenericSubstitutionId,
) -> Result<TraitApplicationId, FactQueryError> {
    let resolved = resolve_trait_application_template(values, template, constants).ok_or_else(|| {
        SemanticQueryFailure::contract(
            SemanticQueryContext::Symbol(template.definition().into()),
            SemanticQueryViolation::Missing(SemanticDataKind::TraitApplication),
        )
    })?;

    values
        .substitute_trait_application(resolved, substitution)
        .map_err(FactQueryError::SemanticValueStore)
}
