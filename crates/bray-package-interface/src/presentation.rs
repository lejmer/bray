use bray_diagnostics::{
    Diagnostic, DiagnosticArg, DiagnosticArtifactDigest, DiagnosticArtifactDigestAlgorithm, DiagnosticId,
    DiagnosticInterfaceCompressionFailure, DiagnosticInterfaceDependency, DiagnosticInterfaceIntegerTarget,
    DiagnosticInterfaceLimit, DiagnosticInterfaceMalformedCause, DiagnosticInterfaceProductKind,
    DiagnosticInterfaceSection, DiagnosticInterfaceSemanticRecordKind, DiagnosticInterfaceUtf8Failure,
    DiagnosticInterfaceValidationContext, DiagnosticInterfaceValidationFailure, DiagnosticInterfaceValidationField,
    DiagnosticKind, DiagnosticMirValidationSite, DiagnosticMirValidationSubject, DiagnosticName,
    DiagnosticPackageInterfaceIdentity, SeverityKind,
};

use crate::{
    CURRENT_FORMAT_REVISION, InterfaceCompressionFailure, InterfaceDependency, InterfaceIntegerTarget, InterfaceLimit,
    InterfaceMalformedCause, InterfaceProductKind, InterfaceSectionTag, InterfaceSemanticRecordKind,
    InterfaceUtf8Failure, InterfaceValidationContext, InterfaceValidationError, InterfaceValidationField,
    PackageInterfaceIdentity,
};

pub(crate) fn validation_diagnostic(error: InterfaceValidationError, id: DiagnosticId) -> Diagnostic {
    let kind = diagnostic_kind(&error);
    let failure = diagnostic_failure(&error);

    if let InterfaceValidationError::Read { path, kind } = error {
        return crate::PackageArtifactLoadError::Read { path, kind }
            .into_diagnostic(id)
            .with_arg(DiagnosticArg::interface_validation_failure(failure));
    }

    Diagnostic::new(id, kind, SeverityKind::Error).with_arg(DiagnosticArg::interface_validation_failure(failure))
}

const fn diagnostic_kind(error: &InterfaceValidationError) -> DiagnosticKind {
    match error {
        InterfaceValidationError::Read { .. } => DiagnosticKind::PackageArtifactReadFailed,
        InterfaceValidationError::InvalidMagic { .. } => DiagnosticKind::InterfaceInvalidMagic,
        InterfaceValidationError::UnsupportedFormatRevision { .. } => {
            DiagnosticKind::InterfaceUnsupportedFormatRevision
        }
        InterfaceValidationError::UnsupportedLanguageRevision { .. } => {
            DiagnosticKind::InterfaceUnsupportedLanguageRevision
        }
        InterfaceValidationError::UnsupportedByteOrder { .. }
        | InterfaceValidationError::UnsupportedRequiredFlags { .. } => DiagnosticKind::InterfaceUnsupportedEncoding,
        InterfaceValidationError::Truncated { .. }
        | InterfaceValidationError::TrailingBytes { .. }
        | InterfaceValidationError::Malformed { .. }
        | InterfaceValidationError::InvalidUtf8 { .. }
        | InterfaceValidationError::InvalidPackageVersion { .. }
        | InterfaceValidationError::Compression { .. }
        | InterfaceValidationError::DigestUnavailable { .. }
        | InterfaceValidationError::AllocationUnavailable { .. }
        | InterfaceValidationError::SurfaceBuild { .. }
        | InterfaceValidationError::SpecializationKeyMismatch { .. }
        | InterfaceValidationError::ImplementationConfigurationMismatch { .. }
        | InterfaceValidationError::ExecutableTemplateTargetMismatch { .. }
        | InterfaceValidationError::ImplementationInterfaceIdentityMismatch { .. }
        | InterfaceValidationError::ImplementationDependencyMismatch { .. } => {
            DiagnosticKind::InterfaceValidationFailed
        }
        InterfaceValidationError::ArtifactHashMismatch { .. }
        | InterfaceValidationError::ContentHashMismatch { .. }
        | InterfaceValidationError::RuntimeRequirementsIdentityMismatch { .. }
        | InterfaceValidationError::NativeUnitDigestMismatch { .. }
        | InterfaceValidationError::PayloadContentHashMismatch { .. }
        | InterfaceValidationError::UnknownSectionChecksumMismatch { .. } => DiagnosticKind::InterfaceHashMismatch,
        InterfaceValidationError::SectionChecksumMismatch { .. }
        | InterfaceValidationError::SectionContentHashMismatch { .. }
        | InterfaceValidationError::PayloadChecksumMismatch { .. } => DiagnosticKind::InterfaceSectionChecksumMismatch,
        InterfaceValidationError::ResourceLimitExceeded { .. } => DiagnosticKind::InterfaceResourceLimitExceeded,
    }
}

pub(crate) fn diagnostic_failure(error: &InterfaceValidationError) -> DiagnosticInterfaceValidationFailure {
    match error {
        InterfaceValidationError::Read { path, kind } => DiagnosticInterfaceValidationFailure::NativeArtifact {
            cause: bray_diagnostics::DiagnosticNativeArtifactCause::ReadFailure,
            unit: None,
            expected: None,
            actual: None,
            owner: None,
            expected_target: None,
            actual_target: None,
            path: Some(path.clone()),
            io_error_kind: Some(bray_diagnostics::DiagnosticIoErrorKind::from(*kind)),
        },
        InterfaceValidationError::InvalidMagic { actual } => {
            DiagnosticInterfaceValidationFailure::InvalidMagic { actual: *actual }
        }
        InterfaceValidationError::UnsupportedFormatRevision { actual } => {
            DiagnosticInterfaceValidationFailure::UnsupportedFormatRevision {
                expected: u64::from(CURRENT_FORMAT_REVISION.raw()),
                actual: u64::from(actual.raw()),
            }
        }
        InterfaceValidationError::UnsupportedLanguageRevision { expected, actual } => {
            DiagnosticInterfaceValidationFailure::UnsupportedLanguageRevision {
                expected: u64::from(expected.raw()),
                actual: u64::from(actual.raw()),
            }
        }
        InterfaceValidationError::UnsupportedByteOrder { expected, actual } => {
            DiagnosticInterfaceValidationFailure::UnsupportedByteOrder { expected: *expected, actual: *actual }
        }
        InterfaceValidationError::UnsupportedRequiredFlags { actual } => {
            DiagnosticInterfaceValidationFailure::UnsupportedRequiredFlags { actual: actual.bits() }
        }
        InterfaceValidationError::Truncated {
            context,
            field,
            offset,
            expected_length,
            actual_length,
        } => DiagnosticInterfaceValidationFailure::Truncated {
            context: diagnostic_context(*context),
            field: diagnostic_field(*field),
            offset: *offset,
            expected_length: *expected_length,
            actual_length: *actual_length,
        },
        InterfaceValidationError::TrailingBytes { context, offset, count } => {
            DiagnosticInterfaceValidationFailure::TrailingBytes {
                context: diagnostic_context(*context),
                offset: *offset,
                count: *count,
            }
        }
        InterfaceValidationError::Malformed { context, cause } => DiagnosticInterfaceValidationFailure::Malformed {
            context: diagnostic_context(*context),
            cause: diagnostic_malformed_cause(*cause),
        },
        InterfaceValidationError::InvalidUtf8 { context, field, offset, length, cause } => {
            DiagnosticInterfaceValidationFailure::InvalidUtf8 {
                context: diagnostic_context(*context),
                field: diagnostic_field(*field),
                offset: *offset,
                length: *length,
                cause: diagnostic_utf8_failure(*cause),
            }
        }
        InterfaceValidationError::Compression { context, cause } => DiagnosticInterfaceValidationFailure::Compression {
            context: diagnostic_context(*context),
            cause: diagnostic_compression_failure(*cause),
        },
        InterfaceValidationError::DigestUnavailable { context, field } => {
            DiagnosticInterfaceValidationFailure::DigestUnavailable {
                context: diagnostic_context(*context),
                field: diagnostic_field(*field),
            }
        }
        InterfaceValidationError::AllocationUnavailable { context, field, requested } => {
            DiagnosticInterfaceValidationFailure::AllocationUnavailable {
                context: diagnostic_context(*context),
                field: diagnostic_field(*field),
                requested: *requested,
            }
        }
        InterfaceValidationError::SurfaceBuild { cause } => DiagnosticInterfaceValidationFailure::SurfaceBuild {
            cause: Box::new(crate::surface::diagnostic_surface_problem(cause)),
        },
        InterfaceValidationError::ArtifactHashMismatch { expected, actual } => {
            DiagnosticInterfaceValidationFailure::ArtifactHashMismatch {
                expected: diagnostic_digest(*expected.as_bytes()),
                actual: diagnostic_digest(*actual.as_bytes()),
            }
        }
        InterfaceValidationError::RuntimeRequirementsIdentityMismatch { expected, actual } => {
            DiagnosticInterfaceValidationFailure::RuntimeRequirementsIdentityMismatch {
                expected: diagnostic_digest(*expected),
                actual: diagnostic_digest(*actual),
            }
        }
        InterfaceValidationError::ContentHashMismatch { expected, actual } => {
            DiagnosticInterfaceValidationFailure::ContentHashMismatch {
                expected: diagnostic_digest(*expected.as_bytes()),
                actual: diagnostic_digest(*actual.as_bytes()),
            }
        }
        InterfaceValidationError::SectionChecksumMismatch { section, expected, actual } => {
            DiagnosticInterfaceValidationFailure::SectionChecksumMismatch {
                section: diagnostic_section(*section),
                expected: diagnostic_digest(*expected.as_bytes()),
                actual: diagnostic_digest(*actual.as_bytes()),
            }
        }
        InterfaceValidationError::UnknownSectionChecksumMismatch { raw_tag, expected, actual } => {
            DiagnosticInterfaceValidationFailure::UnknownSectionChecksumMismatch {
                raw_tag: *raw_tag,
                expected: diagnostic_digest(*expected.as_bytes()),
                actual: diagnostic_digest(*actual.as_bytes()),
            }
        }
        InterfaceValidationError::SectionContentHashMismatch { section, expected, actual } => {
            DiagnosticInterfaceValidationFailure::SectionContentHashMismatch {
                section: diagnostic_section(*section),
                expected: diagnostic_digest(*expected),
                actual: diagnostic_digest(*actual),
            }
        }
        InterfaceValidationError::PayloadChecksumMismatch { context, expected, actual } => {
            DiagnosticInterfaceValidationFailure::PayloadChecksumMismatch {
                context: diagnostic_context(*context),
                expected: diagnostic_digest(*expected),
                actual: diagnostic_digest(*actual),
            }
        }
        InterfaceValidationError::NativeUnitDigestMismatch { expected, actual } => {
            crate::PackageNativeArtifactError::Index(bray_native_artifact::NativeIndexError::PayloadDigestMismatch {
                expected: bray_native_artifact::NativeContentDigest::new(*expected),
                actual: bray_native_artifact::NativeContentDigest::new(*actual),
            })
            .into_diagnostic_failure()
        }
        InterfaceValidationError::PayloadContentHashMismatch { context, expected, actual } => {
            DiagnosticInterfaceValidationFailure::PayloadContentHashMismatch {
                context: diagnostic_context(*context),
                expected: diagnostic_digest(*expected),
                actual: diagnostic_digest(*actual),
            }
        }
        InterfaceValidationError::SpecializationKeyMismatch { expected, actual } => {
            DiagnosticInterfaceValidationFailure::SpecializationKeyMismatch { expected: *expected, actual: *actual }
        }
        InterfaceValidationError::ImplementationConfigurationMismatch { expected, actual } => {
            DiagnosticInterfaceValidationFailure::ImplementationConfigurationMismatch {
                expected: *expected,
                actual: *actual,
            }
        }
        InterfaceValidationError::ExecutableTemplateTargetMismatch { expected, actual } => {
            DiagnosticInterfaceValidationFailure::ExecutableTemplateTargetMismatch {
                expected: *expected,
                actual: *actual,
            }
        }
        InterfaceValidationError::InvalidPackageVersion { context, text } => {
            DiagnosticInterfaceValidationFailure::InvalidPackageVersion {
                context: diagnostic_context(*context),
                text: text.clone(),
            }
        }
        InterfaceValidationError::ImplementationInterfaceIdentityMismatch { expected, actual } => {
            DiagnosticInterfaceValidationFailure::ImplementationInterfaceIdentityMismatch {
                expected: Box::new(diagnostic_interface_identity(expected)),
                actual: Box::new(diagnostic_interface_identity(actual)),
            }
        }
        InterfaceValidationError::ImplementationDependencyMismatch { index, expected, actual } => {
            DiagnosticInterfaceValidationFailure::ImplementationDependencyMismatch {
                index: *index,
                expected: expected.as_deref().map(diagnostic_dependency).map(Box::new),
                actual: actual.as_deref().map(diagnostic_dependency).map(Box::new),
            }
        }
        InterfaceValidationError::ResourceLimitExceeded { limit, actual, maximum } => {
            DiagnosticInterfaceValidationFailure::ResourceLimitExceeded {
                limit: diagnostic_limit(*limit),
                actual: *actual,
                maximum: *maximum,
            }
        }
    }
}

const fn diagnostic_context(context: InterfaceValidationContext) -> DiagnosticInterfaceValidationContext {
    match context {
        InterfaceValidationContext::Artifact => DiagnosticInterfaceValidationContext::Artifact,
        InterfaceValidationContext::Header => DiagnosticInterfaceValidationContext::Header,
        InterfaceValidationContext::Directory => DiagnosticInterfaceValidationContext::Directory,
        InterfaceValidationContext::DirectoryEntry { index, raw_tag } => {
            DiagnosticInterfaceValidationContext::DirectoryEntry { index, raw_tag }
        }
        InterfaceValidationContext::ImplementationEntry { index, raw_kind } => {
            DiagnosticInterfaceValidationContext::ImplementationEntry { index, raw_kind }
        }
        InterfaceValidationContext::Section(section) => {
            DiagnosticInterfaceValidationContext::Section(diagnostic_section(section))
        }
        InterfaceValidationContext::Record { section, index } => {
            DiagnosticInterfaceValidationContext::Record { section: diagnostic_section(section), index }
        }
        InterfaceValidationContext::SemanticRecord { kind, index } => {
            DiagnosticInterfaceValidationContext::SemanticRecord { kind: diagnostic_semantic_record_kind(kind), index }
        }
        InterfaceValidationContext::DependencyContract { index } => {
            DiagnosticInterfaceValidationContext::DependencyContract { index }
        }
        InterfaceValidationContext::ExecutableTemplate => DiagnosticInterfaceValidationContext::ExecutableTemplate,
        InterfaceValidationContext::ExternalSymbolKey { component } => {
            DiagnosticInterfaceValidationContext::ExternalSymbolKey { component }
        }
    }
}

const fn diagnostic_field(field: InterfaceValidationField) -> DiagnosticInterfaceValidationField {
    use DiagnosticInterfaceValidationField as Diagnostic;
    use InterfaceValidationField as Field;

    match field {
        Field::Magic => Diagnostic::Magic,
        Field::FormatRevision => Diagnostic::FormatRevision,
        Field::LanguageRevision => Diagnostic::LanguageRevision,
        Field::ByteOrderMarker => Diagnostic::ByteOrderMarker,
        Field::RequiredFlags => Diagnostic::RequiredFlags,
        Field::DeclaredFileLength => Diagnostic::DeclaredFileLength,
        Field::DirectoryOffset => Diagnostic::DirectoryOffset,
        Field::DirectoryEnd => Diagnostic::DirectoryEnd,
        Field::DirectoryLength => Diagnostic::DirectoryLength,
        Field::ContentHash => Diagnostic::ContentHash,
        Field::ArtifactHash => Diagnostic::ArtifactHash,
        Field::SectionTag => Diagnostic::SectionTag,
        Field::SectionRevision => Diagnostic::SectionRevision,
        Field::SectionCompatibility => Diagnostic::SectionCompatibility,
        Field::SectionEncoding => Diagnostic::SectionEncoding,
        Field::SectionOffset => Diagnostic::SectionOffset,
        Field::EncodedLength => Diagnostic::EncodedLength,
        Field::DecodedLength => Diagnostic::DecodedLength,
        Field::RecordCount => Diagnostic::RecordCount,
        Field::RecordOffset => Diagnostic::RecordOffset,
        Field::RecordLength => Diagnostic::RecordLength,
        Field::RecordPayload => Diagnostic::RecordPayload,
        Field::String => Diagnostic::String,
        Field::StringIndex => Diagnostic::StringIndex,
        Field::PackageName => Diagnostic::PackageName,
        Field::PackageVersion => Diagnostic::PackageVersion,
        Field::ProductName => Diagnostic::ProductName,
        Field::SymbolName => Diagnostic::SymbolName,
        Field::SymbolKind => Diagnostic::SymbolKind,
        Field::Visibility => Diagnostic::Visibility,
        Field::Container => Diagnostic::Container,
        Field::Owner => Diagnostic::Owner,
        Field::Subject => Diagnostic::Subject,
        Field::Role => Diagnostic::Role,
        Field::Ordinal => Diagnostic::Ordinal,
        Field::Dependency => Diagnostic::Dependency,
        Field::Reference => Diagnostic::Reference,
        Field::Index => Diagnostic::Index,
        Field::Declaration => Diagnostic::Declaration,
        Field::Parameter => Diagnostic::Parameter,
        Field::Argument => Diagnostic::Argument,
        Field::Type => Diagnostic::Type,
        Field::Constant => Diagnostic::Constant,
        Field::Template => Diagnostic::Template,
        Field::SchemaRevision => Diagnostic::SchemaRevision,
        Field::Identity => Diagnostic::Identity,
        Field::Hash => Diagnostic::Hash,
        Field::RuntimeRequirements => Diagnostic::RuntimeRequirements,
        Field::Configuration => Diagnostic::Configuration,
        Field::TargetProperty => Diagnostic::TargetProperty,
        Field::EntryOffset => Diagnostic::EntryOffset,
        Field::EntryLength => Diagnostic::EntryLength,
        Field::EntryEncoding => Diagnostic::EntryEncoding,
        Field::EntryKind => Diagnostic::EntryKind,
        Field::Ordering => Diagnostic::Ordering,
        Field::ReservedBytes => Diagnostic::ReservedBytes,
        Field::PayloadDiscriminator => Diagnostic::PayloadDiscriminator,
        Field::PayloadDiscriminatorPadding => Diagnostic::PayloadDiscriminatorPadding,
        Field::FamilySize => Diagnostic::FamilySize,
        Field::PlatformService => Diagnostic::PlatformService,
        Field::ModulePath => Diagnostic::ModulePath,
        Field::SymbolReferenceShape => Diagnostic::SymbolReferenceShape,
        Field::ConstantTerm => Diagnostic::ConstantTerm,
        Field::ConstantValue => Diagnostic::ConstantValue,
        Field::Substitution => Diagnostic::Substitution,
        Field::CallableInstance => Diagnostic::CallableInstance,
        Field::TraitApplication => Diagnostic::TraitApplication,
        Field::DependencyContract => Diagnostic::DependencyContract,
        Field::ImplementationInstance => Diagnostic::ImplementationInstance,
        Field::TemplateInput => Diagnostic::TemplateInput,
        Field::TemplateTemporary => Diagnostic::TemplateTemporary,
        Field::TemplateNode => Diagnostic::TemplateNode,
        Field::SymbolKeyShape => Diagnostic::SymbolKeyShape,
        Field::DeclarationIdentityShape => Diagnostic::DeclarationIdentityShape,
        Field::SemanticDirectoryEntry => Diagnostic::SemanticDirectoryEntry,
        Field::SemanticRecordKind => Diagnostic::SemanticRecordKind,
        Field::SemanticValueVariant => Diagnostic::SemanticValueVariant,
        Field::RuntimeCapability => Diagnostic::RuntimeCapability,
        Field::ExecutionLaneRequirement => Diagnostic::ExecutionLaneRequirement,
        Field::RelationshipKind => Diagnostic::RelationshipKind,
        Field::RelationshipMutation => Diagnostic::RelationshipMutation,
        Field::ProductKind => Diagnostic::ProductKind,
        Field::CompilerKnownReference => Diagnostic::CompilerKnownReference,
        Field::RuntimeKind => Diagnostic::RuntimeKind,
        Field::TargetPropertyValueKind => Diagnostic::TargetPropertyValueKind,
        Field::TargetPropertyBoolean => Diagnostic::TargetPropertyBoolean,
        Field::Architecture => Diagnostic::Architecture,
        Field::ObjectFormat => Diagnostic::ObjectFormat,
        Field::Endianness => Diagnostic::Endianness,
        Field::FrameAbi => Diagnostic::FrameAbi,
        Field::SpecializationArgumentKind => Diagnostic::SpecializationArgumentKind,
        Field::OptimizationLevel => Diagnostic::OptimizationLevel,
        Field::SizePreference => Diagnostic::SizePreference,
        Field::DebugInformation => Diagnostic::DebugInformation,
        Field::Reproducibility => Diagnostic::Reproducibility,
        Field::RuntimeObservations => Diagnostic::RuntimeObservations,
        Field::NativeDirection => Diagnostic::NativeDirection,
        Field::NativeBoundaryKind => Diagnostic::NativeBoundaryKind,
        Field::NativeSymbolIdentity => Diagnostic::NativeSymbolIdentity,
        Field::NativeSymbolVersion => Diagnostic::NativeSymbolVersion,
        Field::NativeSymbolBinding => Diagnostic::NativeSymbolBinding,
        Field::NativeSymbolPresence => Diagnostic::NativeSymbolPresence,
        Field::NativeLinkKind => Diagnostic::NativeLinkKind,
        Field::IdentityPayload => Diagnostic::IdentityPayload,
        Field::TargetIdentity => Diagnostic::TargetIdentity,
        Field::PanicAbi => Diagnostic::PanicAbi,
        Field::CoherenceIndex => Diagnostic::CoherenceIndex,
        Field::RuntimeIdentity => Diagnostic::RuntimeIdentity,
        Field::PublicSurface => Diagnostic::PublicSurface,
        Field::NativeLinkName => Diagnostic::NativeLinkName,
        Field::PointerWidth => Diagnostic::PointerWidth,
        Field::PointerAlignment => Diagnostic::PointerAlignment,
        Field::StackAlignment => Diagnostic::StackAlignment,
        Field::InnerIterations => Diagnostic::InnerIterations,
        Field::ProtectedFrame => Diagnostic::ProtectedFrame,
        Field::RuntimeAbiVersion => Diagnostic::RuntimeAbiVersion,
        Field::ProvenanceRange => Diagnostic::ProvenanceRange,
        Field::Value => Diagnostic::Value,
        Field::ExecutableTemplate(field) => Diagnostic::ExecutableTemplate(field.diagnostic()),
    }
}

const fn diagnostic_malformed_cause(cause: InterfaceMalformedCause) -> DiagnosticInterfaceMalformedCause {
    match cause {
        InterfaceMalformedCause::SectionMissing => DiagnosticInterfaceMalformedCause::SectionMissing,
        InterfaceMalformedCause::Missing { field } => {
            DiagnosticInterfaceMalformedCause::Missing { field: diagnostic_field(field) }
        }
        InterfaceMalformedCause::InvalidValue { field } => {
            DiagnosticInterfaceMalformedCause::InvalidValue { field: diagnostic_field(field) }
        }
        InterfaceMalformedCause::InvalidDiscriminant { field, actual } => {
            DiagnosticInterfaceMalformedCause::InvalidDiscriminant { field: diagnostic_field(field), actual }
        }
        InterfaceMalformedCause::ValueMismatch { field, expected, actual } => {
            DiagnosticInterfaceMalformedCause::ValueMismatch { field: diagnostic_field(field), expected, actual }
        }
        InterfaceMalformedCause::CountMismatch { field, expected, actual } => {
            DiagnosticInterfaceMalformedCause::CountMismatch { field: diagnostic_field(field), expected, actual }
        }
        InterfaceMalformedCause::InvalidValueAt { field, index } => {
            DiagnosticInterfaceMalformedCause::InvalidValueAt { field: diagnostic_field(field), index }
        }
        InterfaceMalformedCause::MissingAt { field, index } => {
            DiagnosticInterfaceMalformedCause::MissingAt { field: diagnostic_field(field), index }
        }
        InterfaceMalformedCause::UndeclaredReference { field, index } => {
            DiagnosticInterfaceMalformedCause::UndeclaredReference { field: diagnostic_field(field), index }
        }
        InterfaceMalformedCause::Unsupported { field } => {
            DiagnosticInterfaceMalformedCause::Unsupported { field: diagnostic_field(field) }
        }
        InterfaceMalformedCause::InvalidReference { field, index, available } => {
            DiagnosticInterfaceMalformedCause::InvalidReference { field: diagnostic_field(field), index, available }
        }
        InterfaceMalformedCause::PositionPastSequence { field, position, count } => {
            DiagnosticInterfaceMalformedCause::PositionPastSequence { field: diagnostic_field(field), position, count }
        }
        InterfaceMalformedCause::OrderingViolation { field, previous, actual } => {
            DiagnosticInterfaceMalformedCause::OrderingViolation { field: diagnostic_field(field), previous, actual }
        }
        InterfaceMalformedCause::OrderingViolationAt { field, index } => {
            DiagnosticInterfaceMalformedCause::OrderingViolationAt { field: diagnostic_field(field), index }
        }
        InterfaceMalformedCause::DuplicateAt { field, index } => {
            DiagnosticInterfaceMalformedCause::DuplicateAt { field: diagnostic_field(field), index }
        }
        InterfaceMalformedCause::Duplicate { field, index } => {
            DiagnosticInterfaceMalformedCause::Duplicate { field: diagnostic_field(field), index }
        }
        InterfaceMalformedCause::Cycle { field, index } => {
            DiagnosticInterfaceMalformedCause::Cycle { field: diagnostic_field(field), index }
        }
        InterfaceMalformedCause::NumericOverflow { field, value, target } => {
            DiagnosticInterfaceMalformedCause::NumericOverflow {
                field: diagnostic_field(field),
                value,
                target: diagnostic_integer_target(target),
            }
        }
        InterfaceMalformedCause::InvalidAlignment { field, value, alignment } => {
            DiagnosticInterfaceMalformedCause::InvalidAlignment { field: diagnostic_field(field), value, alignment }
        }
        InterfaceMalformedCause::RangeOverflow { offset, length } => {
            DiagnosticInterfaceMalformedCause::RangeOverflow { offset, length }
        }
        InterfaceMalformedCause::RangeOverlap {
            offset,
            length,
            conflicting_offset,
            conflicting_length,
        } => DiagnosticInterfaceMalformedCause::RangeOverlap {
            offset,
            length,
            conflicting_offset,
            conflicting_length,
        },
        InterfaceMalformedCause::LengthMismatch { field, expected, actual } => {
            DiagnosticInterfaceMalformedCause::LengthMismatch { field: diagnostic_field(field), expected, actual }
        }
        InterfaceMalformedCause::InvalidSemanticValue { field, defect } => {
            DiagnosticInterfaceMalformedCause::InvalidSemanticValue { field: diagnostic_field(field), defect }
        }
        InterfaceMalformedCause::SemanticRule { rule, subject } => {
            DiagnosticInterfaceMalformedCause::SemanticRule { rule, subject }
        }
        InterfaceMalformedCause::DeclarationRule { rule, subject } => {
            DiagnosticInterfaceMalformedCause::DeclarationRule { rule, subject }
        }
        InterfaceMalformedCause::TargetPropertyValueKind { property, expected, actual } => {
            DiagnosticInterfaceMalformedCause::TargetPropertyValueKind { property: property.as_str(), expected, actual }
        }
        InterfaceMalformedCause::ExecutableTemplateRule { rule, subject } => {
            DiagnosticInterfaceMalformedCause::ExecutableTemplateRule { rule, subject }
        }
        InterfaceMalformedCause::TemplateRule { rule, subject } => {
            DiagnosticInterfaceMalformedCause::TemplateRule { rule, subject }
        }
        InterfaceMalformedCause::UnitRule(error) => DiagnosticInterfaceMalformedCause::UnitRule {
            rule: error.rule(),
            site: diagnostic_unit_site(error.site()),
            subject: diagnostic_unit_subject(error.subject()),
        },
    }
}

const fn diagnostic_unit_site(site: bray_ir::MirValidationSite) -> DiagnosticMirValidationSite {
    use bray_ir::MirValidationSite as Site;

    match site {
        Site::Unit => DiagnosticMirValidationSite::Unit,
        Site::Block(block) => DiagnosticMirValidationSite::Block(block.slot()),
        Site::Terminator(block) => DiagnosticMirValidationSite::BlockEnd(block.slot()),
        Site::Operation(operation) => DiagnosticMirValidationSite::Operation(operation.slot()),
        Site::Value(value) => DiagnosticMirValidationSite::Value(value.slot()),
        Site::Storage(storage) => DiagnosticMirValidationSite::Storage(storage.slot()),
        Site::FrameState(state) => DiagnosticMirValidationSite::FrameState(state.raw()),
    }
}

/// Runtime roles stay in developer text: user messages name no internal role.
const fn diagnostic_unit_subject(
    subject: Option<bray_ir::MirValidationSubject>,
) -> Option<DiagnosticMirValidationSubject> {
    use bray_ir::MirValidationSubject as Subject;

    match subject {
        None | Some(Subject::Role(_)) => None,
        Some(Subject::Block(block)) => Some(DiagnosticMirValidationSubject::Block(block.slot())),
        Some(Subject::Value(value)) => Some(DiagnosticMirValidationSubject::Value(value.slot())),
        Some(Subject::Storage(storage)) => Some(DiagnosticMirValidationSubject::Storage(storage.slot())),
        Some(Subject::Operation(operation)) => Some(DiagnosticMirValidationSubject::Operation(operation.slot())),
        Some(Subject::FrameState(state)) => Some(DiagnosticMirValidationSubject::FrameState(state.raw())),
        Some(Subject::HostEntry(entry)) => Some(DiagnosticMirValidationSubject::HostEntry(entry)),
        Some(Subject::Operand(position)) => Some(DiagnosticMirValidationSubject::Operand(position)),
        Some(Subject::Case(position)) => Some(DiagnosticMirValidationSubject::Case(position)),
    }
}

const fn diagnostic_integer_target(target: InterfaceIntegerTarget) -> DiagnosticInterfaceIntegerTarget {
    match target {
        InterfaceIntegerTarget::U16 => DiagnosticInterfaceIntegerTarget::U16,
        InterfaceIntegerTarget::U32 => DiagnosticInterfaceIntegerTarget::U32,
        InterfaceIntegerTarget::U64 => DiagnosticInterfaceIntegerTarget::U64,
        InterfaceIntegerTarget::Usize => DiagnosticInterfaceIntegerTarget::Usize,
    }
}

const fn diagnostic_utf8_failure(cause: InterfaceUtf8Failure) -> DiagnosticInterfaceUtf8Failure {
    match cause {
        InterfaceUtf8Failure::InvalidSequence { error_length } => {
            DiagnosticInterfaceUtf8Failure::InvalidSequence { error_length }
        }
        InterfaceUtf8Failure::IncompleteSequence => DiagnosticInterfaceUtf8Failure::IncompleteSequence,
    }
}

const fn diagnostic_compression_failure(cause: InterfaceCompressionFailure) -> DiagnosticInterfaceCompressionFailure {
    match cause {
        InterfaceCompressionFailure::Encoding { code } => DiagnosticInterfaceCompressionFailure::Encoding { code },
        InterfaceCompressionFailure::FrameLength { code } => {
            DiagnosticInterfaceCompressionFailure::FrameLength { code }
        }
        InterfaceCompressionFailure::FrameLengthMismatch { expected, actual } => {
            DiagnosticInterfaceCompressionFailure::FrameLengthMismatch { expected, actual }
        }
        InterfaceCompressionFailure::ContentSize => DiagnosticInterfaceCompressionFailure::ContentSize,
        InterfaceCompressionFailure::ContentSizeMismatch { expected, actual } => {
            DiagnosticInterfaceCompressionFailure::ContentSizeMismatch { expected, actual }
        }
        InterfaceCompressionFailure::MissingHeaderByte { offset } => {
            DiagnosticInterfaceCompressionFailure::MissingHeaderByte { offset }
        }
        InterfaceCompressionFailure::InvalidHeaderFlags { descriptor } => {
            DiagnosticInterfaceCompressionFailure::InvalidHeaderFlags { descriptor }
        }
        InterfaceCompressionFailure::WindowSizeOverflow { descriptor } => {
            DiagnosticInterfaceCompressionFailure::WindowSizeOverflow { descriptor }
        }
        InterfaceCompressionFailure::WindowSizeExceeded { actual, maximum } => {
            DiagnosticInterfaceCompressionFailure::WindowSizeExceeded { actual, maximum }
        }
        InterfaceCompressionFailure::Decoding { code } => DiagnosticInterfaceCompressionFailure::Decoding { code },
        InterfaceCompressionFailure::DecodedLengthMismatch { expected, actual } => {
            DiagnosticInterfaceCompressionFailure::DecodedLengthMismatch { expected, actual }
        }
    }
}

const fn diagnostic_limit(limit: InterfaceLimit) -> DiagnosticInterfaceLimit {
    match limit {
        InterfaceLimit::FileSize => DiagnosticInterfaceLimit::FileSize,
        InterfaceLimit::ImplementationFileSize => DiagnosticInterfaceLimit::ImplementationFileSize,
        InterfaceLimit::SectionCount => DiagnosticInterfaceLimit::SectionCount,
        InterfaceLimit::ImplementationEntryCount => DiagnosticInterfaceLimit::ImplementationEntryCount,
        InterfaceLimit::RecordCount => DiagnosticInterfaceLimit::RecordCount,
        InterfaceLimit::StringLength => DiagnosticInterfaceLimit::StringLength,
        InterfaceLimit::BlobLength => DiagnosticInterfaceLimit::BlobLength,
        InterfaceLimit::DecodedAllocation => DiagnosticInterfaceLimit::DecodedAllocation,
        InterfaceLimit::SemanticTypeDepth => DiagnosticInterfaceLimit::SemanticTypeDepth,
        InterfaceLimit::TemplateGraphSize => DiagnosticInterfaceLimit::TemplateGraphSize,
        InterfaceLimit::ExternalReferenceCount => DiagnosticInterfaceLimit::ExternalReferenceCount,
    }
}

const fn diagnostic_section(section: InterfaceSectionTag) -> DiagnosticInterfaceSection {
    match section {
        InterfaceSectionTag::Strings => DiagnosticInterfaceSection::Strings,
        InterfaceSectionTag::PackageMetadata => DiagnosticInterfaceSection::PackageMetadata,
        InterfaceSectionTag::Dependencies => DiagnosticInterfaceSection::Dependencies,
        InterfaceSectionTag::SymbolIdentities => DiagnosticInterfaceSection::SymbolIdentities,
        InterfaceSectionTag::Relationships => DiagnosticInterfaceSection::Relationships,
        InterfaceSectionTag::ExportedLookup => DiagnosticInterfaceSection::ExportedLookup,
        InterfaceSectionTag::SemanticRecordDirectory => DiagnosticInterfaceSection::SymbolDirectory,
        InterfaceSectionTag::SemanticTypes => DiagnosticInterfaceSection::SemanticTypes,
        InterfaceSectionTag::Constants => DiagnosticInterfaceSection::Constants,
        InterfaceSectionTag::Contracts => DiagnosticInterfaceSection::Contracts,
        InterfaceSectionTag::DeclarationSemantics => DiagnosticInterfaceSection::Declarations,
        InterfaceSectionTag::DeclarationTemplates => DiagnosticInterfaceSection::DeclarationTemplates,
        InterfaceSectionTag::Implementations => DiagnosticInterfaceSection::Implementations,
        InterfaceSectionTag::TargetDependencies => DiagnosticInterfaceSection::TargetDependencies,
        InterfaceSectionTag::SourceProvenance => DiagnosticInterfaceSection::SourceProvenance,
    }
}

const fn diagnostic_semantic_record_kind(kind: InterfaceSemanticRecordKind) -> DiagnosticInterfaceSemanticRecordKind {
    match kind {
        InterfaceSemanticRecordKind::CallableSignature => DiagnosticInterfaceSemanticRecordKind::CallableSignature,
        InterfaceSemanticRecordKind::GenericDeclaration => DiagnosticInterfaceSemanticRecordKind::GenericDeclaration,
        InterfaceSemanticRecordKind::CallableParameterDefault => {
            DiagnosticInterfaceSemanticRecordKind::CallableParameterDefault
        }
        InterfaceSemanticRecordKind::PredicateDefinition => DiagnosticInterfaceSemanticRecordKind::PredicateDefinition,
        InterfaceSemanticRecordKind::DeclaredType => DiagnosticInterfaceSemanticRecordKind::DeclaredType,
        InterfaceSemanticRecordKind::TypeRepresentation => DiagnosticInterfaceSemanticRecordKind::TypeRepresentation,
        InterfaceSemanticRecordKind::GenericConstraint => DiagnosticInterfaceSemanticRecordKind::GenericConstraint,
        InterfaceSemanticRecordKind::CallableContracts => DiagnosticInterfaceSemanticRecordKind::CallableContracts,
        InterfaceSemanticRecordKind::CallFacts => DiagnosticInterfaceSemanticRecordKind::CallFacts,
        InterfaceSemanticRecordKind::TypeRequirements => DiagnosticInterfaceSemanticRecordKind::TypeRequirements,
        InterfaceSemanticRecordKind::DeclarationTemplate => DiagnosticInterfaceSemanticRecordKind::DeclarationTemplate,
        InterfaceSemanticRecordKind::Implementation => DiagnosticInterfaceSemanticRecordKind::Implementation,
        InterfaceSemanticRecordKind::TargetProperty => DiagnosticInterfaceSemanticRecordKind::TargetProperty,
        InterfaceSemanticRecordKind::Abi => DiagnosticInterfaceSemanticRecordKind::Abi,
        InterfaceSemanticRecordKind::Runtime => DiagnosticInterfaceSemanticRecordKind::Runtime,
    }
}

const fn diagnostic_digest(bytes: [u8; 32]) -> DiagnosticArtifactDigest {
    DiagnosticArtifactDigest::new(DiagnosticArtifactDigestAlgorithm::Blake3, bytes)
}

fn diagnostic_interface_identity(identity: &PackageInterfaceIdentity) -> DiagnosticPackageInterfaceIdentity {
    DiagnosticPackageInterfaceIdentity::new(
        DiagnosticName::of(identity.package()),
        DiagnosticName::of(identity.version()),
        DiagnosticName::of(identity.product()),
        diagnostic_product_kind(identity.kind()),
        DiagnosticName::of(identity.public_surface()),
    )
}

fn diagnostic_dependency(dependency: &InterfaceDependency) -> DiagnosticInterfaceDependency {
    DiagnosticInterfaceDependency::new(
        DiagnosticName::of(dependency.package()),
        DiagnosticName::of(dependency.product()),
        *dependency.content_hash().as_bytes(),
    )
}

const fn diagnostic_product_kind(kind: InterfaceProductKind) -> DiagnosticInterfaceProductKind {
    match kind {
        InterfaceProductKind::Library => DiagnosticInterfaceProductKind::Library,
        InterfaceProductKind::Executable => DiagnosticInterfaceProductKind::Executable,
        InterfaceProductKind::Test => DiagnosticInterfaceProductKind::Test,
    }
}
