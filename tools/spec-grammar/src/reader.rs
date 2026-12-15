use std::collections::BTreeMap;

use crate::Expression;

/// Reads the rules of the grammar in `text`. `source` names the grammar in error messages.
pub(crate) fn read_rules(text: &str, source: &str) -> Result<BTreeMap<String, Expression>, String> {
    let tokens = tokens(text, source)?;
    let mut parser = Parser { source, tokens: &tokens, position: 0 };
    let mut rules = BTreeMap::new();

    while parser.position < tokens.len() {
        let name = parser.name()?;

        parser.expect(&Token::Symbol('='))?;

        let expression = parser.choice()?;

        parser.expect(&Token::Symbol(';'))?;

        if rules.insert(name.clone(), expression).is_some() {
            return Err(format!("{source} defines `{name}` twice"));
        }
    }

    Ok(rules)
}

#[derive(Clone, Debug, PartialEq)]
enum Token {
    Name(String),
    Literal(String),
    Special,
    Symbol(char),
}

fn tokens(text: &str, source: &str) -> Result<Vec<Token>, String> {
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
                        .ok_or_else(|| format!("{source} has an unterminated comment"))?;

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
                            other => return Err(format!("{source} has an unknown literal escape {other:?}")),
                        }),
                        Some(next) => literal.push(next),
                        None => return Err(format!("{source} has an unterminated literal")),
                    }
                }

                tokens.push(Token::Literal(literal));
            }
            '?' => {
                if !characters.by_ref().any(|next| next == '?') {
                    return Err(format!("{source} has an unterminated special sequence"));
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
            _ => return Err(format!("{source} has an unexpected character {character:?}")),
        }
    }

    Ok(tokens)
}

struct Parser<'a> {
    source: &'a str,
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

        Err(format!("{}: expected {expected:?}, found {:?}", self.source, self.peek()))
    }

    fn name(&mut self) -> Result<String, String> {
        match self.peek() {
            Some(Token::Name(name)) => {
                let name = name.clone();

                self.position += 1;

                Ok(name)
            }
            other => Err(format!("{}: expected a rule name, found {other:?}", self.source)),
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
            0 => Err(format!("{}: expected an expression, found {:?}", self.source, self.peek())),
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
