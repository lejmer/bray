//! Dependency closure for validated native units.

mod demand;
mod selection;

pub use demand::{NativeResolutionError, NativeUnitResolver};
pub use selection::{NativeUnitInclusion, NativeUnitLocation, NativeUnitSelection};
