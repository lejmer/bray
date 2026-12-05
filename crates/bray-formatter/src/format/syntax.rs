use bray_syntax::{MatchArmSyntax, SyntaxKind, SyntaxNodeView, SyntaxToken, SyntaxTrivia};

use super::context::is_callable_declaration;

const fn is_braced_body(kind: SyntaxKind) -> bool {
    matches!(
        kind,
        SyntaxKind::BlockExpression
            | SyntaxKind::ModuleBody
            | SyntaxKind::StructBody
            | SyntaxKind::UnionBody
            | SyntaxKind::TraitBody
            | SyntaxKind::ImplementationBody
            | SyntaxKind::StructConstructionBody
    )
}

/// Returns whether a braced body holds only its braces and whitespace.
pub(super) fn braced_body_is_empty(node: SyntaxNodeView<'_>) -> bool {
    if !is_braced_body(node.kind()) {
        return false;
    }

    let mut tokens = node.tokens().filter(SyntaxToken::is_present);

    let (Some(open), Some(close), None) = (tokens.next(), tokens.next(), tokens.next()) else {
        return false;
    };

    let whitespace_only = |trivia: &[SyntaxTrivia]| {
        trivia
            .iter()
            .all(|trivia| trivia.kind() == SyntaxKind::WhitespaceTrivia)
    };

    open.kind() == SyntaxKind::OpenBraceToken
        && close.kind() == SyntaxKind::CloseBraceToken
        && whitespace_only(open.leading_trivia())
        && whitespace_only(open.trailing_trivia())
        && whitespace_only(close.leading_trivia())
}

pub(super) fn compact_match_arm_body_is_empty(node: SyntaxNodeView<'_>) -> Option<bool> {
    let arm = node.cast::<MatchArmSyntax>()?;
    let body = arm.block_expression();
    let mut items = body.block_items();

    let Some(item) = items.next() else {
        return Some(true);
    };

    if items.next().is_some()
        || item.expression().is_none() && item.generator_iteration_expression().is_none()
    {
        return None;
    }

    Some(false)
}

pub(super) const fn is_declaration_clause_keyword(kind: SyntaxKind) -> bool {
    matches!(
        kind,
        SyntaxKind::RequiresKeyword
            | SyntaxKind::EnsuresKeyword
            | SyntaxKind::ExecutesKeyword
            | SyntaxKind::WhenKeyword
            | SyntaxKind::WithKeyword
            | SyntaxKind::UsesKeyword
    )
}

pub(super) fn is_callable_declaration_header(nodes: &[SyntaxKind]) -> bool {
    nodes
        .iter()
        .rev()
        .skip(1)
        .copied()
        .find(|kind| {
            is_callable_declaration(*kind)
                || matches!(
                    kind,
                    SyntaxKind::ParameterList
                        | SyntaxKind::CallableBodyBlockExpression
                        | SyntaxKind::BlockExpression
                        | SyntaxKind::LambdaExpression
                )
        })
        .is_some_and(is_callable_declaration)
}

pub(super) const fn is_open_delimiter(kind: SyntaxKind) -> bool {
    matches!(
        kind,
        SyntaxKind::OpenParenToken | SyntaxKind::OpenBracketToken | SyntaxKind::LessToken
    )
}

pub(super) const fn is_close_delimiter(kind: SyntaxKind) -> bool {
    matches!(
        kind,
        SyntaxKind::CloseParenToken | SyntaxKind::CloseBracketToken | SyntaxKind::GreaterToken
    )
}
