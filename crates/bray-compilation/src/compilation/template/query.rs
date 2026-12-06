use std::sync::Arc;

use bray_bound_tree::{BoundUnitKey, CheckedTemplate, CheckedTemplateKind};
use bray_checker::ConstantContractEntry;
use bray_declarations::SyntaxAnchor;
use bray_diagnostics::{DiagnosticBag, DiagnosticResult};

use super::{SourceTemplateInput, SourceTemplateRequest, build_source_template};
use crate::compilation::Compilation;
use crate::fact::FactQueryError;

/// A checked template built from source.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub(in crate::compilation) struct SourceTemplate {
    pub(in crate::compilation) template: CheckedTemplate,
    /// The asserted postconditions that the checks of a constant callable body name by position:
    /// those of the callable, and then those of each lambda that the body applies. Another kind
    /// of template has none.
    pub(in crate::compilation) postconditions: Arc<[ConstantContractEntry]>,
}

impl Compilation {
    pub(in crate::compilation) fn checked_source_template(
        &self,
        key: BoundUnitKey,
        kind: CheckedTemplateKind,
        expression: SyntaxAnchor,
        mut inputs: Vec<SourceTemplateInput>,
        dependency: bray_symbols::DependencyContractTemplateId,
        cancellation: &crate::fact::CancellationToken,
    ) -> Result<DiagnosticResult<Option<SourceTemplate>>, FactQueryError> {
        let bound = self.bound_unit_with_cancellation(key.clone(), cancellation)?;

        let semantics = self.expression_semantics_with_cancellation(key.clone(), cancellation)?;

        let context = self.binding_context(cancellation)?;

        let declared =
            self.declared_value_type_templates_with_cancellation(key.clone(), cancellation)?;

        let mut diagnostics = DiagnosticBag::new();

        self.resolve_template_input_types(
            &mut inputs,
            declared.result().value().evidence(),
            &mut diagnostics,
            cancellation,
        )?;

        let result_dependencies =
            crate::compilation::binder::expression_result_dependencies(&context, &key)
                .map_err(crate::compilation::binder::binding_query_error)?;

        let patterns = self.patterns_with_cancellation(key.clone(), cancellation)?;

        let body = self.body_behavior_with_cancellation(key.clone(), cancellation)?;
        let checked_body = self.body_semantics_with_cancellation(key.clone(), cancellation)?;

        for bag in [
            bound.result().diagnostics(),
            semantics.result().diagnostics(),
            declared.result().diagnostics(),
            result_dependencies.diagnostics(),
            patterns.result().diagnostics(),
            body.result().diagnostics(),
            checked_body.result().diagnostics(),
        ] {
            diagnostics.add_range(bag.clone());
        }

        if diagnostics.has_errors() {
            return Ok(DiagnosticResult::new(None, diagnostics));
        }

        assert!(
            !body.result().value().is_recovered(),
            "complete checked source template retains its body behavior: {key:?}"
        );

        let behavior = body.result().value();

        let dependency = crate::compilation::binder::extend_dependency_contract_with_statics(
            &context,
            dependency,
            behavior.static_dependencies(),
        )
        .map_err(crate::compilation::binder::binding_query_error)?;

        let mut properties = Vec::new();
        let mut constant_eligible = false;

        if key.kind() == bray_bound_tree::BoundUnitKind::RuntimeDefault {
            constant_eligible = !self
                .check_predicate_eligibility(&key, cancellation)?
                .has_errors();

            for property in [
                bray_checker::ExecutionProperty::Pure,
                bray_checker::ExecutionProperty::Total,
            ] {
                if constant_eligible
                    || self
                        .certify_execution_obligation(
                            &key,
                            bray_checker::ExecutionObligation::Property(property, None),
                            &mut DiagnosticBag::new(),
                            false,
                            cancellation,
                        )?
                        .0
                        .is_none()
                {
                    properties.push(property);
                }
            }
        }

        let total = properties.contains(&bray_checker::ExecutionProperty::Total);

        let may_unwind = !total
            && self
                .unwind_behavior(key.clone(), cancellation)?
                .result()
                .value()
                .may_unwind();

        let cancellation_behavior = if total {
            bray_symbols::CurrentRunCancellation::NotEntered
        } else {
            behavior.current_run_cancellation()
        };

        let native_behavior = bray_bound_tree::CheckedTemplateBehavior::new(
            behavior
                .effects()
                .iter()
                .map(|requirement| bray_bound_tree::CheckedTemplateEffect::new(requirement.declaration())),
            behavior
                .capabilities()
                .iter()
                .map(|requirement| bray_bound_tree::CheckedTemplateCapability::new(requirement.declaration())),
            behavior
                .trusted_capabilities()
                .iter()
                .map(|requirement| bray_bound_tree::CheckedTemplateTrustedObligation::new((*requirement).into())),
            bray_bound_tree::CheckedTemplateExecution::new(
                behavior
                    .execution_requirements()
                    .iter()
                    .map(|requirement| bray_bound_tree::CheckedTemplateExecutionRequirement::new(requirement.declaration())),
                cancellation_behavior,
            )
            .with_certification(properties, constant_eligible, may_unwind),
            behavior.lifecycle_obligations().iter().copied(),
            dependency,
            *result_dependencies.value(),
            [],
        );

        let storage = self.storage_plan_with_cancellation(key.clone(), cancellation)?;

        diagnostics.add_range(storage.result().diagnostics().clone());

        if diagnostics.has_errors() {
            return Ok(DiagnosticResult::new(None, diagnostics));
        }

        if key.is_static_initializer() {
            let certified =
                self.certified_execution_with_cancellation(key.clone(), cancellation)?;

            diagnostics.add_range(certified.result().diagnostics().iter().cloned());

            if diagnostics.has_errors() {
                return Ok(DiagnosticResult::new(None, diagnostics));
            }
        }

        let execution_goal = if kind == CheckedTemplateKind::ConstantCallableBody
            && !self.unit_requires_constant_evaluation(&key, cancellation)?
        {
            bray_checker::ExecutionObligation::Termination
        } else {
            bray_checker::ExecutionObligation::Property(
                bray_checker::ExecutionProperty::Total,
                None,
            )
        };

        let execution = if matches!(
            key.kind(),
            bray_bound_tree::BoundUnitKind::RuntimeDefault
                | bray_bound_tree::BoundUnitKind::PredicateDefinition
                | bray_bound_tree::BoundUnitKind::ContractClause
                | bray_bound_tree::BoundUnitKind::Constraint
        ) || (matches!(
            key.kind(),
            bray_bound_tree::BoundUnitKind::CallableBody
                | bray_bound_tree::BoundUnitKind::AnonymousCallable
        )) {
            Some(self.execution_candidates_with_cancellation(key.clone(), cancellation)?)
        } else {
            None
        };

        let execution = execution.as_ref().and_then(|execution| {
            execution
                .result()
                .value()
                .get(&execution_goal)
                .map(std::sync::Arc::as_ref)
        });

        let postconditions = if kind == CheckedTemplateKind::ConstantCallableBody {
            let (postconditions, errors) =
                self.constant_postconditions(&key, cancellation)?.into_parts();

            diagnostics.add_range(errors);

            if diagnostics.has_errors() {
                return Ok(DiagnosticResult::new(None, diagnostics));
            }

            postconditions
        } else {
            super::contract::ConstantPostconditions::default()
        };

        let semantics = semantics.result().value();

        let (template, postconditions) = build_source_template(
            &context,
            SourceTemplateRequest {
                kind,
                unit: bound.result().value(),
                patterns: patterns.result().value(),
                types: semantics.types(),
                selections: semantics.selections(),
                literals: semantics.literals(),
                storage: storage.result().value(),
                flow: checked_body.result().value().storage_flow(),
                expression,
                inputs,
                execution,
                behavior: native_behavior,
                postconditions,
            },
        )?;

        Ok(DiagnosticResult::new(
            Some(SourceTemplate {
                template,
                postconditions: postconditions.into(),
            }),
            diagnostics,
        ))
    }
}
