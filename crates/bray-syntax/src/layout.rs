use bray_source::{SourceLayout, SourceLayoutBuilder, TextRange, TextSize};

use crate::green::{GreenElement, GreenNode, checked_add, checked_sub};
use crate::kind::SyntaxKind;

/// Returns the stable position table for the syntax of a whole source.
///
/// The block of a callable and the defining expression of a constant, a static or a predicate are bodies. The closing
/// brace of a block belongs to the surface, so the end of the block stays in place when its content changes.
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
                if body.is_none() && is_body(parent.kind(), node.kind()) {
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

fn is_body(parent: SyntaxKind, node: SyntaxKind) -> bool {
    match node {
        SyntaxKind::CallableBodyBlockExpression => true,
        SyntaxKind::Expression => matches!(
            parent,
            SyntaxKind::ConstantDeclaration
                | SyntaxKind::StaticDeclaration
                | SyntaxKind::PredicateDeclaration
                | SyntaxKind::TraitConstantMemberDeclaration
                | SyntaxKind::TraitPredicateMemberDeclaration
        ),
        _ => false,
    }
}
