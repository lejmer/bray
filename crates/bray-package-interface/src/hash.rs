use std::fmt;

use blake3::Hasher;

use crate::InterfaceSectionTag;
use crate::header::InterfaceHeader;
use bray_base::WireEncoder;

const ARTIFACT_HASH_DOMAIN: &[u8] = b"bray.package-interface.artifact.v1";
const CONTENT_HASH_DOMAIN: &[u8] = b"bray.package-interface.content.v1";
const SECTION_CONTENT_HASH_DOMAIN: &[u8] = b"bray.package-interface.section-content.v1";

macro_rules! interface_hash {
    ($visibility:vis $name:ident, $documentation:literal) => {
        #[doc = $documentation]
        #[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
        $visibility struct $name([u8; Self::LENGTH]);

        impl $name {
            /// Digest length in bytes.
            pub const LENGTH: usize = 32;

            /// Creates a hash from its canonical bytes.
            pub const fn from_bytes(bytes: [u8; Self::LENGTH]) -> Self {
                Self(bytes)
            }

            /// Returns the canonical hash bytes.
            pub const fn as_bytes(&self) -> &[u8; Self::LENGTH] {
                &self.0
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                for byte in self.as_bytes() {
                    write!(formatter, "{byte:02x}")?;
                }

                Ok(())
            }
        }
    };
}

interface_hash!(
    pub InterfaceArtifactHash,
    "Domain-separated BLAKE3 digest that identifies one exact package-interface artifact."
);
interface_hash!(
    pub InterfaceContentHash,
    "BLAKE3 digest of the semantic package-interface sections."
);
interface_hash!(
    pub(crate) InterfaceSectionContentHash,
    "Domain-separated BLAKE3 digest of one package-interface section payload."
);

pub(crate) fn compute_section_content_hash(tag: InterfaceSectionTag, payload: &[u8]) -> InterfaceSectionContentHash {
    let mut prefix = WireEncoder::new();

    prefix.write_u32(tag.wire_value());
    prefix.write_u64(u64::try_from(payload.len()).unwrap_or(u64::MAX));

    let mut hasher = Hasher::new();

    hasher.update(SECTION_CONTENT_HASH_DOMAIN);
    hasher.update(prefix.bytes());
    hasher.update(payload);

    InterfaceSectionContentHash::from_bytes(*hasher.finalize().as_bytes())
}

pub(crate) fn compute_content_hash(
    header: &InterfaceHeader,
    sections: impl IntoIterator<Item = (InterfaceSectionTag, u64, InterfaceSectionContentHash)>,
) -> InterfaceContentHash {
    let mut prefix = WireEncoder::new();

    prefix.write_u16(header.format_revision().raw());
    prefix.write_u16(header.language_revision().raw());
    prefix.write_u64(header.required_flags().bits());

    let mut hasher = Hasher::new();

    hasher.update(CONTENT_HASH_DOMAIN);
    hasher.update(prefix.bytes());

    for (tag, length, content_hash) in sections {
        if !tag.contributes_to_content_hash() {
            continue;
        }

        let mut section_prefix = WireEncoder::new();

        section_prefix.write_u32(tag.wire_value());
        section_prefix.write_u64(length);
        section_prefix.write_bytes(content_hash.as_bytes());

        hasher.update(section_prefix.bytes());
    }

    InterfaceContentHash::from_bytes(*hasher.finalize().as_bytes())
}

/// Hashes the header and the directory. The directory holds the content hash of every section, so the hash identifies
/// all bytes of the artifact.
pub(crate) fn compute_artifact_hash(bytes: &[u8], directory_offset: usize) -> InterfaceArtifactHash {
    let mut hasher = Hasher::new();

    hasher.update(ARTIFACT_HASH_DOMAIN);
    hasher.update(&bytes[..InterfaceHeader::ARTIFACT_HASH_OFFSET]);
    hasher.update(&bytes[directory_offset..]);

    InterfaceArtifactHash::from_bytes(*hasher.finalize().as_bytes())
}

#[cfg(test)]
mod tests {
    use super::{InterfaceArtifactHash, InterfaceContentHash, InterfaceSectionContentHash};

    #[test]
    fn interface_hashes_preserve_exact_digest_bytes() {
        let bytes = [0x5a; 32];

        assert_eq!(InterfaceArtifactHash::from_bytes(bytes).as_bytes(), &bytes);
        assert_eq!(InterfaceContentHash::from_bytes(bytes).as_bytes(), &bytes);

        assert_eq!(InterfaceSectionContentHash::from_bytes(bytes).as_bytes(), &bytes);

        assert_eq!(InterfaceContentHash::from_bytes(bytes).to_string(), "5a".repeat(32));
    }
}
