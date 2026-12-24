use std::fmt::{self, Write};
use std::mem;
use std::slice;
use std::sync::Arc;

use bray_base::shared_slice;
use bray_source::{TextRange, TextSize};

use crate::layout::is_body;
use crate::{SyntaxKind, SyntaxToken, SyntaxTokenPresence, SyntaxTokenView, SyntaxTrivia};

/// Canonical immutable syntax tree node.
///
/// Green nodes are parentless and own the source-order child sequence. Typed
/// syntax nodes wrap green nodes.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub(crate) struct GreenNode {
    data: Arc<GreenNodeData>,
}

#[derive(Debug, Eq, Hash, PartialEq)]
struct GreenNodeData {
    kind: SyntaxKind,
    full_width: TextSize,
    /// Whether the children contain missing tokens or skipped syntax outside bodies. Each anchor of a node asks for it.
    contains_recovery: bool,
    /// The width of the trivia before the first and after the last token text. Each anchor of a node asks for them.
    leading_trivia_width: TextSize,
    trailing_trivia_width: TextSize,
    children: Box<[GreenElement]>,
}

impl GreenNode {
    /// Creates a green node from source-order children.
    pub(crate) fn new(kind: SyntaxKind, children: impl IntoIterator<Item = GreenElement>) -> Self {
        assert!(kind.is_node(), "green node kind must be a node");

        let mut children = children.into_iter().collect::<Vec<_>>().into_boxed_slice();
        let full_width = full_width_for_children(&children);

        for child in &mut children {
            if let GreenElement::Node(node) = child
                && node.contains_recovery()
                && is_body(kind, node)
            {
                *node = node.with_contained_recovery();
            }
        }

        let contains_recovery = contains_recovery(&children);

        // A child without width, such as a missing token, doesn't move the text of its node.
        let has_width = |child: &&GreenElement| child.full_width() != TextSize::ZERO;
        let first = children.iter().find(has_width);
        let last = children.iter().rfind(has_width);

        Self {
            data: Arc::new(GreenNodeData {
                kind,
                full_width,
                contains_recovery,
                leading_trivia_width: first.map_or(TextSize::ZERO, GreenElement::leading_trivia_width),
                trailing_trivia_width: last.map_or(TextSize::ZERO, GreenElement::trailing_trivia_width),
                children,
            }),
        }
    }

    /// Returns this body without the mark of a syntax error, so an error in it does not damage the declaration around it.
    /// The nodes in the body keep their marks.
    fn with_contained_recovery(&self) -> Self {
        let data = &*self.data;

        Self {
            data: Arc::new(GreenNodeData {
                contains_recovery: false,
                // The copy shares the immutable subtrees.
                children: data.children.clone(),
                ..*data
            }),
        }
    }

    /// Returns this node's stable syntax kind.
    pub(crate) fn kind(&self) -> SyntaxKind {
        self.data.kind
    }

    /// Returns the full source width covered by this node and its children.
    pub(crate) fn full_width(&self) -> TextSize {
        self.data.full_width
    }

    /// Returns this node's source-order children.
    pub(crate) fn children(&self) -> &[GreenElement] {
        &self.data.children
    }

    /// Returns descendant syntax tokens in source order.
    pub(crate) fn syntax_tokens(&self, start: TextSize) -> GreenSyntaxTokenIter<'_> {
        GreenSyntaxTokenIter::new(self.children(), start)
    }

    /// Returns the first direct child token with `kind`.
    pub(crate) fn first_child_token(&self, start: TextSize, kind: SyntaxKind) -> Option<SyntaxToken> {
        self.first_child_token_matching(start, |token_kind| token_kind == kind)
    }

    /// Returns the first direct child token accepted by `predicate`.
    pub(crate) fn first_child_token_matching(
        &self,
        start: TextSize,
        predicate: impl Fn(SyntaxKind) -> bool,
    ) -> Option<SyntaxToken> {
        self.child_tokens(start)
            .find(|token| predicate(token.kind()))
            .map(SyntaxTokenView::to_token)
    }

    /// Returns direct child tokens without descending into nested syntax nodes.
    pub(crate) fn child_tokens(&self, start: TextSize) -> impl Iterator<Item = SyntaxTokenView<'_>> {
        let mut offset = start;

        self.children().iter().filter_map(move |child| {
            let child_start = offset;

            offset = checked_add(child_start, child.full_width(), "next child token start");

            match child {
                GreenElement::Token(token) => Some(SyntaxTokenView::new(token, child_start)),
                GreenElement::Node(_) => None,
            }
        })
    }

    /// Returns the source range from the first to the last descendant token text, excluding the
    /// trivia before the first token and after the last one.
    ///
    /// A node without source text or trivia, such as one holding only missing tokens, returns an
    /// empty range at `start`.
    pub(crate) fn range(&self, start: TextSize) -> TextRange {
        let end = checked_add(start, self.full_width(), "green node end");

        TextRange::new(
            checked_add(start, self.data.leading_trivia_width, "green node text start"),
            checked_sub(end, self.data.trailing_trivia_width, "green node text end"),
        )
    }

    /// Returns the last descendant token kind and presence in source order.
    pub(crate) fn last_token(&self) -> Option<(SyntaxKind, SyntaxTokenPresence)> {
        last_token(self.children())
    }

    /// Returns descendant skipped-syntax nodes in source order.
    pub(crate) fn skipped_syntax_nodes(&self, start: TextSize) -> GreenSkippedSyntaxIter<'_> {
        GreenSkippedSyntaxIter::new(self.children(), start)
    }

    /// Returns whether this node contains missing tokens or skipped syntax outside of the bodies in it.
    ///
    /// A body itself never does. The nodes in it do.
    pub(crate) fn contains_recovery(&self) -> bool {
        self.data.contains_recovery
    }

    /// Returns whether this node is skipped syntax or contains recovery.
    pub(crate) fn is_recovered(&self) -> bool {
        self.kind() == SyntaxKind::SkippedSyntax || self.contains_recovery()
    }

    /// Returns direct child nodes with `kind` and their source starts.
    pub(crate) fn child_nodes(&self, start: TextSize, kind: SyntaxKind) -> GreenChildNodeIter<'_> {
        GreenChildNodeIter::new(self.children(), start, kind)
    }

    /// Appends this node's exact source text.
    pub(crate) fn write_source_text(&self, source_text: &str, start: TextSize, writer: &mut dyn Write) -> fmt::Result {
        for token in self.syntax_tokens(start) {
            token.to_token().write_full_text(source_text, writer)?;
        }

        Ok(())
    }
}

/// Returns the token that stands for the text of `children` in a tree that hides it.
///
/// It covers the same text and starts and ends with the same trivia.
pub(crate) fn hidden_token(children: &[GreenElement]) -> Option<GreenElement> {
    let first = outer_token(children, false)?;
    let last = outer_token(children, true)?;
    let full_width = full_width_for_children(children);
    let width = checked_sub(full_width, first.leading_trivia_width(), "hidden body text start");

    Some(GreenElement::Token(GreenToken {
        kind: SyntaxKind::HiddenBodyToken,
        width: checked_sub(width, last.trailing_trivia_width(), "hidden body text end"),
        presence: SyntaxTokenPresence::Present,
        full_width,
        // The hidden text shares the trivia of its outer tokens.
        leading_trivia: Arc::clone(&first.leading_trivia),
        trailing_trivia: Arc::clone(&last.trailing_trivia),
    }))
}

fn contains_recovery(children: &[GreenElement]) -> bool {
    children.iter().any(|child| match child {
        GreenElement::Token(token) => token.presence.is_missing(),
        GreenElement::Node(node) => node.kind() == SyntaxKind::SkippedSyntax || node.contains_recovery(),
    })
}

impl Drop for GreenNodeData {
    fn drop(&mut self) {
        let mut pending = mem::take(&mut self.children).into_vec();

        while let Some(element) = pending.pop() {
            let GreenElement::Node(node) = element else {
                continue;
            };

            let Ok(mut data) = Arc::try_unwrap(node.data) else {
                continue;
            };

            pending.extend(mem::take(&mut data.children));
        }
    }
}

/// Green syntax tree child element.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub(crate) enum GreenElement {
    /// A token child.
    Token(GreenToken),
    /// A node child.
    Node(GreenNode),
}

impl GreenElement {
    /// Returns this element's full source width.
    pub(crate) fn full_width(&self) -> TextSize {
        match self {
            Self::Token(token) => token.full_width(),
            Self::Node(node) => node.full_width(),
        }
    }

    fn leading_trivia_width(&self) -> TextSize {
        match self {
            Self::Token(token) => token.leading_trivia_width(),
            Self::Node(node) => node.data.leading_trivia_width,
        }
    }

    fn trailing_trivia_width(&self) -> TextSize {
        match self {
            Self::Token(token) => token.trailing_trivia_width(),
            Self::Node(node) => node.data.trailing_trivia_width,
        }
    }
}

impl From<SyntaxToken> for GreenElement {
    fn from(token: SyntaxToken) -> Self {
        Self::Token(GreenToken::from_syntax_token(&token))
    }
}

impl From<GreenNode> for GreenElement {
    fn from(node: GreenNode) -> Self {
        Self::Node(node)
    }
}

/// Width-only token stored by green syntax nodes.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub(crate) struct GreenToken {
    kind: SyntaxKind,
    width: TextSize,
    presence: SyntaxTokenPresence,
    full_width: TextSize,
    leading_trivia: Arc<[GreenTrivia]>,
    trailing_trivia: Arc<[GreenTrivia]>,
}

impl GreenToken {
    fn from_syntax_token(token: &SyntaxToken) -> Self {
        let leading_trivia = shared_slice(token.leading_trivia().iter().map(GreenTrivia::from_syntax_trivia));

        let trailing_trivia = shared_slice(token.trailing_trivia().iter().map(GreenTrivia::from_syntax_trivia));

        let full_width = full_width_for_token(token.range().len(), &leading_trivia, &trailing_trivia);

        Self {
            kind: token.kind(),
            width: token.range().len(),
            presence: token.presence(),
            full_width,
            leading_trivia,
            trailing_trivia,
        }
    }

    pub(crate) fn kind(&self) -> SyntaxKind {
        self.kind
    }

    pub(crate) fn presence(&self) -> SyntaxTokenPresence {
        self.presence
    }

    pub(crate) fn width(&self) -> TextSize {
        self.width
    }

    pub(crate) fn full_width(&self) -> TextSize {
        self.full_width
    }

    /// Returns the range of the token text, without trivia, for a token whose trivia begins at `start`.
    pub(crate) fn range(&self, start: TextSize) -> TextRange {
        let token_start = checked_add(start, self.leading_trivia_width(), "green token start");

        TextRange::new(token_start, checked_add(token_start, self.width, "green token end"))
    }

    pub(crate) fn leading_trivia_width(&self) -> TextSize {
        trivia_width(&self.leading_trivia)
    }

    pub(crate) fn trailing_trivia_width(&self) -> TextSize {
        trivia_width(&self.trailing_trivia)
    }

    pub(crate) fn syntax_token(&self, start: TextSize) -> SyntaxToken {
        let (leading_trivia, token_start) = syntax_trivia_list(&self.leading_trivia, start);

        let token_end = checked_add(token_start, self.width, "green token end");

        let (trailing_trivia, _) = syntax_trivia_list(&self.trailing_trivia, token_end);

        SyntaxToken::with_trivia_and_presence(
            self.kind,
            TextRange::new(token_start, token_end),
            self.presence,
            leading_trivia,
            trailing_trivia,
        )
    }
}

/// Width-only trivia stored by green syntax tokens.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub(crate) struct GreenTrivia {
    kind: SyntaxKind,
    width: TextSize,
}

impl GreenTrivia {
    fn from_syntax_trivia(trivia: &SyntaxTrivia) -> Self {
        Self { kind: trivia.kind(), width: trivia.range().len() }
    }

    fn syntax_trivia(&self, start: TextSize) -> SyntaxTrivia {
        let end = checked_add(start, self.width, "green trivia end");

        SyntaxTrivia::new(self.kind, TextRange::new(start, end))
    }
}

/// Source-order syntax-token iterator over a green tree.
pub(crate) struct GreenSyntaxTokenIter<'green> {
    stack: Vec<GreenChildCursor<'green>>,
}

struct GreenChildCursor<'green> {
    children: slice::Iter<'green, GreenElement>,
    offset: TextSize,
}

impl<'green> GreenSyntaxTokenIter<'green> {
    fn new(children: &'green [GreenElement], start: TextSize) -> Self {
        Self {
            stack: vec![GreenChildCursor { children: children.iter(), offset: start }],
        }
    }
}

impl<'green> Iterator for GreenSyntaxTokenIter<'green> {
    type Item = SyntaxTokenView<'green>;

    fn next(&mut self) -> Option<Self::Item> {
        loop {
            let current = self.stack.last_mut()?;

            match current.children.next() {
                Some(GreenElement::Token(token)) => {
                    let start = current.offset;

                    current.offset = checked_add(start, token.full_width(), "next token start");

                    return Some(SyntaxTokenView::new(token, start));
                }
                Some(GreenElement::Node(node)) => {
                    let start = current.offset;

                    current.offset = checked_add(start, node.full_width(), "next node start");

                    self.stack
                        .push(GreenChildCursor { children: node.children().iter(), offset: start });
                }
                None => {
                    self.stack.pop();
                }
            }
        }
    }
}

/// Source-order skipped-syntax iterator over a green tree.
pub(crate) struct GreenSkippedSyntaxIter<'green> {
    stack: Vec<GreenChildCursor<'green>>,
}

impl<'green> GreenSkippedSyntaxIter<'green> {
    fn new(children: &'green [GreenElement], start: TextSize) -> Self {
        Self {
            stack: vec![GreenChildCursor { children: children.iter(), offset: start }],
        }
    }
}

impl Iterator for GreenSkippedSyntaxIter<'_> {
    type Item = (GreenNode, TextSize);

    fn next(&mut self) -> Option<Self::Item> {
        loop {
            let current = self.stack.last_mut()?;

            match current.children.next() {
                Some(GreenElement::Token(token)) => {
                    current.offset = checked_add(current.offset, token.full_width(), "next token start");
                }
                Some(GreenElement::Node(node)) => {
                    let start = current.offset;

                    current.offset = checked_add(start, node.full_width(), "next node start");

                    if node.kind() == SyntaxKind::SkippedSyntax {
                        return Some((share_node(node), start));
                    }

                    self.stack
                        .push(GreenChildCursor { children: node.children().iter(), offset: start });
                }
                None => {
                    self.stack.pop();
                }
            }
        }
    }
}

/// Source-order direct child-node iterator over a green node.
pub(crate) struct GreenChildNodeIter<'green> {
    children: slice::Iter<'green, GreenElement>,
    offset: TextSize,
    kind: SyntaxKind,
}

impl<'green> GreenChildNodeIter<'green> {
    fn new(children: &'green [GreenElement], start: TextSize, kind: SyntaxKind) -> Self {
        Self { children: children.iter(), offset: start, kind }
    }
}

impl Iterator for GreenChildNodeIter<'_> {
    type Item = (GreenNode, TextSize);

    fn next(&mut self) -> Option<Self::Item> {
        for child in self.children.by_ref() {
            let start = self.offset;

            self.offset = checked_add(start, child.full_width(), "next child node start");

            let GreenElement::Node(node) = child else {
                continue;
            };

            if node.kind() == self.kind {
                return Some((share_node(node), start));
            }
        }

        None
    }
}

fn full_width_for_children(children: &[GreenElement]) -> TextSize {
    let mut width = TextSize::ZERO;

    for child in children {
        width = checked_add(width, child.full_width(), "green node width");
    }

    width
}

fn last_token(children: &[GreenElement]) -> Option<(SyntaxKind, SyntaxTokenPresence)> {
    let mut current = children.last()?;

    loop {
        match current {
            GreenElement::Token(token) => return Some((token.kind(), token.presence())),
            GreenElement::Node(node) => current = node.children().last()?,
        }
    }
}

/// Returns the first or last descendant token that covers text.
fn outer_token(mut children: &[GreenElement], from_end: bool) -> Option<&GreenToken> {
    let has_width = |child: &&GreenElement| child.full_width() != TextSize::ZERO;

    loop {
        let child = if from_end {
            children.iter().rfind(has_width)
        } else {
            children.iter().find(has_width)
        }?;

        match child {
            GreenElement::Token(token) => return Some(token),
            GreenElement::Node(node) => children = node.children(),
        }
    }
}

fn trivia_width(trivia: &[GreenTrivia]) -> TextSize {
    let mut width = TextSize::ZERO;

    for item in trivia {
        width = checked_add(width, item.width, "green trivia width");
    }

    width
}

fn full_width_for_token(width: TextSize, leading_trivia: &[GreenTrivia], trailing_trivia: &[GreenTrivia]) -> TextSize {
    let mut full_width = width;

    for trivia in leading_trivia.iter().chain(trailing_trivia.iter()) {
        full_width = checked_add(full_width, trivia.width, "green token width");
    }

    full_width
}

fn syntax_trivia_list(trivia: &[GreenTrivia], start: TextSize) -> (Vec<SyntaxTrivia>, TextSize) {
    let mut values = Vec::with_capacity(trivia.len());
    let mut offset = start;

    for green_trivia in trivia {
        let syntax_trivia = green_trivia.syntax_trivia(offset);

        offset = syntax_trivia.end();

        values.push(syntax_trivia);
    }

    (values, offset)
}

pub(crate) fn checked_add(lhs: TextSize, rhs: TextSize, message: &'static str) -> TextSize {
    match lhs.checked_add(rhs) {
        Some(value) => value,
        None => panic!("{message} overflow"),
    }
}

pub(crate) fn checked_sub(lhs: TextSize, rhs: TextSize, message: &'static str) -> TextSize {
    match lhs.checked_sub(rhs) {
        Some(value) => value,
        None => panic!("{message} underflow"),
    }
}

fn share_node(node: &GreenNode) -> GreenNode {
    // GreenNode clones share immutable Arc-backed tree storage.
    node.clone()
}

#[cfg(test)]
mod tests {
    use bray_source::{TextRange, TextSize};

    use super::{GreenElement, GreenNode};
    use crate::test_support::func_keyword_with_trailing_space;
    use crate::{SyntaxKind, SyntaxToken, SyntaxTokenView, SyntaxTrivia};

    #[test]
    fn green_nodes_store_tokens_and_nodes_in_source_order() {
        let source_text = "func main";

        let func = func_keyword_with_trailing_space();

        let main = SyntaxToken::new(SyntaxKind::IdentifierToken, TextRange::new(TextSize::new(5), TextSize::new(9)));

        let child = GreenNode::new(SyntaxKind::SourceUnit, [GreenElement::from(func.clone())]);

        let parent = GreenNode::new(
            SyntaxKind::SourceUnit,
            [
                GreenElement::from(child.clone()),
                GreenElement::from(main.clone()),
            ],
        );

        let tokens = parent
            .syntax_tokens(TextSize::ZERO)
            .map(SyntaxTokenView::to_token)
            .collect::<Vec<_>>();

        let mut written_text = String::new();

        match parent.write_source_text(source_text, TextSize::ZERO, &mut written_text) {
            Ok(()) => {}
            Err(error) => panic!("writing green text should succeed: {error:?}"),
        }

        assert_eq!(child.kind(), SyntaxKind::SourceUnit);
        assert_eq!(child.full_width(), TextSize::new(5));
        assert_eq!(parent.full_width(), TextSize::new(9));
        assert_eq!(tokens, [func, main]);
        assert_eq!(written_text, source_text);
    }

    #[test]
    fn green_nodes_synthesize_shifted_syntax_tokens_from_widths() {
        let token = SyntaxToken::new(SyntaxKind::FuncKeyword, TextRange::new(TextSize::new(12), TextSize::new(16)))
            .with_leading_trivia([SyntaxTrivia::whitespace(TextRange::new(
                TextSize::new(10),
                TextSize::new(12),
            ))])
            .with_trailing_trivia([SyntaxTrivia::whitespace(TextRange::new(
                TextSize::new(16),
                TextSize::new(17),
            ))]);

        let node = GreenNode::new(SyntaxKind::SourceUnit, [GreenElement::from(token)]);

        let shifted = node
            .syntax_tokens(TextSize::new(20))
            .map(SyntaxTokenView::to_token)
            .collect::<Vec<_>>();

        assert_eq!(shifted.len(), 1);

        assert_eq!(shifted[0].full_range(), TextRange::new(TextSize::new(20), TextSize::new(27)));

        assert_eq!(shifted[0].range(), TextRange::new(TextSize::new(22), TextSize::new(26)));
    }

    #[test]
    fn green_nodes_preserve_missing_token_presence() {
        let token = SyntaxToken::missing(SyntaxKind::SemicolonToken, TextSize::new(4));
        let node = GreenNode::new(SyntaxKind::SourceUnit, [GreenElement::from(token.clone())]);

        let tokens = node
            .syntax_tokens(TextSize::new(4))
            .map(SyntaxTokenView::to_token)
            .collect::<Vec<_>>();

        assert_eq!(tokens, [token]);
    }

    #[test]
    fn green_nodes_find_skipped_syntax_nodes() {
        let skipped = GreenNode::new(
            SyntaxKind::SkippedSyntax,
            [GreenElement::from(SyntaxToken::invalid(TextRange::new(
                TextSize::new(1),
                TextSize::new(2),
            )))],
        );

        let parent = GreenNode::new(
            SyntaxKind::SourceUnit,
            [
                GreenElement::from(SyntaxToken::new(
                    SyntaxKind::FuncKeyword,
                    TextRange::new(TextSize::ZERO, TextSize::new(1)),
                )),
                GreenElement::from(skipped.clone()),
            ],
        );

        let skipped_nodes = parent.skipped_syntax_nodes(TextSize::ZERO).collect::<Vec<_>>();

        assert_eq!(skipped_nodes, [(skipped, TextSize::new(1))]);
    }

    #[test]
    fn green_nodes_find_direct_child_nodes_by_kind() {
        let first = GreenNode::new(
            SyntaxKind::IdentifierListItem,
            [GreenElement::from(SyntaxToken::new(
                SyntaxKind::IdentifierToken,
                TextRange::new(TextSize::ZERO, TextSize::new(1)),
            ))],
        );

        let skipped = GreenNode::new(
            SyntaxKind::SkippedSyntax,
            [GreenElement::from(SyntaxToken::invalid(TextRange::new(
                TextSize::new(1),
                TextSize::new(2),
            )))],
        );

        let second = GreenNode::new(
            SyntaxKind::IdentifierListItem,
            [GreenElement::from(SyntaxToken::new(
                SyntaxKind::IdentifierToken,
                TextRange::new(TextSize::new(2), TextSize::new(3)),
            ))],
        );

        let parent = GreenNode::new(
            SyntaxKind::IdentifierList,
            [
                GreenElement::from(first.clone()),
                GreenElement::from(skipped),
                GreenElement::from(second.clone()),
            ],
        );

        let children = parent
            .child_nodes(TextSize::ZERO, SyntaxKind::IdentifierListItem)
            .collect::<Vec<_>>();

        assert_eq!(children, [(first, TextSize::ZERO), (second, TextSize::new(2))]);
    }

    #[test]
    fn green_nodes_find_direct_child_tokens_without_descending_into_child_nodes() {
        let child = GreenNode::new(
            SyntaxKind::SourceUnit,
            [GreenElement::from(SyntaxToken::new(
                SyntaxKind::IdentifierToken,
                TextRange::new(TextSize::ZERO, TextSize::new(3)),
            ))],
        );

        let direct = SyntaxToken::new(SyntaxKind::IdentifierToken, TextRange::new(TextSize::new(3), TextSize::new(7)));

        let parent = GreenNode::new(
            SyntaxKind::SourceUnit,
            [
                GreenElement::from(child),
                GreenElement::from(direct.clone()),
            ],
        );

        assert_eq!(
            parent.first_child_token(TextSize::ZERO, SyntaxKind::IdentifierToken),
            Some(direct)
        );
    }

    #[test]
    fn green_node_ranges_skip_outer_trivia_and_missing_tokens() {
        let range = |start, end| TextRange::new(TextSize::new(start), TextSize::new(end));

        let keyword = SyntaxToken::new(SyntaxKind::FuncKeyword, range(3, 7))
            .with_leading_trivia([SyntaxTrivia::whitespace(range(0, 3))]);

        let name = SyntaxToken::new(SyntaxKind::IdentifierToken, range(8, 12))
            .with_leading_trivia([SyntaxTrivia::whitespace(range(7, 8))])
            .with_trailing_trivia([SyntaxTrivia::whitespace(range(12, 14))]);

        let missing = || SyntaxToken::missing(SyntaxKind::SemicolonToken, TextSize::ZERO);

        let node = GreenNode::new(
            SyntaxKind::SourceUnit,
            [
                GreenElement::from(missing()),
                GreenElement::from(GreenNode::new(
                    SyntaxKind::SourceUnit,
                    [GreenElement::from(missing()), GreenElement::from(keyword)],
                )),
                GreenElement::from(name),
                GreenElement::from(missing()),
            ],
        );

        let only_missing = GreenNode::new(SyntaxKind::SourceUnit, [GreenElement::from(missing())]);

        assert_eq!(node.range(TextSize::new(20)), range(23, 32));
        assert_eq!(only_missing.range(TextSize::new(5)), TextRange::empty(TextSize::new(5)));
    }

    #[test]
    fn green_nodes_are_send_and_sync() {
        assert_send_sync::<GreenElement>();
        assert_send_sync::<GreenNode>();
    }

    fn assert_send_sync<T: Send + Sync>() {}
}
