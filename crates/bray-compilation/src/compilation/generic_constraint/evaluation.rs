use std::collections::BTreeMap;

use bray_bound_tree::{BoundSourceAnchor, BoundUnitKey};
use bray_checker::semantic_unit_context;
use bray_checker::{
    CheckedConstantTerms, ConstantChecker, ConstantEvaluationInput, ConstantEvaluator, DefaultConstantChecker,
    DefaultConstantEvaluator, closed_type_is_copyable, evaluate_generic_constraint_template,
    resolve_trait_application_template, resolve_type_expression_template, type_is_copyable_in_context,
};
use bray_diagnostics::{DiagnosticBag, DiagnosticResult};
use bray_source::SourceSpan;
use bray_symbols::{
    ConstantExpressionOccurrence, ConstantValueKind, GenericConstraintObligationKey, GenericConstraintTemplate,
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
    /// its parameters standing for themselves. A trait constraint counts once it names only concrete types, and any
    /// other constraint once the whole substitution is concrete, because a constraint about an open parameter can
    /// fail without being false for every type that the parameter stands for.
    pub(in crate::compilation) fn generic_declaration_disproven(
        &self,
        template: &GenericDeclarationTemplate,
        substitution: GenericSubstitutionId,
        cancellation: &CancellationToken,
    ) -> Result<bool, FactQueryError> {
        let values = self.semantic_value_store()?;
        let concrete = values.substitution_is_concrete(substitution);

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
                _ if concrete => self.evaluate_constraint(template.owner(), constraint, substitution, cancellation)?,
                _ => continue,
            };

            if *outcome.value() == ProofOutcome::Disproven {
                return Ok(true);
            }
        }

        Ok(false)
    }

    pub(super) fn evaluate_constraint(
        &self,
        owner: bray_symbols::GenericOwnerId,
        constraint: &GenericConstraintTemplate,
        substitution: GenericSubstitutionId,
        cancellation: &CancellationToken,
    ) -> Result<DiagnosticResult<ProofOutcome>, FactQueryError> {
        match constraint {
            GenericConstraintTemplate::Resolved(constraint) => match constraint.kind() {
                bray_symbols::CheckedConstraintKind::Predicate(_) => {
                    self.evaluate_imported_predicate_constraint(owner, constraint.ordinal(), substitution, cancellation)
                }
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

    fn evaluate_source_predicate_constraint(
        &self,
        unit: bray_declarations::SyntaxAnchor,
        expression: bray_symbols::DeclarationExpressionTemplate,
        substitution: GenericSubstitutionId,
        cancellation: &CancellationToken,
    ) -> Result<DiagnosticResult<ProofOutcome>, FactQueryError> {
        let key = self.constraint_unit_key(expression.owner(), unit)?;
        let bound = self.bound_unit_with_cancellation(key.clone(), cancellation)?;
        let semantics = self.expression_semantics_with_cancellation(key.clone(), cancellation)?;
        let patterns = self.patterns_with_cancellation(key.clone(), cancellation)?;

        let diagnostics = DiagnosticBag::merged_all([
            bound.result().diagnostics(),
            semantics.result().diagnostics(),
            patterns.result().diagnostics(),
        ]);

        if diagnostics.has_errors() {
            return Ok(DiagnosticResult::new(ProofOutcome::Recovered, diagnostics));
        }

        let root = bound
            .result()
            .value()
            .declaration_expression(expression.syntax())
            .ok_or_else(|| {
                let syntax = expression.syntax();

                SemanticQueryFailure::located_contract(
                    SemanticQueryContext::Unit(key.clone()),
                    SemanticQueryViolation::Missing(SemanticDataKind::BoundExpression),
                    SourceSpan::new(syntax.source_id(), syntax.range()),
                )
            })?;

        let references = self.concrete_call_references(
            bound.result().value(),
            semantics.result().value().selections(),
            substitution,
            None,
            &BTreeMap::new(),
            bray_checker::ConstantEvaluationLimits::default(),
            cancellation,
        )?;

        let (references, reference_diagnostics) = references;

        let context =
            CompilationCheckerContext::new(self.binding_context_for(bound.result().value().key(), cancellation)?);

        let semantic_context = semantic_unit_context(context.symbols(), bound.result().value());

        let request = bray_checker::CheckerUnitView::new(bound.result().value(), &semantic_context, &context);

        let resolver = super::super::constant::CompilationConstantCallResolver::new(self, cancellation)
            .with_substitution(substitution);

        let input = ConstantEvaluationInput::for_expression(semantics.result().value(), root, references, &resolver)
            .with_patterns(patterns.result().value());

        let values = self.semantic_value_store()?;

        let evaluated = if values.substitution_is_concrete(substitution) {
            checker_result(DefaultConstantEvaluator.evaluate_constant(request, &input))?.map(Some)
        } else {
            checker_result(DefaultConstantChecker.check_constant_term(request, &input))?.map(|term| {
                match values.constant_term_data(term) {
                    bray_symbols::ConstantTermData::Value(value) => Some(*value),
                    _ => None,
                }
            })
        };

        let diagnostics = DiagnosticBag::merged_all([
            &diagnostics,
            &reference_diagnostics,
            evaluated.diagnostics(),
        ]);

        if diagnostics.has_errors() {
            return Ok(DiagnosticResult::new(ProofOutcome::Recovered, diagnostics));
        }

        let outcome = match *evaluated.value() {
            Some(value) => constant_predicate_outcome(
                values,
                value,
                SemanticQueryContext::Expression { unit: key, expression: root },
            )?,
            None => ProofOutcome::Unknown,
        };

        Ok(DiagnosticResult::new(outcome, diagnostics))
    }

    fn evaluate_imported_predicate_constraint(
        &self,
        owner: bray_symbols::GenericOwnerId,
        ordinal: bray_symbols::SymbolOrdinal,
        substitution: GenericSubstitutionId,
        cancellation: &CancellationToken,
    ) -> Result<DiagnosticResult<ProofOutcome>, FactQueryError> {
        let values = self.semantic_value_store()?;

        if !values.substitution_is_concrete(substitution) {
            return Ok(DiagnosticResult::without_diagnostics(ProofOutcome::Unknown));
        }

        let binding_context = self.binding_context(cancellation)?;

        let Some(address) = binding_context
            .imported_semantic_address(owner.symbol())
            .map_err(super::super::binder::binding_query_error)?
        else {
            return Err(SemanticQueryFailure::contract(
                SemanticQueryContext::Symbol(owner.symbol()),
                SemanticQueryViolation::Missing(SemanticDataKind::ImportedTemplate),
            )
            .into());
        };

        let template_result = super::super::binder::imported_declaration_template_at(
            &binding_context,
            address,
            bray_bound_tree::CheckedTemplateKind::GenericConstraint,
            ordinal,
        )
        .map_err(super::super::binder::binding_query_error)?;

        let Some(template) = template_result.value() else {
            if template_result.diagnostics().has_errors() {
                return Ok(DiagnosticResult::new(
                    ProofOutcome::Recovered,
                    template_result.diagnostics().clone(),
                ));
            }

            return Err(SemanticQueryFailure::contract(
                SemanticQueryContext::Symbol(owner.symbol()),
                SemanticQueryViolation::Missing(SemanticDataKind::ImportedTemplate),
            )
            .into());
        };

        let context = CompilationCheckerContext::new(binding_context);

        let resolver = super::super::constant::CompilationConstantTemplateResolver::new(self, cancellation);

        let result_index = usize::try_from(template.template().result().raw()).map_err(|_| {
            SemanticQueryFailure::contract(
                SemanticQueryContext::Symbol(owner.symbol()),
                SemanticQueryViolation::CountOverflow {
                    data: SemanticDataKind::BoundExpression,
                    value: u64::from(template.template().result().raw()),
                },
            )
        })?;

        let result_type = template
            .template()
            .nodes()
            .get(result_index)
            .ok_or_else(|| {
                SemanticQueryFailure::contract(
                    SemanticQueryContext::Symbol(owner.symbol()),
                    SemanticQueryViolation::CountMismatch {
                        data: SemanticDataKind::BoundExpression,
                        expected: result_index.saturating_add(1),
                        actual: template.template().nodes().len(),
                    },
                )
            })?
            .ty();

        let diagnostic_span = self
            .dependency_interface_input(address.interface())
            .and_then(crate::request::DependencyInterfaceInput::dependency_span);

        let evaluated = checker_result(evaluate_generic_constraint_template(
            &context,
            template.template(),
            substitution,
            result_type,
            &resolver,
            diagnostic_span,
        ))?;

        let diagnostics = DiagnosticBag::merged_all([template_result.diagnostics(), evaluated.diagnostics()]);

        let Some(value) = evaluated.value() else {
            return Ok(DiagnosticResult::new(ProofOutcome::Recovered, diagnostics));
        };

        let outcome = constant_predicate_outcome(values, *value, SemanticQueryContext::Symbol(owner.symbol()))?;

        Ok(DiagnosticResult::new(outcome, diagnostics))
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

        let application_data = values.trait_application_data(application);

        let context = CompilationCheckerContext::new(self.binding_context(cancellation)?);

        let built_in = bray_checker::built_in_trait_operation(&context, subject, application);

        let outcome = if built_in.is_some() {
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

        let version = if syntax.source_id().is_generated() {
            let declaration = symbols
                .compiler_known_provider()
                .declaration_semantics_for_symbol(owner)
                .expect("generated constraint syntax belongs to its compiler-owned declaration");

            let fragment = declaration
                .surface()
                .syntax_fragment()
                .expect("compiler-owned constraint surface has valid preparsed syntax");

            assert_eq!(
                syntax.source_id(),
                fragment.source().source_id(),
                "constraint source matches its owning catalog fragment"
            );

            fragment.source().version()
        } else {
            self.source(syntax.source_id())
                .ok_or_else(|| {
                    SemanticQueryFailure::located_contract(
                        SemanticQueryContext::Symbol(owner),
                        SemanticQueryViolation::Missing(SemanticDataKind::SourceAnchor),
                        SourceSpan::new(syntax.source_id(), syntax.range()),
                    )
                })?
                .version()
        };

        let source = BoundSourceAnchor::new(syntax, version);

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

fn constant_predicate_outcome(
    values: &bray_symbols::SemanticValueStore,
    value: bray_symbols::ConstantValueId,
    context: SemanticQueryContext,
) -> Result<ProofOutcome, FactQueryError> {
    let value = values.constant_value_data(value);

    match value.kind() {
        ConstantValueKind::Boolean(true) => Ok(ProofOutcome::Proven),
        ConstantValueKind::Boolean(false) => Ok(ProofOutcome::Disproven),
        ConstantValueKind::Error => Ok(ProofOutcome::Recovered),
        kind => Err(SemanticQueryFailure::contract(
            context,
            SemanticQueryViolation::UnexpectedConstantValueKind(kind.clone()),
        )
        .into()),
    }
}
