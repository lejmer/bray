use std::sync::Arc;

use crate::hash::{compute_artifact_hash, compute_content_hash, compute_section_content_hash};
use crate::header::{BYTE_ORDER_MARKER, InterfaceHeader, MAGIC};
use crate::section::DirectoryEntry;
use crate::surface::{EncodedSurfaceSection, encode_surface};
use crate::{
    CURRENT_FORMAT_REVISION, InterfaceLanguageRevision, InterfaceRequiredFlags, InterfaceSectionTag,
    InterfaceValidationError, PackageInterfaceExportBundle, PackageInterfaceIdentity,
};
use bray_base::WireEncoder;

/// Complete immutable artifact for one encoded package interface.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct InterfaceArtifact {
    identity: PackageInterfaceIdentity,
    bytes: Arc<[u8]>,
    byte_len: u64,
    section_count: u64,
    content_hash: crate::InterfaceContentHash,
    artifact_hash: crate::InterfaceArtifactHash,
}

impl InterfaceArtifact {
    fn new(
        identity: PackageInterfaceIdentity,
        bytes: Vec<u8>,
        byte_len: u64,
        section_count: u64,
        content_hash: crate::InterfaceContentHash,
        artifact_hash: crate::InterfaceArtifactHash,
    ) -> Self {
        Self {
            identity,
            bytes: bytes.into(),
            byte_len,
            section_count,
            content_hash,
            artifact_hash,
        }
    }

    /// Returns the package and product identity represented by this artifact.
    pub const fn identity(&self) -> &PackageInterfaceIdentity {
        &self.identity
    }

    /// Returns the complete canonical artifact bytes.
    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }

    /// Returns shared ownership of the complete canonical artifact bytes.
    pub fn shared_bytes(&self) -> Arc<[u8]> {
        Arc::clone(&self.bytes)
    }

    /// Returns the exact artifact byte length.
    pub const fn byte_len(&self) -> u64 {
        self.byte_len
    }

    /// Returns the exact number of canonical interface sections.
    pub const fn section_count(&self) -> u64 {
        self.section_count
    }

    /// Returns the semantic content identity of the encoded interface.
    pub const fn content_hash(&self) -> crate::InterfaceContentHash {
        self.content_hash
    }

    /// Returns the identity of the exact encoded artifact bytes.
    pub const fn artifact_hash(&self) -> crate::InterfaceArtifactHash {
        self.artifact_hash
    }
}

impl AsRef<[u8]> for InterfaceArtifact {
    fn as_ref(&self) -> &[u8] {
        self.bytes()
    }
}

pub(crate) fn encode_interface_artifact(
    bundle: &PackageInterfaceExportBundle,
) -> Result<InterfaceArtifact, InterfaceValidationError> {
    let mut sections = encode_surface(bundle.surface())
        .into_iter()
        .map(EncodedArtifactSection::from_surface)
        .chain(
            crate::semantic::encode_validated_semantics(bundle.semantics())
                .into_iter()
                .map(EncodedArtifactSection::from_semantic),
        )
        .collect::<Vec<_>>();

    sections.sort_by_key(|section| section.tag);

    if sections.windows(2).any(|pair| pair[0].tag == pair[1].tag) {
        let duplicate = sections
            .windows(2)
            .find(|pair| pair[0].tag == pair[1].tag)
            .map(|pair| pair[0].tag.wire_value())
            .unwrap_or_default();

        return Err(InterfaceValidationError::Malformed {
            context: crate::InterfaceValidationContext::Directory,
            cause: crate::InterfaceMalformedCause::Duplicate {
                field: crate::InterfaceValidationField::SectionTag,
                index: u64::from(duplicate),
            },
        });
    }

    assemble_sections(&sections, bundle.surface().identity().clone(), bundle.language_revision())
}

pub(crate) fn assemble_sections(
    sections: &[EncodedArtifactSection],
    identity: PackageInterfaceIdentity,
    language_revision: InterfaceLanguageRevision,
) -> Result<InterfaceArtifact, InterfaceValidationError> {
    let payload_length = sections
        .iter()
        .try_fold(0_usize, |total, section| total.checked_add(section.payload.len()));

    let directory_length =
        sections
            .len()
            .checked_mul(DirectoryEntry::LENGTH)
            .ok_or(InterfaceValidationError::Malformed {
                context: crate::InterfaceValidationContext::Directory,
                cause: crate::InterfaceMalformedCause::RangeOverflow {
                    offset: sections.len() as u64,
                    length: DirectoryEntry::LENGTH as u64,
                },
            })?;

    let directory_offset = InterfaceHeader::LENGTH
        .checked_add(payload_length.ok_or(InterfaceValidationError::Malformed {
            context: crate::InterfaceValidationContext::Artifact,
            cause: crate::InterfaceMalformedCause::RangeOverflow {
                offset: 0,
                length: sections.iter().map(|section| section.payload.len() as u64).sum(),
            },
        })?)
        .ok_or(InterfaceValidationError::Malformed {
            context: crate::InterfaceValidationContext::Artifact,
            cause: crate::InterfaceMalformedCause::RangeOverflow {
                offset: InterfaceHeader::LENGTH as u64,
                length: payload_length.unwrap_or(usize::MAX) as u64,
            },
        })?;

    let file_length = directory_offset
        .checked_add(directory_length)
        .ok_or(InterfaceValidationError::Malformed {
            context: crate::InterfaceValidationContext::Artifact,
            cause: crate::InterfaceMalformedCause::RangeOverflow {
                offset: directory_offset as u64,
                length: directory_length as u64,
            },
        })?;

    let mut encoder = WireEncoder::new();

    encode_header(&mut encoder, language_revision, file_length, directory_offset, directory_length)?;

    let mut entries = Vec::with_capacity(sections.len());
    let mut payload_offset = InterfaceHeader::LENGTH;

    for section in sections {
        entries.push(DirectoryEntry::new(
            section.tag,
            usize_to_u64(
                crate::InterfaceValidationContext::Section(section.tag),
                crate::InterfaceValidationField::SectionOffset,
                payload_offset,
            )?,
            usize_to_u64(
                crate::InterfaceValidationContext::Section(section.tag),
                crate::InterfaceValidationField::EncodedLength,
                section.payload.len(),
            )?,
            section.record_count,
            compute_section_content_hash(section.tag, &section.payload),
        ));

        encoder.write_bytes(&section.payload);

        // The sum of all payload lengths has been checked above.
        payload_offset += section.payload.len();
    }

    for entry in &entries {
        entry.encode(&mut encoder);
    }

    finish_hashes(identity, encoder.into_bytes(), directory_offset, &entries)
}

fn encode_header(
    encoder: &mut WireEncoder,
    language_revision: InterfaceLanguageRevision,
    file_length: usize,
    directory_offset: usize,
    directory_length: usize,
) -> Result<(), InterfaceValidationError> {
    encoder.write_bytes(&MAGIC);

    encoder.write_u16(CURRENT_FORMAT_REVISION.raw());
    encoder.write_u16(language_revision.raw());
    encoder.write_u32(BYTE_ORDER_MARKER);

    encoder.write_u64(InterfaceRequiredFlags::NONE.bits());

    encoder.write_u64(usize_to_u64(
        crate::InterfaceValidationContext::Header,
        crate::InterfaceValidationField::DeclaredFileLength,
        file_length,
    )?);

    encoder.write_u64(usize_to_u64(
        crate::InterfaceValidationContext::Header,
        crate::InterfaceValidationField::DirectoryOffset,
        directory_offset,
    )?);

    encoder.write_u64(usize_to_u64(
        crate::InterfaceValidationContext::Header,
        crate::InterfaceValidationField::DirectoryLength,
        directory_length,
    )?);

    encoder.write_bytes(&[0; 32]);
    encoder.write_bytes(&[0; 32]);

    Ok(())
}

fn finish_hashes(
    identity: PackageInterfaceIdentity,
    mut bytes: Vec<u8>,
    directory_offset: usize,
    entries: &[DirectoryEntry],
) -> Result<InterfaceArtifact, InterfaceValidationError> {
    let decoded = InterfaceHeader::decode(&bytes).map_err(|error| {
        crate::decode::map_wire_error(
            crate::InterfaceValidationContext::Header,
            crate::InterfaceValidationField::Value,
            error,
        )
    })?;

    let content_hash = compute_content_hash(
        &decoded.header,
        entries
            .iter()
            .filter_map(|entry| entry.tag().map(|tag| (tag, entry.length, entry.content_hash))),
    );

    bytes[InterfaceHeader::CONTENT_HASH_OFFSET..InterfaceHeader::CONTENT_HASH_OFFSET + 32]
        .copy_from_slice(content_hash.as_bytes());

    let artifact_hash = compute_artifact_hash(&bytes, directory_offset);

    bytes[InterfaceHeader::ARTIFACT_HASH_OFFSET..InterfaceHeader::ARTIFACT_HASH_OFFSET + 32]
        .copy_from_slice(artifact_hash.as_bytes());

    let byte_len = usize_to_u64(
        crate::InterfaceValidationContext::Artifact,
        crate::InterfaceValidationField::DeclaredFileLength,
        bytes.len(),
    )?;

    let section_count = usize_to_u64(
        crate::InterfaceValidationContext::Directory,
        crate::InterfaceValidationField::RecordCount,
        entries.len(),
    )?;

    Ok(InterfaceArtifact::new(
        identity,
        bytes,
        byte_len,
        section_count,
        content_hash,
        artifact_hash,
    ))
}

fn usize_to_u64(
    context: crate::InterfaceValidationContext,
    field: crate::InterfaceValidationField,
    value: usize,
) -> Result<u64, InterfaceValidationError> {
    u64::try_from(value).map_err(|_| InterfaceValidationError::Malformed {
        context,
        cause: crate::InterfaceMalformedCause::NumericOverflow {
            field,
            value: u64::MAX,
            target: crate::InterfaceIntegerTarget::U64,
        },
    })
}

pub(crate) struct EncodedArtifactSection {
    tag: InterfaceSectionTag,
    record_count: u64,
    payload: Vec<u8>,
}

impl EncodedArtifactSection {
    #[cfg(test)]
    pub(crate) fn new(tag: InterfaceSectionTag, record_count: u64, payload: Vec<u8>) -> Self {
        Self { tag, record_count, payload }
    }

    pub(crate) fn from_surface(section: EncodedSurfaceSection) -> Self {
        Self {
            tag: section.tag,
            record_count: section.record_count,
            payload: section.payload,
        }
    }

    pub(crate) fn from_semantic(section: crate::EncodedSemanticSection) -> Self {
        let (tag, record_count, payload) = section.into_parts();

        Self { tag, record_count, payload }
    }

    #[cfg(test)]
    pub(crate) const fn tag(&self) -> InterfaceSectionTag {
        self.tag
    }

    #[cfg(test)]
    pub(crate) fn payload_mut(&mut self) -> &mut Vec<u8> {
        &mut self.payload
    }
}

#[cfg(test)]
mod tests {
    use super::{EncodedArtifactSection, assemble_sections};
    use crate::encode_package_interface;
    use crate::test_support::package_interface_export_bundle;
    use crate::{InterfaceSectionTag, InterfaceValidationPolicy, ValidatedPackageInterface};

    #[test]
    fn completed_artifacts_retain_identity_and_length() {
        let bundle = package_interface_export_bundle();

        let artifact =
            encode_package_interface(&bundle).unwrap_or_else(|error| panic!("test interface must encode: {error:?}"));

        let byte_len = u64::try_from(artifact.bytes().len())
            .unwrap_or_else(|_| panic!("test artifact length must fit the contract"));

        assert_eq!(artifact.identity(), bundle.surface().identity());
        assert_eq!(artifact.byte_len(), byte_len);
        assert!(artifact.section_count() > 0);
    }

    #[test]
    fn sections_are_stored_as_they_are_read() {
        let bundle = package_interface_export_bundle();
        let payload = vec![0x5a; 4096];

        let sections = [EncodedArtifactSection::new(
            InterfaceSectionTag::Strings,
            1,
            payload.clone(),
        )];

        let artifact = assemble_sections(&sections, bundle.surface().identity().clone(), bundle.language_revision())
            .unwrap_or_else(|error| panic!("section must assemble: {error:?}"));

        assert!(artifact.byte_len() > 4096);

        let interface = ValidatedPackageInterface::try_new(
            artifact.shared_bytes(),
            InterfaceValidationPolicy::new(bundle.language_revision()),
        )
        .unwrap_or_else(|error| panic!("section must validate: {error:?}"));

        let section = interface
            .section(InterfaceSectionTag::Strings)
            .unwrap_or_else(|error| panic!("section must be readable: {error:?}"))
            .unwrap_or_else(|| panic!("section must be present"));

        assert_eq!(section.bytes(), payload);
    }
}
