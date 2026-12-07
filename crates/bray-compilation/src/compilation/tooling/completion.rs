use std::collections::BTreeMap;

use bray_source::{SourceId, TextSize};
use bray_symbols::{AnySymbolId, SymbolKind, SymbolOrigin};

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

fn is_accessible_completion_symbol(
    graph: &bray_symbols::SymbolGraph,
    symbol: AnySymbolId,
    origin: Option<SymbolOrigin>,
) -> bool {
    matches!(origin, Some(SymbolOrigin::Source))
        || graph.symbol_visibility(symbol).is_none_or(|visibility| visibility.is_public())
}
