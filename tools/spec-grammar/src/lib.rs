//! Reads the EBNF grammars of the language specification.
//!
//! The reader turns each rule of a grammar into an expression tree. Tools that derive something from the specification,
//! such as the editor grammar or the keyword lists of completion, read the specification through it, so they fail when
//! the specification changes in a way they do not follow.

mod grammar;
mod reader;

pub use grammar::{Expression, Grammar};
