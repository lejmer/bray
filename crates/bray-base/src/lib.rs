//! Small foundational filesystem, cancellation, collection, text, and binary encoding helpers shared
//! across Bray compiler crates.

#![forbid(unsafe_code)]

mod cancellation;
mod content_hash;
mod digest;
mod directory;
mod file_staging;
mod graph;
mod hex;
mod json;
mod path;
mod persistent;
mod slice;
#[cfg(test)]
mod test_support;
mod text;
mod wire;

pub use cancellation::Cancellation;
pub use content_hash::{ContentHashBuilder, ContentHasher};
pub use digest::{Sha256Reader, StableDigestHasher, sha256_file, sha256_reader};
pub use directory::{atomic_rename_exclusive, retry_permission_denied};
pub use file_staging::{
    CompletedStagedFile, FileReplacementMode, StagedFile, is_staged_file_name, write_file_atomically,
    write_file_durably,
};
pub use graph::{strongly_connected_components, transitive_dependencies};
pub use hex::{decode_lowercase_hex, is_lowercase_hex, lowercase_hex};
pub use json::{JsonDecodeFailure, JsonDecodeFailureKind};
pub use path::is_canonical_relative_path;
pub use persistent::{Difference, Entry, Iter, PersistentMap, PersistentSet};
pub use slice::{shared_slice, sorted_unique_shared_slice};
pub use text::{NonEmptySharedStr, shared_str};
pub use wire::{WireDecodeError, WireEncoder, WireReader};
