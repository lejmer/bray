use super::context::DiagnosticInterfaceValidationContext;
use super::identity::{DiagnosticInterfaceDependency, DiagnosticPackageInterfaceIdentity};
use super::inventory::{DiagnosticInterfaceLimit, DiagnosticInterfaceSection};
use super::native_artifact::DiagnosticNativeArtifactCause;
use super::problem::DiagnosticInterfaceSymbolGraphProblem;
use super::template::DiagnosticExecutableTemplateField;
use crate::DiagnosticArtifactDigest;

macro_rules! define_interface_validation_fields {
    ($($variant:ident => $key:literal, $documentation:literal;)+) => {
        /// Package-interface field associated with a structural validation failure.
        #[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
        pub enum DiagnosticInterfaceValidationField {
            $(#[doc = $documentation] $variant,)+
            /// Field of an imported executable template.
            ExecutableTemplate(DiagnosticExecutableTemplateField),
        }

        impl DiagnosticInterfaceValidationField {
            /// Every field of the package-interface format itself. Executable template fields are listed by
            /// `DiagnosticExecutableTemplateField::ALL`.
            pub const INTERFACE_FIELDS: &'static [Self] = &[$(Self::$variant,)+];

            /// Returns the stable machine key for this field category.
            pub const fn as_str(self) -> &'static str {
                match self {
                    $(Self::$variant => $key,)+
                    Self::ExecutableTemplate(field) => field.as_str(),
                }
            }
        }
    };
}

define_interface_validation_fields! {
    Magic => "magic", "File magic.";
    FormatRevision => "format_revision", "Wire-format revision.";
    LanguageRevision => "language_revision", "Language semantic revision.";
    ByteOrderMarker => "byte_order_marker", "Byte-order marker.";
    RequiredFlags => "required_flags", "Required compatibility flags.";
    DeclaredFileLength => "declared_file_length", "Declared complete file length.";
    DirectoryOffset => "directory_offset", "Section-directory offset.";
    DirectoryEnd => "directory_end", "End offset of the implementation directory.";
    DirectoryLength => "directory_length", "Section-directory length.";
    ContentHash => "content_hash", "Semantic content hash.";
    ArtifactHash => "artifact_hash", "Exact artifact hash.";
    SectionTag => "section_tag", "Section tag.";
    SectionRevision => "section_revision", "Section revision.";
    SectionCompatibility => "section_compatibility", "Section compatibility policy.";
    SectionEncoding => "section_encoding", "Section payload encoding.";
    SectionOffset => "section_offset", "Section payload offset.";
    EncodedLength => "encoded_length", "Encoded byte length.";
    DecodedLength => "decoded_length", "Decoded byte length.";
    RecordCount => "record_count", "Declared record count.";
    RecordOffset => "record_offset", "Record byte offset.";
    RecordLength => "record_length", "Record byte length.";
    RecordPayload => "record_payload", "Record payload.";
    String => "string", "UTF-8 string value.";
    StringIndex => "string_index", "String-table index.";
    PackageName => "package_name", "Package name.";
    PackageVersion => "package_version", "Package version.";
    ProductName => "product_name", "Product name.";
    SymbolName => "symbol_name", "Symbol name.";
    SymbolKind => "symbol_kind", "Symbol category.";
    Visibility => "visibility", "Declaration or lookup-path accessibility.";
    Container => "container", "Containing declaration or container.";
    Owner => "owner", "Owning record or declaration.";
    Subject => "subject", "Subject record or declaration.";
    Role => "role", "Semantic role.";
    Ordinal => "ordinal", "Owner-relative ordinal.";
    Dependency => "dependency", "Dependency identity or slot.";
    Reference => "reference", "Cross-record reference.";
    Index => "index", "Generic table index.";
    Declaration => "declaration", "Declaration identity.";
    Parameter => "parameter", "Callable parameter.";
    Argument => "argument", "Generic or callable argument.";
    Type => "type", "Semantic type.";
    Constant => "constant", "Constant value or term.";
    Template => "template", "Checked template.";
    SchemaRevision => "schema_revision", "Nested schema or payload revision.";
    Identity => "identity", "Stable semantic identity.";
    Hash => "hash", "Stored digest.";
    RuntimeRequirements => "runtime_requirements", "Runtime-requirements contract.";
    Configuration => "configuration", "Implementation configuration.";
    TargetProperty => "target_property", "Target property.";
    EntryOffset => "entry_offset", "Implementation entry offset.";
    EntryLength => "entry_length", "Implementation entry length.";
    EntryEncoding => "entry_encoding", "Implementation entry encoding.";
    EntryKind => "entry_kind", "Implementation entry category.";
    Ordering => "ordering", "Stable ordering contract.";
    ReservedBytes => "reserved_bytes", "Reserved bytes that must be zero.";
    PayloadDiscriminator => "payload_discriminator", "Discriminator that selects an implementation payload within its owner.";
    PayloadDiscriminatorPadding => "payload_discriminator_padding", "Zero padding after the used part of a payload discriminator.";
    FamilySize => "family_size", "Number of payloads in an executable template family.";
    PlatformService => "platform_service", "Platform service that an implementation payload provides.";
    ModulePath => "module_path", "Module path of an external symbol key.";
    SymbolReferenceShape => "symbol_reference_shape", "Shape tag of a symbol reference.";
    ConstantTerm => "constant_term", "Constant term table slot.";
    ConstantValue => "constant_value", "Constant value table slot.";
    Substitution => "substitution", "Generic substitution table slot.";
    CallableInstance => "callable_instance", "Callable instance table slot.";
    TraitApplication => "trait_application", "Trait application table slot.";
    DependencyContract => "dependency_contract", "Dependency contract table slot.";
    ImplementationInstance => "implementation_instance", "Implementation instance table slot.";
    TemplateInput => "template_input", "Input slot of a declaration template.";
    TemplateTemporary => "template_temporary", "Temporary slot of a declaration template.";
    TemplateNode => "template_node", "Node slot of a declaration template.";
    SymbolKeyShape => "symbol_key_shape", "Shape tag of a symbol key component.";
    DeclarationIdentityShape => "declaration_identity_shape", "Shape tag of a declaration identity.";
    SemanticDirectoryEntry => "semantic_directory_entry", "Entry of the semantic record directory.";
    SemanticRecordKind => "semantic_record_kind", "Kind tag of a semantic record directory entry.";
    SemanticValueVariant => "semantic_value_variant", "Variant tag of a semantic value outside any named family.";
    RuntimeCapability => "runtime_capability", "Runtime capability tag.";
    ExecutionLaneRequirement => "execution_lane_requirement", "Execution lane requirement tag.";
    RelationshipKind => "relationship_kind", "Kind tag of a symbol relationship.";
    RelationshipMutation => "relationship_mutation", "Mutation flag of a symbol relationship.";
    ProductKind => "product_kind", "Kind tag of a product.";
    CompilerKnownReference => "compiler_known_reference", "Key of a compiler-known symbol reference.";
    RuntimeKind => "runtime_kind", "Runtime selection tag.";
    TargetPropertyValueKind => "target_property_value_kind", "Value kind tag of a target property.";
    TargetPropertyBoolean => "target_property_boolean", "Boolean value of a target property.";
    Architecture => "architecture", "Target architecture tag.";
    ObjectFormat => "object_format", "Target object format tag.";
    Endianness => "endianness", "Target endianness tag.";
    FrameAbi => "frame_abi", "Frame calling convention tag.";
    SpecializationArgumentKind => "specialization_argument_kind", "Kind tag of an implementation specialization argument.";
    OptimizationLevel => "optimization_level", "Producer optimization level tag.";
    SizePreference => "size_preference", "Producer size preference tag.";
    DebugInformation => "debug_information", "Producer debug information mode tag.";
    Reproducibility => "reproducibility", "Producer reproducibility level tag.";
    RuntimeObservations => "runtime_observations", "Producer runtime observation mode tag.";
    NativeDirection => "native_direction", "Direction tag of a native boundary.";
    NativeBoundaryKind => "native_boundary_kind", "Kind tag of a native boundary.";
    NativeSymbolIdentity => "native_symbol_identity", "Identity shape tag of a native symbol.";
    NativeSymbolVersion => "native_symbol_version", "Version presence tag of a native symbol.";
    NativeSymbolBinding => "native_symbol_binding", "Binding tag of a native symbol.";
    NativeSymbolPresence => "native_symbol_presence", "Presence tag of a native symbol.";
    NativeLinkKind => "native_link_kind", "Kind tag of a native link request.";
    IdentityPayload => "identity_payload", "Identity payload entry of an implementation artifact.";
    TargetIdentity => "target_identity", "Target identity of a runtime requirement.";
    PanicAbi => "panic_abi", "Panic calling convention of a runtime requirement.";
    CoherenceIndex => "coherence_index", "Coherence record index listed by an implementation.";
    RuntimeIdentity => "runtime_identity", "Runtime identity named by an implementation configuration.";
    PublicSurface => "public_surface", "Public surface identity of a package interface.";
    NativeLinkName => "native_link_name", "Library name of a native link requirement.";
    PointerWidth => "pointer_width", "Pointer width of a target machine, in bits.";
    PointerAlignment => "pointer_alignment", "Pointer alignment of a target machine, in bytes.";
    StackAlignment => "stack_alignment", "Stack alignment of a target machine, in bytes.";
    InnerIterations => "inner_iterations", "Inner iteration count of a performance observation interval.";
    ProtectedFrame => "protected_frame", "Protected asynchronous frame identity.";
    RuntimeAbiVersion => "runtime_abi_version", "Runtime ABI version.";
    ProvenanceRange => "provenance_range", "Source range of a provenance record.";
    Value => "value", "Generic structural value.";
}

/// Integer representation that rejected an interface value.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum DiagnosticInterfaceIntegerTarget {
    /// Unsigned 16-bit value.
    U16,
    /// Unsigned 32-bit value.
    U32,
    /// Unsigned 64-bit value.
    U64,
    /// Host-sized allocation or slice value.
    Usize,
}

impl DiagnosticInterfaceIntegerTarget {
    /// Returns the stable machine key for this integer representation.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::U16 => "u16",
            Self::U32 => "u32",
            Self::U64 => "u64",
            Self::Usize => "usize",
        }
    }
}

/// Exact invalid UTF-8 condition retained by interface validation.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum DiagnosticInterfaceUtf8Failure {
    /// An invalid byte sequence was encountered.
    InvalidSequence {
        /// Length of the invalid byte sequence when known.
        error_length: Option<u64>,
    },
    /// Input ended within an otherwise valid UTF-8 sequence.
    IncompleteSequence,
}

impl DiagnosticInterfaceUtf8Failure {
    /// Returns the stable machine key for this UTF-8 failure.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::InvalidSequence { .. } => "invalid_sequence",
            Self::IncompleteSequence => "incomplete_sequence",
        }
    }
}

/// Exact malformed structural contract retained by interface validation.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum DiagnosticInterfaceMalformedCause {
    /// A required value was absent.
    Missing {
        /// Missing field.
        field: DiagnosticInterfaceValidationField,
    },
    /// A required section is absent from the artifact. The context names the section.
    SectionMissing,
    /// A required value was absent for one indexed entry.
    MissingAt {
        /// Missing field.
        field: DiagnosticInterfaceValidationField,
        /// Entry that lacks the value.
        index: u64,
    },
    /// A value failed its domain or shape contract.
    InvalidValue {
        /// Invalid field.
        field: DiagnosticInterfaceValidationField,
    },
    /// The value of one indexed entry failed its shape contract.
    InvalidValueAt {
        /// Invalid field.
        field: DiagnosticInterfaceValidationField,
        /// Entry that holds the invalid value.
        index: u64,
    },
    /// A closed wire discriminant was unknown.
    InvalidDiscriminant {
        /// Field containing the discriminant.
        field: DiagnosticInterfaceValidationField,
        /// Unknown discriminant value.
        actual: u64,
    },
    /// A declared count disagreed with retained values.
    CountMismatch {
        /// Counted field.
        field: DiagnosticInterfaceValidationField,
        /// Required count.
        expected: u64,
        /// Retained count.
        actual: u64,
    },
    /// A reference addressed a missing table slot.
    InvalidReference {
        /// Reference field.
        field: DiagnosticInterfaceValidationField,
        /// Requested index.
        index: u64,
        /// Number of available entries.
        available: u64,
    },
    /// A reference addressed a slot that its owner did not declare.
    UndeclaredReference {
        /// Reference field.
        field: DiagnosticInterfaceValidationField,
        /// Undeclared index.
        index: u64,
    },
    /// A value appeared where its container never carries that kind of value.
    Unsupported {
        /// Unsupported field.
        field: DiagnosticInterfaceValidationField,
    },
    /// Values violated strict ordering.
    OrderingViolation {
        /// Ordered field.
        field: DiagnosticInterfaceValidationField,
        /// Previous value.
        previous: u64,
        /// Later out-of-order value.
        actual: u64,
    },
    /// An entry broke the required strict ordering of a value that has no number.
    OrderingViolationAt {
        /// Ordered field.
        field: DiagnosticInterfaceValidationField,
        /// Index of the out-of-order entry.
        index: u64,
    },
    /// An entry repeated a unique value that has no number.
    DuplicateAt {
        /// Repeated field.
        field: DiagnosticInterfaceValidationField,
        /// Index of the repeating entry.
        index: u64,
    },
    /// A unique value or slot appeared more than once.
    Duplicate {
        /// Duplicated field.
        field: DiagnosticInterfaceValidationField,
        /// Duplicate index or value.
        index: u64,
    },
    /// A supposedly acyclic record graph contains a cycle.
    Cycle {
        /// Cyclic field.
        field: DiagnosticInterfaceValidationField,
        /// Record at which the cycle was observed.
        index: u64,
    },
    /// A numeric value cannot fit its required representation.
    NumericOverflow {
        /// Overflowing field.
        field: DiagnosticInterfaceValidationField,
        /// Rejected value.
        value: u64,
        /// Required integer representation.
        target: DiagnosticInterfaceIntegerTarget,
    },
    /// A byte range overflowed its representation.
    RangeOverflow {
        /// Range offset.
        offset: u64,
        /// Range length.
        length: u64,
    },
    /// A structural value disagreed with its required value.
    ValueMismatch {
        /// Mismatched field.
        field: DiagnosticInterfaceValidationField,
        /// Required value.
        expected: u64,
        /// Retained value.
        actual: u64,
    },
    /// A value violates its required byte alignment.
    InvalidAlignment {
        /// Misaligned field.
        field: DiagnosticInterfaceValidationField,
        /// Misaligned value.
        value: u64,
        /// Required alignment.
        alignment: u64,
    },
    /// Two independently declared byte ranges overlap.
    RangeOverlap {
        /// First range offset.
        offset: u64,
        /// First range length.
        length: u64,
        /// Conflicting range offset.
        conflicting_offset: u64,
        /// Conflicting range length.
        conflicting_length: u64,
    },
    /// A declared length disagreed with the retained value.
    LengthMismatch {
        /// Length-bearing field.
        field: DiagnosticInterfaceValidationField,
        /// Declared length.
        expected: u64,
        /// Retained length.
        actual: u64,
    },
    /// Decoded plain data is not a valid semantic value.
    InvalidSemanticValue {
        /// Field that holds the value.
        field: DiagnosticInterfaceValidationField,
        /// Exact defect of the value.
        defect: crate::DiagnosticSemanticValueDefect,
    },
    /// Decoded package-interface contracts broke a semantic rule.
    SemanticRule {
        /// Broken rule.
        rule: super::DiagnosticInterfaceSemanticRule,
        /// Local entity that the violation concerns.
        subject: Option<super::DiagnosticInterfaceSemanticSubject>,
    },
    /// Decoded package-interface declaration records broke a rule.
    DeclarationRule {
        /// Broken rule.
        rule: super::DiagnosticInterfaceDeclarationRule,
        /// Local entity that the violation concerns.
        subject: Option<super::DiagnosticInterfaceSemanticSubject>,
    },
    /// Decoded package-interface checked templates broke a rule.
    TemplateRule {
        /// Broken rule.
        rule: super::DiagnosticInterfaceTemplateRule,
        /// Local entity that the violation concerns.
        subject: Option<super::DiagnosticInterfaceSemanticSubject>,
    },
    /// A target property holds a value of another kind than the property takes.
    TargetPropertyValueKind {
        /// Language-defined path of the property.
        property: &'static str,
        /// Value kind the property takes.
        expected: crate::DiagnosticTargetPredicateValueKind,
        /// Value kind the artifact holds.
        actual: crate::DiagnosticTargetPredicateValueKind,
    },
    /// A decoded executable template payload broke a rule.
    ExecutableTemplateRule {
        /// Broken rule.
        rule: super::DiagnosticExecutableTemplateRule,
        /// Entity that the violation concerns.
        subject: Option<super::DiagnosticInterfaceSemanticSubject>,
    },
    /// A decoded executable template body broke a structural rule.
    UnitRule {
        /// Broken rule.
        rule: crate::DiagnosticMirValidationRule,
        /// Part of the body whose check found the violation.
        site: crate::DiagnosticMirValidationSite,
        /// Referenced entity that the violation concerns, when it differs from the site.
        subject: Option<crate::DiagnosticMirValidationSubject>,
    },
}

impl DiagnosticInterfaceMalformedCause {
    /// Returns the stable machine key for this malformed contract.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Missing { .. } => "missing",
            Self::SectionMissing => "section_missing",
            Self::MissingAt { .. } => "missing_at",
            Self::InvalidValue { .. } => "invalid_value",
            Self::InvalidValueAt { .. } => "invalid_value_at",
            Self::InvalidDiscriminant { .. } => "invalid_discriminant",
            Self::CountMismatch { .. } => "count_mismatch",
            Self::InvalidReference { .. } => "invalid_reference",
            Self::UndeclaredReference { .. } => "undeclared_reference",
            Self::Unsupported { .. } => "unsupported",
            Self::OrderingViolation { .. } => "ordering_violation",
            Self::OrderingViolationAt { .. } => "ordering_violation_at",
            Self::DuplicateAt { .. } => "duplicate_at",
            Self::Duplicate { .. } => "duplicate",
            Self::Cycle { .. } => "cycle",
            Self::NumericOverflow { .. } => "numeric_overflow",
            Self::RangeOverflow { .. } => "range_overflow",
            Self::RangeOverlap { .. } => "range_overlap",
            Self::ValueMismatch { .. } => "value_mismatch",
            Self::InvalidAlignment { .. } => "invalid_alignment",
            Self::LengthMismatch { .. } => "length_mismatch",
            Self::InvalidSemanticValue { .. } => "invalid_semantic_value",
            Self::SemanticRule { .. } => "semantic_rule",
            Self::DeclarationRule { .. } => "declaration_rule",
            Self::TemplateRule { .. } => "template_rule",
            Self::TargetPropertyValueKind { .. } => "target_property_value_kind",
            Self::ExecutableTemplateRule { .. } => "executable_template_rule",
            Self::UnitRule { .. } => "unit_rule",
        }
    }
}

/// Exact compression or framing failure retained by interface validation.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum DiagnosticInterfaceCompressionFailure {
    /// Section compression failed with a zstd error code.
    Encoding {
        /// The zstd error code.
        code: u64,
    },
    /// Frame-length inspection failed with a zstd error code.
    FrameLength {
        /// The zstd error code.
        code: u64,
    },
    /// Frame length disagreed with retained bytes.
    FrameLengthMismatch {
        /// Declared length.
        expected: u64,
        /// Retained length.
        actual: u64,
    },
    /// Frame content-size inspection failed.
    ContentSize,
    /// Declared decoded size disagreed with the frame.
    ContentSizeMismatch {
        /// Declared size.
        expected: u64,
        /// Frame size when present.
        actual: Option<u64>,
    },
    /// Required frame-header byte was absent.
    MissingHeaderByte {
        /// Missing byte offset.
        offset: u64,
    },
    /// Frame-header flags violate the encoding contract.
    InvalidHeaderFlags {
        /// Frame descriptor byte.
        descriptor: u8,
    },
    /// Frame window arithmetic overflowed.
    WindowSizeOverflow {
        /// Frame descriptor byte.
        descriptor: u8,
    },
    /// Frame window exceeds the validation ceiling.
    WindowSizeExceeded {
        /// Declared window size.
        actual: u64,
        /// Configured maximum.
        maximum: u64,
    },
    /// Section decompression failed with a zstd error code.
    Decoding {
        /// The zstd error code.
        code: u64,
    },
    /// Decoded bytes disagree with the committed length.
    DecodedLengthMismatch {
        /// Committed length.
        expected: u64,
        /// Decoded length.
        actual: u64,
    },
}

impl DiagnosticInterfaceCompressionFailure {
    /// Returns the stable machine key for this compression failure.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Encoding { .. } => "encoding",
            Self::FrameLength { .. } => "frame_length",
            Self::FrameLengthMismatch { .. } => "frame_length_mismatch",
            Self::ContentSize => "content_size",
            Self::ContentSizeMismatch { .. } => "content_size_mismatch",
            Self::MissingHeaderByte { .. } => "missing_header_byte",
            Self::InvalidHeaderFlags { .. } => "invalid_header_flags",
            Self::WindowSizeOverflow { .. } => "window_size_overflow",
            Self::WindowSizeExceeded { .. } => "window_size_exceeded",
            Self::Decoding { .. } => "decoding",
            Self::DecodedLengthMismatch { .. } => "decoded_length_mismatch",
        }
    }
}

/// Exact locale-neutral package-interface validation failure.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum DiagnosticInterfaceValidationFailure {
    /// File magic differs from the package-interface identity.
    InvalidMagic {
        /// Bytes found at the file-magic position.
        actual: [u8; 8],
    },
    /// Wire-format revision is unsupported.
    UnsupportedFormatRevision {
        /// Format revision required by this compiler.
        expected: u64,
        /// Format revision declared by the artifact.
        actual: u64,
    },
    /// Language semantic revision is unsupported.
    UnsupportedLanguageRevision {
        /// Language revision required by the validation policy.
        expected: u64,
        /// Language revision declared by the artifact.
        actual: u64,
    },
    /// Byte-order marker is unsupported.
    UnsupportedByteOrder {
        /// Required byte-order marker.
        expected: u32,
        /// Byte-order marker declared by the artifact.
        actual: u32,
    },
    /// Required compatibility flags are unsupported.
    UnsupportedRequiredFlags {
        /// Required compatibility flags declared by the artifact.
        actual: u64,
    },
    /// Input ended before a field was complete.
    Truncated {
        /// Region being decoded.
        context: DiagnosticInterfaceValidationContext,
        /// Field whose bytes are incomplete.
        field: DiagnosticInterfaceValidationField,
        /// Byte offset relative to the region.
        offset: u64,
        /// Number of bytes required by the field.
        expected_length: u64,
        /// Number of bytes available at the offset.
        actual_length: u64,
    },
    /// Bytes remained after an exact payload was consumed.
    TrailingBytes {
        /// Region being decoded.
        context: DiagnosticInterfaceValidationContext,
        /// Offset of the first trailing byte.
        offset: u64,
        /// Number of trailing bytes.
        count: u64,
    },
    /// A structural contract failed.
    Malformed {
        /// Region whose structural contract failed.
        context: DiagnosticInterfaceValidationContext,
        /// Exact violated contract.
        cause: DiagnosticInterfaceMalformedCause,
    },
    /// A string contains invalid UTF-8.
    InvalidUtf8 {
        /// Region containing the string.
        context: DiagnosticInterfaceValidationContext,
        /// String field being decoded.
        field: DiagnosticInterfaceValidationField,
        /// Byte offset of the invalid sequence.
        offset: u64,
        /// Number of bytes in the string range.
        length: u64,
        /// Exact UTF-8 failure.
        cause: DiagnosticInterfaceUtf8Failure,
    },
    /// Compression or framing failed.
    Compression {
        /// Compressed region being processed.
        context: DiagnosticInterfaceValidationContext,
        /// Exact compression or framing failure.
        cause: DiagnosticInterfaceCompressionFailure,
    },
    /// A digest could not be computed from invalid retained bytes.
    DigestUnavailable {
        /// Region whose digest was requested.
        context: DiagnosticInterfaceValidationContext,
        /// Digest field being computed.
        field: DiagnosticInterfaceValidationField,
    },
    /// A bounded allocation required by validation was unavailable.
    AllocationUnavailable {
        /// Region requiring the allocation.
        context: DiagnosticInterfaceValidationContext,
        /// Field requiring allocated storage.
        field: DiagnosticInterfaceValidationField,
        /// Requested byte count.
        requested: u64,
    },
    /// Surface reconstruction failed.
    SurfaceBuild {
        /// Exact declaration-surface construction failure.
        cause: Box<DiagnosticInterfaceSymbolGraphProblem>,
    },
    /// Exact artifact hash does not match retained bytes.
    ArtifactHashMismatch {
        /// Hash declared by the artifact.
        expected: DiagnosticArtifactDigest,
        /// Hash computed from retained bytes.
        actual: DiagnosticArtifactDigest,
    },
    /// Runtime requirements identity does not match the retained runtime requirements.
    RuntimeRequirementsIdentityMismatch {
        /// Identity declared by the artifact.
        expected: DiagnosticArtifactDigest,
        /// Identity computed from the retained runtime requirements.
        actual: DiagnosticArtifactDigest,
    },
    /// Semantic content hash does not match retained section identities.
    ContentHashMismatch {
        /// Content hash declared by the artifact.
        expected: DiagnosticArtifactDigest,
        /// Hash computed from retained section identities.
        actual: DiagnosticArtifactDigest,
    },
    /// An implementation payload checksum does not match its encoded bytes.
    PayloadChecksumMismatch {
        /// Implementation payload entry whose bytes failed validation.
        context: DiagnosticInterfaceValidationContext,
        /// Checksum declared by the implementation directory.
        expected: DiagnosticArtifactDigest,
        /// Checksum computed from the encoded payload bytes.
        actual: DiagnosticArtifactDigest,
    },
    /// An implementation payload content hash does not match its decoded content.
    PayloadContentHashMismatch {
        /// Implementation payload entry whose decoded content failed validation.
        context: DiagnosticInterfaceValidationContext,
        /// Content hash declared by the implementation directory.
        expected: DiagnosticArtifactDigest,
        /// Hash computed from the decoded payload content.
        actual: DiagnosticArtifactDigest,
    },
    /// A pre-specialized payload key does not match its encoded specialization.
    SpecializationKeyMismatch {
        /// Specialization key declared by the implementation directory.
        expected: [u8; 32],
        /// Specialization key reconstructed from the payload.
        actual: [u8; 32],
    },
    /// An implementation artifact targets a different configuration.
    ImplementationConfigurationMismatch {
        /// Configuration digest required by the consumer.
        expected: [u8; 32],
        /// Configuration digest declared by the implementation artifact.
        actual: [u8; 32],
    },
    /// An executable template was lowered for a different target contract.
    ExecutableTemplateTargetMismatch {
        /// Target compatibility digest required by the consumer.
        expected: [u8; 32],
        /// Target compatibility digest declared by the executable template.
        actual: [u8; 32],
    },
    /// A package version is not a valid semantic version.
    InvalidPackageVersion {
        /// Region containing the version.
        context: DiagnosticInterfaceValidationContext,
        /// Rejected version text.
        text: Box<str>,
    },
    /// An implementation artifact belongs to a different package interface.
    ImplementationInterfaceIdentityMismatch {
        /// Package-interface identity required by the consumer.
        expected: Box<DiagnosticPackageInterfaceIdentity>,
        /// Package-interface identity declared by the implementation artifact.
        actual: Box<DiagnosticPackageInterfaceIdentity>,
    },
    /// One implementation dependency does not match the package-interface dependency graph.
    ImplementationDependencyMismatch {
        /// Zero-based dependency index.
        index: u64,
        /// Dependency required by the package interface, if present.
        expected: Option<Box<DiagnosticInterfaceDependency>>,
        /// Dependency declared by the implementation artifact, if present.
        actual: Option<Box<DiagnosticInterfaceDependency>>,
    },
    /// A known section checksum does not match its bytes.
    SectionChecksumMismatch {
        /// Section whose bytes failed checksum validation.
        section: DiagnosticInterfaceSection,
        /// Checksum declared by the section directory.
        expected: DiagnosticArtifactDigest,
        /// Checksum computed from retained bytes.
        actual: DiagnosticArtifactDigest,
    },
    /// An unknown optional section checksum does not match its bytes.
    UnknownSectionChecksumMismatch {
        /// Raw tag of the unknown optional section.
        raw_tag: u32,
        /// Checksum declared by the section directory.
        expected: DiagnosticArtifactDigest,
        /// Checksum computed from retained bytes.
        actual: DiagnosticArtifactDigest,
    },
    /// A decoded section content hash does not match its payload.
    SectionContentHashMismatch {
        /// Section whose decoded content failed validation.
        section: DiagnosticInterfaceSection,
        /// Content hash declared by the section directory.
        expected: DiagnosticArtifactDigest,
        /// Hash computed from decoded content.
        actual: DiagnosticArtifactDigest,
    },
    /// Embedded native package metadata is invalid.
    NativeArtifact {
        cause: DiagnosticNativeArtifactCause,
        unit: Option<[u8; 32]>,
        expected: Option<[u8; 32]>,
        actual: Option<[u8; 32]>,
        owner: Option<u32>,
        expected_target: Option<crate::DiagnosticName>,
        actual_target: Option<crate::DiagnosticName>,
        path: Option<std::path::PathBuf>,
        io_error_kind: Option<crate::DiagnosticIoErrorKind>,
    },
    /// Externally controlled input exceeds a configured ceiling.
    ResourceLimitExceeded {
        /// Resource category that exceeded its ceiling.
        limit: DiagnosticInterfaceLimit,
        /// Externally supplied size or count.
        actual: u64,
        /// Configured maximum.
        maximum: u64,
    },
}

impl DiagnosticInterfaceValidationFailure {
    /// Returns the stable machine key for this validation failure.
    pub const fn as_str(&self) -> &'static str {
        match self {
            Self::InvalidMagic { .. } => "invalid_magic",
            Self::UnsupportedFormatRevision { .. } => "unsupported_format_revision",
            Self::UnsupportedLanguageRevision { .. } => "unsupported_language_revision",
            Self::UnsupportedByteOrder { .. } => "unsupported_byte_order",
            Self::UnsupportedRequiredFlags { .. } => "unsupported_required_flags",
            Self::Truncated { .. } => "truncated",
            Self::TrailingBytes { .. } => "trailing_bytes",
            Self::Malformed { .. } => "malformed",
            Self::InvalidUtf8 { .. } => "invalid_utf8",
            Self::Compression { .. } => "compression",
            Self::DigestUnavailable { .. } => "digest_unavailable",
            Self::AllocationUnavailable { .. } => "allocation_unavailable",
            Self::SurfaceBuild { .. } => "surface_build",
            Self::ArtifactHashMismatch { .. } => "artifact_hash_mismatch",
            Self::ContentHashMismatch { .. } => "content_hash_mismatch",
            Self::RuntimeRequirementsIdentityMismatch { .. } => "runtime_requirements_identity_mismatch",
            Self::PayloadChecksumMismatch { .. } => "payload_checksum_mismatch",
            Self::PayloadContentHashMismatch { .. } => "payload_content_hash_mismatch",
            Self::SpecializationKeyMismatch { .. } => "specialization_key_mismatch",
            Self::ImplementationConfigurationMismatch { .. } => "implementation_configuration_mismatch",
            Self::ExecutableTemplateTargetMismatch { .. } => "executable_template_target_mismatch",
            Self::InvalidPackageVersion { .. } => "invalid_package_version",
            Self::ImplementationInterfaceIdentityMismatch { .. } => "implementation_interface_identity_mismatch",
            Self::ImplementationDependencyMismatch { .. } => "implementation_dependency_mismatch",
            Self::SectionChecksumMismatch { .. } => "section_checksum_mismatch",
            Self::UnknownSectionChecksumMismatch { .. } => "unknown_section_checksum_mismatch",
            Self::SectionContentHashMismatch { .. } => "section_content_hash_mismatch",
            Self::NativeArtifact { .. } => "native_artifact",
            Self::ResourceLimitExceeded { .. } => "resource_limit_exceeded",
        }
    }
}
