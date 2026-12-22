use bray_bound_tree::{
    AnyBoundNodeId, BoundBlockItem, BoundExpression, BoundExpressionId, BoundPatternId, BoundStructuredExpressionKind,
    BoundWalkControl, BoundWalkEvent, BoundWalkOutcome, walk_bound_unit_view,
};

use crate::{CheckerRequestContext, CheckerUnitView};

/// A pattern and the expression that it gets its value from.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PatternSource {
    pub(crate) pattern: BoundPatternId,
    pub(crate) value: BoundExpressionId,
    pub(crate) kind: PatternSourceKind,
}

/// How a pattern gets its value from an expression.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum PatternSourceKind {
    /// A declaration initializes the pattern with the value.
    Declared,
    /// The pattern is matched against the value.
    Matched,
    /// The pattern only tests the value, so it can't have variables.
    Tested,
    /// This expression selects an operation that turns the value into what the pattern gets.
    Selected(BoundExpressionId),
}

impl PatternSource {
    /// Returns the expression whose operation turns the value into what the pattern gets, such as a `for` loop.
    pub const fn selected_by(self) -> Option<BoundExpressionId> {
        match self.kind {
            PatternSourceKind::Selected(expression) => Some(expression),
            PatternSourceKind::Declared | PatternSourceKind::Matched | PatternSourceKind::Tested => None,
        }
    }

    /// Returns the pattern.
    pub const fn pattern(self) -> BoundPatternId {
        self.pattern
    }
}

/// Collects every pattern that gets a value, in source order.
pub(crate) fn pattern_sources<C>(request: CheckerUnitView<'_, C>) -> Vec<PatternSource>
where
    C: CheckerRequestContext + ?Sized,
{
    let mut sources = Vec::new();

    let outcome = walk_bound_unit_view(request.view(), request.outermost_node(), |event| {
        if request.is_cancelled() {
            return BoundWalkControl::Stop;
        }

        match event {
            BoundWalkEvent::Enter(AnyBoundNodeId::Block(id)) => {
                let block = request.view().block(id).expect("a visited block is committed");

                sources.extend(block.items().iter().filter_map(|item| match item {
                    BoundBlockItem::LocalBinding(binding) => Some(PatternSource {
                        pattern: binding.pattern(),
                        value: binding.initializer(),
                        kind: PatternSourceKind::Declared,
                    }),
                    _ => None,
                }));
            }
            BoundWalkEvent::Enter(AnyBoundNodeId::Expression(id)) => {
                let expression = request.view().expression(id).expect("a visited expression is committed");

                add_expression_sources(id, expression, &mut sources);
            }
            BoundWalkEvent::Enter(_) | BoundWalkEvent::Exit(_) => {}
        }

        BoundWalkControl::Continue
    });

    assert!(
        request.is_cancelled() || outcome == BoundWalkOutcome::Completed,
        "the walk over the patterns of a committed unit must complete: {outcome:?}"
    );

    sources
}

fn add_expression_sources(id: BoundExpressionId, expression: &BoundExpression, sources: &mut Vec<PatternSource>) {
    let mut add = |pattern, value, kind| sources.push(PatternSource { pattern, value, kind });

    match expression {
        BoundExpression::Match(selection) => {
            for arm in selection.arms() {
                add(arm.pattern(), selection.subject(), PatternSourceKind::Matched);
            }
        }
        BoundExpression::For(iteration) => {
            add(iteration.pattern(), iteration.source(), PatternSourceKind::Selected(id));
        }
        BoundExpression::Generator(iteration) => {
            add(iteration.pattern(), iteration.source(), PatternSourceKind::Selected(id));
        }
        BoundExpression::Structured(structured) => {
            let kind = match structured.kind() {
                BoundStructuredExpressionKind::With => PatternSourceKind::Selected(id),
                BoundStructuredExpressionKind::PatternBinding => PatternSourceKind::Matched,
                BoundStructuredExpressionKind::PatternTest => PatternSourceKind::Tested,
                _ => return,
            };

            let Some(value) = structured.operands().first() else {
                return;
            };

            for pattern in structured.patterns() {
                add(*pattern, *value, kind);
            }
        }
        _ => {}
    }
}
