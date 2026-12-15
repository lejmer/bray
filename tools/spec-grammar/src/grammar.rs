use std::collections::BTreeMap;

use crate::reader::read_rules;

/// One EBNF expression.
#[derive(Clone, Debug, PartialEq)]
pub enum Expression {
    /// A quoted terminal.
    Literal(String),
    /// A reference to another rule.
    Reference(String),
    /// A special sequence, `? ... ?`, which describes its terminals in prose.
    Special,
    Sequence(Vec<Self>),
    Choice(Vec<Self>),
    Optional(Box<Self>),
    Repeat(Box<Self>),
}

/// The rules of one grammar by name.
pub struct Grammar {
    source: String,
    rules: BTreeMap<String, Expression>,
}

impl Grammar {
    /// Reads the grammar in `text`. `source` names the grammar in error messages.
    pub fn parse(text: &str, source: &str) -> Result<Self, String> {
        let rules = read_rules(&text.replace("\r\n", "\n"), source)?;

        Ok(Self { source: source.to_owned(), rules })
    }

    /// Returns the expression of the rule called `name`.
    pub fn rule(&self, name: &str) -> Result<&Expression, String> {
        self.rules
            .get(name)
            .ok_or_else(|| format!("{} has no rule `{name}`", self.source))
    }
}
