//! Generates the TextMate grammar of the VS Code extension from the lexical grammar in the language specification.
//!
//! The generator reads the EBNF rules for comments, keywords, numbers, characters and strings and turns them into
//! regular expressions. It fails when a rule it needs is missing, recursive or uses a special sequence without a known
//! pattern, so the grammar cannot drift from the specification without an error.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;

use serde_json::{Value, json};

use crate::workspace;

const SPECIFICATION: &str = "docs/language/lexical-grammar.ebnf";
const GRAMMAR: &str = "editors/vscode/syntaxes/bray.tmLanguage.json";

/// Patterns for the special sequences that the highlighted rules use, keyed by the rule that holds the sequence.
const SPECIAL_SEQUENCES: [(&str, &[char]); 3] = [
    ("not-line-break", &['\n', '\r']),
    ("character-literal-scalar", &['\'', '\\', '\n', '\r']),
    ("string-literal-scalar", &['"', '\\', '\n', '\r']),
];

/// Writes the generated grammar.
pub(crate) fn write(root: &Path) -> Result<(), String> {
    let path = root.join(GRAMMAR);
    let grammar = generate(root)?;

    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|error| workspace::io_error("create", parent, error))?;
    }

    fs::write(&path, grammar).map_err(|error| workspace::io_error("write", &path, error))
}

/// Fails when the committed grammar differs from the one the specification generates.
pub(crate) fn check(root: &Path) -> Result<(), String> {
    let path = root.join(GRAMMAR);
    let committed = fs::read_to_string(&path).map_err(|error| workspace::io_error("read", &path, error))?;

    if committed.replace("\r\n", "\n") == generate(root)? {
        Ok(())
    } else {
        Err(format!(
            "{GRAMMAR} is not generated from {SPECIFICATION}. Run `cargo xtask editor grammar` to regenerate it."
        ))
    }
}

fn generate(root: &Path) -> Result<String, String> {
    let path = root.join(SPECIFICATION);
    let specification = fs::read_to_string(&path).map_err(|error| workspace::io_error("read", &path, error))?;
    let grammar = Grammar::parse(&specification.replace("\r\n", "\n"))?;
    let mut text = serde_json::to_string_pretty(&grammar.textmate()?).map_err(|error| error.to_string())?;

    text.push('\n');

    Ok(text)
}

#[derive(Clone, Debug, PartialEq)]
enum Expression {
    Literal(String),
    Reference(String),
    Special,
    Sequence(Vec<Expression>),
    Choice(Vec<Expression>),
    Optional(Box<Expression>),
    Repeat(Box<Expression>),
}

struct Grammar {
    rules: BTreeMap<String, Expression>,
}

impl Grammar {
    fn parse(text: &str) -> Result<Self, String> {
        let tokens = tokens(text)?;
        let mut parser = Parser { tokens: &tokens, position: 0 };
        let mut rules = BTreeMap::new();

        while parser.position < tokens.len() {
            let name = parser.name()?;

            parser.expect(&Token::Symbol('='))?;

            let expression = parser.choice()?;

            parser.expect(&Token::Symbol(';'))?;

            if rules.insert(name.clone(), expression).is_some() {
                return Err(format!("{SPECIFICATION} defines `{name}` twice"));
            }
        }

        Ok(Self { rules })
    }

    fn rule(&self, name: &str) -> Result<&Expression, String> {
        self.rules
            .get(name)
            .ok_or_else(|| format!("{SPECIFICATION} has no rule `{name}`"))
    }

    fn pattern(&self, name: &str) -> Result<String, String> {
        Ok(self.lower_rule(name, &mut Vec::new())?.render())
    }

    fn lower_rule(&self, name: &str, stack: &mut Vec<String>) -> Result<Pattern, String> {
        if stack.iter().any(|entry| entry == name) {
            return Err(format!("`{name}` in {SPECIFICATION} is recursive and has no regular pattern"));
        }

        stack.push(name.to_owned());

        let pattern = self.lower(name, self.rule(name)?, stack);

        stack.pop();

        pattern
    }

    fn lower(&self, rule: &str, expression: &Expression, stack: &mut Vec<String>) -> Result<Pattern, String> {
        Ok(match expression {
            Expression::Literal(text) => {
                let mut characters = text.chars();

                match (characters.next(), characters.next()) {
                    (Some(character), None) => Pattern::Class(BTreeSet::from([character])),
                    _ => Pattern::Text(text.clone()),
                }
            }
            Expression::Reference(name) => self.lower_rule(name, stack)?,
            Expression::Special => {
                let (_, excluded) = SPECIAL_SEQUENCES.iter().find(|(name, _)| *name == rule).ok_or_else(|| {
                    format!("the special sequence in `{rule}` has no pattern for the TextMate grammar")
                })?;

                Pattern::Excluded(excluded.iter().copied().collect())
            }
            Expression::Sequence(items) => Pattern::Sequence(
                items
                    .iter()
                    .map(|item| self.lower(rule, item, stack))
                    .collect::<Result<_, _>>()?,
            ),
            Expression::Choice(alternatives) => {
                let alternatives = alternatives
                    .iter()
                    .map(|alternative| self.lower(rule, alternative, stack))
                    .collect::<Result<Vec<_>, _>>()?;

                let mut merged = BTreeSet::new();

                for alternative in &alternatives {
                    let Pattern::Class(characters) = alternative else {
                        return Ok(Pattern::Choice(alternatives));
                    };

                    merged.extend(characters);
                }

                Pattern::Class(merged)
            }
            Expression::Optional(item) => Pattern::Optional(Box::new(self.lower(rule, item, stack)?)),
            Expression::Repeat(item) => Pattern::Repeat(Box::new(self.lower(rule, item, stack)?)),
        })
    }

    /// Returns the opening and closing literals of a rule shaped like `"open" { item } "close"`.
    fn delimiters(&self, name: &str) -> Result<(&str, &str), String> {
        if let Expression::Sequence(items) = self.rule(name)?
            && let [Expression::Literal(open), .., Expression::Literal(close)] = items.as_slice()
        {
            return Ok((open, close));
        }

        Err(format!("`{name}` in {SPECIFICATION} does not start and end with a literal"))
    }

    fn keywords(&self) -> Result<String, String> {
        let Expression::Choice(alternatives) = self.rule("keyword")? else {
            return Err(format!("`keyword` in {SPECIFICATION} is not a list of choices"));
        };

        let keywords = alternatives
            .iter()
            .map(|alternative| match alternative {
                Expression::Literal(keyword) => Ok(escape(keyword)),
                _ => Err(format!("`keyword` in {SPECIFICATION} has an alternative that is not a literal")),
            })
            .collect::<Result<Vec<_>, _>>()?;

        Ok(format!("\\b(?:{})\\b", keywords.join("|")))
    }

    fn block(&self, name: &str, scope: &str) -> Result<Value, String> {
        let (open, close) = self.delimiters(name)?;

        Ok(json!({
            "name": scope,
            "begin": escape(open),
            "end": escape(close),
            "patterns": [{ "include": "#block-comment" }],
        }))
    }

    fn string(&self, name: &str, scope: &str, escapes: &[&str]) -> Result<Value, String> {
        let (open, close) = self.delimiters(name)?;

        let escapes = escapes
            .iter()
            .map(|escape| self.pattern(escape))
            .collect::<Result<Vec<_>, _>>()?;

        Ok(json!({
            "name": scope,
            "begin": escape(open),
            "end": escape(close),
            "patterns": [{ "name": "constant.character.escape.bray", "match": format!("(?:{})", escapes.join("|")) }],
        }))
    }

    fn textmate(&self) -> Result<Value, String> {
        Ok(json!({
            "information_for_contributors": [
                format!("This file is generated from {SPECIFICATION} by `cargo xtask editor grammar`. Do not edit it."),
            ],
            "name": "Bray",
            "scopeName": "source.bray",
            "fileTypes": ["bray"],
            "patterns": [
                { "include": "#comments" },
                { "include": "#strings" },
                { "include": "#characters" },
                { "include": "#numbers" },
                { "include": "#keywords" },
            ],
            "repository": {
                "comments": {
                    "patterns": [
                        { "include": "#documentation-block-comment" },
                        { "include": "#block-comment" },
                        {
                            "name": "comment.line.documentation.bray",
                            "match": self.pattern("documentation-line-comment")?,
                        },
                        { "name": "comment.line.double-slash.bray", "match": self.pattern("line-comment")? },
                    ],
                },
                "documentation-block-comment": self.block("documentation-block-comment", "comment.block.documentation.bray")?,
                "block-comment": self.block("block-comment", "comment.block.bray")?,
                "strings": {
                    "patterns": [
                        self.string(
                            "byte-string-literal",
                            "string.quoted.double.byte.bray",
                            &["string-escape-sequence", "byte-escape-sequence"],
                        )?,
                        self.string("string-literal", "string.quoted.double.bray", &["string-escape-sequence"])?,
                    ],
                },
                "characters": {
                    "patterns": [{ "name": "string.quoted.single.bray", "match": self.pattern("character-literal")? }],
                },
                "numbers": {
                    "patterns": [{
                        "name": "constant.numeric.bray",
                        "match": format!("\\b(?:{})\\b", self.pattern("numeric-literal")?),
                    }],
                },
                "keywords": {
                    "patterns": [{ "name": "keyword.other.bray", "match": self.keywords()? }],
                },
            },
        }))
    }
}

/// A regular expression built from grammar rules.
#[derive(Clone, Debug)]
enum Pattern {
    Class(BTreeSet<char>),
    Excluded(BTreeSet<char>),
    Text(String),
    Sequence(Vec<Pattern>),
    Choice(Vec<Pattern>),
    Optional(Box<Pattern>),
    Repeat(Box<Pattern>),
}

impl Pattern {
    fn render(&self) -> String {
        match self {
            Self::Class(characters) if characters.len() == 1 => {
                characters.iter().map(|character| escape(&character.to_string())).collect()
            }
            Self::Class(characters) => format!("[{}]", class(characters)),
            Self::Excluded(characters) => format!("[^{}]", class(characters)),
            Self::Text(text) => escape(text),
            Self::Sequence(items) => items.iter().map(Self::render_in_sequence).collect(),
            Self::Choice(alternatives) => alternatives.iter().map(Self::render).collect::<Vec<_>>().join("|"),
            Self::Optional(item) => format!("{}?", item.render_atom()),
            Self::Repeat(item) => format!("{}*", item.render_atom()),
        }
    }

    fn render_in_sequence(&self) -> String {
        match self {
            Self::Choice(_) => format!("(?:{})", self.render()),
            _ => self.render(),
        }
    }

    fn render_atom(&self) -> String {
        match self {
            Self::Class(_) | Self::Excluded(_) => self.render(),
            Self::Text(text) if text.chars().count() == 1 => self.render(),
            _ => format!("(?:{})", self.render()),
        }
    }
}

/// Renders the contents of a character class, joining consecutive characters into ranges.
fn class(characters: &BTreeSet<char>) -> String {
    let mut ranges: Vec<(char, char)> = Vec::new();

    for &character in characters {
        match ranges.last_mut() {
            Some((_, end)) if u32::from(*end) + 1 == u32::from(character) => *end = character,
            _ => ranges.push((character, character)),
        }
    }

    ranges
        .into_iter()
        .map(|(start, end)| match u32::from(end) - u32::from(start) {
            0 => class_character(start),
            1 => format!("{}{}", class_character(start), class_character(end)),
            _ => format!("{}-{}", class_character(start), class_character(end)),
        })
        .collect()
}

fn class_character(character: char) -> String {
    match character {
        '\n' => String::from("\\n"),
        '\r' => String::from("\\r"),
        '\t' => String::from("\\t"),
        '\\' | ']' | '[' | '^' | '-' => format!("\\{character}"),
        _ => character.to_string(),
    }
}

fn escape(text: &str) -> String {
    let mut escaped = String::new();

    for character in text.chars() {
        match character {
            '\n' => escaped.push_str("\\n"),
            '\r' => escaped.push_str("\\r"),
            '\t' => escaped.push_str("\\t"),
            '\\' | '.' | '^' | '$' | '|' | '?' | '*' | '+' | '(' | ')' | '[' | ']' | '{' | '}' | '/' => {
                escaped.push('\\');
                escaped.push(character);
            }
            _ => escaped.push(character),
        }
    }

    escaped
}

#[derive(Clone, Debug, PartialEq)]
enum Token {
    Name(String),
    Literal(String),
    Special,
    Symbol(char),
}

fn tokens(text: &str) -> Result<Vec<Token>, String> {
    let mut tokens = Vec::new();
    let mut characters = text.chars().peekable();

    while let Some(character) = characters.next() {
        match character {
            _ if character.is_whitespace() => {}
            '(' if characters.peek() == Some(&'*') => {
                characters.next();

                let mut previous = ' ';

                loop {
                    let next = characters
                        .next()
                        .ok_or_else(|| format!("{SPECIFICATION} has an unterminated comment"))?;

                    if previous == '*' && next == ')' {
                        break;
                    }

                    previous = next;
                }
            }
            '"' => {
                let mut literal = String::new();

                loop {
                    match characters.next() {
                        Some('"') => break,
                        Some('\\') => literal.push(match characters.next() {
                            Some('n') => '\n',
                            Some('r') => '\r',
                            Some('t') => '\t',
                            Some(escaped @ ('"' | '\\')) => escaped,
                            other => return Err(format!("{SPECIFICATION} has an unknown literal escape {other:?}")),
                        }),
                        Some(next) => literal.push(next),
                        None => return Err(format!("{SPECIFICATION} has an unterminated literal")),
                    }
                }

                tokens.push(Token::Literal(literal));
            }
            '?' => {
                if !characters.by_ref().any(|next| next == '?') {
                    return Err(format!("{SPECIFICATION} has an unterminated special sequence"));
                }

                tokens.push(Token::Special);
            }
            '=' | ';' | '|' | '{' | '}' | '[' | ']' | '(' | ')' => tokens.push(Token::Symbol(character)),
            _ if character.is_ascii_alphabetic() => {
                let mut name = String::from(character);

                while let Some(&next) = characters.peek()
                    && (next.is_ascii_alphanumeric() || next == '-')
                {
                    name.push(next);
                    characters.next();
                }

                tokens.push(Token::Name(name));
            }
            _ => return Err(format!("{SPECIFICATION} has an unexpected character {character:?}")),
        }
    }

    Ok(tokens)
}

struct Parser<'a> {
    tokens: &'a [Token],
    position: usize,
}

impl Parser<'_> {
    fn peek(&self) -> Option<&Token> {
        self.tokens.get(self.position)
    }

    fn expect(&mut self, expected: &Token) -> Result<(), String> {
        if self.peek() == Some(expected) {
            self.position += 1;

            return Ok(());
        }

        Err(format!("{SPECIFICATION}: expected {expected:?}, found {:?}", self.peek()))
    }

    fn name(&mut self) -> Result<String, String> {
        match self.peek() {
            Some(Token::Name(name)) => {
                let name = name.clone();

                self.position += 1;

                Ok(name)
            }
            other => Err(format!("{SPECIFICATION}: expected a rule name, found {other:?}")),
        }
    }

    fn choice(&mut self) -> Result<Expression, String> {
        if self.peek() == Some(&Token::Symbol('|')) {
            self.position += 1;
        }

        let mut alternatives = vec![self.sequence()?];

        while self.peek() == Some(&Token::Symbol('|')) {
            self.position += 1;
            alternatives.push(self.sequence()?);
        }

        Ok(if alternatives.len() == 1 {
            alternatives.remove(0)
        } else {
            Expression::Choice(alternatives)
        })
    }

    fn sequence(&mut self) -> Result<Expression, String> {
        let mut items = Vec::new();

        while let Some(item) = self.item()? {
            items.push(item);
        }

        match items.len() {
            0 => Err(format!("{SPECIFICATION}: expected an expression, found {:?}", self.peek())),
            1 => Ok(items.remove(0)),
            _ => Ok(Expression::Sequence(items)),
        }
    }

    fn item(&mut self) -> Result<Option<Expression>, String> {
        let Some(token) = self.peek().cloned() else {
            return Ok(None);
        };

        let close = match token {
            Token::Name(name) => {
                self.position += 1;

                return Ok(Some(Expression::Reference(name)));
            }
            Token::Literal(text) => {
                self.position += 1;

                return Ok(Some(Expression::Literal(text)));
            }
            Token::Special => {
                self.position += 1;

                return Ok(Some(Expression::Special));
            }
            Token::Symbol('{') => '}',
            Token::Symbol('[') => ']',
            Token::Symbol('(') => ')',
            Token::Symbol(_) => return Ok(None),
        };

        self.position += 1;

        let inner = self.choice()?;

        self.expect(&Token::Symbol(close))?;

        Ok(Some(match close {
            '}' => Expression::Repeat(Box::new(inner)),
            ']' => Expression::Optional(Box::new(inner)),
            _ => inner,
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::Grammar;

    #[test]
    fn the_committed_grammar_is_generated_from_the_specification() {
        let root = crate::workspace::root().unwrap_or_else(|error| panic!("the repository root must resolve: {error}"));

        super::check(&root).unwrap_or_else(|error| panic!("{error}"));
    }

    #[test]
    fn numbers_follow_the_lexical_grammar() {
        let numbers = whole(&specification().pattern("numeric-literal").expect("numbers must have a pattern"));

        for number in [
            "0", "1_000", "0x1F", "0B1010", "1.5", "1.5e-3", "2E+10", "3i", "1.5i", "0xFFi",
        ] {
            assert!(numbers.is_match(number), "{number} is a numeric literal");
        }

        for text in ["1__0", "0x", "1.", ".5", "1e", "0b2", "_1"] {
            assert!(!numbers.is_match(text), "{text} is not a numeric literal");
        }
    }

    #[test]
    fn keywords_match_only_whole_words() {
        let keywords = regex_lite::Regex::new(&specification().keywords().expect("keywords must have a pattern"))
            .unwrap_or_else(|error| panic!("the keyword pattern must compile: {error}"));

        assert!(keywords.is_match("func main()"));
        assert!(keywords.is_match("Self"));
        assert!(!keywords.is_match("function letter"));
    }

    #[test]
    fn escapes_follow_the_lexical_grammar() {
        let escapes = whole(
            &specification()
                .pattern("byte-escape-sequence")
                .expect("escapes must have a pattern"),
        );

        assert!(escapes.is_match(r"\x7F"));
        assert!(!escapes.is_match(r"\x7"));
    }

    #[test]
    fn rules_without_a_regular_pattern_fail() {
        let grammar = Grammar::parse("special = ? anything ? ; recursive = \"x\" [ recursive ] ;")
            .unwrap_or_else(|error| panic!("the test grammar must parse: {error}"));

        assert!(grammar.pattern("special").is_err());
        assert!(grammar.pattern("recursive").is_err());
        assert!(grammar.pattern("missing").is_err());
    }

    fn specification() -> Grammar {
        let root = crate::workspace::root().unwrap_or_else(|error| panic!("the repository root must resolve: {error}"));

        let text = std::fs::read_to_string(root.join(super::SPECIFICATION))
            .unwrap_or_else(|error| panic!("the lexical grammar must be readable: {error}"));

        Grammar::parse(&text.replace("\r\n", "\n")).unwrap_or_else(|error| panic!("{error}"))
    }

    fn whole(pattern: &str) -> regex_lite::Regex {
        regex_lite::Regex::new(&format!("^(?:{pattern})$"))
            .unwrap_or_else(|error| panic!("the pattern {pattern} must compile: {error}"))
    }
}
