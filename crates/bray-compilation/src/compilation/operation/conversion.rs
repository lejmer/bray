use bray_binder::BindingQueryContext;
use bray_bound_tree::BoundExpression;
use bray_checker::semantic_unit_context;
use bray_diagnostics::DiagnosticBag;
use bray_symbols::TypeId;

use super::super::Compilation;
use super::super::binder::CompilationBindingContext;

use crate::compilation::operation::OperationSubject;
use crate::compilation::{SemanticDataKind, SemanticQueryViolation};
use crate::fact::{CancellationToken, FactQueryError};

use super::model::{ConversionPlan, SemanticResolution, TraitOperation};
use super::query::{expression_type, operation_contract_failure};

impl Compilation {
    pub(super) fn resolve_conversion_operation(
        &self,
        key: &OperationSubject,
        binding_context: &CompilationBindingContext<'_>,
        unit: &bray_bound_tree::BoundUnit,
        types: &bray_bound_tree::CheckedExpressionTypes,
        cancellation: &CancellationToken,
        diagnostics: &mut DiagnosticBag,
    ) -> Result<Option<SemanticResolution>, FactQueryError> {
        let Some(BoundExpression::Conversion(conversion)) = unit.view().expression(key.expression()) else {
            return Err(operation_contract_failure(
                key,
                SemanticQueryViolation::Unsupported(SemanticDataKind::OperationSelection),
            ));
        };

        // The type after `as` reports its own error.
        if types.expression(key.expression()).is_some_and(|result| result.is_recovered()) {
            return Ok(None);
        }

        let source_type = expression_type(types, conversion.operand())?;
        let target_type = expression_type(types, key.expression())?;

        let context = self.checker_context_for(key.unit(), cancellation)?;
        let semantic_context = semantic_unit_context(binding_context.symbols(), unit);

        let request = bray_checker::CheckerUnitView::new(unit, &semantic_context, &context);

        let candidate = self
            .resolve_conversion_plan(
                key,
                request,
                binding_context,
                source_type,
                target_type,
                cancellation,
                diagnostics,
            )?
            .map(|plan| plan.into_candidate(source_type));

        // The written type has its own error when no conversion can give a value of it.
        if candidate.is_none() && bray_checker::stored_type_problem(request.semantic_values(), target_type).is_some() {
            return Ok(None);
        }

        self.select_operation(
            key,
            binding_context,
            unit,
            types,
            [conversion.operand()],
            candidate,
            cancellation,
            diagnostics,
        )
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "conversion selection joins checker view, binding context, source and target types, and diagnostics"
    )]
    fn resolve_conversion_plan(
        &self,
        key: &OperationSubject,
        request: bray_checker::CheckerUnitView<'_, super::super::checker::CompilationCheckerContext<'_>>,
        binding_context: &CompilationBindingContext<'_>,
        source: TypeId,
        target: TypeId,
        cancellation: &CancellationToken,
        diagnostics: &mut DiagnosticBag,
    ) -> Result<Option<ConversionPlan>, FactQueryError> {
        if let Some(conversion) = bray_checker::built_in_conversion_plan(request, source, target)? {
            return Ok(Some(ConversionPlan::built_in(conversion)));
        }

        if let Some(children) = bray_checker::composite_conversion_children(request, source, target) {
            let mut plans = Vec::with_capacity(children.len());

            for (source, target) in children {
                let Some(plan) = self.resolve_conversion_plan(
                    key,
                    request,
                    binding_context,
                    source,
                    target,
                    cancellation,
                    diagnostics,
                )?
                else {
                    return Ok(None);
                };

                plans.push(plan);
            }

            return Ok(Some(ConversionPlan::composite(source, target, plans)));
        }

        let Some(candidate) = self.trait_operation_candidate_data(
            binding_context,
            key.unit(),
            bray_compiler_known::CompilerKnownOperationRole::PlainConversion,
            source,
            &[target],
            &[],
            &[],
            TraitOperation::Conversion(target),
            cancellation,
            diagnostics,
        )?
        else {
            return Ok(None);
        };

        ConversionPlan::trait_backed(candidate, key).map(Some)
    }
}
