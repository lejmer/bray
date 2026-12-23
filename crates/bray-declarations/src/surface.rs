use bray_source::{SourceId, SourceLayout, SourceSnapshot, SourceSpan, StableRange, TextRange};
use bray_syntax::{
    SourceSyntaxNode, SyntaxCast, SyntaxKind, SyntaxNodeView, SyntaxTree, SyntaxWalkControl, SyntaxWalkEvent,
    walk_direct_child_nodes, walk_syntax_node,
};

#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub(crate) enum DeclarationBodyKind {
    None,
    Expression,
    Block,
}

/// Stable source-backed reference to a syntax node used by later compiler phases.
///
/// The source ID, syntax kind, and full range correlate a declaration with parsed syntax. The
/// trivia-free range locates the anchored construct in diagnostics and other reported positions.
/// For a postfix operation, that construct is the whole expression the operation completes.
///
/// Both ranges are stable, so an anchor stays equal when an edit changes only trivia or another body.
/// [`SyntaxAnchor::text_range`] and [`SyntaxAnchor::full_text_range`] find the text of the anchor.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct SyntaxAnchor {
    source_id: SourceId,
    syntax_kind: SyntaxKind,
    full_range: StableRange,
    range: StableRange,
    is_recovered: bool,
}

impl SyntaxAnchor {
    /// Creates a stable source-backed reference to one typed syntax node.
    pub fn from_node(node: &impl SourceSyntaxNode) -> Self {
        let (full_range, range) = node.source().layout().stable_node_ranges(node.full_range(), node.range());

        Self {
            source_id: node.source().source_id(),
            syntax_kind: node.kind(),
            full_range,
            range,
            is_recovered: node.is_recovered(),
        }
    }

    /// Creates a reference to a postfix operation that reports the whole expression it completes.
    ///
    /// The anchor still names `operation`. Its range starts at the first significant token of
    /// `expression`, the syntax that holds the postfix chain, and ends with `operation`, so a call
    /// covers its callee and a member access covers its qualifier.
    pub fn from_postfix_operation(expression: &impl SourceSyntaxNode, operation: &impl SourceSyntaxNode) -> Self {
        let operation = Self::from_node(operation);
        let expression = Self::from_node(expression);

        assert!(
            expression.range.start() <= operation.range.start(),
            "postfix chain {expression:?} starts after its operation {operation:?}",
        );

        Self {
            range: StableRange::new(expression.range.start(), operation.range.end()),
            ..operation
        }
    }

    /// Extends the reported range through a later postfix operation that completes the anchored
    /// expression, such as explicit generic arguments applied to a name.
    ///
    /// The anchor still names the same node, so `app.identity<bool>` keeps the identity of its
    /// member access and reports the whole application.
    pub fn through(self, operation: Self) -> Self {
        assert_eq!(
            self.source_id, operation.source_id,
            "a postfix operation belongs to the source of the expression it completes"
        );

        assert!(
            self.range.start() <= operation.range.end(),
            "postfix operation {operation:?} ends before its expression {self:?}"
        );

        Self {
            range: StableRange::new(self.range.start(), operation.range.end()),
            ..self
        }
    }

    /// Returns the region of the body that holds the anchored syntax node, none for a node of the surface.
    pub const fn body_region(self) -> Option<u32> {
        let start = self.full_range.start();

        if start.is_in_body() {
            Some(start.region())
        } else {
            None
        }
    }

    /// Returns the source snapshot that contains the anchored syntax node.
    pub const fn source_id(self) -> SourceId {
        self.source_id
    }

    /// Returns the concrete syntax node kind this anchor refers to.
    pub const fn syntax_kind(self) -> SyntaxKind {
        self.syntax_kind
    }

    /// Returns the full source range covered by the anchored syntax node, including the trivia
    /// attached to its first and last tokens.
    ///
    /// Use it to correlate syntax by position. Use [`SyntaxAnchor::range`] for source locations.
    pub const fn full_range(self) -> StableRange {
        self.full_range
    }

    /// Returns the trivia-free source range of the anchored construct.
    ///
    /// It spans the anchored node's first token text to its last token text. A postfix operation
    /// anchor created by [`SyntaxAnchor::from_postfix_operation`] starts at its expression instead.
    pub const fn range(self) -> StableRange {
        self.range
    }

    /// Returns the span that reports the anchored construct.
    pub const fn span(self) -> SourceSpan {
        SourceSpan::new(self.source_id, self.range)
    }

    /// Returns the trivia-free text range of the anchored construct in `source`.
    pub fn text_range(self, source: &SourceSnapshot) -> TextRange {
        self.layout(source).text_range(self.range)
    }

    /// Returns the full text range of the anchored syntax node in `source`.
    pub fn full_text_range(self, source: &SourceSnapshot) -> TextRange {
        self.layout(source).full_text_range(self.full_range)
    }

    fn layout(self, source: &SourceSnapshot) -> &SourceLayout {
        assert_eq!(self.source_id, source.source_id(), "an anchor belongs to its own source");

        source.layout()
    }

    /// Returns whether the anchored syntax node contains parser recovery.
    pub const fn is_recovered(self) -> bool {
        self.is_recovered
    }

    /// Resolves this exact anchored syntax node in the tree that `syntax` returns for it.
    pub fn find_node<'syntax>(self, syntax: impl Fn(Self) -> &'syntax SyntaxTree) -> Option<SyntaxNodeView<'syntax>> {
        syntax(self).find_node(self.source_id, self.syntax_kind, self.full_range, self.is_recovered)
    }

    /// Resolves the first direct child of `T` within this exact anchored syntax node.
    pub fn find_child<'syntax, T: SyntaxCast>(self, syntax: impl Fn(Self) -> &'syntax SyntaxTree) -> Option<T> {
        let mut result = None;

        walk_direct_child_nodes(&self.find_node(&syntax)?, |child| {
            if child.kind() != T::KIND {
                return SyntaxWalkControl::Continue;
            }

            result = self.resolve(child, &syntax);

            SyntaxWalkControl::Stop
        });

        result
    }

    /// Resolves the first descendant of `T` within this exact anchored syntax node.
    ///
    /// The search does not enter a body from the surface around it.
    pub fn find_descendant<'syntax, T: SyntaxCast>(self, syntax: impl Fn(Self) -> &'syntax SyntaxTree) -> Option<T> {
        let mut result = None;

        walk_syntax_node(&self.find_node(&syntax)?, |event| {
            if let SyntaxWalkEvent::EnterNode(node) = event
                && node.kind() == T::KIND
            {
                result = self.resolve(node, &syntax);

                return SyntaxWalkControl::Stop;
            }

            SyntaxWalkControl::Continue
        });

        result
    }

    /// Returns `node`, which lies within this one. The surface hides what a body holds, so a body comes from its own tree.
    fn resolve<'syntax, T: SyntaxCast>(
        self,
        node: SyntaxNodeView<'_>,
        syntax: impl Fn(Self) -> &'syntax SyntaxTree,
    ) -> Option<T> {
        let found = Self::from_node(&node);

        if found.body_region() == self.body_region() {
            node.cast()
        } else {
            found.find_node(syntax)?.cast()
        }
    }
}

/// Syntax-backed declaration metadata needed before symbol construction.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct DeclarationSurface {
    visibility: Option<SyntaxKind>,
    internal_use: bool,
    modifiers: Box<[SyntaxKind]>,
    modifier_occurrences: Box<[SyntaxKind]>,
    directives: Box<[SyntaxAnchor]>,
    constraints: Box<[SyntaxAnchor]>,
    contract_clauses: Box<[SyntaxAnchor]>,
    runtime_default: Option<SyntaxAnchor>,
    overload_arms: Box<[SyntaxAnchor]>,
    body_kind: DeclarationBodyKind,
}

impl DeclarationSurface {
    pub(crate) fn new(
        visibility: Option<SyntaxKind>,
        modifiers: impl IntoIterator<Item = SyntaxKind>,
        modifier_occurrences: impl IntoIterator<Item = SyntaxKind>,
        directives: impl IntoIterator<Item = SyntaxAnchor>,
        constraints: impl IntoIterator<Item = SyntaxAnchor>,
        contract_clauses: impl IntoIterator<Item = SyntaxAnchor>,
    ) -> Self {
        Self {
            visibility,
            internal_use: false,
            modifiers: modifiers.into_iter().collect(),
            modifier_occurrences: modifier_occurrences.into_iter().collect(),
            directives: directives.into_iter().collect(),
            constraints: constraints.into_iter().collect(),
            contract_clauses: contract_clauses.into_iter().collect(),
            runtime_default: None,
            overload_arms: Box::new([]),
            body_kind: DeclarationBodyKind::None,
        }
    }

    pub(crate) fn with_runtime_default(mut self, runtime_default: Option<SyntaxAnchor>) -> Self {
        self.runtime_default = runtime_default;

        self
    }

    pub(crate) fn with_overload_arms(mut self, overload_arms: impl IntoIterator<Item = SyntaxAnchor>) -> Self {
        self.overload_arms = overload_arms.into_iter().collect();

        self
    }

    pub(crate) const fn with_body_kind(mut self, body_kind: DeclarationBodyKind) -> Self {
        self.body_kind = body_kind;

        self
    }

    pub(crate) const fn with_internal_use(mut self, internal_use: bool) -> Self {
        self.internal_use = internal_use;

        self
    }

    /// Returns whether this using declaration acknowledges internal access.
    pub const fn acknowledges_internal_use(&self) -> bool {
        self.internal_use
    }

    pub(crate) fn empty() -> Self {
        Self::new(None, [], [], [], [], [])
    }

    /// Returns the declaration visibility token kind when one was present.
    pub const fn visibility(&self) -> Option<SyntaxKind> {
        self.visibility
    }

    /// Returns whether the declaration has explicit internal visibility.
    pub const fn is_internal(&self) -> bool {
        matches!(self.visibility, Some(SyntaxKind::InternalKeyword))
    }

    /// Returns non-visibility modifier token kinds in source order.
    pub fn modifiers(&self) -> &[SyntaxKind] {
        &self.modifiers
    }

    pub(crate) fn modifier_occurrences(&self) -> &[SyntaxKind] {
        &self.modifier_occurrences
    }

    /// Returns whether the declaration carries the `static` modifier.
    pub fn has_static_modifier(&self) -> bool {
        self.modifiers.contains(&SyntaxKind::StaticKeyword)
    }

    /// Returns directive syntax anchors in source order.
    pub fn directives(&self) -> &[SyntaxAnchor] {
        &self.directives
    }

    /// Returns syntax anchors for declaration constraint clauses in source order.
    pub fn constraints(&self) -> &[SyntaxAnchor] {
        &self.constraints
    }

    /// Returns syntax anchors for callable contract clauses in source order.
    pub fn contract_clauses(&self) -> &[SyntaxAnchor] {
        &self.contract_clauses
    }

    /// Returns the default expression anchor, or its recovered owner anchor, when present.
    pub const fn runtime_default(&self) -> Option<SyntaxAnchor> {
        self.runtime_default
    }

    /// Returns overload arm path anchors in source order.
    pub fn overload_arms(&self) -> &[SyntaxAnchor] {
        &self.overload_arms
    }

    pub(crate) const fn body_kind(&self) -> DeclarationBodyKind {
        self.body_kind
    }
}

#[cfg(test)]
mod tests {
    use bray_syntax::{
        CallableBodyBlockExpressionSyntax, SourceUnitSyntax, SyntaxKind, SyntaxTree, SyntaxWalkControl,
        SyntaxWalkEvent, walk_syntax_node,
    };
    use bray_testing::{test_source_at, test_source_store};

    use super::SyntaxAnchor;

    #[test]
    fn syntax_anchors_resolve_typed_descendants_only_within_their_node() {
        let sources = test_source_store([concat!(
            "module app;\n",
            "func first()\n",
            "{\n",
            "}\n",
            "extern func second();\n",
        )]);

        let parsed = bray_parser::parse_source_unit(test_source_at(&sources, 0));
        let source_unit = parsed.source_unit().clone();
        let functions = source_unit.function_declarations().collect::<Vec<_>>();

        let [first, second] = functions.as_slice() else {
            panic!("test source must contain two functions");
        };

        let first = SyntaxAnchor::from_node(first);
        let second = SyntaxAnchor::from_node(second);
        let syntax = SyntaxTree::compilation_unit([source_unit]);

        assert!(
            first
                .find_descendant::<CallableBodyBlockExpressionSyntax>(|_| &syntax)
                .is_some()
        );

        assert!(
            second
                .find_descendant::<CallableBodyBlockExpressionSyntax>(|_| &syntax)
                .is_none()
        );
    }

    #[test]
    fn syntax_anchor_range_excludes_outer_trivia_that_full_range_keeps() {
        let text = concat!(
            "module app;\n",
            "\n",
            "// documents the function\n",
            "func main() {} // trailing note\n",
            "func other() {}\n",
        );

        let sources = test_source_store([text]);
        let source = test_source_at(&sources, 0);
        let parsed = bray_parser::parse_source_unit(source);
        let source_unit = parsed.source_unit().clone();

        let Some(function) = source_unit.function_declarations().next() else {
            panic!("test source must contain a function");
        };

        let anchor = SyntaxAnchor::from_node(&function);

        let slice = |range: bray_source::TextRange| {
            range
                .slice_str(text)
                .unwrap_or_else(|| panic!("anchor range {range:?} must slice the source"))
        };

        assert_eq!(slice(anchor.text_range(source)), "func main() {}");

        assert_eq!(
            slice(anchor.full_text_range(source)),
            "\n// documents the function\nfunc main() {} // trailing note\n"
        );
    }
    #[test]
    fn anchors_tell_bodies_from_the_surface_in_broken_sources() {
        let text = concat!(
            "module app;\n",
            "const LIMIT: i32 = 1 + 2;\n",
            "static shared: i32 = LIMIT;\n",
            "predicate small(value: i32) = value < LIMIT;\n",
            "struct Page { id: i32; destruct() {} finalize() { return; } }\n",
            "trait Sized { const SIZE: i32 = 1; func size() -> i32 { return Self.SIZE; } }\n",
            "func first<T>(value: i32 = LIMIT) -> i32 requires(value > 0)\n",
            "{\n",
            "    let apply = lambda(inner: i32) -> i32 { return inner; };\n",
            "    return apply(value);\n",
            "}\n",
            "func second() { if LIMIT > 1 { return; } else {} }\n",
        );

        let tokens = parse(text).tokens().map(|token| token.range()).collect::<Vec<_>>();

        for token in tokens {
            let (start, end) = (token.start().bytes() as usize, token.end().bytes() as usize);

            for broken in [
                text[..start].to_owned(),
                [&text[..start], &text[end..]].concat(),
            ] {
                assert_bodies_have_their_own_regions(&broken);
            }
        }
    }

    /// Asserts that an anchor lies in a body if and only if the surface tree hides the node that it names.
    ///
    /// A surface node without text may count as a part of the body that it touches. A body only holds together with the
    /// surface around it, so whoever reads it there depends on the surface too.
    fn assert_bodies_have_their_own_regions(text: &str) {
        let source_unit = parse(text);
        let visible = visible_nodes(&source_unit.surface());

        for node in visible_nodes(&source_unit) {
            let is_visible = visible.contains(&node);
            let may_count_as_body = is_visible && node.full_range().start() == node.full_range().end();

            assert!(
                node.body_region().is_none() == is_visible || may_count_as_body,
                "{node:?} in\n{text}"
            );
        }
    }

    /// Returns the nodes of a source unit whose content its tree holds.
    fn visible_nodes(source_unit: &SourceUnitSyntax) -> Vec<SyntaxAnchor> {
        let mut nodes = Vec::new();

        walk_syntax_node(source_unit, |event| {
            match event {
                SyntaxWalkEvent::EnterNode(node) => nodes.push(SyntaxAnchor::from_node(&node)),
                // A second, missing token tells that the hidden body is broken.
                SyntaxWalkEvent::Token(token) if token.kind() == SyntaxKind::HiddenBodyToken && !token.is_missing() => {
                    nodes.pop();
                }
                _ => {}
            }

            SyntaxWalkControl::Continue
        });

        nodes
    }

    fn parse(text: &str) -> SourceUnitSyntax {
        let sources = test_source_store([text]);

        // The syntax keeps its immutable source text alive.
        bray_parser::parse_source_unit(test_source_at(&sources, 0))
            .source_unit()
            .clone()
    }
}
