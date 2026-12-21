//! Checks the naming and file organization rules of the Bray source style guide.
//!
//! The formatter owns the layout of Bray source. These rules need a decision from the author, so the check only reports
//! them. A file states an exemption in a comment before its first token:
//!
//! ```text
//! // bray-style: allow(file-too-large, reason = "one flat table")
//! ```

mod check;
mod exemption;
mod name;
mod violation;

pub(crate) use self::check::check_workspace;
