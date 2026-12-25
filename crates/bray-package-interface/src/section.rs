use crate::hash::InterfaceSectionContentHash;
use bray_base::{WireDecodeError, WireEncoder, WireReader};

/// Exact revision of one package-interface section's representation.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct InterfaceSectionRevision(u16);

impl InterfaceSectionRevision {
    /// Revision implemented by the current package-interface format.
    pub const CURRENT: Self = Self(1);

    /// Creates a section revision from its stable wire value.
    pub const fn new(raw: u16) -> Self {
        Self(raw)
    }

    /// Returns the stable wire value.
    pub const fn raw(self) -> u16 {
        self.0
    }
}

/// Compatibility behavior for one package-interface section.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
#[repr(u8)]
pub enum InterfaceSectionCompatibility {
    /// The section must be recognized and decoded successfully.
    Required = 0,
    /// An unknown non-semantic section may be omitted when rewriting the artifact.
    Discardable = 1,
    /// An unknown non-semantic section must be retained byte-for-byte when rewriting the artifact.
    PreserveOpaque = 2,
}

impl InterfaceSectionCompatibility {
    pub(crate) const fn from_wire_value(value: u8) -> Option<Self> {
        match value {
            0 => Some(Self::Required),
            1 => Some(Self::Discardable),
            2 => Some(Self::PreserveOpaque),
            _ => None,
        }
    }

    /// Returns the stable wire value.
    pub const fn wire_value(self) -> u8 {
        self as u8
    }

    pub(crate) const fn is_optional(self) -> bool {
        matches!(self, Self::Discardable | Self::PreserveOpaque)
    }
}

/// Stable tag for one package-interface section category.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum InterfaceSectionTag {
    /// Canonically ordered UTF-8 string table.
    Strings,
    /// Package and product metadata.
    PackageMetadata,
    /// Direct dependency references.
    Dependencies,
    /// Imported symbol identity skeleton.
    SymbolIdentities,
    /// Containment and typed relationships.
    Relationships,
    /// Exported lookup and re-export edges.
    ExportedLookup,
    /// Lazy symbol-record payload directory.
    SemanticRecordDirectory,
    /// Canonical semantic types.
    SemanticTypes,
    /// Constant values and checked const templates.
    Constants,
    /// Constraints, contracts, effects, capabilities, and dependency contracts.
    Contracts,
    /// Declaration-owned checked templates.
    DeclarationTemplates,
    /// Implementation and coherence records.
    Implementations,
    /// Target-property and ABI dependencies.
    TargetDependencies,
    /// Optional source provenance excluded from semantic identity.
    SourceProvenance,
    /// Source-independent declaration signature and default-template semantics.
    DeclarationSemantics,
}

impl InterfaceSectionTag {
    /// Every section category implemented by the current exact format revision.
    pub const ALL: [Self; 15] = [
        Self::Strings,
        Self::PackageMetadata,
        Self::Dependencies,
        Self::SymbolIdentities,
        Self::Relationships,
        Self::ExportedLookup,
        Self::SemanticRecordDirectory,
        Self::SemanticTypes,
        Self::Constants,
        Self::Contracts,
        Self::DeclarationTemplates,
        Self::Implementations,
        Self::TargetDependencies,
        Self::SourceProvenance,
        Self::DeclarationSemantics,
    ];

    pub(crate) const fn from_wire_value(value: u32) -> Option<Self> {
        match value {
            1 => Some(Self::Strings),
            2 => Some(Self::PackageMetadata),
            3 => Some(Self::Dependencies),
            4 => Some(Self::SymbolIdentities),
            5 => Some(Self::Relationships),
            6 => Some(Self::ExportedLookup),
            7 => Some(Self::SemanticRecordDirectory),
            8 => Some(Self::SemanticTypes),
            9 => Some(Self::Constants),
            10 => Some(Self::Contracts),
            11 => Some(Self::DeclarationTemplates),
            12 => Some(Self::Implementations),
            13 => Some(Self::TargetDependencies),
            14 => Some(Self::SourceProvenance),
            15 => Some(Self::DeclarationSemantics),
            _ => None,
        }
    }

    /// Returns the stable wire tag.
    pub const fn wire_value(self) -> u32 {
        match self {
            Self::Strings => 1,
            Self::PackageMetadata => 2,
            Self::Dependencies => 3,
            Self::SymbolIdentities => 4,
            Self::Relationships => 5,
            Self::ExportedLookup => 6,
            Self::SemanticRecordDirectory => 7,
            Self::SemanticTypes => 8,
            Self::Constants => 9,
            Self::Contracts => 10,
            Self::DeclarationTemplates => 11,
            Self::Implementations => 12,
            Self::TargetDependencies => 13,
            Self::SourceProvenance => 14,
            Self::DeclarationSemantics => 15,
        }
    }

    /// Returns the stable machine-readable section name.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Strings => "strings",
            Self::PackageMetadata => "package_metadata",
            Self::Dependencies => "dependencies",
            Self::SymbolIdentities => "symbol_identities",
            Self::Relationships => "relationships",
            Self::ExportedLookup => "exported_lookup",
            Self::SemanticRecordDirectory => "semantic_record_directory",
            Self::SemanticTypes => "semantic_types",
            Self::Constants => "constants",
            Self::Contracts => "contracts",
            Self::DeclarationTemplates => "declaration_templates",
            Self::Implementations => "implementations",
            Self::TargetDependencies => "target_dependencies",
            Self::SourceProvenance => "source_provenance",
            Self::DeclarationSemantics => "declaration_semantics",
        }
    }

    /// Resolves one exact machine-readable section name.
    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|section| section.as_str() == name)
    }

    pub(crate) const fn is_optional(self) -> bool {
        matches!(self, Self::SourceProvenance)
    }

    pub(crate) const fn contributes_to_content_hash(self) -> bool {
        !matches!(self, Self::SourceProvenance)
    }

    pub(crate) const fn compatibility(self) -> InterfaceSectionCompatibility {
        match self {
            Self::SourceProvenance => InterfaceSectionCompatibility::Discardable,
            _ => InterfaceSectionCompatibility::Required,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub(crate) struct DirectoryEntry {
    pub(crate) raw_tag: u32,
    pub(crate) section_revision: InterfaceSectionRevision,
    pub(crate) raw_compatibility: u8,
    pub(crate) offset: u64,
    pub(crate) length: u64,
    pub(crate) record_count: u64,
    pub(crate) content_hash: InterfaceSectionContentHash,
}

impl DirectoryEntry {
    pub(crate) const LENGTH: usize = 63;
    pub(crate) const WIRE_LENGTH: u64 = 63;

    pub(crate) const fn new(
        tag: InterfaceSectionTag,
        offset: u64,
        length: u64,
        record_count: u64,
        content_hash: InterfaceSectionContentHash,
    ) -> Self {
        Self {
            raw_tag: tag.wire_value(),
            section_revision: InterfaceSectionRevision::CURRENT,
            raw_compatibility: tag.compatibility().wire_value(),
            offset,
            length,
            record_count,
            content_hash,
        }
    }

    pub(crate) fn decode(bytes: &[u8; Self::LENGTH]) -> Result<Self, WireDecodeError> {
        let mut reader = WireReader::new(bytes);

        Ok(Self {
            raw_tag: reader.read_u32()?,
            section_revision: InterfaceSectionRevision::new(reader.read_u16()?),
            raw_compatibility: reader.read_u8()?,
            offset: reader.read_u64()?,
            length: reader.read_u64()?,
            record_count: reader.read_u64()?,
            content_hash: InterfaceSectionContentHash::from_bytes(reader.read_array::<32>()?),
        })
    }

    pub(crate) fn encode(&self, encoder: &mut WireEncoder) {
        encoder.write_u32(self.raw_tag);
        encoder.write_u16(self.section_revision.raw());
        encoder.write_u8(self.raw_compatibility);
        encoder.write_u64(self.offset);
        encoder.write_u64(self.length);
        encoder.write_u64(self.record_count);
        encoder.write_bytes(self.content_hash.as_bytes());
    }

    pub(crate) const fn tag(self) -> Option<InterfaceSectionTag> {
        let Some(tag) = InterfaceSectionTag::from_wire_value(self.raw_tag) else {
            return None;
        };

        if self.section_revision.raw() != InterfaceSectionRevision::CURRENT.raw()
            || self.raw_compatibility != tag.compatibility().wire_value()
        {
            return None;
        }

        Some(tag)
    }

    pub(crate) fn payload(self, bytes: &[u8]) -> &[u8] {
        let start = usize::try_from(self.offset).expect("the directory of a loaded interface is in bounds");
        let length = usize::try_from(self.length).expect("the directory of a loaded interface is in bounds");

        &bytes[start..start + length]
    }
}

/// Read-only view of one structurally validated package-interface section.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct ValidatedInterfaceSection<'bytes> {
    tag: InterfaceSectionTag,
    revision: InterfaceSectionRevision,
    record_count: u64,
    bytes: &'bytes [u8],
}

impl<'bytes> ValidatedInterfaceSection<'bytes> {
    pub(crate) const fn new(entry: DirectoryEntry, tag: InterfaceSectionTag, bytes: &'bytes [u8]) -> Self {
        Self {
            tag,
            revision: entry.section_revision,
            record_count: entry.record_count,
            bytes,
        }
    }

    #[cfg(test)]
    pub(crate) const fn for_test(tag: InterfaceSectionTag, record_count: u64, bytes: &'bytes [u8]) -> Self {
        Self {
            tag,
            revision: InterfaceSectionRevision::CURRENT,
            record_count,
            bytes,
        }
    }

    /// Returns the section category.
    pub const fn tag(self) -> InterfaceSectionTag {
        self.tag
    }

    /// Returns the exact representation revision.
    pub const fn revision(self) -> InterfaceSectionRevision {
        self.revision
    }

    /// Returns the validated record count declared by the section.
    pub const fn record_count(self) -> u64 {
        self.record_count
    }

    /// Returns the immutable length-delimited section payload.
    pub const fn bytes(self) -> &'bytes [u8] {
        self.bytes
    }
}

#[cfg(test)]
mod tests {
    use super::InterfaceSectionTag;

    #[test]
    fn section_tags_round_trip_exact_wire_values() {
        for value in 1..=15 {
            let Some(tag) = InterfaceSectionTag::from_wire_value(value) else {
                panic!("known section tag was rejected: {value}");
            };

            assert_eq!(tag.wire_value(), value);
        }

        assert_eq!(InterfaceSectionTag::from_wire_value(0), None);
        assert_eq!(InterfaceSectionTag::from_wire_value(16), None);
    }

    #[test]
    fn section_names_round_trip_in_canonical_order() {
        for section in InterfaceSectionTag::ALL {
            assert_eq!(InterfaceSectionTag::from_name(section.as_str()), Some(section));
        }

        assert_eq!(InterfaceSectionTag::from_name("unknown"), None);
    }

    #[test]
    fn provenance_is_excluded_from_semantic_content() {
        assert!(!InterfaceSectionTag::SourceProvenance.contributes_to_content_hash());
        assert!(InterfaceSectionTag::SymbolIdentities.contributes_to_content_hash());
    }
}
