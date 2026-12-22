use bray_bound_tree::{
    AnyBoundNodeId, BoundExpression, BoundExpressionId, BoundStructuredExpressionKind, BoundUnit, BoundUnitKey,
    BoundWalkControl, BoundWalkEvent, BoundWalkOutcome, CheckedExpressionSemantics, walk_bound_unit_view,
};
use bray_checker::semantic_unit_context;
use bray_checker::{
    CheckerRequestContext, CheckerUnitView, ConstantChecker, ConstantEvaluationInput, DefaultConstantChecker,
    DefaultPatternChecker, PatternCheckInput, PatternChecker,
};
use bray_diagnostics::DiagnosticBag;
use bray_symbols::ConstantTermId;

use super::CompilationConstantCallResolver;
use crate::compilation::Compilation;
use crate::compilation::checker::checker_result;
use crate::fact::{CancellationToken, FactQueryError};

/// The length of each repeated array, or none for one whose count has an error.
type RepeatedArrayLengths = Vec<(BoundExpressionId, Option<ConstantTermId>)>;

impl Compilation {
    pub(in crate::compilation) fn repeated_array_lengths(
        &self,
        key: &BoundUnitKey,
        bound: &BoundUnit,
        semantics: &CheckedExpressionSemantics,
        pattern_input: &PatternCheckInput,
        cancellation: &CancellationToken,
    ) -> Result<Option<(RepeatedArrayLengths, DiagnosticBag)>, FactQueryError> {
        let repetitions = bound
            .tree()
            .expressions()
            .filter_map(|(id, expression)| {
                let BoundExpression::Structured(expression) = expression else {
                    return None;
                };

                if expression.kind() != BoundStructuredExpressionKind::RepeatedArray {
                    return None;
                }

                let [_, count] = expression.operands() else {
                    return None;
                };

                Some((id, *count))
            })
            .collect::<Vec<_>>();

        if repetitions.is_empty() {
            return Ok(None);
        }

        let context = self.checker_context_for(key, cancellation)?;
        let semantic_context = semantic_unit_context(context.symbols(), bound);
        let request = CheckerUnitView::new(bound, &semantic_context, &context);
        let resolver = CompilationConstantCallResolver::new(self, cancellation);

        let mut has_patterns = false;

        for (_, count) in &repetitions {
            let outcome = walk_bound_unit_view(bound.view(), *count, |event| {
                has_patterns |= matches!(event, BoundWalkEvent::Enter(AnyBoundNodeId::Pattern(_)));

                BoundWalkControl::Continue
            });

            assert_eq!(outcome, BoundWalkOutcome::Completed, "a bound count forms a complete tree");
        }

        let mut diagnostics = DiagnosticBag::new();

        let patterns = if has_patterns {
            let declared = self.declared_value_type_templates_with_cancellation(key.clone(), cancellation)?;

            let pattern_input = pattern_input.clone().with_declared_pattern_types(declared.result().value());

            let (pattern_input, pattern_diagnostics) = self.add_constant_pattern_evidence(
                request,
                semantics.types(),
                semantics.selections(),
                pattern_input,
                cancellation,
            )?;

            let result =
                checker_result(DefaultPatternChecker.check_patterns(request, semantics.types(), &pattern_input))?;

            diagnostics.extend(pattern_diagnostics.iter().cloned());
            diagnostics.extend(result.diagnostics().iter().cloned());

            Some(result.into_parts().0)
        } else {
            None
        };

        let mut input =
            ConstantEvaluationInput::new(semantics.types(), semantics.selections()).with_call_resolver(&resolver);

        if let Some(patterns) = &patterns {
            input = input.with_patterns(patterns);
        }

        let mut lengths = Vec::new();

        for (expression, count) in repetitions {
            cancellation.check()?;

            if semantics.types().expression(count).is_none_or(|ty| ty.is_recovered()) {
                continue;
            }

            let (references, reference_diagnostics) =
                self.symbolic_references(bound, semantics.selections(), count, cancellation)?;

            // The constant that the count names has the error.
            if reference_diagnostics.has_errors() {
                lengths.push((expression, None));

                continue;
            }

            input = input.with_root(count).with_references(references);

            let result = checker_result(DefaultConstantChecker.check_constant_term(request, &input))?;

            let term = *result.value();
            let failed = result.diagnostics().has_errors();

            diagnostics.extend(result.diagnostics().iter().cloned());

            if failed {
                lengths.push((expression, None));

                continue;
            }

            let source = request.source(
                bound
                    .view()
                    .expression(count)
                    .expect("a bound count forms a complete tree")
                    .origin()
                    .source_anchor(),
            );

            let normalized = context.normalize_array_length(term, Some(source.span()))?;

            let length = (!normalized.diagnostics().has_errors()).then_some(*normalized.value());

            lengths.push((expression, length));
            diagnostics.extend(normalized.diagnostics().iter().cloned());
        }

        Ok(Some((lengths, diagnostics)))
    }
}
