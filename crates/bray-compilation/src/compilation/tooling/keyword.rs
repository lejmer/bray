use bray_source::{TextRange, TextSize};
use bray_syntax::{SourceUnitSyntax, SyntaxKind, SyntaxWalkControl, SyntaxWalkEvent, walk_syntax_node};

use super::position::PositionSyntax;

// Each list holds the keywords that can begin one rule of the syntax grammar. A test checks every list against
// docs/language/syntax-grammar.ebnf.

/// Keywords that begin a module item or a block module declaration: `module-item`, `block-module-declaration`.
pub(super) const SOURCE_UNIT: &[&str] = &[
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

/// Keywords that begin a module item in a module body: `module-item`.
pub(super) const MODULE_BODY: &[&str] = &[
    "async",
    "callable",
    "const",
    "export",
    "extern",
    "func",
    "impl",
    "internal",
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

/// Keywords that begin a struct body item: `struct-body-item`.
pub(super) const STRUCT_BODY: &[&str] = &[
    "async",
    "const",
    "construct",
    "consume",
    "destruct",
    "enter",
    "exit",
    "finalize",
    "func",
    "internal",
    "mut",
    "overload",
    "predicate",
    "public",
    "static",
    "trusted",
];

/// Keywords that begin a union body item: `union-body-item`.
pub(super) const UNION_BODY: &[&str] = STRUCT_BODY;

/// Keywords that begin a trait member: `trait-member-declaration`.
pub(super) const TRAIT_BODY: &[&str] = &[
    "async",
    "const",
    "consume",
    "destruct",
    "enter",
    "exit",
    "finalize",
    "func",
    "mut",
    "predicate",
    "static",
    "trusted",
    "type",
];

/// Keywords that begin an implementation member: `implementation-member-declaration`.
pub(super) const IMPLEMENTATION_BODY: &[&str] = &[
    "async",
    "const",
    "construct",
    "consume",
    "destruct",
    "enter",
    "exit",
    "finalize",
    "func",
    "internal",
    "mut",
    "overload",
    "predicate",
    "public",
    "static",
    "trusted",
    "type",
];

/// Keywords that begin a block item: `block-item`.
pub(super) const STATEMENT: &[&str] = &[
    "assert", "async", "await", "box", "break", "catch", "const", "continue", "each", "false", "for", "if", "internal",
    "lambda", "let", "loop", "match", "none", "panic", "public", "return", "self", "true", "trusted", "try", "unit",
    "while", "with", "yield",
];

/// Keywords that begin an expression: `expression`.
pub(super) const EXPRESSION: &[&str] = &[
    "assert", "async", "await", "box", "break", "catch", "const", "continue", "false", "for", "if", "internal",
    "lambda", "loop", "match", "none", "panic", "return", "self", "true", "trusted", "try", "unit", "while", "with",
    "yield",
];

/// Keywords that begin a match subject: `match-subject`.
pub(super) const MATCH_SUBJECT: &[&str] = &[
    "assert", "async", "await", "box", "break", "catch", "const", "consume", "continue", "false", "for", "if",
    "internal", "lambda", "loop", "match", "none", "panic", "return", "self", "true", "trusted", "try", "unit",
    "while", "with", "yield",
];

/// Keywords that begin an iteration source: `iteration-source`.
pub(super) const ITERATION_SOURCE: &[&str] = &[
    "assert", "async", "await", "box", "break", "catch", "const", "continue", "false", "for", "if", "internal",
    "lambda", "loop", "match", "move", "mut", "none", "panic", "return", "self", "true", "trusted", "try", "unit",
    "while", "with", "yield",
];

/// Keywords that begin a match arm: `match-arm`.
pub(super) const MATCH_ARM: &[&str] = &["case"];

/// Keywords that begin a type expression: `type-expression`.
pub(super) const TYPE: &[&str] = &[
    "Self", "async", "box", "const", "func", "trusted", "unit", "view",
];

/// Keywords that begin a case pattern: `case-pattern`.
pub(super) const PATTERN: &[&str] = &["box", "false", "mut", "none", "true"];

/// Classifies a position by the token before the word that ends at it and by the container it is in.
///
/// A word begins an item after the start of a module, or after a `{`, `;` or `}` in a module, type, trait or
/// implementation body. Only keywords begin an item there. It begins a block item after the `{`, `;` or `}` of a
/// block, and an arm after the `{` or `}` of a match body. After an operand, such as a name or a `)`, no keyword can
/// follow. Other tokens, such as an operator or `(`, start an expression.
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

    let only = |keywords| {
        if begins_item {
            PositionSyntax::Keywords(keywords)
        } else {
            PositionSyntax::Any
        }
    };

    match (container, previous) {
        (SyntaxKind::SourceUnit, _) => only(SOURCE_UNIT),
        (SyntaxKind::ModuleBody, _) => only(MODULE_BODY),
        (SyntaxKind::StructBody, _) => only(STRUCT_BODY),
        (SyntaxKind::UnionBody, _) => only(UNION_BODY),
        (SyntaxKind::TraitBody, _) => only(TRAIT_BODY),
        (SyntaxKind::ImplementationBody, _) => only(IMPLEMENTATION_BODY),
        (SyntaxKind::MatchBody, Some(SyntaxKind::OpenBraceToken | SyntaxKind::CloseBraceToken)) => {
            PositionSyntax::Keywords(MATCH_ARM)
        }
        (SyntaxKind::BlockExpression, Some(SyntaxKind::MatchKeyword)) => PositionSyntax::Expression(MATCH_SUBJECT),
        (SyntaxKind::BlockExpression, Some(SyntaxKind::InKeyword)) => PositionSyntax::Expression(ITERATION_SOURCE),
        (SyntaxKind::BlockExpression, Some(_)) if begins_item => PositionSyntax::Expression(STATEMENT),
        (SyntaxKind::BlockExpression, Some(kind)) if begins_expression(kind) => PositionSyntax::Expression(EXPRESSION),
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

#[cfg(test)]
mod tests {
    use std::collections::{BTreeMap, BTreeSet};
    use std::path::Path;

    use spec_grammar::{Expression, Grammar};

    #[test]
    fn every_keyword_list_holds_the_keywords_that_begin_its_rules() {
        let first = FirstKeywords::new();

        for (list, rules) in [
            (super::SOURCE_UNIT, &["module-item", "block-module-declaration"][..]),
            (super::MODULE_BODY, &["module-item"]),
            (super::STRUCT_BODY, &["struct-body-item"]),
            (super::UNION_BODY, &["union-body-item"]),
            (super::TRAIT_BODY, &["trait-member-declaration"]),
            (super::IMPLEMENTATION_BODY, &["implementation-member-declaration"]),
            (super::STATEMENT, &["block-item"]),
            (super::EXPRESSION, &["expression"]),
            (super::MATCH_SUBJECT, &["match-subject"]),
            (super::ITERATION_SOURCE, &["iteration-source"]),
            (super::MATCH_ARM, &["match-arm"]),
            (super::TYPE, &["type-expression"]),
            (super::PATTERN, &["case-pattern"]),
        ] {
            let listed = list.iter().map(|keyword| (*keyword).to_owned()).collect::<BTreeSet<_>>();

            assert_eq!(listed, first.of(rules), "the keywords that begin {rules:?}");
            assert_eq!(listed.len(), list.len(), "the keywords for {rules:?} are listed once");
        }
    }

    /// Computes which keywords can begin the rules of the syntax grammar.
    struct FirstKeywords {
        grammar: Grammar,
        keywords: BTreeSet<String>,
    }

    impl FirstKeywords {
        fn new() -> Self {
            let specification = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/language");

            let read = |name: &str| {
                let text = std::fs::read_to_string(specification.join(name))
                    .unwrap_or_else(|error| panic!("the specification grammar {name} must be readable: {error}"));

                Grammar::parse(&text, name).unwrap_or_else(|error| panic!("{error}"))
            };

            let Expression::Choice(keywords) = read("lexical-grammar.ebnf")
                .rule("keyword")
                .unwrap_or_else(|error| panic!("{error}"))
                .clone()
            else {
                panic!("the lexical grammar lists the keywords as a choice of literals");
            };

            let keywords = keywords
                .into_iter()
                .map(|keyword| match keyword {
                    Expression::Literal(keyword) => keyword,
                    other => panic!("a keyword is a literal: {other:?}"),
                })
                .collect();

            Self { grammar: read("syntax-grammar.ebnf"), keywords }
        }

        /// Returns the keywords that can begin any of `rules`.
        fn of(&self, rules: &[&str]) -> BTreeSet<String> {
            let mut memo = BTreeMap::new();

            rules
                .iter()
                .flat_map(|rule| self.rule(rule, &mut memo, &mut Vec::new()).0)
                .collect()
        }

        /// Returns the keywords that can begin the rule `name`, and whether it can match nothing. A name the syntax
        /// grammar does not define is a lexical terminal, such as `identifier`.
        fn rule(
            &self,
            name: &str,
            memo: &mut BTreeMap<String, (BTreeSet<String>, bool)>,
            stack: &mut Vec<String>,
        ) -> (BTreeSet<String>, bool) {
            if let Some(first) = memo.get(name) {
                return first.clone();
            }

            let Ok(expression) = self.grammar.rule(name) else {
                return (BTreeSet::new(), false);
            };

            assert!(
                !stack.iter().any(|entered| entered == name),
                "the syntax grammar is left-recursive at {name}"
            );

            stack.push(name.to_owned());

            let first = self.expression(expression, memo, stack);

            stack.pop();
            memo.insert(name.to_owned(), first.clone());

            first
        }

        fn expression(
            &self,
            expression: &Expression,
            memo: &mut BTreeMap<String, (BTreeSet<String>, bool)>,
            stack: &mut Vec<String>,
        ) -> (BTreeSet<String>, bool) {
            match expression {
                Expression::Literal(text) => (self.keywords.get(text).into_iter().cloned().collect(), false),
                Expression::Reference(name) => self.rule(name, memo, stack),
                Expression::Special => (BTreeSet::new(), false),
                Expression::Sequence(items) => {
                    let mut first = BTreeSet::new();

                    for item in items {
                        let (item_first, nullable) = self.expression(item, memo, stack);

                        first.extend(item_first);

                        if !nullable {
                            return (first, false);
                        }
                    }

                    (first, true)
                }
                Expression::Choice(alternatives) => {
                    let mut first = BTreeSet::new();
                    let mut nullable = false;

                    for alternative in alternatives {
                        let (alternative_first, alternative_nullable) = self.expression(alternative, memo, stack);

                        first.extend(alternative_first);
                        nullable |= alternative_nullable;
                    }

                    (first, nullable)
                }
                Expression::Optional(item) | Expression::Repeat(item) => (self.expression(item, memo, stack).0, true),
            }
        }
    }
}
