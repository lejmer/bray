use std::collections::BTreeMap;

use bray_bound_tree::{
    AnyBoundNodeId, BoundExpressionId, BoundWalkControl, BoundWalkEvent, BoundWalkOutcome, CheckedExpressionSemantics,
    walk_bound_unit_view,
};
use bray_checker::{
    CheckerRequestContext, CheckerUnitView, ConstantChecker, ConstantEvaluationInput, DefaultConstantChecker,
    DefaultPatternChecker, PatternCheckInput, PatternChecker, PatternSubjectType,
};
use bray_diagnostics::DiagnosticBag;
use bray_symbols::ConstantTermId;

use super::CompilationConstantCallResolver;
use crate::compilation::Compilation;
use crate::compilation::checker::{CompilationCheckerContext, checker_result};
use crate::fact::{CancellationToken, FactQueryError};

/// The length of each repeated array, or none for one whose count has an error.
type RepeatedArrayLengths = BTreeMap<BoundExpressionId, Option<ConstantTermId>>;

impl Compilation {
    /// Evaluates the counts of some repeated arrays. Each entry of `repetitions` holds an array and its count.
    pub(in crate::compilation) fn repeated_array_lengths(
        &self,
        request: CheckerUnitView<'_, CompilationCheckerContext<'_>>,
        repetitions: &[(BoundExpressionId, BoundExpressionId)],
        semantics: &CheckedExpressionSemantics,
        pattern_subjects: Vec<PatternSubjectType>,
        cancellation: &CancellationToken,
    ) -> Result<(RepeatedArrayLengths, DiagnosticBag), FactQueryError> {
        let bound = request.unit();
        let key = bound.key();
        let context = request.context();
        let resolver = CompilationConstantCallResolver::new(self, cancellation);

        let mut has_patterns = false;

        for (_, count) in repetitions {
            let outcome = walk_bound_unit_view(bound.view(), *count, |event| {
                has_patterns |= matches!(event, BoundWalkEvent::Enter(AnyBoundNodeId::Pattern(_)));

                BoundWalkControl::Continue
            });

            assert_eq!(outcome, BoundWalkOutcome::Completed, "a bound count forms a complete tree");
        }

        let mut diagnostics = DiagnosticBag::new();

        let patterns = if has_patterns {
            let declared = self.declared_value_type_templates_with_cancellation(key.clone(), cancellation)?;

            let pattern_input = PatternCheckInput::new()
                .with_subject_types(pattern_subjects)
                .with_declared_pattern_types(declared.result().value());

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

        let mut lengths = BTreeMap::new();

        for &(expression, count) in repetitions {
            cancellation.check()?;

            if semantics.types().expression(count).is_none_or(|ty| ty.is_recovered()) {
                continue;
            }

            let (references, reference_diagnostics) =
                self.symbolic_references(bound, semantics.selections(), count, cancellation)?;

            // The constant that the count names has the error.
            if reference_diagnostics.has_errors() {
                lengths.insert(expression, None);

                continue;
            }

            input = input.with_root(count).with_references(references);

            let result = checker_result(DefaultConstantChecker.check_constant_term(request, &input))?;

            let term = *result.value();
            let failed = result.diagnostics().has_errors();

            diagnostics.extend(result.diagnostics().iter().cloned());

            if failed {
                lengths.insert(expression, None);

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

            lengths.insert(expression, length);
            diagnostics.extend(normalized.diagnostics().iter().cloned());
        }

        Ok((lengths, diagnostics))
    }
}
