use bray_bound_tree::{
    BoundUnitKey, CheckedTemplate, CheckedTemplateInputKind, CheckedTemplateKind, CheckedTemplateOperation,
};
use bray_checker::{
    ConstantChecker, ConstantForm, ConstantTermInput, DefaultConstantChecker, evaluate_generic_constraint_template,
    semantic_unit_context,
};
use bray_diagnostics::{DiagnosticBag, DiagnosticResult};
use bray_source::SourceSpan;
use bray_symbols::{
    ConstantValueKind, GenericArgument, GenericSubstitutionId, ProofOutcome, SemanticReference, SemanticValue,
    SemanticValueStore,
};

use super::super::Compilation;
use super::super::checker::{CompilationCheckerContext, checker_result};
use super::super::template::generic_template_inputs;
use crate::compilation::{SemanticDataKind, SemanticQueryContext, SemanticQueryFailure, SemanticQueryViolation};
use crate::fact::{CancellationToken, FactQueryError};

impl Compilation {
    pub(super) fn evaluate_source_predicate_constraint(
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

        let (references, reference_diagnostics) = self.symbolic_references(
            bound.result().value(),
            semantics.result().value().selections(),
            root,
            cancellation,
        )?;

        let context =
            CompilationCheckerContext::new(self.binding_context_for(bound.result().value().key(), cancellation)?);

        let semantic_context = semantic_unit_context(context.symbols(), bound.result().value());

        let request = bray_checker::CheckerUnitView::new(bound.result().value(), &semantic_context, &context);

        let resolver = super::super::constant::CompilationConstantCallResolver::new(self, cancellation)
            .with_substitution(substitution);

        let input = ConstantTermInput::for_expression(semantics.result().value(), root, references, &resolver);

        let condition = checker_result(DefaultConstantChecker.check_constant_term(request, &input))?;
        let span = expression.syntax();
        let span = SourceSpan::new(span.source_id(), span.range());

        let evaluated = match condition.value() {
            _ if condition.diagnostics().has_errors() => {
                DiagnosticResult::new(ProofOutcome::Recovered, condition.diagnostics().clone())
            }
            ConstantForm::Term(term) => {
                self.predicate_term_outcome(expression.owner(), *term, substitution, Some(span), cancellation)?
            }
            // Only running the code of the clause decides it.
            ConstantForm::Code(_) => self.run_source_predicate(&key, expression, substitution, span, cancellation)?,
        };

        // A clause that can fail has an error where it is written, whatever its arguments are.
        if evaluated.diagnostics().has_errors() && self.condition_unit_errors(&key, cancellation)?.is_some() {
            return Ok(DiagnosticResult::new(ProofOutcome::Recovered, diagnostics));
        }

        let diagnostics = DiagnosticBag::merged_all([
            &diagnostics,
            &reference_diagnostics,
            evaluated.diagnostics(),
        ]);

        let outcome = if diagnostics.has_errors() {
            ProofOutcome::Recovered
        } else {
            *evaluated.value()
        };

        Ok(DiagnosticResult::new(outcome, diagnostics))
    }

    /// Decides a constraint by running its code. It is unknown when the code uses an argument that isn't known.
    fn run_source_predicate(
        &self,
        key: &BoundUnitKey,
        expression: bray_symbols::DeclarationExpressionTemplate,
        substitution: GenericSubstitutionId,
        span: SourceSpan,
        cancellation: &CancellationToken,
    ) -> Result<DiagnosticResult<ProofOutcome>, FactQueryError> {
        let symbols = self.symbol_graph()?;
        let parameters = crate::compilation::binder::visible_generic_parameters(symbols, expression.owner());

        let built = self.checked_source_template(
            key.clone(),
            CheckedTemplateKind::GenericConstraint,
            expression.syntax(),
            generic_template_inputs(self, parameters)?,
            cancellation,
        )?;

        let Some(template) = built.value() else {
            return Ok(DiagnosticResult::new(ProofOutcome::Recovered, built.diagnostics().clone()));
        };

        if !uses_known_arguments(self.semantic_value_store()?, &template.template, substitution)? {
            return Ok(DiagnosticResult::without_diagnostics(ProofOutcome::Unknown));
        }

        let context = CompilationCheckerContext::new(self.binding_context_for(key, cancellation)?);
        let resolver = super::super::constant::CompilationConstantTemplateResolver::new(self, cancellation);

        let evaluated = checker_result(evaluate_generic_constraint_template(
            &context,
            &template.template,
            substitution,
            self.target_property_type(bray_target::TargetPropertyKind::ScalarBool)?,
            &resolver,
            Some(span),
        ))?;

        let outcome = match evaluated.value() {
            Some(value) => constant_predicate_outcome(
                self.semantic_value_store()?,
                *value,
                SemanticQueryContext::Unit(key.clone()),
            )?,
            None => ProofOutcome::Recovered,
        };

        Ok(DiagnosticResult::new(outcome, evaluated.diagnostics().clone()))
    }

    /// Returns the errors that the check of a `with(...)` clause or of a predicate finds, whatever its arguments are.
    pub(in crate::compilation) fn condition_unit_errors(
        &self,
        key: &BoundUnitKey,
        cancellation: &CancellationToken,
    ) -> Result<Option<DiagnosticBag>, FactQueryError> {
        match self.lowered_unit_with_cancellation(key.clone(), cancellation) {
            Ok(lowered) if lowered.diagnostics().has_errors() => Ok(Some(lowered.diagnostics().clone())),
            Ok(_) | Err(FactQueryError::Cycle(_)) => Ok(None),
            Err(error) => Err(error),
        }
    }

    /// Decides the condition of a predicate constraint. It holds or fails when it reads only arguments that are known, and
    /// is unknown otherwise.
    fn predicate_term_outcome(
        &self,
        owner: bray_symbols::AnySymbolId,
        condition: bray_symbols::ConstantTermId,
        substitution: GenericSubstitutionId,
        span: Option<SourceSpan>,
        cancellation: &CancellationToken,
    ) -> Result<DiagnosticResult<ProofOutcome>, FactQueryError> {
        let condition = self
            .semantic_value_store()?
            .substitute_constant_term(condition, substitution)
            .map_err(FactQueryError::SemanticValueStore)?;

        self.closed_term_outcome(SemanticQueryContext::Symbol(owner), condition, span, cancellation)
    }

    /// Decides the condition of a predicate that is written for the arguments it is about.
    pub(super) fn closed_predicate_outcome(
        &self,
        condition: bray_symbols::ConstantTermId,
        cancellation: &CancellationToken,
    ) -> Result<ProofOutcome, FactQueryError> {
        let context = SemanticQueryContext::Fact(crate::fact::CompilationFactKey::CheckDiagnostics);

        Ok(*self.closed_term_outcome(context, condition, None, cancellation)?.value())
    }

    fn closed_term_outcome(
        &self,
        query_context: SemanticQueryContext,
        condition: bray_symbols::ConstantTermId,
        span: Option<SourceSpan>,
        cancellation: &CancellationToken,
    ) -> Result<DiagnosticResult<ProofOutcome>, FactQueryError> {
        let values = self.semantic_value_store()?;

        if !values.constant_term_is_closed(condition) {
            return Ok(DiagnosticResult::without_diagnostics(ProofOutcome::Unknown));
        }

        let context = CompilationCheckerContext::new(self.binding_context(cancellation)?);
        let resolver = super::super::constant::CompilationConstantTemplateResolver::new(self, cancellation);
        let boolean = self.target_property_type(bray_target::TargetPropertyKind::ScalarBool)?;

        let evaluated = checker_result(bray_checker::evaluate_constant_term(
            &context, condition, boolean, &resolver, span,
        ))?;

        let Some(value) = evaluated.value() else {
            return Ok(DiagnosticResult::new(ProofOutcome::Recovered, evaluated.diagnostics().clone()));
        };

        let outcome = constant_predicate_outcome(values, value.value(), query_context)?;

        Ok(DiagnosticResult::new(outcome, evaluated.diagnostics().clone()))
    }

    /// Decides a predicate constraint of an imported declaration. The constraint's template is evaluated when every
    /// generic argument is known, and its condition otherwise.
    pub(super) fn evaluate_imported_predicate_constraint(
        &self,
        owner: bray_symbols::GenericOwnerId,
        ordinal: bray_symbols::SymbolOrdinal,
        condition: Option<bray_symbols::ConstantTermId>,
        substitution: GenericSubstitutionId,
        cancellation: &CancellationToken,
    ) -> Result<DiagnosticResult<ProofOutcome>, FactQueryError> {
        let values = self.semantic_value_store()?;

        if !values.substitution_is_concrete(substitution) {
            return match condition {
                Some(condition) => {
                    self.predicate_term_outcome(owner.symbol(), condition, substitution, None, cancellation)
                }
                None => Ok(DiagnosticResult::without_diagnostics(ProofOutcome::Unknown)),
            };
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
            CheckedTemplateKind::GenericConstraint,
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
}

/// Whether the code of a clause uses only generic arguments that are known, whatever the others are.
fn uses_known_arguments(
    values: &SemanticValueStore,
    template: &CheckedTemplate,
    substitution: GenericSubstitutionId,
) -> Result<bool, FactQueryError> {
    if values.substitution_is_concrete(substitution) {
        return Ok(true);
    }

    let arguments = values.generic_substitution_data(substitution);

    for node in template.nodes() {
        if let CheckedTemplateOperation::Input(input) = node.operation() {
            let input = usize::try_from(input.raw()).expect("a template input fits in the address space");

            let (CheckedTemplateInputKind::GenericType(parameter)
            | CheckedTemplateInputKind::GenericConstant(parameter)) = template.inputs()[input].kind()
            else {
                panic!("a constraint has only generic inputs");
            };

            let argument = arguments
                .bindings()
                .iter()
                .find(|binding| binding.parameter().into_any() == *parameter);

            let known = match argument.map(|binding| binding.argument()) {
                Some(GenericArgument::Type(ty)) => values.type_is_concrete(ty),
                Some(GenericArgument::Constant(term)) => values.constant_term_is_closed(term),
                None => false,
            };

            if !known {
                return Ok(false);
            }
        }

        let node = values.substitute_value(node, substitution)?;
        let mut known = true;

        node.references(|reference| {
            known &= match reference {
                SemanticReference::Type(ty) => values.type_is_concrete(ty),
                SemanticReference::ConstantTerm(term) => values.constant_term_is_closed(term),
                SemanticReference::Substitution(arguments) => values.substitution_is_concrete(arguments),
                SemanticReference::TraitApplication(application) => {
                    values.substitution_is_concrete(values.trait_application_data(application).substitution())
                }
                SemanticReference::CallableInstance(callable) => {
                    values.substitution_is_concrete(values.callable_instance_data(callable).substitution())
                }
                SemanticReference::ImplementationInstance(implementation) => {
                    values.substitution_is_concrete(values.implementation_instance_data(implementation).substitution())
                }
                SemanticReference::ImplementationRequirement(requirement) => {
                    values.type_is_concrete(requirement.subject())
                        && values.substitution_is_concrete(
                            values.trait_application_data(requirement.trait_application()).substitution(),
                        )
                }
                SemanticReference::ConstantValue(_) | SemanticReference::Symbol(_) => true,
                // A constraint can't read a static.
                SemanticReference::StaticReference(_) => false,
            };
        });

        if !known {
            return Ok(false);
        }
    }

    Ok(true)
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
