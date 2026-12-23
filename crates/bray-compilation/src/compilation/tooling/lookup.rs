use std::cmp::Ordering;
use std::sync::Arc;

use bray_bound_tree::{
    BoundExpression, BoundExpressionId, BoundReferenceTarget, BoundSourceAnchor, BoundUnit, BoundUnitKey,
    SemanticSelection,
};
use bray_declarations::{DeclarationRecord, DeclarationTable, SyntaxAnchor};
use bray_diagnostics::DiagnosticResult;
use bray_syntax::{SyntaxWalkControl, SyntaxWalkEvent, walk_syntax_node};

use crate::compilation::state::Compilation;
use crate::fact::{CancellationToken, FactQueryError, QueryPriority};

pub(super) type BoundUnitResult = Arc<DiagnosticResult<BoundUnit>>;
type SyntaxBoundExpression = (BoundUnitResult, BoundExpressionId);
type SyntaxBoundUnit = (BoundUnitKey, BoundUnitResult);

/// Availability of one source-correlated semantic answer.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum SemanticAvailability<T> {
    /// Semantic analysis produced an ordinary answer.
    Available(T),
    /// Recovery affected the answer, which may still retain a usable value.
    Recovered(Option<T>),
    /// The requested semantic provider has no answer for this syntax.
    Unavailable,
}

impl Compilation {
    pub(super) fn run_semantic_query<T>(
        &self,
        cancellation: &CancellationToken,
        priority: QueryPriority,
        query: impl FnOnce() -> Result<T, FactQueryError> + Send,
    ) -> Result<T, FactQueryError>
    where
        T: Send,
    {
        cancellation.check()?;

        self.state.fact_runtime.run(priority, || {
            cancellation.check()?;

            let result = query()?;

            cancellation.check()?;

            Ok(result)
        })
    }

    pub(super) fn bound_expression_for_syntax(
        &self,
        syntax: SyntaxAnchor,
        cancellation: &CancellationToken,
    ) -> Result<Option<SyntaxBoundExpression>, FactQueryError> {
        let Some((_, bound)) = self.bound_unit_for_syntax(syntax, cancellation)? else {
            return Ok(None);
        };

        let expression = expression_for_syntax(bound.value(), syntax);

        Ok(expression.map(|expression| (bound, expression)))
    }

    pub(super) fn current_syntax(
        &self,
        source: BoundSourceAnchor,
        cancellation: &CancellationToken,
    ) -> Result<Option<SyntaxAnchor>, FactQueryError> {
        let syntax = source.syntax();

        let Some(snapshot) = self.source(syntax.source_id()) else {
            return Ok(None);
        };

        if snapshot.version() != source.source_version() {
            return Ok(None);
        }

        let Some(source_unit) = self.source_unit_syntax(syntax.source_id()) else {
            return Ok(None);
        };

        let mut found = false;

        walk_syntax_node(source_unit.source_unit(), |event| {
            if cancellation.is_cancelled() {
                return SyntaxWalkControl::Stop;
            }

            let SyntaxWalkEvent::EnterNode(node) = event else {
                return SyntaxWalkControl::Continue;
            };

            let anchor = SyntaxAnchor::from_node(&node);

            if anchor == syntax {
                found = true;

                return SyntaxWalkControl::Stop;
            }

            if !syntax_contains(anchor, syntax) {
                return SyntaxWalkControl::SkipChildren;
            }

            SyntaxWalkControl::Continue
        });

        cancellation.check()?;

        Ok(found.then_some(syntax))
    }

    pub(super) fn symbol_for_current_syntax(
        &self,
        syntax: SyntaxAnchor,
        cancellation: &CancellationToken,
    ) -> Result<SemanticAvailability<BoundReferenceTarget>, FactQueryError> {
        let declarations = self.product_source_graph()?.declarations();

        if let Some(declaration) = declaration_at_syntax(declarations, syntax) {
            let Some(symbol) = self.symbol_graph()?.symbol_for_declaration(declaration.id()) else {
                return Ok(recovery_or_unavailable(
                    syntax.is_recovered() || declaration.is_recovered(),
                    None,
                ));
            };

            return Ok(availability(
                syntax.is_recovered() || declaration.is_recovered(),
                BoundReferenceTarget::Surface(symbol),
            ));
        }

        let Some((_, bound)) = self.bound_unit_for_syntax(syntax, cancellation)? else {
            return Ok(recovery_or_unavailable(syntax.is_recovered(), None));
        };

        if let Some(expression) = expression_for_syntax(bound.value(), syntax) {
            return self.expression_symbol(bound.value(), expression, syntax, cancellation);
        }

        let local = bound
            .value()
            .local_symbols()
            .symbol_for_syntax(syntax)
            .map(BoundReferenceTarget::Local);

        Ok(recovery_or_unavailable(syntax.is_recovered(), local))
    }

    pub(super) fn bound_unit_for_syntax(
        &self,
        syntax: SyntaxAnchor,
        cancellation: &CancellationToken,
    ) -> Result<Option<SyntaxBoundUnit>, FactQueryError> {
        if !self.admits_semantic_analysis() {
            return Ok(None);
        }

        let keys = self.declared_unit_keys()?;

        let Some(key) = keys
            .iter()
            .filter(|key| syntax_contains(key.source().syntax(), syntax))
            .min_by(|left, right| compare_syntax_ranges(left.source().syntax(), right.source().syntax()))
        else {
            return Ok(None);
        };

        // The query must retain the selected Arc-backed unit identity after dropping `keys`.
        let mut key = key.clone();

        loop {
            // The result retains `key` while the query request owns its Arc-backed clone.
            let bound = self.bound_unit_with_cancellation(key.clone(), cancellation)?;

            let nested = bound
                .result()
                .value()
                .nested_units()
                .iter()
                .filter(|nested| syntax_contains(nested.source().syntax(), syntax))
                .min_by(|left, right| compare_syntax_ranges(left.source().syntax(), right.source().syntax()));

            let Some(nested) = nested else {
                return Ok(Some((key, Arc::clone(bound.result()))));
            };

            // The next request owns the selected Arc-backed nested identity.
            key = nested.clone();
        }
    }

    pub(super) fn expression_symbol(
        &self,
        bound: &BoundUnit,
        expression: BoundExpressionId,
        syntax: SyntaxAnchor,
        cancellation: &CancellationToken,
    ) -> Result<SemanticAvailability<BoundReferenceTarget>, FactQueryError> {
        let Some(node) = bound.view().expression(expression) else {
            return Err(crate::compilation::SemanticQueryFailure::contract(
                crate::compilation::SemanticQueryContext::BoundExpression { unit: bound.unit(), expression },
                crate::compilation::SemanticQueryViolation::MissingBoundNode(expression.into()),
            )
            .into());
        };

        let target = match node {
            BoundExpression::Name(reference) => Some(reference.target().declared()),
            BoundExpression::PatternReference(_) => {
                // The semantic result owns its Arc-backed unit key independently of `bound`.
                let key = bound.key().clone();

                let semantics = self.expression_semantics_with_cancellation(key, cancellation)?;

                match semantics.result().value().selections().expression(expression) {
                    Some(SemanticSelection::Reference(target)) => Some(*target),
                    _ => None,
                }
            }
            _ => None,
        };

        Ok(recovery_or_unavailable(syntax.is_recovered() || node.is_recovered(), target))
    }

    pub(super) fn definition_for_symbol(
        &self,
        symbol: BoundReferenceTarget,
        syntax: SyntaxAnchor,
        cancellation: &CancellationToken,
    ) -> Result<Option<BoundSourceAnchor>, FactQueryError> {
        match symbol {
            BoundReferenceTarget::Entry(input) => self.definition_for_symbol(input.into(), syntax, cancellation),
            BoundReferenceTarget::Surface(symbol) => Ok(self
                .symbol_graph()?
                .declaration_syntax_anchor(symbol)
                .and_then(|syntax| self.versioned_syntax(syntax))),
            BoundReferenceTarget::Local(symbol) => {
                let Some((_, bound)) = self.bound_unit_for_syntax(syntax, cancellation)? else {
                    return Ok(None);
                };

                Ok(bound
                    .value()
                    .local_symbols()
                    .syntax_anchor(symbol)
                    .map(|syntax| BoundSourceAnchor::new(syntax, bound.value().key().source().source_version())))
            }
        }
    }

    fn versioned_syntax(&self, syntax: SyntaxAnchor) -> Option<BoundSourceAnchor> {
        let version = self.source(syntax.source_id())?.version();

        Some(BoundSourceAnchor::new(syntax, version))
    }
}

pub(in crate::compilation) fn declaration_for_syntax(
    declarations: &DeclarationTable,
    syntax: SyntaxAnchor,
) -> Option<&DeclarationRecord> {
    declarations
        .source_declarations(syntax.source_id())
        .iter()
        .filter(|declaration| syntax_contains(declaration.syntax_anchor(), syntax))
        .min_by(|left, right| {
            compare_syntax_ranges(left.syntax_anchor(), right.syntax_anchor()).then_with(|| left.id().cmp(&right.id()))
        })
}

fn declaration_at_syntax(declarations: &DeclarationTable, syntax: SyntaxAnchor) -> Option<&DeclarationRecord> {
    declarations
        .source_declarations(syntax.source_id())
        .iter()
        .find(|declaration| declaration.syntax_anchor() == syntax)
}

fn expression_for_syntax(bound: &BoundUnit, syntax: SyntaxAnchor) -> Option<BoundExpressionId> {
    expression_containers(bound).innermost(syntax).copied()
}

/// Indexes the expressions of a bound unit by their syntax. Among expressions of one syntax node, the written one
/// comes before the ones that binding synthesized for it.
pub(super) fn expression_containers(bound: &BoundUnit) -> SyntaxContainers<BoundExpressionId> {
    let mut expressions = bound.tree().expressions().collect::<Vec<_>>();

    expressions.sort_by_key(|(id, expression)| (expression.origin().synthesized_origin().is_some(), *id));

    SyntaxContainers::new(
        expressions
            .into_iter()
            .map(|(id, expression)| (expression.origin().source_anchor().syntax(), id)),
    )
}

/// Values that belong to syntax nodes of one source, indexed to find the innermost node that contains another one.
///
/// Syntax nodes are either nested or disjoint, so the containers of a node form a chain.
pub(super) struct SyntaxContainers<T> {
    /// The containers in source order. An outer container precedes the ones inside it.
    entries: Vec<SyntaxContainer<T>>,
}

struct SyntaxContainer<T> {
    syntax: SyntaxAnchor,
    value: T,
    parent: Option<usize>,
}

impl<T> SyntaxContainers<T> {
    /// Indexes `values` by their syntax. For values of the same syntax, the first one is the innermost.
    pub(super) fn new(values: impl IntoIterator<Item = (SyntaxAnchor, T)>) -> Self {
        let mut values = values.into_iter().collect::<Vec<_>>();

        // The stable sort places the first value of a syntax node last, where the lookup starts.
        values.reverse();

        values.sort_by(|(left, _), (right, _)| {
            let start = |syntax: &SyntaxAnchor| syntax.full_range().start();

            start(left)
                .cmp(&start(right))
                .then_with(|| compare_syntax_ranges(*right, *left))
        });

        let mut entries = Vec::<SyntaxContainer<T>>::with_capacity(values.len());

        for (syntax, value) in values {
            let mut parent = entries.len().checked_sub(1);

            while let Some(index) = parent
                && !syntax_contains(entries[index].syntax, syntax)
            {
                parent = entries[index].parent;
            }

            entries.push(SyntaxContainer { syntax, value, parent });
        }

        Self { entries }
    }

    /// Returns the value of the innermost node that contains `syntax`, which may be `syntax` itself.
    pub(super) fn innermost(&self, syntax: SyntaxAnchor) -> Option<&T> {
        let start = syntax.full_range().start();

        let mut candidate = self
            .entries
            .partition_point(|entry| entry.syntax.full_range().start() <= start)
            .checked_sub(1);

        while let Some(index) = candidate {
            let entry = &self.entries[index];

            if syntax_contains(entry.syntax, syntax) {
                return Some(&entry.value);
            }

            candidate = entry.parent;
        }

        None
    }
}

pub(super) fn compare_syntax_ranges(left: SyntaxAnchor, right: SyntaxAnchor) -> Ordering {
    left.full_range()
        .len()
        .cmp(&right.full_range().len())
        .then_with(|| left.full_range().start().cmp(&right.full_range().start()))
        .then_with(|| left.syntax_kind().cmp(&right.syntax_kind()))
}

pub(super) fn syntax_contains(container: SyntaxAnchor, syntax: SyntaxAnchor) -> bool {
    container.source_id() == syntax.source_id() && container.full_range().contains_range(syntax.full_range())
}

pub(super) fn availability<T>(recovered: bool, value: T) -> SemanticAvailability<T> {
    if recovered {
        SemanticAvailability::Recovered(Some(value))
    } else {
        SemanticAvailability::Available(value)
    }
}

pub(super) fn recovery_or_unavailable<T>(recovered: bool, value: Option<T>) -> SemanticAvailability<T> {
    match (recovered, value) {
        (true, value) => SemanticAvailability::Recovered(value),
        (false, Some(value)) => SemanticAvailability::Available(value),
        (false, None) => SemanticAvailability::Unavailable,
    }
}
