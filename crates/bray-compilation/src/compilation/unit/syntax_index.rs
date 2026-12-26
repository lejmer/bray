use std::collections::HashMap;

use bray_base::ContentHashBuilder;
use bray_declarations::{DeclarationChunk, DeclarationKind, DiscoveredDeclaration, DiscoveredModulePart, SyntaxAnchor};
use bray_syntax::{
    SourceSyntaxNode, SourceUnitSyntax, SyntaxKind, SyntaxNodeView, SyntaxWalkControl, SyntaxWalkEvent,
    walk_source_unit,
};

/// Where the surface or the whole syntax of one source unit holds the expressions, bodies and clauses that become
/// semantic units.
///
/// The index covers every declaration of the source, including the ones that the selected product leaves out.
pub(super) struct SemanticSyntaxIndex {
    entries: HashMap<SyntaxAnchor, SemanticSyntaxEntry, ContentHashBuilder>,
}

/// A `requires(...)` or `ensures(...)` clause, or a `when(...)` group for its guard.
pub(super) struct ClauseSource {
    anchor: SyntaxAnchor,
    /// The lambda or the callable type that the clause belongs to, unless it belongs to the declaration itself.
    callable: Option<SyntaxAnchor>,
}

impl ClauseSource {
    pub(super) const fn anchor(&self) -> SyntaxAnchor {
        self.anchor
    }

    pub(super) const fn callable(&self) -> Option<SyntaxAnchor> {
        self.callable
    }
}

/// A node around the current one, with its anchor when the index has an entry for it.
struct ParentNode<'syntax> {
    node: SyntaxNodeView<'syntax>,
    entry: Option<SyntaxAnchor>,
}

impl SemanticSyntaxIndex {
    pub(super) fn new(syntax: &SourceUnitSyntax, declarations: &DeclarationChunk) -> Self {
        let mut entries = HashMap::<SyntaxAnchor, SemanticSyntaxEntry, ContentHashBuilder>::default();

        let mut pending = declarations
            .module_parts()
            .iter()
            .flat_map(DiscoveredModulePart::declarations)
            .collect::<Vec<_>>();

        while let Some(declaration) = pending.pop() {
            pending.extend(DiscoveredDeclaration::children(declaration));

            // The type of a parameter belongs to the callable around it.
            let is_parameter = matches!(
                declaration.kind(),
                DeclarationKind::CallableParameter | DeclarationKind::PredicateParameter
            );

            entries.entry(declaration.syntax_anchor()).or_default().owns_clauses |= !is_parameter;

            if let Some(default) = declaration.surface().runtime_default() {
                entries.entry(default).or_default().owns_clauses |= default != declaration.syntax_anchor();
            }

            for anchor in declaration
                .surface()
                .directives()
                .iter()
                .chain(declaration.surface().constraints())
            {
                entries.entry(*anchor).or_default();
            }
        }

        // Most nodes have no entry. Their text positions rule them out, which saves the stable positions of an anchor.
        let anchors = entries
            .keys()
            .map(|anchor| {
                let node = (
                    anchor.full_text_range(syntax.source()),
                    anchor.syntax_kind(),
                    anchor.is_recovered(),
                );

                (node, *anchor)
            })
            .collect::<HashMap<_, _, ContentHashBuilder>>();

        let mut active = Vec::new();
        let mut parents = Vec::<ParentNode<'_>>::new();
        let mut depth = 0_usize;

        walk_source_unit(syntax, |event| {
            let node = match event {
                SyntaxWalkEvent::EnterNode(node) => {
                    depth += 1;

                    node
                }
                SyntaxWalkEvent::ExitNode(_) => {
                    if parents.pop().is_some_and(|parent| parent.entry.is_some()) {
                        active.pop();
                    }

                    depth -= 1;

                    return SyntaxWalkControl::Continue;
                }
                SyntaxWalkEvent::Token(_) => return SyntaxWalkControl::Continue,
            };

            let mut entry = anchors.get(&(node.full_range(), node.kind(), node.is_recovered())).copied();

            if is_clause(node.kind()) {
                // A clause stands directly below what it belongs to, or in the groups there.
                let owner = parents
                    .iter()
                    .rfind(|parent| parent.node.kind() != SyntaxKind::WhenClause)
                    .map(|parent| SyntaxAnchor::from_node(&parent.node));

                let declaration = parents
                    .iter()
                    .rev()
                    .filter_map(|parent| parent.entry)
                    .find(|parent| entries[parent].owns_clauses);

                if let Some(declaration) = declaration {
                    let anchor = SyntaxAnchor::from_node(&node);

                    entries
                        .get_mut(&declaration)
                        .expect("the declaration has an entry")
                        .clauses
                        .push(ClauseSource {
                            anchor,
                            callable: owner.filter(|owner| *owner != declaration),
                        });

                    entries.entry(anchor).or_default();
                    entry = Some(anchor);
                }
            }

            if node.kind() == SyntaxKind::CallableBodyBlockExpression
                && let Some(parent) = parents.last().and_then(|parent| parent.entry)
            {
                entries.get_mut(&parent).expect("the parent has an entry").has_callable_body = true;
            }

            parents.push(ParentNode { node, entry });

            if let Some(entry) = entry {
                active.push((entry, depth));
            }

            if node.kind() == SyntaxKind::Expression
                && let Some((active_anchor, active_depth)) = active.last()
            {
                let expression_depth = depth - active_depth;
                let entry = entries.get_mut(active_anchor).expect("the active node has an entry");

                // The length in an array type isn't the value of what has the type.
                if entry.surface_expression_depth.is_none_or(|current| expression_depth < current)
                    && !parents[*active_depth..]
                        .iter()
                        .any(|parent| parent.node.kind() == SyntaxKind::TypeExpression)
                {
                    entry.surface_expression = Some(SyntaxAnchor::from_node(&node));
                    entry.surface_expression_depth = Some(expression_depth);
                }
            }

            SyntaxWalkControl::Continue
        });

        Self { entries }
    }

    pub(super) fn clauses(&self, declaration: SyntaxAnchor) -> &[ClauseSource] {
        self.entries.get(&declaration).map_or(&[], |entry| &entry.clauses)
    }

    pub(super) fn has_callable_body(&self, anchor: SyntaxAnchor) -> bool {
        self.entries.get(&anchor).is_some_and(|entry| entry.has_callable_body)
    }

    pub(super) fn surface_expression(&self, anchor: SyntaxAnchor) -> Option<SyntaxAnchor> {
        self.entries.get(&anchor)?.surface_expression
    }
}

/// Returns whether a node of this kind is a [`ClauseSource`].
pub(super) const fn is_clause(kind: SyntaxKind) -> bool {
    matches!(
        kind,
        SyntaxKind::RequiresClause | SyntaxKind::EnsuresClause | SyntaxKind::WhenClause
    )
}

#[derive(Default)]
struct SemanticSyntaxEntry {
    /// Whether the clauses inside belong to this node. It is a declaration or a default value.
    owns_clauses: bool,
    /// The clauses with conditions that belong to this node, in source order.
    clauses: Vec<ClauseSource>,
    surface_expression: Option<SyntaxAnchor>,
    surface_expression_depth: Option<usize>,
    has_callable_body: bool,
}
