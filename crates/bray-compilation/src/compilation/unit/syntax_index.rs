use std::collections::{BTreeMap, HashMap};

use bray_base::ContentHashBuilder;
use bray_declarations::{DeclarationChunk, DeclarationKind, DiscoveredDeclaration, DiscoveredModulePart, SyntaxAnchor};
use bray_syntax::{
    LambdaExpressionSyntax, SourceSyntaxNode, SourceUnitSyntax, SyntaxCast, SyntaxKind, SyntaxNodeView,
    SyntaxWalkControl, SyntaxWalkEvent, walk_source_unit,
};

/// Where the surface or the whole syntax of one source unit holds the expressions, bodies and clauses that become
/// semantic units.
///
/// The index covers every declaration of the source, including the ones that the selected product leaves out.
pub(super) struct SemanticSyntaxIndex {
    entries: BTreeMap<SyntaxAnchor, SemanticSyntaxEntry>,
    /// The clauses with conditions inside each declaration and each default value, in source order.
    clauses: BTreeMap<SyntaxAnchor, Vec<ClauseSource>>,
    /// The trusted lambdas in source order.
    trusted_lambdas: Vec<SyntaxAnchor>,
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
        let mut entries: BTreeMap<SyntaxAnchor, SemanticSyntaxEntry> = BTreeMap::new();

        let mut clauses = BTreeMap::<SyntaxAnchor, Vec<ClauseSource>>::new();

        let mut pending = declarations
            .module_parts()
            .iter()
            .flat_map(DiscoveredModulePart::declarations)
            .collect::<Vec<_>>();

        while let Some(declaration) = pending.pop() {
            pending.extend(DiscoveredDeclaration::children(declaration));

            entries.entry(declaration.syntax_anchor()).or_default();

            // The type of a parameter belongs to the callable around it.
            if !matches!(
                declaration.kind(),
                DeclarationKind::CallableParameter | DeclarationKind::PredicateParameter
            ) {
                clauses.entry(declaration.syntax_anchor()).or_default();
            }

            if let Some(default) = declaration.surface().runtime_default()
                && default != declaration.syntax_anchor()
            {
                clauses.entry(default).or_default();
            }

            for anchor in declaration
                .surface()
                .directives()
                .iter()
                .chain(declaration.surface().constraints())
                .copied()
                .chain(declaration.surface().runtime_default())
            {
                entries.entry(anchor).or_default();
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

        let mut trusted_lambdas = Vec::new();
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

            if matches!(
                node.kind(),
                SyntaxKind::RequiresClause | SyntaxKind::EnsuresClause | SyntaxKind::WhenClause
            ) {
                // A clause stands directly below what it belongs to, or in the groups there.
                let owner = parents
                    .iter()
                    .rfind(|parent| parent.node.kind() != SyntaxKind::WhenClause)
                    .map(|parent| SyntaxAnchor::from_node(&parent.node));

                let declaration = parents
                    .iter()
                    .rev()
                    .filter_map(|parent| parent.entry)
                    .find(|parent| clauses.contains_key(parent));

                if let Some(declaration) = declaration {
                    let anchor = SyntaxAnchor::from_node(&node);

                    clauses
                        .get_mut(&declaration)
                        .expect("the declaration has an entry")
                        .push(ClauseSource {
                            anchor,
                            callable: owner.filter(|owner| *owner != declaration),
                        });

                    entries.entry(anchor).or_default();
                    entry = Some(anchor);
                }
            }

            if let Some(lambda) = LambdaExpressionSyntax::cast_from(node)
                && lambda.callable_modifiers().trusted_token().is_some()
            {
                trusted_lambdas.push(SyntaxAnchor::from_node(&node));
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

        Self { entries, clauses, trusted_lambdas }
    }

    pub(super) fn into_trusted_lambdas(self) -> Box<[SyntaxAnchor]> {
        self.trusted_lambdas.into_boxed_slice()
    }

    pub(super) fn clauses(&self, declaration: SyntaxAnchor) -> &[ClauseSource] {
        self.clauses.get(&declaration).map_or(&[], Vec::as_slice)
    }

    pub(super) fn has_callable_body(&self, anchor: SyntaxAnchor) -> bool {
        self.entries.get(&anchor).is_some_and(|entry| entry.has_callable_body)
    }

    pub(super) fn surface_expression(&self, anchor: SyntaxAnchor) -> Option<SyntaxAnchor> {
        self.entries.get(&anchor)?.surface_expression
    }
}

#[derive(Default)]
struct SemanticSyntaxEntry {
    surface_expression: Option<SyntaxAnchor>,
    surface_expression_depth: Option<usize>,
    has_callable_body: bool,
}
