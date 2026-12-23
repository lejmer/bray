use std::slice;

use bray_source::{TextRange, TextSize};

use crate::green::{GreenElement, GreenNode, GreenToken, checked_add, hidden_token};
use crate::layout::is_body;
use crate::node::GreenSyntaxNode;
use crate::{SourceSyntaxNode, SourceUnitSyntax, SyntaxKind};

impl SourceUnitSyntax {
    /// Returns this source unit with the content of every body hidden.
    ///
    /// Each body keeps its kind and its extent. Every node outside a body has the same anchor in
    /// both trees.
    pub fn surface(&self) -> Self {
        Self::from_green(
            // Source snapshots share their immutable text.
            self.source().clone(),
            hide_bodies(self.green_node()),
            TextSize::ZERO,
        )
    }

    /// Returns whether the source unit contains missing tokens or skipped syntax, also in its bodies.
    pub fn has_syntax_errors(&self) -> bool {
        let mut pending = vec![self.green_node()];

        while let Some(node) = pending.pop() {
            if node.kind() == SyntaxKind::SkippedSyntax {
                return true;
            }

            for child in node.children() {
                match child {
                    GreenElement::Token(token) if token.presence().is_missing() => return true,
                    GreenElement::Token(_) => {}
                    GreenElement::Node(node) => pending.push(node),
                }
            }
        }

        false
    }

    /// Returns whether two source units have the same nodes and tokens.
    ///
    /// Trivia between declarations and hidden text do not count. Trivia inside a signature counts, because a message can
    /// quote it.
    pub fn has_same_content(&self, other: &Self) -> bool {
        has_same_contents(Contents::of_unit(self), Contents::of_unit(other))
    }

    /// Returns the regions of the bodies that differ from the ones in `other`, which has the same surface.
    ///
    /// All text of a body counts, so whatever a reader takes from an unchanged body is the same in both.
    pub fn changed_bodies(&self, other: &Self) -> impl Iterator<Item = u32> {
        let (left, right) = (Bodies::of(self), Bodies::of(other));

        assert_eq!(
            left.0.len(),
            right.0.len(),
            "source units with the same surface have the same bodies"
        );

        left.0
            .into_iter()
            .zip(right.0)
            .zip((1..).step_by(2))
            .filter(|((left, right), _)| !has_same_contents(Contents::of_body(*left), Contents::of_body(*right)))
            .map(|(_, region)| region)
            .collect::<Vec<_>>()
            .into_iter()
    }
}

/// A node on the way to the bodies below it.
struct Parent<'green> {
    node: &'green GreenNode,
    next: usize,
    /// The children before `next`, set as soon as one of them differs from the original.
    changed: Option<Vec<GreenElement>>,
}

impl<'green> Parent<'green> {
    const fn new(node: &'green GreenNode) -> Self {
        Self { node, next: 0, changed: None }
    }

    /// Moves behind the next child, which `replacement` replaces.
    fn finish_child(&mut self, replacement: Option<GreenNode>) {
        let children = self.node.children();

        if let Some(replacement) = replacement {
            self.changed
                .get_or_insert_with(|| children[..self.next].to_vec())
                .push(GreenElement::Node(replacement));
        } else if let Some(changed) = &mut self.changed {
            // Unchanged children share their immutable subtrees.
            changed.push(children[self.next].clone());
        }

        self.next += 1;
    }
}

fn hide_bodies(root: &GreenNode) -> GreenNode {
    let mut parents = vec![Parent::new(root)];

    loop {
        let parent = parents.last_mut().expect("the root ends the walk");

        match parent.node.children().get(parent.next) {
            Some(GreenElement::Token(_)) => parent.finish_child(None),
            // A block in a signature belongs to the surface with all that it declares.
            Some(GreenElement::Node(child)) if child.kind() == SyntaxKind::BlockItem => parent.finish_child(None),
            Some(GreenElement::Node(child)) if is_body(parent.node.kind(), child) => {
                parent.finish_child(Some(hidden_body(child)));
            }
            Some(GreenElement::Node(child)) => parents.push(Parent::new(child)),
            None => {
                let finished = parents.pop().expect("the current node is on the stack");

                let changed = finished.changed.map(|children| GreenNode::new(finished.node.kind(), children));

                let Some(parent) = parents.last_mut() else {
                    // A source unit without bodies is its own surface.
                    return changed.unwrap_or_else(|| root.clone());
                };

                parent.finish_child(changed);
            }
        }
    }
}

fn hidden_body(body: &GreenNode) -> GreenNode {
    GreenNode::new(body.kind(), hidden_token(body.children()))
}

#[derive(Clone, Copy)]
struct Body<'syntax> {
    text: &'syntax str,
    offset: TextSize,
    node: &'syntax GreenNode,
}

/// The bodies of a source unit in source order.
struct Bodies<'syntax>(Vec<Body<'syntax>>);

impl<'syntax> Bodies<'syntax> {
    fn of(source_unit: &'syntax SourceUnitSyntax) -> Self {
        let mut bodies = Vec::new();
        let mut pending = vec![(source_unit.green_node(), TextSize::ZERO)];

        while let Some((parent, mut offset)) = pending.pop() {
            for child in parent.children() {
                if let GreenElement::Node(node) = child {
                    if is_body(parent.kind(), node) {
                        bodies.push(Body { text: source_unit.source().text(), offset, node });
                    } else if node.kind() != SyntaxKind::BlockItem {
                        pending.push((node, offset));
                    }
                }

                offset = checked_add(offset, child.full_width(), "offset of a body");
            }
        }

        bodies.sort_by_key(|body| body.offset);

        Self(bodies)
    }
}

fn has_same_contents(mut left: Contents<'_>, mut right: Contents<'_>) -> bool {
    loop {
        match (left.next(), right.next()) {
            (None, None) => return true,
            (left, right) if left == right => {}
            _ => return false,
        }
    }
}

/// The nodes and tokens of a tree in source order.
struct Contents<'syntax> {
    text: &'syntax str,
    offset: TextSize,
    pending: Vec<(SyntaxKind, slice::Iter<'syntax, GreenElement>)>,
    /// Whether trivia between declarations counts.
    is_exact: bool,
    /// The end of the last token, none before the first one and behind a hidden body.
    last_end: Option<TextSize>,
    /// The number of open nodes that hold both the last token and the next one.
    shared_depth: usize,
}

#[derive(Eq, PartialEq)]
enum Content<'syntax> {
    Node(SyntaxKind),
    Token {
        kind: SyntaxKind,
        is_missing: bool,
        /// An end of file without trivia has no extent, so nodes do not reach up to it.
        is_empty: bool,
        text: Option<&'syntax str>,
        /// The trivia between the last token and this one.
        trivia: Option<&'syntax str>,
    },
    End,
}

impl<'syntax> Contents<'syntax> {
    fn of_unit(source_unit: &'syntax SourceUnitSyntax) -> Self {
        Self::new(source_unit.source().text(), TextSize::ZERO, source_unit.green_node(), false)
    }

    fn of_body(body: Body<'syntax>) -> Self {
        Self::new(body.text, body.offset, body.node, true)
    }

    fn new(text: &'syntax str, offset: TextSize, root: &'syntax GreenNode, is_exact: bool) -> Self {
        Self {
            text,
            offset,
            pending: vec![(root.kind(), root.children().iter())],
            is_exact,
            last_end: None,
            shared_depth: 1,
        }
    }

    fn token(&mut self, token: &GreenToken) -> Content<'syntax> {
        let start = checked_add(self.offset, token.leading_trivia_width(), "compared token start");
        let end = checked_add(start, token.width(), "compared token end");
        let is_hidden = token.kind() == SyntaxKind::HiddenBodyToken;

        let slice = |start, end| {
            TextRange::new(start, end)
                .slice_str(self.text)
                .expect("a token covers text of its source")
        };

        let trivia_counts = !is_hidden && (self.is_exact || !holds_declarations(self.pending[self.shared_depth - 1].0));

        let content = Content::Token {
            kind: token.kind(),
            is_missing: token.presence().is_missing(),
            is_empty: token.full_width() == TextSize::ZERO,
            text: (!is_hidden).then(|| slice(start, end)),
            trivia: self.last_end.filter(|_| trivia_counts).map(|last_end| slice(last_end, start)),
        };

        self.offset = checked_add(self.offset, token.full_width(), "compared token full end");
        self.last_end = (!is_hidden).then_some(end);
        self.shared_depth = self.pending.len();

        content
    }
}

impl<'syntax> Iterator for Contents<'syntax> {
    type Item = Content<'syntax>;

    fn next(&mut self) -> Option<Self::Item> {
        match self.pending.last_mut()?.1.next() {
            Some(GreenElement::Token(token)) => Some(self.token(token)),
            Some(GreenElement::Node(node)) => {
                self.pending.push((node.kind(), node.children().iter()));

                Some(Content::Node(node.kind()))
            }
            None => {
                self.pending.pop();
                self.shared_depth = self.shared_depth.min(self.pending.len());

                Some(Content::End)
            }
        }
    }
}

/// Returns whether a node holds whole declarations, with trivia between them that no message quotes.
const fn holds_declarations(kind: SyntaxKind) -> bool {
    matches!(
        kind,
        SyntaxKind::SourceUnit
            | SyntaxKind::ModuleBody
            | SyntaxKind::StructBody
            | SyntaxKind::UnionBody
            | SyntaxKind::TraitBody
            | SyntaxKind::ImplementationBody
    )
}
