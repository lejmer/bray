use bray_bound_tree::{BoundUnit, BoundUnitKey, CheckedTemplateKind};
use bray_declarations::SyntaxAnchor;
use bray_diagnostics::{DiagnosticBag, DiagnosticId, DiagnosticResult};
use bray_source::SourceSpan;

use super::{SourceTemplate, SourceTemplateInput, SourceTemplateRequest, build_source_template};
use crate::compilation::Compilation;
use crate::fact::FactQueryError;

impl Compilation {
    pub(in crate::compilation) fn checked_source_template(
        &self,
        key: BoundUnitKey,
        kind: CheckedTemplateKind,
        expression: SyntaxAnchor,
        mut inputs: Vec<SourceTemplateInput>,
        cancellation: &crate::fact::CancellationToken,
    ) -> Result<DiagnosticResult<Option<SourceTemplate>>, FactQueryError> {
        let bound = self.bound_unit_with_cancellation(key.clone(), cancellation)?;

        let semantics = self.expression_semantics_with_cancellation(key.clone(), cancellation)?;

        let context = self.binding_context(cancellation)?;

        let declared = self.declared_value_type_templates_with_cancellation(key.clone(), cancellation)?;

        let mut diagnostics = DiagnosticBag::new();

        self.resolve_template_input_types(
            &mut inputs,
            declared.result().value().evidence(),
            &mut diagnostics,
            cancellation,
        )?;

        let patterns = self.patterns_with_cancellation(key.clone(), cancellation)?;

        let body = self.body_behavior_with_cancellation(key.clone(), cancellation)?;
        let execution = self.declared_unit_execution_requirements(&key, cancellation)?;

        for bag in [
            bound.result().diagnostics(),
            semantics.result().diagnostics(),
            declared.result().diagnostics(),
            patterns.result().diagnostics(),
            body.result().diagnostics(),
            execution.diagnostics(),
        ] {
            diagnostics.add_range(bag.clone());
        }

        if diagnostics.has_errors() {
            return Ok(DiagnosticResult::new(None, diagnostics));
        }

        let checked = semantics.result().value();

        if body.result().value().is_recovered() {
            self.report_incomplete_initializer(bound.result().value(), &mut diagnostics);

            return Ok(DiagnosticResult::new(None, diagnostics));
        }

        let view = bound.result().value().view();

        // Code that uses a declaration with an error can have a type that nobody knows. The declaration has the report.
        // The name that a call or a path starts with can do without a type of its own.
        if checked.types().entries().iter().any(|entry| {
            entry.result().is_recovered()
                && !view.is_callee(entry.expression())
                && !view.is_compile_time_qualifier(entry.expression(), Some(checked.selections()))
        }) {
            return Ok(DiagnosticResult::new(None, diagnostics));
        }

        let behavior = body.result().value();

        // The body check holds these to constant evaluation.
        let constant_eligible = match key.kind() {
            bray_bound_tree::BoundUnitKind::RuntimeDefault => {
                self.unit_requires_constant_evaluation(&key, cancellation)?
            }
            _ => self.initializer_needs_check(&key, cancellation)?,
        };

        let native_behavior = bray_bound_tree::CheckedTemplateBehavior::new(
            bray_bound_tree::CheckedTemplateExecution::new(execution.value().iter().map(|requirement| {
                bray_bound_tree::CheckedTemplateExecutionRequirement::new(requirement.declaration())
            }))
            .with_constant_eligibility(constant_eligible),
            behavior
                .static_dependencies()
                .iter()
                .copied()
                .map(bray_symbols::StaticDependency::new),
        );

        let storage = self.storage_plan_with_cancellation(key.clone(), cancellation)?;

        diagnostics.add_range(storage.result().diagnostics().clone());

        // Code that runs calls a lambda through the lambda's own template, which has these errors.
        if !kind.runs_code() {
            self.add_constant_lambda_errors(bound.result().value(), &mut diagnostics, cancellation)?;
        }

        if diagnostics.has_errors() {
            return Ok(DiagnosticResult::new(None, diagnostics));
        }

        if matches!(
            key.kind(),
            bray_bound_tree::BoundUnitKind::ConstantTemplate | bray_bound_tree::BoundUnitKind::EmbeddedConstant
        ) {
            match self.lowered_unit_with_cancellation(key.clone(), cancellation) {
                Ok(lowered) => {
                    diagnostics.add_range(lowered.diagnostics().iter().cloned());

                    if lowered.value().is_none() && !diagnostics.has_errors() {
                        self.report_incomplete_initializer(bound.result().value(), &mut diagnostics);

                        return Ok(DiagnosticResult::new(None, diagnostics));
                    }
                }
                // The check of a function that the initializer calls needs the value of the constant. The evaluation
                // finds the same cycle and reports it.
                Err(FactQueryError::Cycle(_)) => {}
                Err(error) => return Err(error),
            }

            if diagnostics.has_errors() {
                return Ok(DiagnosticResult::new(None, diagnostics));
            }
        }

        if kind == CheckedTemplateKind::ConstantCallableBody {
            self.add_constant_body_errors(&key, &mut diagnostics, cancellation)?;

            if diagnostics.has_errors() {
                return Ok(DiagnosticResult::new(None, diagnostics));
            }
        }

        let declared_type = match key.kind() {
            bray_bound_tree::BoundUnitKind::ConstantTemplate
            | bray_bound_tree::BoundUnitKind::EmbeddedConstant
            | bray_bound_tree::BoundUnitKind::RuntimeDefault => Some(self.initializer_type(&key, cancellation)?),
            _ => None,
        };

        let template = build_source_template(
            &context,
            SourceTemplateRequest {
                kind,
                unit: bound.result().value(),
                patterns: patterns.result().value(),
                types: checked.types(),
                selections: checked.selections(),
                literals: checked.literals(),
                storage: storage.result().value(),
                expression,
                declared_type,
                inputs,
                behavior: native_behavior,
            },
        )?;

        let (template, template_diagnostics) = template.into_parts();

        Ok(DiagnosticResult::new(template, diagnostics.merged(&template_diagnostics)))
    }

    /// Reports an initializer that contains code without a meaning there, such as a `return`. A syntax error already has
    /// its own report.
    fn report_incomplete_initializer(&self, bound: &BoundUnit, diagnostics: &mut DiagnosticBag) {
        let whole = bound.key().source().syntax();

        if whole.is_recovered() {
            return;
        }

        let cause = bound
            .tree()
            .expressions()
            .find(|(_, expression)| expression.is_recovered())
            .map_or(whole, |(_, expression)| expression.origin().source_anchor().syntax());

        diagnostics.add(bray_checker::constant_eligibility_diagnostic(
            DiagnosticId::from_index(diagnostics.len()),
            bound,
            SourceSpan::new(cause.source_id(), cause.range()),
        ));
    }

    /// Adds the errors of a callable body that constant evaluation reads. Only a body that keeps what its declaration
    /// promises has a value.
    fn add_constant_body_errors(
        &self,
        key: &BoundUnitKey,
        diagnostics: &mut DiagnosticBag,
        cancellation: &crate::fact::CancellationToken,
    ) -> Result<(), FactQueryError> {
        let body = self.lowered_unit_with_cancellation(key.clone(), cancellation)?;

        diagnostics.add_range(body.diagnostics().clone());

        Ok(())
    }

    /// Adds the errors of the `const` lambdas in a unit, whose templates become parts of the template of the unit.
    fn add_constant_lambda_errors(
        &self,
        unit: &bray_bound_tree::BoundUnit,
        diagnostics: &mut DiagnosticBag,
        cancellation: &crate::fact::CancellationToken,
    ) -> Result<(), FactQueryError> {
        let mut pending = unit.nested_units().to_vec();

        while let Some(key) = pending.pop() {
            if self.unit_requires_constant_evaluation(&key, cancellation)? {
                self.add_constant_body_errors(&key, diagnostics, cancellation)?;
            }

            let nested = self.bound_unit_with_cancellation(key, cancellation)?;

            pending.extend(nested.result().value().nested_units().iter().cloned());
        }

        Ok(())
    }
}
