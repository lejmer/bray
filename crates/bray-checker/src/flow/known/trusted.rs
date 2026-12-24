//! The trusted conditions that hold at the points of a body.

mod carriers;
mod check;
mod collect;
mod completions;
mod copies;
mod denials;
mod ended;
mod ends;
mod facts;
mod flow;
mod guards;
mod kept;
mod model;
mod parts;
mod pointed;
mod proof;
mod result;
mod stored;
mod tested;
mod values;

pub(super) use collect::conjuncts;
pub(super) use completions::Completions;
