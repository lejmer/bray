use bray_source::{TextRange, TextSize};
use bray_syntax::{SourceUnitSyntax, SyntaxKind, SyntaxWalkControl, SyntaxWalkEvent, walk_syntax_node};

use super::position::PositionSyntax;

/// Keywords that begin a module item, from the module item and declaration modifier grammar.
pub(super) const ITEM: &[&str] = &[
    "async",
    "callable",
    "const",
    "export",
    "extern",
    "func",
    "impl",
    "internal",
    "module",
    "overload",
    "predicate",
    "public",
    "static",
    "struct",
    "trait",
    "trusted",
    "union",
    "using",
];

/// Keywords that begin an expression, from the primary and access root expression grammar.
pub(super) const EXPRESSION: &[&str] = &[
    "assert", "await", "box", "break", "catch", "continue", "false", "for", "if", "internal", "lambda", "loop",
    "match", "none", "panic", "return", "self", "true", "trusted", "try", "unit", "while", "with", "yield",
];

/// Keywords that begin a block item: the expression keywords, and those of block-level declarations and
/// generator iteration.
pub(super) const STATEMENT: &[&str] = &[
    "assert", "await", "box", "break", "catch", "const", "continue", "each", "false", "for", "if", "internal",
    "lambda", "let", "loop", "match", "none", "panic", "return", "self", "true", "trusted", "try", "unit", "while",
    "with", "yield",
];

/// Keywords that begin a match arm.
pub(super) const MATCH_ARM: &[&str] = &["case"];

/// Keywords that begin a type expression.
pub(super) const TYPE: &[&str] = &["Self", "box", "func", "unit", "view"];

/// Keywords that begin a literal or nullable pattern.
pub(super) const PATTERN: &[&str] = &["false", "none", "true"];

/// Classifies a position by the token before the word that ends at it and by the container it is in.
///
/// A word begins a module item after the start of a module, a `;` or a `}`. It begins a block item after the
/// `{`, `;` or `}` of a block, and an arm after the `{` or `}` of a match body. After an operand, such as a
/// name or a `)`, no keyword can follow. Other tokens, such as an operator or `(`, start an expression.
pub(super) fn word_start_position(source_unit: &SourceUnitSyntax, text: &str, position: TextSize) -> PositionSyntax {
    let word_start = word_start(text, position);
    let mut container = SyntaxKind::SourceUnit;
    let mut previous = None;

    walk_syntax_node(source_unit, |event| match event {
        SyntaxWalkEvent::EnterNode(node) => {
            let range = node.full_range();

            if word_start < range.start() {
                return SyntaxWalkControl::Stop;
            }

            if range.end() < word_start {
                previous = last_token_before(&node, word_start).or(previous);

                return SyntaxWalkControl::SkipChildren;
            }

            if is_container(node.kind()) {
                container = node.kind();
            }

            SyntaxWalkControl::Continue
        }
        SyntaxWalkEvent::Token(token) => {
            if token.range().end() <= word_start && !token.kind().is_trivia() && !token.is_missing() {
                previous = Some(token.kind());
            }

            SyntaxWalkControl::Continue
        }
        SyntaxWalkEvent::ExitNode(_) => SyntaxWalkControl::Continue,
    });

    let begins_item = matches!(
        previous,
        None | Some(SyntaxKind::SemicolonToken | SyntaxKind::CloseBraceToken | SyntaxKind::OpenBraceToken)
    );

    match container {
        SyntaxKind::SourceUnit | SyntaxKind::ModuleBody if begins_item => PositionSyntax::Item,
        SyntaxKind::BlockExpression if begins_item && previous.is_some() => PositionSyntax::Statement,
        SyntaxKind::MatchBody if matches!(previous, Some(SyntaxKind::OpenBraceToken | SyntaxKind::CloseBraceToken)) => {
            PositionSyntax::MatchArm
        }
        SyntaxKind::BlockExpression if previous.is_some_and(begins_expression) => PositionSyntax::Expression,
        _ => PositionSyntax::Any,
    }
}

/// Returns where the identifier characters that end at `position` begin.
fn word_start(text: &str, position: TextSize) -> TextSize {
    let before = TextRange::new(TextSize::from(0), position)
        .to_usize_range()
        .and_then(|range| text.get(range))
        .expect("a completion position lies within its source text");

    let word = before
        .chars()
        .rev()
        .take_while(|character| character.is_alphanumeric() || *character == '_')
        .map(char::len_utf8)
        .sum::<usize>();

    TextSize::try_from(before.len() - word).expect("a source offset fits in TextSize")
}

/// Returns the kind of the last significant token of `node` that ends at or before `offset`.
fn last_token_before(node: &bray_syntax::SyntaxNodeView<'_>, offset: TextSize) -> Option<SyntaxKind> {
    let mut last = None;

    walk_syntax_node(node, |event| {
        if let SyntaxWalkEvent::Token(token) = event
            && token.range().end() <= offset
            && !token.kind().is_trivia()
            && !token.is_missing()
        {
            last = Some(token.kind());
        }

        SyntaxWalkControl::Continue
    });

    last
}

/// Returns whether a node decides which keywords begin an item within it.
const fn is_container(kind: SyntaxKind) -> bool {
    matches!(
        kind,
        SyntaxKind::SourceUnit
            | SyntaxKind::ModuleBody
            | SyntaxKind::BlockExpression
            | SyntaxKind::MatchBody
            | SyntaxKind::StructConstructionBody
            | SyntaxKind::StructBody
            | SyntaxKind::UnionBody
            | SyntaxKind::TraitBody
            | SyntaxKind::ImplementationBody
            | SyntaxKind::ParameterList
            | SyntaxKind::GenericParameterList
            | SyntaxKind::GenericArgumentList
    )
}

/// Returns whether a word after a token of `kind` begins an expression.
fn begins_expression(kind: SyntaxKind) -> bool {
    !(kind == SyntaxKind::IdentifierToken
        || kind.is_literal()
        || matches!(
            kind,
            SyntaxKind::CloseParenToken
                | SyntaxKind::CloseBracketToken
                | SyntaxKind::SelfValueKeyword
                | SyntaxKind::TrueKeyword
                | SyntaxKind::FalseKeyword
                | SyntaxKind::NoneKeyword
                | SyntaxKind::UnitKeyword
                | SyntaxKind::ContinueKeyword
        ))
}
