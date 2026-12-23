use bray_source::{SourceLayout, SourceLayoutBuilder, TextRange, TextSize};

use crate::green::{GreenElement, GreenNode, checked_add, checked_sub};
use crate::kind::SyntaxKind;

/// Returns the stable position table for the syntax of a whole source.
///
/// The block of a callable and the defining expression of a constant, a static or a predicate are bodies. The closing
/// brace of a block belongs to the surface, so the end of the block stays in place when its content changes. An
/// expression in a signature belongs to the surface with all that it declares.
pub(crate) fn source_layout(root: &GreenNode) -> SourceLayout {
    let mut builder = SourceLayoutBuilder::default();
    let mut offset = TextSize::ZERO;
    let mut pending = vec![(root, 0)];
    let mut body = None::<Body>;

    while let Some((parent, index)) = pending.pop() {
        if body
            .as_ref()
            .is_some_and(|body| pending.len() < body.outer_depth || body.is_closed_by(parent, index, pending.len()))
        {
            builder.end_region();
            body = None;
        }

        let Some(child) = parent.children().get(index) else {
            continue;
        };

        pending.push((parent, index + 1));

        match child {
            GreenElement::Token(token) => {
                let full_end = checked_add(offset, token.full_width(), "layout token end");

                let text = TextRange::new(
                    checked_add(offset, token.leading_trivia_width(), "layout token text start"),
                    checked_sub(full_end, token.trailing_trivia_width(), "layout token text end"),
                );

                builder.push_token(text, full_end);
                offset = full_end;
            }
            GreenElement::Node(node) => {
                let is_in_block = || pending.iter().any(|(outer, _)| outer.kind() == SyntaxKind::BlockItem);

                if body.is_none() && is_body(parent, node) && !is_in_block() {
                    builder.end_region();

                    body = Some(Body { kind: node.kind(), outer_depth: pending.len() });
                }

                pending.push((node, 0));
            }
        }
    }

    builder.build()
}

/// The body that the walk is in.
struct Body {
    kind: SyntaxKind,
    /// The number of nodes around the body.
    outer_depth: usize,
}

impl Body {
    /// Returns whether the child at `index` is the brace that ends the block of a callable.
    fn is_closed_by(&self, parent: &GreenNode, index: usize, depth: usize) -> bool {
        self.kind == SyntaxKind::CallableBodyBlockExpression
            && depth == self.outer_depth + 1
            && index + 1 == parent.children().len()
            && matches!(&parent.children()[index], GreenElement::Token(token) if token.kind() == SyntaxKind::CloseBraceToken)
    }
}

/// Returns whether `node` below `parent` is a body, unless a block item contains it.
///
/// A body with no text before its closing brace has nothing to hide, so it belongs to the surface.
pub(crate) fn is_body(parent: &GreenNode, node: &GreenNode) -> bool {
    let has_body_kind = match node.kind() {
        // A lambda outside a body is part of a signature.
        SyntaxKind::CallableBodyBlockExpression => parent.kind() != SyntaxKind::LambdaExpression,
        SyntaxKind::Expression => matches!(
            parent.kind(),
            SyntaxKind::ConstantDeclaration
                | SyntaxKind::StaticDeclaration
                | SyntaxKind::PredicateDeclaration
                | SyntaxKind::TraitConstantMemberDeclaration
                | SyntaxKind::TraitPredicateMemberDeclaration
        ),
        _ => false,
    };

    has_body_kind && has_hidden_text(node)
}

/// Returns whether a body has text before the brace that ends it.
fn has_hidden_text(body: &GreenNode) -> bool {
    let children = match body.children() {
        [GreenElement::Node(block)] if body.kind() == SyntaxKind::CallableBodyBlockExpression => block.children(),
        children => children,
    };

    children.iter().any(|child| {
        child.full_width() > TextSize::ZERO
            && !matches!(child, GreenElement::Token(token) if token.kind() == SyntaxKind::CloseBraceToken)
    })
}
