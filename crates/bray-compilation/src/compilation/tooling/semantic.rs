use std::sync::Arc;

use bray_bound_tree::{
    BoundReferenceTarget, BoundSourceAnchor, BoundUnit, ExpressionTypeResult, SelectedCall, SemanticSelection,
};
use bray_declarations::{DeclarationId, SyntaxAnchor};
use bray_diagnostics::DiagnosticResult;
use bray_source::{SourceId, TextRange, TextSize};
use bray_syntax::{SyntaxWalkControl, SyntaxWalkEvent, walk_syntax_node};

use super::lookup::{
    BoundUnitResult, SemanticAvailability, availability, compare_syntax_ranges, declaration_for_syntax,
    recovery_or_unavailable, syntax_contains,
};
use crate::compilation::state::Compilation;
use crate::fact::{CancellationToken, FactQueryError, QueryPriority};

impl Compilation {
    /// Returns the innermost syntax node covering a source position.
    pub fn syntax_at(
        &self,
        source_id: SourceId,
        position: TextSize,
        cancellation: &CancellationToken,
        priority: QueryPriority,
    ) -> Result<Option<BoundSourceAnchor>, FactQueryError> {
        self.run_semantic_query(cancellation, priority, || {
            let Some(source) = self.source(source_id) else {
                return Ok(None);
            };

            let Some(syntax) = self.source_unit_syntax(source_id) else {
                return Ok(None);
            };

            cancellation.check()?;

            let mut result = None;

            // The whitespace and comments at the end of a source belong to its end-of-file token, so the nodes
            // that end the source also cover the position where that token's trivia starts, such as the cursor
            // after an unfinished last line.
            let is_end_of_source = position == syntax.source_unit().eof_token().full_range().start();

            walk_syntax_node(syntax.source_unit(), |event| {
                let SyntaxWalkEvent::EnterNode(node) = event else {
                    return SyntaxWalkControl::Continue;
                };

                let range = node.full_range();

                if !range_covers_position(range, position) && !(is_end_of_source && range.end() == position) {
                    return SyntaxWalkControl::SkipChildren;
                }

                result = Some(SyntaxAnchor::from_node(&node));

                SyntaxWalkControl::Continue
            });

            Ok(result.map(|syntax| BoundSourceAnchor::new(syntax, source.version())))
        })
    }

    /// Returns the innermost declaration covering a source position.
    pub fn declaration_at(
        &self,
        source_id: SourceId,
        position: TextSize,
        cancellation: &CancellationToken,
        priority: QueryPriority,
    ) -> Result<SemanticAvailability<DeclarationId>, FactQueryError> {
        let Some(syntax) = self.syntax_at(source_id, position, cancellation, priority)? else {
            return Ok(SemanticAvailability::Unavailable);
        };

        self.declaration_for_syntax(syntax, cancellation, priority)
    }

    /// Returns the innermost declaration containing a syntax identity.
    pub fn declaration_for_syntax(
        &self,
        source: BoundSourceAnchor,
        cancellation: &CancellationToken,
        priority: QueryPriority,
    ) -> Result<SemanticAvailability<DeclarationId>, FactQueryError> {
        self.run_semantic_query(cancellation, priority, || {
            let Some(syntax) = self.current_syntax(source, cancellation)? else {
                return Ok(SemanticAvailability::Unavailable);
            };

            let Some(declaration) = declaration_for_syntax(self.declaration_table(), syntax) else {
                return Ok(recovery_or_unavailable(syntax.is_recovered(), None));
            };

            Ok(availability(
                syntax.is_recovered() || declaration.is_recovered(),
                declaration.id(),
            ))
        })
    }

    /// Returns the semantic reference or declaration at a source position.
    pub fn symbol_at(
        &self,
        source_id: SourceId,
        position: TextSize,
        cancellation: &CancellationToken,
        priority: QueryPriority,
    ) -> Result<SemanticAvailability<BoundReferenceTarget>, FactQueryError> {
        let Some(syntax) = self.syntax_at(source_id, position, cancellation, priority)? else {
            return Ok(SemanticAvailability::Unavailable);
        };

        self.symbol_for_syntax(syntax, cancellation, priority)
    }

    /// Returns the semantic reference or declaration associated with a syntax identity.
    pub fn symbol_for_syntax(
        &self,
        source: BoundSourceAnchor,
        cancellation: &CancellationToken,
        priority: QueryPriority,
    ) -> Result<SemanticAvailability<BoundReferenceTarget>, FactQueryError> {
        self.run_semantic_query(cancellation, priority, || {
            let Some(syntax) = self.current_syntax(source, cancellation)? else {
                return Ok(SemanticAvailability::Unavailable);
            };

            self.symbol_for_current_syntax(syntax, cancellation)
        })
    }

    /// Returns the source definition reached from a source position.
    pub fn definition_at(
        &self,
        source_id: SourceId,
        position: TextSize,
        cancellation: &CancellationToken,
        priority: QueryPriority,
    ) -> Result<SemanticAvailability<BoundSourceAnchor>, FactQueryError> {
        let Some(syntax) = self.syntax_at(source_id, position, cancellation, priority)? else {
            return Ok(SemanticAvailability::Unavailable);
        };

        self.definition_for_syntax(syntax, cancellation, priority)
    }

    /// Returns the source definition reached from a syntax identity.
    pub fn definition_for_syntax(
        &self,
        source: BoundSourceAnchor,
        cancellation: &CancellationToken,
        priority: QueryPriority,
    ) -> Result<SemanticAvailability<BoundSourceAnchor>, FactQueryError> {
        self.run_semantic_query(cancellation, priority, || {
            let Some(syntax) = self.current_syntax(source, cancellation)? else {
                return Ok(SemanticAvailability::Unavailable);
            };

            let symbol = self.symbol_for_current_syntax(syntax, cancellation)?;

            Ok(match symbol {
                SemanticAvailability::Available(symbol) => self
                    .definition_for_symbol(symbol, syntax, cancellation)?
                    .map(SemanticAvailability::Available)
                    .unwrap_or(SemanticAvailability::Unavailable),
                SemanticAvailability::Recovered(symbol) => {
                    let definition = match symbol {
                        Some(symbol) => self.definition_for_symbol(symbol, syntax, cancellation)?,
                        None => None,
                    };

                    SemanticAvailability::Recovered(definition)
                }
                SemanticAvailability::Unavailable => SemanticAvailability::Unavailable,
            })
        })
    }

    /// Returns the checked expression type at a source position.
    pub fn expression_type_at(
        &self,
        source_id: SourceId,
        position: TextSize,
        cancellation: &CancellationToken,
        priority: QueryPriority,
    ) -> Result<SemanticAvailability<ExpressionTypeResult>, FactQueryError> {
        let Some(syntax) = self.syntax_at(source_id, position, cancellation, priority)? else {
            return Ok(SemanticAvailability::Unavailable);
        };

        self.expression_type_for_syntax(syntax, cancellation, priority)
    }

    /// Returns the checked expression type associated with a syntax identity.
    pub fn expression_type_for_syntax(
        &self,
        source: BoundSourceAnchor,
        cancellation: &CancellationToken,
        priority: QueryPriority,
    ) -> Result<SemanticAvailability<ExpressionTypeResult>, FactQueryError> {
        self.run_semantic_query(cancellation, priority, || {
            let Some(syntax) = self.current_syntax(source, cancellation)? else {
                return Ok(SemanticAvailability::Unavailable);
            };

            let Some((bound, expression)) = self.bound_expression_for_syntax(syntax, cancellation)? else {
                return Ok(recovery_or_unavailable(syntax.is_recovered(), None));
            };

            // The semantic result owns its Arc-backed unit key independently of `bound`.
            let key = bound.value().key().clone();
            let semantics = self.expression_semantics_with_cancellation(key, cancellation)?;

            let Some(result) = semantics.result().value().types().expression(expression) else {
                return Ok(recovery_or_unavailable(true, None));
            };

            Ok(availability(syntax.is_recovered() || result.is_recovered(), result))
        })
    }

    /// Returns the innermost independently checked bound unit covering a source position.
    ///
    /// Packages that do not admit semantic analysis have no bound units.
    pub fn bound_unit_at(
        &self,
        source_id: SourceId,
        position: TextSize,
        cancellation: &CancellationToken,
        priority: QueryPriority,
    ) -> Result<Option<Arc<DiagnosticResult<BoundUnit>>>, FactQueryError> {
        let Some(source) = self.syntax_at(source_id, position, cancellation, priority)? else {
            return Ok(None);
        };

        self.run_semantic_query(cancellation, priority, || {
            self.bound_unit_for_syntax(source.syntax(), cancellation)
                .map(|bound| bound.map(|(_, result)| result))
        })
    }

    /// Returns every independently checked bound unit rooted in one source.
    ///
    /// Packages that do not admit semantic analysis have no bound units.
    pub fn bound_units_for_source(
        &self,
        source_id: SourceId,
        cancellation: &CancellationToken,
        priority: QueryPriority,
    ) -> Result<Vec<BoundUnitResult>, FactQueryError> {
        self.run_semantic_query(cancellation, priority, || {
            if !self.admits_semantic_analysis() {
                return Ok(Vec::new());
            }

            let mut keys = self
                .declared_unit_keys()?
                .iter()
                .filter(|key| key.source().syntax().source_id() == source_id)
                .collect::<Vec<_>>();

            keys.sort_by_key(|key| {
                let source = key.source().syntax();

                (source.full_range().start(), source.full_range().end(), key.kind())
            });

            let mut units = Vec::new();

            for key in keys {
                // Family traversal owns a shared identity while expanding nested units.
                units.extend(self.bound_unit_family_with_cancellation(key.clone(), cancellation)?);
            }

            Ok(units)
        })
    }

    /// Returns the checked call selected for one call-operation syntax identity.
    pub fn selected_call_for_syntax(
        &self,
        source: BoundSourceAnchor,
        cancellation: &CancellationToken,
        priority: QueryPriority,
    ) -> Result<SemanticAvailability<SelectedCall>, FactQueryError> {
        self.run_semantic_query(cancellation, priority, || {
            let Some(syntax) = self.current_syntax(source, cancellation)? else {
                return Ok(SemanticAvailability::Unavailable);
            };

            let Some((_, bound)) = self.bound_unit_for_syntax(syntax, cancellation)? else {
                return Ok(recovery_or_unavailable(syntax.is_recovered(), None));
            };

            let expressions = self.expression_semantics_with_cancellation(bound.value().key().clone(), cancellation)?;

            let selected = bound
                .value()
                .tree()
                .expressions()
                .filter(|(_, expression)| syntax_contains(expression.origin().source_anchor().syntax(), syntax))
                .filter_map(|(expression, node)| {
                    let SemanticSelection::Call(call) =
                        expressions.result().value().selections().expression(expression)?
                    else {
                        return None;
                    };

                    Some((expression, node, node.origin().source_anchor().syntax(), call))
                })
                .min_by(|left, right| compare_syntax_ranges(left.2, right.2));

            let Some((_, expression, _, call)) = selected else {
                return Ok(recovery_or_unavailable(syntax.is_recovered(), None));
            };

            let recovered = syntax.is_recovered() || expression.is_recovered();

            Ok(availability(recovered, call.clone()))
        })
    }
}

fn range_covers_position(range: TextRange, position: TextSize) -> bool {
    range.contains(position) || (range.is_empty() && range.start() == position)
}
