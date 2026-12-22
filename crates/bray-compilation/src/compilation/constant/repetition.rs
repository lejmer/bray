use std::collections::BTreeMap;

use bray_bound_tree::{
    AnyBoundNodeId, BoundExpression, BoundExpressionId, BoundReferenceTarget, BoundUnit, BoundWalkControl,
    BoundWalkEvent, CheckedExpressionSemantics, walk_bound_unit_view,
};
use bray_checker::{
    CheckerRequestContext, CheckerUnitView, ConstantChecker, ConstantForm, ConstantTermInput, DefaultConstantChecker,
};
use bray_declarations::SyntaxAnchor;
use bray_diagnostics::{DiagnosticBag, DiagnosticResult};
use bray_symbols::{
    AnyLocalSymbolId, AnySymbolId, ConstantExpressionExpectedType, ConstantExpressionOccurrence,
    ConstantExpressionOccurrenceKey, ConstantTermId, TypeId,
};
use bray_syntax::ArrayExpressionSyntax;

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
        cancellation: &CancellationToken,
    ) -> Result<(RepeatedArrayLengths, DiagnosticBag), FactQueryError> {
        let bound = request.unit();
        let context = request.context();
        let resolver = CompilationConstantCallResolver::new(self, cancellation);
        let mut diagnostics = DiagnosticBag::new();

        let mut input = ConstantTermInput::new(semantics.types(), semantics.selections()).with_call_resolver(&resolver);

        let mut lengths = BTreeMap::new();

        for &(expression, count) in repetitions {
            cancellation.check()?;

            let Some(count_type) = semantics.types().expression(count).filter(|ty| !ty.is_recovered()) else {
                continue;
            };

            let count_type = count_type.ty();

            let (references, reference_diagnostics) =
                self.symbolic_references(bound, semantics.selections(), count, cancellation)?;

            // The constant that the count names has the error.
            if reference_diagnostics.has_errors() {
                lengths.insert(expression, None);

                continue;
            }

            input = input.with_root(count).with_references(references);

            let result = checker_result(DefaultConstantChecker.check_constant_term(request, &input))?;

            let (term, term_diagnostics) = result.into_parts();

            let failed = term_diagnostics.has_errors();

            diagnostics.extend(term_diagnostics.iter().cloned());

            let term = match term {
                ConstantForm::Term(term) if !failed => term,
                ConstantForm::Term(_) => {
                    lengths.insert(expression, None);

                    continue;
                }
                // The body around the count can't run before it is checked, so the count runs on its own.
                ConstantForm::Code(inexpressible) => {
                    let evaluated = if names_enclosing_local(bound, count) {
                        DiagnosticResult::new(None, DiagnosticBag::from(inexpressible))
                    } else {
                        self.separate_count(bound, expression, count_type, cancellation)?
                    };

                    diagnostics.extend(evaluated.diagnostics().iter().cloned());

                    let Some(term) = *evaluated.value() else {
                        lengths.insert(expression, None);

                        continue;
                    };

                    term
                }
            };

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

    /// Evaluates the count of `array` as a constant expression with its own unit, like the length in an array type.
    fn separate_count(
        &self,
        bound: &BoundUnit,
        array: BoundExpressionId,
        ty: TypeId,
        cancellation: &CancellationToken,
    ) -> Result<DiagnosticResult<Option<ConstantTermId>>, FactQueryError> {
        let owner = self
            .symbol_graph()?
            .symbol_for_key(bound.key().declared_owner())
            .expect("a unit has the declaration around it");

        let syntax = bound
            .view()
            .expression(array)
            .expect("a bound array forms a complete tree")
            .origin()
            .source_anchor()
            .syntax()
            .find_descendant::<ArrayExpressionSyntax>(bray_binder::BindingQueryContext::syntax(
                &self.binding_context(cancellation)?,
            ))
            .and_then(|array| array.expressions().nth(1))
            .expect("a repeated array has a count");

        let occurrence = ConstantExpressionOccurrence::new(
            ConstantExpressionOccurrenceKey::new(owner, SyntaxAnchor::from_node(&syntax)),
            ConstantExpressionExpectedType::Resolved(ty),
        );

        let (term, diagnostics) = self
            .embedded_unit_term(self.embedded_constant_key(occurrence)?, cancellation)?
            .into_parts();

        Ok(DiagnosticResult::new((!diagnostics.has_errors()).then_some(term), diagnostics))
    }
}

/// Whether a count names a parameter or a variable of the body around it, which has no value before the body runs.
fn names_enclosing_local(bound: &BoundUnit, count: BoundExpressionId) -> bool {
    let range = bound
        .view()
        .expression(count)
        .expect("a bound count forms a complete tree")
        .origin()
        .source_anchor()
        .syntax()
        .range();

    let mut is_found = false;

    walk_bound_unit_view(bound.view(), count, |event| {
        let BoundWalkEvent::Enter(AnyBoundNodeId::Expression(expression)) = event else {
            return BoundWalkControl::Continue;
        };

        let Some(BoundExpression::Name(name)) = bound.view().expression(expression) else {
            return BoundWalkControl::Continue;
        };

        is_found = match name.target() {
            BoundReferenceTarget::Local(AnyLocalSymbolId::Constant(_)) => false,
            BoundReferenceTarget::Local(local) => bound
                .local_symbols()
                .syntax_anchor(local)
                .is_none_or(|declaration| !range.contains_range(declaration.range())),
            // A value from before a call is as unknown as the input that it comes from.
            BoundReferenceTarget::Entry(_) => true,
            BoundReferenceTarget::Surface(symbol) => {
                matches!(symbol, AnySymbolId::CallableParameter(_) | AnySymbolId::ReceiverParameter(_))
            }
        };

        if is_found {
            BoundWalkControl::Stop
        } else {
            BoundWalkControl::Continue
        }
    });

    is_found
}
