mod footprint;
mod shape;

pub(crate) use footprint::{Footprint, prepare, restrict};
pub(crate) use shape::carries_no_borrows;
