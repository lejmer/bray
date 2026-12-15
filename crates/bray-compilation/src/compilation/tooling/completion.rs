use std::collections::BTreeMap;

use bray_bound_tree::BoundExpression;
use bray_declarations::SyntaxAnchor;
use bray_source::{SourceId, TextSize};
use bray_symbols::{AnySymbolId, SymbolKind, SymbolOrigin};
use bray_syntax::{SyntaxKind, SyntaxWalkControl, SyntaxWalkEvent, walk_syntax_node};

use super::lookup::SemanticAvailability;
use crate::compilation::state::Compilation;
use crate::fact::{CancellationToken, FactQueryError, QueryPriority};

/// One ordinary name visible to completion lookup at a source position.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CompletionCandidate {
    name: String,
    kind: SymbolKind,
}

impl CompletionCandidate {
    /// Returns the visible ordinary name.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// Returns the semantic category of the visible symbol.
    pub const fn kind(&self) -> SymbolKind {
        self.kind
    }
}

impl Compilation {
    /// Returns declaration-backed names visible from one source position.
    pub fn completion_candidates_at(
        &self,
        source_id: SourceId,
        position: TextSize,
        cancellation: &CancellationToken,
        priority: QueryPriority,
    ) -> Result<Vec<CompletionCandidate>, FactQueryError> {
        self.run_semantic_query(cancellation, priority, || {
            let declaration = match self.declaration_at(source_id, position, cancellation, priority)? {
                SemanticAvailability::Available(declaration) | SemanticAvailability::Recovered(Some(declaration)) => {
                    Some(declaration)
                }
                SemanticAvailability::Recovered(None) | SemanticAvailability::Unavailable => None,
            };

            let graph = self.symbol_graph()?;
            let mut owners = Vec::new();

            if let Some(symbol) = declaration.and_then(|declaration| graph.symbol_for_declaration(declaration)) {
                let mut current = Some(symbol);

                while let Some(symbol) = current {
                    owners.push(symbol);
                    current = graph.containing_symbol(symbol);
                }
            }

            let mut candidates = BTreeMap::<String, SymbolKind>::new();

            for symbol in graph.symbols() {
                cancellation.check()?;

                let origin = graph.symbol_origin(symbol);

                let is_visible_member = graph.containing_symbol(symbol).is_some_and(|owner| owners.contains(&owner))
                    && is_accessible_completion_symbol(graph, symbol, origin);

                let is_global_module = matches!(symbol, AnySymbolId::Module(_))
                    && matches!(origin, Some(SymbolOrigin::Imported | SymbolOrigin::CompilerKnown))
                    && graph.symbol_visibility(symbol).is_none_or(|visibility| visibility.is_public());

                if !is_visible_member && !is_global_module {
                    continue;
                }

                let Some(name) = graph.member_name(symbol) else {
                    continue;
                };

                candidates.entry(name.as_str().to_owned()).or_insert(symbol.kind());
            }

            Ok(candidates
                .into_iter()
                .map(|(name, kind)| CompletionCandidate { name, kind })
                .collect())
        })
    }
}

impl Compilation {
    /// Returns the members that can complete the name after the `.` of a member access on a value.
    ///
    /// Returns `None` when the position is not in the member name of such an access, so the names visible in the
    /// enclosing scopes apply instead. The answer comes from the receiver alone and does not visit other symbols.
    pub fn member_completion_candidates_at(
        &self,
        source_id: SourceId,
        position: TextSize,
        cancellation: &CancellationToken,
        priority: QueryPriority,
    ) -> Result<Option<Vec<CompletionCandidate>>, FactQueryError> {
        self.run_semantic_query(cancellation, priority, || {
            let Some(access) = self.member_access_syntax_at(source_id, position) else {
                return Ok(None);
            };

            let Some((key, bound)) = self.bound_unit_for_syntax(access, cancellation)? else {
                return Ok(None);
            };

            let expression = bound.value().tree().expressions().find_map(|(id, expression)| {
                let anchor = expression.origin().source_anchor().syntax();

                (matches!(expression, BoundExpression::MemberAccess(_))
                    && anchor.syntax_kind() == access.syntax_kind()
                    && anchor.full_range() == access.full_range())
                .then_some(id)
            });

            let Some(expression) = expression else {
                return Ok(None);
            };

            let binding_context = self.binding_context_for(&key, cancellation)?;
            let semantics = self.expression_semantics_with_cancellation(key, cancellation)?;

            let members =
                self.member_access_candidates(&binding_context, bound.value(), expression, semantics.result().value())?;

            Ok(Some(
                members
                    .into_iter()
                    .map(|(name, member)| CompletionCandidate {
                        name: name.as_str().to_owned(),
                        kind: member.kind(),
                    })
                    .collect(),
            ))
        })
    }

    /// Returns the innermost member access whose member name, after its `.`, contains a source position.
    fn member_access_syntax_at(&self, source_id: SourceId, position: TextSize) -> Option<SyntaxAnchor> {
        let syntax = self.source_unit_syntax(source_id)?;
        let mut access = None;

        walk_syntax_node(syntax.source_unit(), |event| {
            let SyntaxWalkEvent::EnterNode(node) = event else {
                return SyntaxWalkControl::Continue;
            };

            let full_range = node.full_range();

            if position < full_range.start() || full_range.end() < position {
                return SyntaxWalkControl::SkipChildren;
            }

            let range = node.range();

            if node.kind() == SyntaxKind::MemberAccessOperation && range.start() < position && position <= range.end() {
                access = Some(SyntaxAnchor::from_node(&node));
            }

            SyntaxWalkControl::Continue
        });

        access
    }
}

fn is_accessible_completion_symbol(
    graph: &bray_symbols::SymbolGraph,
    symbol: AnySymbolId,
    origin: Option<SymbolOrigin>,
) -> bool {
    matches!(origin, Some(SymbolOrigin::Source))
        || graph.symbol_visibility(symbol).is_none_or(|visibility| visibility.is_public())
}
