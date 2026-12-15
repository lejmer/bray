use bray_source::{SourceSnapshot, TextSize};
use bray_syntax::{
    SyntaxCast, SyntaxKind, SyntaxToken, SyntaxWalkControl, SyntaxWalkEvent, SyntaxWalkRoot, walk_syntax_node,
};

/// Returns the first source-ordered descendant of the requested typed syntax category.
pub fn first_syntax_descendant<T>(root: &impl SyntaxWalkRoot) -> Option<T>
where
    T: SyntaxCast,
{
    let mut result = None;

    walk_syntax_node(root, |event| {
        let SyntaxWalkEvent::EnterNode(node) = event else {
            return SyntaxWalkControl::Continue;
        };

        if node.kind() != T::KIND {
            return SyntaxWalkControl::Continue;
        }

        result = node.cast();

        SyntaxWalkControl::Stop
    });

    result
}

/// Returns all source-ordered descendants of the requested typed syntax category.
pub fn syntax_descendants<T>(root: &impl SyntaxWalkRoot) -> Vec<T>
where
    T: SyntaxCast,
{
    let mut result = Vec::new();

    walk_syntax_node(root, |event| {
        let SyntaxWalkEvent::EnterNode(node) = event else {
            return SyntaxWalkControl::Continue;
        };

        if node.kind() == T::KIND
            && let Some(node) = node.cast()
        {
            result.push(node);
        }

        SyntaxWalkControl::Continue
    });

    result
}

/// Asserts that a token stream ends in its only EOF token.
pub fn assert_single_final_eof(snapshot: &SourceSnapshot, tokens: &[SyntaxToken]) {
    let Some(last) = tokens.len().checked_sub(1) else {
        panic!("token stream must end in EOF in {:?}", snapshot.origin());
    };

    let eof_positions = tokens
        .iter()
        .enumerate()
        .filter(|(_, token)| token.kind() == SyntaxKind::EndOfFileToken)
        .map(|(position, _)| position)
        .collect::<Vec<_>>();

    assert_eq!(
        eof_positions,
        [last],
        "token stream must end in its only EOF token in {:?}",
        snapshot.origin()
    );
}

/// Asserts that token and trivia ranges cover the full source text without gaps or overlaps.
pub fn assert_tokens_cover_source_text(snapshot: &SourceSnapshot, tokens: &[SyntaxToken]) {
    let mut cursor = TextSize::ZERO;

    for token in tokens {
        let range = token.full_range();

        assert_eq!(
            range.start(),
            cursor,
            "token stream has a gap or overlap in {:?}",
            snapshot.origin()
        );

        cursor = range.end();
    }

    assert_eq!(
        cursor,
        snapshot.text_len(),
        "token stream must end at the end of {:?}",
        snapshot.origin()
    );
}

/// All callable grammar forms with unconditional and nested execution guarantees.
pub const EXECUTION_GUARANTEES_SOURCE: &str = include_str!("../fixtures/execution_guarantees.bray");
