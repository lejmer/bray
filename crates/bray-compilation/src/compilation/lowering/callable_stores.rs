//! Checks the callable values that get types with hidden borrows. Generic code calls such a value and relies on it to
//! store nothing behind the borrows that it can't see.

mod search;
mod uses;
