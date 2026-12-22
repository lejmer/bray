//! Builds the term of a constant expression.
//!
//! A term is the form of an expression that stays the same while its generic arguments are unknown. It decides whether two
//! types are the same, and it is what a proof reads about a constant. A template can do neither: it is code to run, and it
//! needs every argument. The value of a constant always comes from the evaluation of a term or a template.

mod call;
mod engine;
mod selected;
mod support;

pub use engine::ConstantForm;
pub(crate) use engine::check_constant_term;
pub(super) use support::TermFailure;
