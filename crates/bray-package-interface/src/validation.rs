use std::hash::{Hash, Hasher};
use std::ops::Range;
use std::sync::{Arc, OnceLock};

use crate::diagnostic::{
    InterfaceMalformedCause, InterfaceValidationContext, InterfaceValidationError, InterfaceValidationField,
};
use crate::framing::{
    allocate_items, checked_range, directory_entry_context, header_field, malformed, map_wire_error,
    range_validation_error, usize_to_u64_saturating,
};
use crate::hash::{compute_artifact_hash, compute_content_hash, compute_section_content_hash};
use crate::header::{BYTE_ORDER_MARKER, CURRENT_FORMAT_REVISION, InterfaceHeader, MAGIC};
use crate::limits::{InterfaceLimit, InterfaceValidationLimits, InterfaceValidationPolicy};
use crate::section::{DirectoryEntry, InterfaceSectionTag, ValidatedInterfaceSection};
use crate::{InterfaceSectionCompatibility, InterfaceSectionRevision};

pub(crate) fn is_strictly_sorted<T: Ord>(values: &[T]) -> bool {
    values.windows(2).all(|pair| pair[0] < pair[1])
}

/// Immutable package-interface bytes with an eagerly validated structural envelope.
///
/// The header and the directory are verified when the interface is loaded. A section is verified when it is first
/// requested, so a section that nobody requests costs nothing.
#[derive(Clone, Debug)]
pub struct ValidatedPackageInterface {
    bytes: Arc<[u8]>,
    header: InterfaceHeader,
    directory: Arc<[DirectoryEntry]>,
    verified_sections: Arc<[OnceLock<Result<(), InterfaceValidationError>>]>,
    semantic_records: Arc<crate::semantic::SemanticRecordIndex>,
    limits: InterfaceValidationLimits,
}

impl PartialEq for ValidatedPackageInterface {
    fn eq(&self, other: &Self) -> bool {
        self.bytes == other.bytes
            && self.header == other.header
            && self.directory == other.directory
            && self.limits == other.limits
    }
}

impl Eq for ValidatedPackageInterface {}

impl Hash for ValidatedPackageInterface {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.bytes.hash(state);
        self.header.hash(state);
        self.directory.hash(state);
        self.limits.hash(state);
    }
}

impl ValidatedPackageInterface {
    /// Validates untrusted bytes under an exact compatibility and resource policy.
    pub fn try_new(
        bytes: impl Into<Arc<[u8]>>,
        policy: InterfaceValidationPolicy,
    ) -> Result<Self, InterfaceValidationError> {
        let bytes = bytes.into();

        validate_file_size(bytes.len(), policy)?;

        let decoded = InterfaceHeader::decode(&bytes)
            .map_err(|error| map_wire_error(InterfaceValidationContext::Header, header_field(error.offset()), error))?;

        validate_header(decoded.magic, decoded.byte_order_marker, decoded.header, &bytes, policy)?;

        let directory_range = checked_range(
            decoded.header.directory_offset(),
            decoded.header.directory_length(),
            bytes.len(),
        )
        .map_err(|error| {
            range_validation_error(
                InterfaceValidationContext::Directory,
                InterfaceValidationField::DirectoryLength,
                error,
            )
        })?;

        let directory_start = directory_range.start;
        let directory = decode_directory(&bytes, directory_range, policy)?;

        validate_hashes(decoded.header, &directory, directory_start, &bytes)?;

        let verified_sections = directory.iter().map(|_| OnceLock::new()).collect();

        Ok(Self {
            bytes,
            header: decoded.header,
            directory: directory.into(),
            verified_sections,
            semantic_records: Arc::new(crate::semantic::SemanticRecordIndex::default()),
            limits: policy.limits(),
        })
    }

    /// Returns the validated fixed header.
    pub const fn header(&self) -> InterfaceHeader {
        self.header
    }

    /// Returns the exact validated artifact byte length.
    pub const fn byte_len(&self) -> u64 {
        self.header.declared_file_length()
    }

    /// Returns the total number of validated sections.
    pub fn section_count(&self) -> usize {
        self.directory.len()
    }

    /// Returns one validated section by its stable category.
    pub fn section(
        &self,
        tag: InterfaceSectionTag,
    ) -> Result<Option<ValidatedInterfaceSection<'_>>, InterfaceValidationError> {
        let Ok(index) = self.directory.binary_search_by_key(&tag.wire_value(), |entry| entry.raw_tag) else {
            return Ok(None);
        };

        let entry = self.directory[index];

        if entry.tag() != Some(tag) {
            return Ok(None);
        }

        self.verified_section(index, tag).map(Some)
    }

    /// Verifies every known section and returns views in canonical tag order.
    pub fn sections(&self) -> Result<Vec<ValidatedInterfaceSection<'_>>, InterfaceValidationError> {
        let mut sections = allocate_items(
            InterfaceValidationContext::Directory,
            InterfaceValidationField::RecordCount,
            self.directory.len(),
        )?;

        for (index, entry) in self.directory.iter().enumerate() {
            if let Some(tag) = entry.tag() {
                sections.push(self.verified_section(index, tag)?);
            }
        }

        Ok(sections)
    }

    fn sections_by_tag(
        &self,
        tags: &[InterfaceSectionTag],
    ) -> Result<Vec<ValidatedInterfaceSection<'_>>, InterfaceValidationError> {
        tags.iter()
            .map(|tag| {
                self.section(*tag)?.ok_or_else(|| {
                    malformed(
                        InterfaceValidationContext::Section(*tag),
                        InterfaceMalformedCause::SectionMissing,
                    )
                })
            })
            .collect()
    }

    fn verified_section(
        &self,
        index: usize,
        tag: InterfaceSectionTag,
    ) -> Result<ValidatedInterfaceSection<'_>, InterfaceValidationError> {
        let entry = self.directory[index];
        let bytes = entry.payload(&self.bytes);

        self.verified_sections[index]
            .get_or_init(|| verify_section(entry, tag, bytes))
            .clone()?;

        Ok(ValidatedInterfaceSection::new(entry, tag, bytes))
    }

    /// Decodes and validates the eager package identity and symbol-surface sections.
    pub fn decode_identity_surface(&self) -> Result<crate::PackageInterfaceSurface, InterfaceValidationError> {
        crate::surface::decode_surface(self, self.limits)
    }

    /// Decodes and validates semantics against an already decoded identity surface.
    pub fn decode_semantics(
        &self,
        surface: &crate::PackageInterfaceSurface,
    ) -> Result<crate::InterfaceSemantics, InterfaceValidationError> {
        let sections = self.sections_by_tag(crate::semantic::COMPLETE_SEMANTIC_SECTIONS)?;

        crate::semantic::decode_semantics_with_context(
            &sections,
            surface,
            crate::semantic::SemanticDecodeContext::with_index(self.limits, Arc::clone(&self.semantic_records)),
        )
    }

    /// Decodes only the interface values that one executable template references, with the
    /// renumbering its decoder reads through.
    pub fn decode_selected_template_values(
        &self,
        surface: &crate::PackageInterfaceSurface,
        owner: bray_symbols::InterfaceSymbolId,
        references: &crate::ExecutableTemplateReferences,
    ) -> Result<(crate::InterfaceSemantics, crate::ExecutableTemplateSlots), InterfaceValidationError> {
        let sections = self.sections_by_tag(crate::semantic::COMPLETE_SEMANTIC_SECTIONS)?;

        crate::semantic::decode_selected_template_values(
            &sections,
            surface,
            owner,
            references,
            crate::semantic::SemanticDecodeContext::with_index(self.limits, Arc::clone(&self.semantic_records)),
        )
    }

    /// Decodes only the interface values that one checked template references. The returned template refers to these
    /// values.
    pub fn decode_selected_checked_template(
        &self,
        surface: &crate::PackageInterfaceSurface,
        owner: bray_symbols::InterfaceSymbolId,
        template: &crate::InterfaceCheckedTemplate,
    ) -> Result<(crate::InterfaceSemantics, crate::InterfaceCheckedTemplate), InterfaceValidationError> {
        let sections = self.sections_by_tag(crate::semantic::COMPLETE_SEMANTIC_SECTIONS)?;

        crate::semantic::decode_selected_checked_template(
            &sections,
            surface,
            owner,
            template,
            crate::semantic::SemanticDecodeContext::with_index(self.limits, Arc::clone(&self.semantic_records)),
        )
    }

    /// Decodes the records of one kind that a symbol owns, with everything that they refer to.
    pub fn decode_selected_semantic_graph(
        &self,
        surface: &crate::PackageInterfaceSurface,
        owner: bray_symbols::InterfaceSymbolId,
        kind: crate::InterfaceSemanticRecordKind,
    ) -> Result<crate::InterfaceSemantics, InterfaceValidationError> {
        let sections = self.sections_by_tag(crate::semantic::selected_semantic_sections(kind))?;

        crate::semantic::decode_selected_semantic_graph(
            &sections,
            surface,
            owner,
            kind,
            crate::semantic::SemanticDecodeContext::with_index(self.limits, Arc::clone(&self.semantic_records)),
        )
    }

    /// Decodes the source locations of the declarations that can fail in cleanup. Only reports of such failures need
    /// them, so no semantic decoding requests them.
    pub fn decode_source_provenance(
        &self,
    ) -> Result<Arc<[crate::InterfaceSourceProvenance]>, InterfaceValidationError> {
        let Some(section) = self.section(crate::InterfaceSectionTag::SourceProvenance)? else {
            return Ok(Arc::from([]));
        };

        crate::semantic::decode_source_provenance(section, self.limits)
    }

    /// Decodes and validates the complete semantic closure of this interface.
    pub fn validate_complete(&self) -> Result<(), InterfaceValidationError> {
        let surface = self.decode_identity_surface()?;

        self.decode_semantics(&surface)?;

        Ok(())
    }

    pub(crate) const fn limits(&self) -> InterfaceValidationLimits {
        self.limits
    }
}

fn verify_section(
    entry: DirectoryEntry,
    tag: InterfaceSectionTag,
    bytes: &[u8],
) -> Result<(), InterfaceValidationError> {
    let actual = compute_section_content_hash(tag, bytes);

    if actual != entry.content_hash {
        return Err(InterfaceValidationError::SectionContentHashMismatch {
            section: tag,
            expected: *entry.content_hash.as_bytes(),
            actual: *actual.as_bytes(),
        });
    }

    Ok(())
}

fn validate_file_size(byte_length: usize, policy: InterfaceValidationPolicy) -> Result<(), InterfaceValidationError> {
    let actual = usize_to_u64_saturating(byte_length);

    policy.limits().check(InterfaceLimit::FileSize, actual)
}

fn validate_header(
    magic: [u8; 8],
    byte_order_marker: u32,
    header: InterfaceHeader,
    bytes: &[u8],
    policy: InterfaceValidationPolicy,
) -> Result<(), InterfaceValidationError> {
    if magic != MAGIC {
        return Err(InterfaceValidationError::InvalidMagic { actual: magic });
    }

    if header.format_revision() != CURRENT_FORMAT_REVISION {
        return Err(InterfaceValidationError::UnsupportedFormatRevision { actual: header.format_revision() });
    }

    if header.language_revision() != policy.language_revision() {
        return Err(InterfaceValidationError::UnsupportedLanguageRevision {
            expected: policy.language_revision(),
            actual: header.language_revision(),
        });
    }

    if byte_order_marker != BYTE_ORDER_MARKER {
        return Err(InterfaceValidationError::UnsupportedByteOrder {
            expected: BYTE_ORDER_MARKER,
            actual: byte_order_marker,
        });
    }

    if header.required_flags() != crate::InterfaceRequiredFlags::NONE {
        return Err(InterfaceValidationError::UnsupportedRequiredFlags { actual: header.required_flags() });
    }

    let actual_length = usize_to_u64_saturating(bytes.len());

    if header.declared_file_length() > actual_length {
        return Err(InterfaceValidationError::Truncated {
            context: InterfaceValidationContext::Artifact,
            field: InterfaceValidationField::DeclaredFileLength,
            offset: actual_length,
            expected_length: header.declared_file_length() - actual_length,
            actual_length: 0,
        });
    }

    if header.declared_file_length() != actual_length {
        return Err(InterfaceValidationError::TrailingBytes {
            context: InterfaceValidationContext::Artifact,
            offset: header.declared_file_length(),
            count: actual_length - header.declared_file_length(),
        });
    }

    if !header.directory_length().is_multiple_of(DirectoryEntry::WIRE_LENGTH) {
        return Err(malformed(
            InterfaceValidationContext::Header,
            InterfaceMalformedCause::InvalidAlignment {
                field: InterfaceValidationField::DirectoryLength,
                value: header.directory_length(),
                alignment: DirectoryEntry::WIRE_LENGTH,
            },
        ));
    }

    Ok(())
}

fn decode_directory(
    bytes: &[u8],
    directory_range: Range<usize>,
    policy: InterfaceValidationPolicy,
) -> Result<Vec<DirectoryEntry>, InterfaceValidationError> {
    let directory_length = usize_to_u64_saturating(directory_range.len());
    let section_count = directory_length / DirectoryEntry::WIRE_LENGTH;

    policy.limits().check(InterfaceLimit::SectionCount, section_count)?;

    let capacity = usize::try_from(section_count).map_err(|_| InterfaceValidationError::ResourceLimitExceeded {
        limit: InterfaceLimit::SectionCount,
        actual: section_count,
        maximum: policy.limits().maximum(InterfaceLimit::SectionCount),
    })?;

    let mut entries = allocate_items(
        InterfaceValidationContext::Directory,
        InterfaceValidationField::RecordCount,
        capacity,
    )?;

    let mut previous_tag = None;

    // The sections follow the header without gaps and the directory ends the file. The hashes in the header and the
    // directory therefore cover every byte.
    let mut expected_offset = InterfaceHeader::LENGTH;

    for (index, chunk) in bytes[directory_range.clone()]
        .as_chunks::<{ DirectoryEntry::LENGTH }>()
        .0
        .iter()
        .enumerate()
    {
        let entry = DirectoryEntry::decode(chunk).expect("a directory entry has a fixed length");
        let context = directory_entry_context(index, entry.raw_tag);
        let tag = InterfaceSectionTag::from_wire_value(entry.raw_tag);

        validate_section_contract(context, tag, entry)?;

        if previous_tag.is_some_and(|previous| entry.raw_tag <= previous) {
            return Err(malformed(
                context,
                InterfaceMalformedCause::OrderingViolation {
                    field: InterfaceValidationField::SectionTag,
                    previous: u64::from(previous_tag.unwrap_or(entry.raw_tag)),
                    actual: u64::from(entry.raw_tag),
                },
            ));
        }

        policy.limits().check(InterfaceLimit::RecordCount, entry.record_count)?;

        let payload_range = checked_range(entry.offset, entry.length, directory_range.start)
            .map_err(|error| range_validation_error(context, InterfaceValidationField::EncodedLength, error))?;

        validate_offset(
            context,
            InterfaceValidationField::SectionOffset,
            payload_range.start,
            expected_offset,
        )?;

        expected_offset = payload_range.end;
        previous_tag = Some(entry.raw_tag);

        entries.push(entry);
    }

    validate_offset(
        InterfaceValidationContext::Directory,
        InterfaceValidationField::DirectoryOffset,
        directory_range.start,
        expected_offset,
    )?;

    validate_offset(
        InterfaceValidationContext::Directory,
        InterfaceValidationField::DirectoryEnd,
        directory_range.end,
        bytes.len(),
    )?;

    Ok(entries)
}

fn validate_offset(
    context: InterfaceValidationContext,
    field: InterfaceValidationField,
    actual: usize,
    expected: usize,
) -> Result<(), InterfaceValidationError> {
    if actual != expected {
        return Err(malformed(
            context,
            InterfaceMalformedCause::ValueMismatch {
                field,
                expected: usize_to_u64_saturating(expected),
                actual: usize_to_u64_saturating(actual),
            },
        ));
    }

    Ok(())
}

fn validate_hashes(
    header: InterfaceHeader,
    directory: &[DirectoryEntry],
    directory_start: usize,
    bytes: &[u8],
) -> Result<(), InterfaceValidationError> {
    let artifact_hash = compute_artifact_hash(bytes, directory_start);

    if artifact_hash != header.artifact_hash() {
        return Err(InterfaceValidationError::ArtifactHashMismatch {
            expected: header.artifact_hash(),
            actual: artifact_hash,
        });
    }

    let content_hash = compute_content_hash(
        &header,
        directory
            .iter()
            .filter_map(|entry| entry.tag().map(|tag| (tag, entry.length, entry.content_hash))),
    );

    if content_hash != header.content_hash() {
        return Err(InterfaceValidationError::ContentHashMismatch {
            expected: header.content_hash(),
            actual: content_hash,
        });
    }

    Ok(())
}

fn validate_section_contract(
    context: InterfaceValidationContext,
    tag: Option<InterfaceSectionTag>,
    entry: DirectoryEntry,
) -> Result<(), InterfaceValidationError> {
    let Some(compatibility) = InterfaceSectionCompatibility::from_wire_value(entry.raw_compatibility) else {
        return Err(malformed(
            context,
            InterfaceMalformedCause::InvalidDiscriminant {
                field: InterfaceValidationField::SectionCompatibility,
                actual: u64::from(entry.raw_compatibility),
            },
        ));
    };

    let Some(tag) = tag else {
        if compatibility.is_optional() {
            return Ok(());
        }

        return Err(malformed(
            context,
            InterfaceMalformedCause::InvalidDiscriminant {
                field: InterfaceValidationField::SectionTag,
                actual: u64::from(entry.raw_tag),
            },
        ));
    };

    if compatibility != tag.compatibility() {
        return Err(malformed(
            context,
            InterfaceMalformedCause::ValueMismatch {
                field: InterfaceValidationField::SectionCompatibility,
                expected: u64::from(tag.compatibility().wire_value()),
                actual: u64::from(entry.raw_compatibility),
            },
        ));
    }

    if entry.section_revision != InterfaceSectionRevision::CURRENT {
        if compatibility.is_optional() {
            return Ok(());
        }

        return Err(malformed(
            context,
            InterfaceMalformedCause::ValueMismatch {
                field: InterfaceValidationField::SectionRevision,
                expected: u64::from(InterfaceSectionRevision::CURRENT.raw()),
                actual: u64::from(entry.section_revision.raw()),
            },
        ));
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use bray_diagnostics::{
        DiagnosticArg, DiagnosticInterfaceLimit, DiagnosticInterfaceValidationFailure, DiagnosticKind,
    };
    use bray_messages::DiagnosticRenderer;
    use bray_symbols::PackageIdentity;

    use super::ValidatedPackageInterface;
    use crate::artifact::{EncodedArtifactSection, assemble_sections};
    use crate::diagnostic::{
        InterfaceMalformedCause, InterfaceValidationContext, InterfaceValidationError, InterfaceValidationField,
    };
    use crate::framing::header_field;
    use crate::hash::compute_artifact_hash;
    use crate::header::{BYTE_ORDER_MARKER, InterfaceHeader, MAGIC};
    use crate::limits::{InterfaceLimit, InterfaceValidationLimits, InterfaceValidationPolicy};
    use crate::section::{DirectoryEntry, InterfaceSectionRevision, InterfaceSectionTag};
    use crate::test_support::{package_interface_export_bundle, package_version};
    use crate::{
        CURRENT_FORMAT_REVISION, InterfaceLanguageRevision, InterfaceProductIdentity, InterfaceProductKind,
        InterfaceSectionCompatibility, PackageInterfaceIdentity,
    };

    const LANGUAGE_REVISION: InterfaceLanguageRevision = InterfaceLanguageRevision::new(7);

    #[test]
    fn concurrent_clones_decode_distinct_records_with_shared_addressing() {
        let bundle = package_interface_export_bundle();

        let encoded = crate::encode_package_interface(&bundle)
            .unwrap_or_else(|error| panic!("test interface must encode: {error:?}"));

        let interface = ValidatedPackageInterface::try_new(
            encoded.bytes().to_vec(),
            InterfaceValidationPolicy::new(bundle.language_revision()),
        )
        .unwrap_or_else(|error| panic!("test interface must validate: {error:?}"));

        let surface = interface
            .decode_identity_surface()
            .unwrap_or_else(|error| panic!("surface must decode: {error:?}"));

        let sections = interface
            .sections()
            .unwrap_or_else(|error| panic!("sections must decode: {error:?}"));

        let requests = bundle
            .semantics()
            .semantic_directory()
            .iter()
            .filter_map(|entry| {
                let crate::InterfaceSymbolReference::Local(owner) = entry.owner() else {
                    return None;
                };

                let kind = entry.kind();

                let expected = crate::semantic::decode_selected_semantic_graph(
                    &sections,
                    &surface,
                    *owner,
                    kind,
                    crate::semantic::SemanticDecodeContext::new(interface.limits()),
                );

                Some((*owner, kind, expected))
            })
            .collect::<Vec<_>>();

        assert!(!requests.is_empty());

        std::thread::scope(|scope| {
            for _ in 0..8 {
                let clone = interface.clone();
                let surface = &surface;
                let requests = &requests;

                assert!(std::sync::Arc::ptr_eq(&clone.semantic_records, &interface.semantic_records));

                scope.spawn(move || {
                    for (owner, kind, expected) in requests.iter().rev() {
                        assert_eq!(clone.decode_selected_semantic_graph(surface, *owner, *kind), *expected);
                    }
                });
            }
        });

        assert_eq!(
            interface.decode_semantics(&surface),
            crate::decode_semantics(&sections, &surface, interface.limits(),)
        );

        assert_eq!(interface.decode_semantics(&surface), Ok(bundle.semantics().clone()));
    }

    #[test]
    fn changed_artifacts_do_not_reuse_semantic_addressing() {
        let first = crate::test_support::interface_artifact_for(
            PackageIdentity::try_new("example.first").expect("test package must be valid"),
            "first",
        );

        let second = crate::test_support::interface_artifact_for(
            PackageIdentity::try_new("example.second").expect("test package must be valid"),
            "second",
        );

        let interfaces = [first, second].map(|artifact| {
            ValidatedPackageInterface::try_new(
                artifact.bytes().to_vec(),
                InterfaceValidationPolicy::new(crate::InterfaceLanguageRevision::new(0)),
            )
            .unwrap_or_else(|error| panic!("test interface must validate: {error:?}"))
        });

        assert!(!std::sync::Arc::ptr_eq(
            &interfaces[0].semantic_records,
            &interfaces[1].semantic_records
        ));

        for interface in &interfaces {
            interface
                .validate_complete()
                .unwrap_or_else(|error| panic!("complete interface must decode: {error:?}"));
        }

        assert_ne!(interfaces[0].header().content_hash(), interfaces[1].header().content_hash());
    }

    struct SectionFixture<'bytes> {
        tag: InterfaceSectionTag,
        record_count: u64,
        payload: &'bytes [u8],
    }

    #[test]
    fn valid_artifacts_publish_immutable_section_views() {
        let bytes = artifact(&[
            SectionFixture {
                tag: InterfaceSectionTag::Strings,
                record_count: 2,
                payload: b"alpha beta",
            },
            SectionFixture {
                tag: InterfaceSectionTag::SourceProvenance,
                record_count: 1,
                payload: b"source.bray",
            },
        ]);

        let interface = validate(bytes);

        assert_eq!(interface.header().format_revision(), CURRENT_FORMAT_REVISION);

        assert_eq!(interface.header().language_revision(), LANGUAGE_REVISION);

        let Some(strings) = interface
            .section(InterfaceSectionTag::Strings)
            .unwrap_or_else(|error| panic!("validated section must decode: {error:?}"))
        else {
            panic!("validated string section must exist");
        };

        assert_eq!(strings.tag(), InterfaceSectionTag::Strings);
        assert_eq!(strings.revision(), crate::InterfaceSectionRevision::CURRENT);
        assert_eq!(strings.record_count(), 2);
        assert_eq!(strings.bytes(), b"alpha beta");

        assert_eq!(
            interface
                .sections()
                .unwrap_or_else(|error| panic!("validated sections must decode: {error:?}"))
                .len(),
            2
        );

        assert_eq!(interface.section(InterfaceSectionTag::Contracts), Ok(None));
    }

    #[test]
    fn every_truncated_header_boundary_is_rejected_without_panicking() {
        let bytes = artifact(&[]);

        for length in 0..InterfaceHeader::LENGTH {
            let error = ValidatedPackageInterface::try_new(&bytes[..length], policy())
                .expect_err("truncated header prefix must fail validation");

            let InterfaceValidationError::Truncated {
                context,
                field,
                offset,
                expected_length,
                actual_length,
            } = error
            else {
                panic!("unexpected result for prefix length {length}: {error:?}")
            };

            assert_eq!(context, InterfaceValidationContext::Header);
            assert_eq!(field, header_field(offset_usize(offset)));
            assert_eq!(offset + actual_length, wire_length(length));
            assert!(actual_length < expected_length);
        }
    }

    #[test]
    fn header_identity_and_compatibility_are_exact() {
        let bytes = artifact(&[]);
        let unsupported_revision = unsupported_format_revision();

        let unsupported_revision_byte = u8::try_from(unsupported_revision.raw())
            .unwrap_or_else(|error| panic!("test format revision must fit one byte: {error}"));

        let mut invalid_magic = MAGIC;

        invalid_magic[0] = 0;

        assert_mutation_error(&bytes, 0, 0, InterfaceValidationError::InvalidMagic { actual: invalid_magic });

        assert_mutation_error(
            &bytes,
            8,
            unsupported_revision_byte,
            InterfaceValidationError::UnsupportedFormatRevision { actual: unsupported_revision },
        );

        assert_mutation_error(
            &bytes,
            10,
            8,
            InterfaceValidationError::UnsupportedLanguageRevision {
                expected: LANGUAGE_REVISION,
                actual: InterfaceLanguageRevision::new(8),
            },
        );

        assert_mutation_error(
            &bytes,
            12,
            0,
            InterfaceValidationError::UnsupportedByteOrder {
                expected: BYTE_ORDER_MARKER,
                actual: BYTE_ORDER_MARKER & !0xff,
            },
        );

        assert_mutation_error(
            &bytes,
            16,
            1,
            InterfaceValidationError::UnsupportedRequiredFlags {
                actual: crate::InterfaceRequiredFlags::from_bits(1),
            },
        );
    }

    #[test]
    fn declared_lengths_and_range_arithmetic_are_checked() {
        let bytes = artifact(&[SectionFixture {
            tag: InterfaceSectionTag::Strings,
            record_count: 1,
            payload: b"a",
        }]);

        let mut truncated = bytes.clone();

        write_u64(&mut truncated, 24, wire_length(bytes.len()) + 1);

        assert_eq!(
            ValidatedPackageInterface::try_new(truncated, policy()),
            Err(InterfaceValidationError::Truncated {
                context: InterfaceValidationContext::Artifact,
                field: InterfaceValidationField::DeclaredFileLength,
                offset: wire_length(bytes.len()),
                expected_length: 1,
                actual_length: 0,
            })
        );

        let mut trailing = bytes.clone();

        write_u64(&mut trailing, 24, wire_length(bytes.len()) - 1);

        assert_eq!(
            ValidatedPackageInterface::try_new(trailing, policy()),
            Err(InterfaceValidationError::TrailingBytes {
                context: InterfaceValidationContext::Artifact,
                offset: wire_length(bytes.len()) - 1,
                count: 1,
            })
        );

        let mut invalid_directory_length = bytes.clone();

        write_u64(&mut invalid_directory_length, 40, 1);

        assert_eq!(
            ValidatedPackageInterface::try_new(invalid_directory_length, policy()),
            Err(InterfaceValidationError::Malformed {
                context: InterfaceValidationContext::Header,
                cause: InterfaceMalformedCause::InvalidAlignment {
                    field: InterfaceValidationField::DirectoryLength,
                    value: 1,
                    alignment: DirectoryEntry::WIRE_LENGTH,
                },
            })
        );

        let mut overflowing_directory = bytes;

        write_u64(&mut overflowing_directory, 32, u64::MAX);

        assert_eq!(
            ValidatedPackageInterface::try_new(overflowing_directory, policy()),
            Err(InterfaceValidationError::Malformed {
                context: InterfaceValidationContext::Directory,
                cause: InterfaceMalformedCause::RangeOverflow {
                    offset: u64::MAX,
                    length: DirectoryEntry::WIRE_LENGTH,
                },
            })
        );
    }

    #[test]
    fn directory_tags_ordering_and_ranges_are_validated_before_hashes() {
        let mut unknown_tag = artifact(&[SectionFixture {
            tag: InterfaceSectionTag::Strings,
            record_count: 1,
            payload: b"a",
        }]);

        let directory = unknown_tag.len() - DirectoryEntry::LENGTH;

        write_u32(&mut unknown_tag, directory, 99);

        assert_eq!(
            ValidatedPackageInterface::try_new(unknown_tag, policy()),
            Err(InterfaceValidationError::Malformed {
                context: InterfaceValidationContext::DirectoryEntry { index: 0, raw_tag: 99 },
                cause: InterfaceMalformedCause::InvalidDiscriminant {
                    field: InterfaceValidationField::SectionTag,
                    actual: 99,
                },
            })
        );

        let mut revised_section = artifact(&[SectionFixture {
            tag: InterfaceSectionTag::Strings,
            record_count: 1,
            payload: b"a",
        }]);

        let directory = revised_section.len() - DirectoryEntry::LENGTH;

        write_u16(&mut revised_section, directory + 4, u16::MAX);

        assert_eq!(
            ValidatedPackageInterface::try_new(revised_section, policy()),
            Err(InterfaceValidationError::Malformed {
                context: InterfaceValidationContext::DirectoryEntry {
                    index: 0,
                    raw_tag: InterfaceSectionTag::Strings.wire_value(),
                },
                cause: InterfaceMalformedCause::ValueMismatch {
                    field: InterfaceValidationField::SectionRevision,
                    expected: u64::from(InterfaceSectionRevision::CURRENT.raw()),
                    actual: u64::from(u16::MAX),
                },
            })
        );

        let mut duplicate = artifact(&[
            SectionFixture {
                tag: InterfaceSectionTag::Strings,
                record_count: 1,
                payload: b"a",
            },
            SectionFixture {
                tag: InterfaceSectionTag::Dependencies,
                record_count: 1,
                payload: b"b",
            },
        ]);

        let directory = duplicate.len() - 2 * DirectoryEntry::LENGTH;

        write_u32(
            &mut duplicate,
            directory + DirectoryEntry::LENGTH,
            InterfaceSectionTag::Strings.wire_value(),
        );

        assert_eq!(
            ValidatedPackageInterface::try_new(duplicate, policy()),
            Err(InterfaceValidationError::Malformed {
                context: InterfaceValidationContext::DirectoryEntry {
                    index: 1,
                    raw_tag: InterfaceSectionTag::Strings.wire_value(),
                },
                cause: InterfaceMalformedCause::OrderingViolation {
                    field: InterfaceValidationField::SectionTag,
                    previous: u64::from(InterfaceSectionTag::Strings.wire_value()),
                    actual: u64::from(InterfaceSectionTag::Strings.wire_value()),
                },
            })
        );

        let mut overlap = artifact(&[
            SectionFixture {
                tag: InterfaceSectionTag::Strings,
                record_count: 1,
                payload: b"aa",
            },
            SectionFixture {
                tag: InterfaceSectionTag::Dependencies,
                record_count: 1,
                payload: b"bb",
            },
        ]);

        let directory = overlap.len() - 2 * DirectoryEntry::LENGTH;

        write_u64(
            &mut overlap,
            directory + DirectoryEntry::LENGTH + 7,
            wire_length(InterfaceHeader::LENGTH),
        );

        assert_eq!(
            ValidatedPackageInterface::try_new(overlap, policy()),
            Err(InterfaceValidationError::Malformed {
                context: InterfaceValidationContext::DirectoryEntry {
                    index: 1,
                    raw_tag: InterfaceSectionTag::Dependencies.wire_value(),
                },
                cause: InterfaceMalformedCause::ValueMismatch {
                    field: InterfaceValidationField::SectionOffset,
                    expected: wire_length(InterfaceHeader::LENGTH) + 2,
                    actual: wire_length(InterfaceHeader::LENGTH),
                },
            })
        );

        let mut overflow = artifact(&[SectionFixture {
            tag: InterfaceSectionTag::Strings,
            record_count: 1,
            payload: b"aa",
        }]);

        let directory = overflow.len() - DirectoryEntry::LENGTH;

        write_u64(&mut overflow, directory + 7, u64::MAX);

        assert_eq!(
            ValidatedPackageInterface::try_new(overflow, policy()),
            Err(InterfaceValidationError::Malformed {
                context: InterfaceValidationContext::DirectoryEntry {
                    index: 0,
                    raw_tag: InterfaceSectionTag::Strings.wire_value(),
                },
                cause: InterfaceMalformedCause::RangeOverflow { offset: u64::MAX, length: 2 },
            })
        );
    }

    #[test]
    fn explicitly_optional_unknown_sections_are_validated_and_ignored() {
        let bytes = artifact(&[SectionFixture {
            tag: InterfaceSectionTag::SourceProvenance,
            record_count: 1,
            payload: b"future tooling data",
        }]);

        let content_hash = validate(bytes.clone()).header().content_hash();

        let extension = optional_extension(bytes.clone(), 99, InterfaceSectionCompatibility::Discardable);

        let interface = validate(extension.clone());

        assert_eq!(interface.header().content_hash(), content_hash);

        assert_eq!(
            interface
                .sections()
                .unwrap_or_else(|error| panic!("optional sections must remain skippable: {error:?}"))
                .len(),
            0
        );

        assert_eq!(interface.section(InterfaceSectionTag::SourceProvenance), Ok(None));

        let preserved = optional_extension(bytes.clone(), 99, InterfaceSectionCompatibility::PreserveOpaque);

        assert_eq!(validate(preserved).section_count(), 1);

        let future_provenance = optional_extension(
            bytes,
            InterfaceSectionTag::SourceProvenance.wire_value(),
            InterfaceSectionCompatibility::Discardable,
        );

        let interface = validate(future_provenance);

        assert_eq!(interface.section(InterfaceSectionTag::SourceProvenance), Ok(None));

        let mut required = extension;
        let directory = required.len() - DirectoryEntry::LENGTH;

        required[directory + 6] = 0;

        assert_eq!(
            ValidatedPackageInterface::try_new(required, policy()),
            Err(InterfaceValidationError::Malformed {
                context: InterfaceValidationContext::DirectoryEntry { index: 0, raw_tag: 99 },
                cause: InterfaceMalformedCause::InvalidDiscriminant {
                    field: InterfaceValidationField::SectionTag,
                    actual: 99,
                },
            })
        );
    }

    #[test]
    fn file_section_and_record_limits_are_enforced() {
        let bytes = artifact(&[SectionFixture {
            tag: InterfaceSectionTag::Strings,
            record_count: 3,
            payload: b"payload",
        }]);

        assert_limit_error(
            &bytes,
            InterfaceValidationLimits::default().with_file_size(wire_length(bytes.len()) - 1),
            InterfaceLimit::FileSize,
            wire_length(bytes.len()),
            wire_length(bytes.len()) - 1,
        );

        assert_limit_error(
            &bytes,
            InterfaceValidationLimits::default().with_section_count(0),
            InterfaceLimit::SectionCount,
            1,
            0,
        );

        assert_limit_error(
            &bytes,
            InterfaceValidationLimits::default().with_records_per_section(2),
            InterfaceLimit::RecordCount,
            3,
            2,
        );
    }

    #[test]
    fn content_identity_is_verified_without_decoding_sections() {
        let mut bytes = artifact(&[SectionFixture {
            tag: InterfaceSectionTag::Strings,
            record_count: 1,
            payload: b"payload",
        }]);

        bytes[InterfaceHeader::CONTENT_HASH_OFFSET] ^= 0xff;

        rewrite_artifact_hash(&mut bytes);

        let error = ValidatedPackageInterface::try_new(bytes, policy())
            .expect_err("corrupted content identity must fail validation");

        assert!(matches!(error, InterfaceValidationError::ContentHashMismatch { .. }));
    }

    #[test]
    fn sections_are_verified_once_when_they_are_requested() {
        let mut bytes = artifact(&[SectionFixture {
            tag: InterfaceSectionTag::Strings,
            record_count: 1,
            payload: b"payload",
        }]);

        let interface = validate(bytes.clone());

        assert!(interface.verified_sections[0].get().is_none());
        assert!(interface.section(InterfaceSectionTag::Strings).is_ok());
        assert_eq!(interface.verified_sections[0].get(), Some(&Ok(())));

        bytes[InterfaceHeader::LENGTH] ^= 0xff;

        let interface = validate(bytes);

        for _ in 0..2 {
            let error = interface
                .section(InterfaceSectionTag::Strings)
                .expect_err("changed section bytes must fail their content hash");

            assert!(matches!(
                error,
                InterfaceValidationError::SectionContentHashMismatch { section: InterfaceSectionTag::Strings, .. }
            ));
        }
    }

    #[test]
    fn every_byte_belongs_to_the_header_a_section_or_the_directory() {
        let bytes = artifact(&[SectionFixture {
            tag: InterfaceSectionTag::Strings,
            record_count: 1,
            payload: b"payload",
        }]);

        let directory = bytes.len() - DirectoryEntry::LENGTH;
        let mut gap = bytes.clone();

        write_u64(&mut gap, directory + 15, 6);

        assert_eq!(
            ValidatedPackageInterface::try_new(gap, policy()),
            Err(InterfaceValidationError::Malformed {
                context: InterfaceValidationContext::Directory,
                cause: InterfaceMalformedCause::ValueMismatch {
                    field: InterfaceValidationField::DirectoryOffset,
                    expected: wire_length(directory) - 1,
                    actual: wire_length(directory),
                },
            })
        );

        let mut trailing = bytes.clone();

        trailing.push(0);

        write_u64(&mut trailing, 24, wire_length(bytes.len()) + 1);

        assert_eq!(
            ValidatedPackageInterface::try_new(trailing, policy()),
            Err(InterfaceValidationError::Malformed {
                context: InterfaceValidationContext::Directory,
                cause: InterfaceMalformedCause::ValueMismatch {
                    field: InterfaceValidationField::DirectoryEnd,
                    expected: wire_length(bytes.len()) + 1,
                    actual: wire_length(bytes.len()),
                },
            })
        );
    }

    #[test]
    fn semantic_decoding_does_not_request_optional_provenance() {
        let bundle = package_interface_export_bundle();

        let mut sections = crate::surface::encode_surface(bundle.surface())
            .into_iter()
            .map(EncodedArtifactSection::from_surface)
            .chain(
                crate::semantic::encode_validated_semantics(bundle.semantics())
                    .into_iter()
                    .map(EncodedArtifactSection::from_semantic),
            )
            .collect::<Vec<_>>();

        let provenance = sections
            .iter_mut()
            .find(|section| section.tag() == InterfaceSectionTag::SourceProvenance)
            .unwrap_or_else(|| panic!("encoded semantics must contain provenance"));

        *provenance.payload_mut() = vec![0; 4096];

        sections.sort_by_key(EncodedArtifactSection::tag);

        let language_revision = bundle.language_revision();

        let bytes = assemble_sections(&sections, bundle.surface().identity().clone(), language_revision)
            .map(|artifact| artifact.bytes().to_vec())
            .unwrap_or_else(|error| panic!("test artifact must encode: {error:?}"));

        let interface = ValidatedPackageInterface::try_new(bytes, InterfaceValidationPolicy::new(language_revision))
            .unwrap_or_else(|error| panic!("valid test artifact was rejected: {error:?}"));

        let provenance = interface
            .directory
            .binary_search_by_key(&InterfaceSectionTag::SourceProvenance.wire_value(), |entry| entry.raw_tag)
            .unwrap_or_else(|_| panic!("provenance directory entry must exist"));

        let surface = interface
            .decode_identity_surface()
            .unwrap_or_else(|error| panic!("identity surface must decode: {error:?}"));

        interface
            .decode_semantics(&surface)
            .unwrap_or_else(|error| panic!("semantics must decode: {error:?}"));

        assert!(interface.verified_sections[provenance].get().is_none());

        assert!(
            interface.decode_source_provenance().is_err(),
            "source locations are decoded when a report asks for them"
        );
    }

    #[test]
    fn the_artifact_hash_covers_the_header_and_the_directory() {
        let bytes = artifact(&[SectionFixture {
            tag: InterfaceSectionTag::Strings,
            record_count: 1,
            payload: b"payload",
        }]);

        for offset in [
            InterfaceHeader::CONTENT_HASH_OFFSET,
            InterfaceHeader::ARTIFACT_HASH_OFFSET,
            bytes.len() - 1,
        ] {
            let mut corrupted = bytes.clone();

            corrupted[offset] ^= 0xff;

            let error = ValidatedPackageInterface::try_new(corrupted, policy())
                .expect_err("changed artifact identity must fail its exact hash");

            assert!(matches!(error, InterfaceValidationError::ArtifactHashMismatch { .. }));
        }
    }

    #[test]
    fn provenance_changes_preserve_content_hash_but_change_artifact_hash() {
        let first = validate(artifact(&[SectionFixture {
            tag: InterfaceSectionTag::SourceProvenance,
            record_count: 1,
            payload: b"first.bray",
        }]));

        let second = validate(artifact(&[SectionFixture {
            tag: InterfaceSectionTag::SourceProvenance,
            record_count: 1,
            payload: b"other.bray",
        }]));

        assert_eq!(first.header().content_hash(), second.header().content_hash());

        assert_ne!(first.header().artifact_hash(), second.header().artifact_hash());
    }

    #[test]
    fn validation_errors_convert_to_localized_structured_diagnostics() {
        let error = InterfaceValidationError::ResourceLimitExceeded {
            limit: InterfaceLimit::RecordCount,
            actual: 12,
            maximum: 10,
        };

        let diagnostic = error.into_diagnostic();

        assert_eq!(diagnostic.kind(), DiagnosticKind::InterfaceResourceLimitExceeded);

        assert_eq!(
            diagnostic.args(),
            &[DiagnosticArg::interface_validation_failure(
                DiagnosticInterfaceValidationFailure::ResourceLimitExceeded {
                    limit: DiagnosticInterfaceLimit::RecordCount,
                    actual: 12,
                    maximum: 10,
                }
            )]
        );

        assert_eq!(
            DiagnosticRenderer::english().render(&diagnostic).message(),
            "package interface requires record count of 12, but the configured maximum is 10"
        );

        let section = InterfaceValidationError::SectionContentHashMismatch {
            section: InterfaceSectionTag::Contracts,
            expected: [0; 32],
            actual: [1; 32],
        }
        .into_diagnostic();

        let expected = format!(
            "decoded package-interface contracts section declares content hash BLAKE3 {}, but its content has hash BLAKE3 {}",
            "00".repeat(32),
            "01".repeat(32),
        );

        assert_eq!(DiagnosticRenderer::english().render(&section).message(), expected);

        let unsupported_revision = unsupported_format_revision();

        let revision =
            InterfaceValidationError::UnsupportedFormatRevision { actual: unsupported_revision }.into_diagnostic();

        let expected = format!(
            "package interface uses format revision {}, but this compiler requires {}",
            unsupported_revision.raw(),
            CURRENT_FORMAT_REVISION.raw()
        );

        assert_eq!(DiagnosticRenderer::english().render(&revision).message(), expected);
    }

    #[test]
    fn validated_interfaces_are_send_and_sync() {
        fn assert_send_sync<T: Send + Sync>() {}

        assert_send_sync::<ValidatedPackageInterface>();
    }

    fn artifact(sections: &[SectionFixture<'_>]) -> Vec<u8> {
        let sections = sections
            .iter()
            .map(|section| EncodedArtifactSection::new(section.tag, section.record_count, section.payload.to_vec()))
            .collect::<Vec<_>>();

        assemble_sections(&sections, interface_identity(), LANGUAGE_REVISION)
            .map(|artifact| artifact.bytes().to_vec())
            .unwrap_or_else(|error| panic!("test artifact must encode: {error:?}"))
    }

    fn optional_extension(mut bytes: Vec<u8>, raw_tag: u32, compatibility: InterfaceSectionCompatibility) -> Vec<u8> {
        let directory = bytes.len() - DirectoryEntry::LENGTH;

        write_u32(&mut bytes, directory, raw_tag);
        write_u16(&mut bytes, directory + 4, u16::MAX);

        bytes[directory + 6] = compatibility.wire_value();

        rewrite_artifact_hash(&mut bytes);

        bytes
    }

    fn rewrite_artifact_hash(bytes: &mut [u8]) {
        let decoded =
            InterfaceHeader::decode(bytes).unwrap_or_else(|error| panic!("test header must decode: {error:?}"));

        let artifact_hash = compute_artifact_hash(bytes, offset_usize(decoded.header.directory_offset()));

        bytes[InterfaceHeader::ARTIFACT_HASH_OFFSET..InterfaceHeader::ARTIFACT_HASH_OFFSET + 32]
            .copy_from_slice(artifact_hash.as_bytes());
    }

    fn interface_identity() -> PackageInterfaceIdentity {
        let Some(package) = PackageIdentity::try_new("example.package") else {
            panic!("test package identity must be valid");
        };

        let Some(product) = InterfaceProductIdentity::try_new("library") else {
            panic!("test product identity must be valid");
        };

        PackageInterfaceIdentity::try_new(
            package,
            package_version(),
            product,
            InterfaceProductKind::Library,
            "public-v1",
        )
        .unwrap_or_else(|| panic!("test package-interface identity must be valid"))
    }

    fn validate(bytes: Vec<u8>) -> ValidatedPackageInterface {
        match ValidatedPackageInterface::try_new(bytes, policy()) {
            Ok(interface) => interface,
            Err(error) => panic!("valid test artifact was rejected: {error:?}"),
        }
    }

    const fn policy() -> InterfaceValidationPolicy {
        InterfaceValidationPolicy::new(LANGUAGE_REVISION)
    }

    fn unsupported_format_revision() -> crate::InterfaceFormatRevision {
        let raw = CURRENT_FORMAT_REVISION
            .raw()
            .checked_add(1)
            .unwrap_or_else(|| panic!("test format revision must have a successor"));

        crate::InterfaceFormatRevision::new(raw)
    }

    fn assert_mutation_error(bytes: &[u8], offset: usize, value: u8, expected: InterfaceValidationError) {
        let mut mutated = bytes.to_vec();

        mutated[offset] = value;

        assert_eq!(ValidatedPackageInterface::try_new(mutated, policy()), Err(expected));
    }

    fn assert_limit_error(
        bytes: &[u8],
        limits: InterfaceValidationLimits,
        limit: InterfaceLimit,
        actual: u64,
        maximum: u64,
    ) {
        assert_eq!(
            ValidatedPackageInterface::try_new(bytes, policy().with_limits(limits)),
            Err(InterfaceValidationError::ResourceLimitExceeded { limit, actual, maximum })
        );
    }

    fn write_u32(bytes: &mut [u8], offset: usize, value: u32) {
        bytes[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
    }

    fn write_u16(bytes: &mut [u8], offset: usize, value: u16) {
        bytes[offset..offset + 2].copy_from_slice(&value.to_le_bytes());
    }

    fn write_u64(bytes: &mut [u8], offset: usize, value: u64) {
        bytes[offset..offset + 8].copy_from_slice(&value.to_le_bytes());
    }

    fn wire_length(value: usize) -> u64 {
        match u64::try_from(value) {
            Ok(value) => value,
            Err(error) => panic!("test length must fit the wire format: {error:?}"),
        }
    }

    fn offset_usize(value: u64) -> usize {
        match usize::try_from(value) {
            Ok(value) => value,
            Err(error) => panic!("test offset must fit the host: {error:?}"),
        }
    }
}
