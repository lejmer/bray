use bray_syntax::{MatchArmSyntax, SyntaxKind, SyntaxNodeView, SyntaxToken, SyntaxTrivia};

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

    let whitespace_only =
        |trivia: &[SyntaxTrivia]| trivia.iter().all(|trivia| trivia.kind() == SyntaxKind::WhitespaceTrivia);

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

    if items.next().is_some() || item.expression().is_none() && item.generator_iteration_expression().is_none() {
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
            | SyntaxKind::BorrowsKeyword
            | SyntaxKind::WritesKeyword
    )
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

pub(super) fn required_token_text<'source>(token: &SyntaxToken, source_text: &'source str) -> &'source str {
    match token.text(source_text) {
        Some(text) => text,
        None => panic!("syntax token range must be covered by its source snapshot"),
    }
}

pub(super) fn required_trivia_text<'source>(trivia: &SyntaxTrivia, source_text: &'source str) -> &'source str {
    match trivia.text(source_text) {
        Some(text) => text,
        None => panic!("syntax trivia range must be covered by its source snapshot"),
    }
}

/// Whether the last comment in a run of trivia is a Braydoc comment.
pub(super) fn ends_with_documentation_comment(trivia: &[SyntaxTrivia]) -> bool {
    trivia
        .iter()
        .rfind(|item| item.kind() != SyntaxKind::WhitespaceTrivia)
        .is_some_and(|item| {
            matches!(
                item.kind(),
                SyntaxKind::DocumentationLineCommentTrivia | SyntaxKind::DocumentationBlockCommentTrivia
            )
        })
}
