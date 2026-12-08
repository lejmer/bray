//! Persistent ordered maps and sets.
//!
//! A map is a treap whose node priorities derive from key hashes. Equal key sets
//! therefore have equal shapes, so versions derived from a common map keep sharing
//! unchanged subtrees. Cloning is constant time, and comparisons and differences
//! skip every shared subtree. Lookups match an ordered map, while iteration and
//! construction cost more, so the map suits values that are copied and compared
//! more often than they are scanned.
mod iter;
mod map;
mod set;
mod tree;

pub use iter::Iter;
pub use map::{Difference, Entry, PersistentMap};
pub use set::PersistentSet;
