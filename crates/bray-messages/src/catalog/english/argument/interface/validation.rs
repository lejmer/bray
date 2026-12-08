use super::super::native::format_english_document_parse_kind;
use super::declaration_rule::format_english_interface_declaration_rule;
use super::executable_rule::format_english_executable_template_rule;
use super::field::format_english_interface_field;
use super::inventory::format_english_semantic_record_kind;
use super::problem::format_english_interface_symbol_graph_problem;
use super::semantic_rule::{format_english_interface_semantic_rule, format_english_interface_semantic_subject};
use super::semantic_value::format_english_semantic_value_defect;
use super::template_rule::format_english_interface_template_rule;
use super::unit_rule::{format_english_mir_validation_rule, format_english_unit_rule_location};
use super::{format_english_interface_limit, format_english_interface_section};
use crate::catalog::english::argument::source::{
    format_english_artifact_digest, format_english_io_error_kind, format_english_quoted_code,
};

pub(crate) fn format_english_interface_validation_failure(
    failure: &bray_diagnostics::DiagnosticInterfaceValidationFailure,
) -> String {
    use bray_diagnostics::DiagnosticInterfaceValidationFailure as Failure;

    match failure {
        Failure::InvalidMagic { actual } => format!(
            "package interface has file identity 0x{}, which is not a Bray package interface",
            hex_bytes(actual)
        ),
        Failure::UnsupportedFormatRevision { expected, actual } => {
            format!("package interface uses format revision {actual}, but this compiler requires {expected}")
        }
        Failure::UnsupportedLanguageRevision { expected, actual } => {
            format!("package interface uses language revision {actual}, but this compiler requires {expected}")
        }
        Failure::UnsupportedByteOrder { expected, actual } => {
            format!("package interface has byte-order marker 0x{actual:08X}, but 0x{expected:08X} is required")
        }
        Failure::UnsupportedRequiredFlags { actual } => {
            format!("package interface requires unsupported compatibility flags 0x{actual:016X}")
        }
        Failure::Truncated {
            context,
            field,
            offset,
            expected_length,
            actual_length,
        } => {
            let required = if *expected_length == 1 {
                "is"
            } else {
                "are"
            };

            let remaining = match actual_length {
                0 => "none remain".to_owned(),
                1 => "1 remains".to_owned(),
                count => format!("{count} remain"),
            };

            format!(
                "{} ends while reading {} at byte {offset}: {} {required} required, but {remaining}",
                format_context(context),
                format_english_interface_field(*field),
                byte_count(*expected_length),
            )
        }
        Failure::TrailingBytes { context, offset, count } => {
            format!(
                "{} has {} starting at byte {offset}",
                format_context(context),
                if *count == 1 {
                    "1 trailing byte".to_owned()
                } else {
                    format!("{count} trailing bytes")
                }
            )
        }
        Failure::Malformed { context, cause } => format_malformed(context, *cause),
        Failure::InvalidUtf8 { context, field, offset, length, cause } => format!(
            "{} has invalid UTF-8 in {} at byte {offset} within a {length}-byte value: {}",
            format_context(context),
            format_english_interface_field(*field),
            format_utf8_failure(*cause),
        ),
        Failure::Compression { context, cause } => {
            format!(
                "{} has invalid compressed data: {}",
                format_context(context),
                format_compression_failure(*cause),
            )
        }
        Failure::DigestUnavailable { context, field } => format!(
            "cannot compute {} for {} because its retained bytes are structurally invalid",
            format_english_interface_field(*field),
            format_context(context),
        ),
        Failure::AllocationUnavailable { context, field, requested } => {
            format!(
                "cannot reserve {requested} bytes for {} in {}",
                format_english_interface_field(*field),
                format_context(context),
            )
        }
        Failure::SurfaceBuild { cause } => format!(
            "package-interface declaration surface is invalid: {}",
            format_english_interface_symbol_graph_problem(cause)
        ),
        Failure::ArtifactHashMismatch { expected, actual } => format_digest_mismatch("artifact hash", expected, actual),
        Failure::ContentHashMismatch { expected, actual } => {
            format_digest_mismatch("semantic content hash", expected, actual)
        }
        Failure::RuntimeRequirementsIdentityMismatch { expected, actual } => {
            format_digest_mismatch("runtime requirements identity", expected, actual)
        }
        Failure::PayloadChecksumMismatch { context, expected, actual } => format!(
            "{} declares checksum {}, but its encoded bytes have checksum {}",
            format_context(context),
            format_english_artifact_digest(expected),
            format_english_artifact_digest(actual),
        ),
        Failure::PayloadContentHashMismatch { context, expected, actual } => format!(
            "{} declares content hash {}, but its decoded content has hash {}",
            format_context(context),
            format_english_artifact_digest(expected),
            format_english_artifact_digest(actual),
        ),
        Failure::SpecializationKeyMismatch { expected, actual } => format!(
            "implementation payload declares specialization key 0x{}, but its content has key 0x{}",
            hex_bytes(expected),
            hex_bytes(actual),
        ),
        Failure::ImplementationConfigurationMismatch { expected, actual } => format!(
            "implementation artifact declares configuration 0x{}, but configuration 0x{} is required",
            hex_bytes(actual),
            hex_bytes(expected),
        ),
        Failure::ExecutableTemplateTargetMismatch { expected, actual } => format!(
            "executable template was lowered for target contract 0x{}, but target contract 0x{} is required",
            hex_bytes(actual),
            hex_bytes(expected),
        ),
        Failure::InvalidPackageVersion { context, text } => format!(
            "{} has package version {}, which is not a semantic version",
            format_context(context),
            format_english_quoted_code(text),
        ),
        Failure::ImplementationInterfaceIdentityMismatch { expected, actual } => format!(
            "implementation artifact targets {}, but {} is required",
            format_package_interface_identity(actual),
            format_package_interface_identity(expected),
        ),
        Failure::ImplementationDependencyMismatch { index, expected, actual } => format!(
            "implementation dependency {index} is {}, but {} is required",
            format_interface_dependency(actual.as_deref()),
            format_interface_dependency(expected.as_deref()),
        ),
        Failure::SectionChecksumMismatch { section, expected, actual } => format!(
            "package-interface {} section declares checksum {}, but its bytes have checksum {}",
            format_english_interface_section(*section),
            format_english_artifact_digest(expected),
            format_english_artifact_digest(actual),
        ),
        Failure::UnknownSectionChecksumMismatch { raw_tag, expected, actual } => format!(
            "package-interface section tag {raw_tag} declares checksum {}, but its bytes have checksum {}",
            format_english_artifact_digest(expected),
            format_english_artifact_digest(actual),
        ),
        Failure::SectionContentHashMismatch { section, expected, actual } => format!(
            "decoded package-interface {} section declares content hash {}, but its content has hash {}",
            format_english_interface_section(*section),
            format_english_artifact_digest(expected),
            format_english_artifact_digest(actual),
        ),
        Failure::NativeArtifact {
            cause,
            unit,
            expected,
            actual,
            owner,
            expected_target,
            actual_target,
            path,
            io_error_kind,
        } => {
            use bray_diagnostics::DiagnosticNativeArtifactCause as Cause;

            let detail = match cause {
                Cause::IndexSizeLimitExceeded => "native index exceeds its size limit",
                Cause::IndexMalformed(_) => "native index encoding is malformed",
                Cause::IndexUnsupportedSchema => "native index schema is unsupported",
                Cause::IndexInvalidTarget => "native index target is invalid",
                Cause::IndexInvalidDigest => "native index digest is invalid",
                Cause::IndexInvalidSymbol => "native index symbol is invalid",
                Cause::IndexInvalidLink => "native index link requirement is invalid",
                Cause::IndexDigestMismatch => "native index digest differs from its commitment",
                Cause::PayloadDigestMismatch => "native unit bytes differ from their content identity",
                Cause::WrongTarget => "native index targets another platform",
                Cause::WrongProducer => "native index uses another code generation policy",
                Cause::ReadFailure => "native unit could not be read",
                Cause::DuplicateUnit => "native index repeats a unit",
                Cause::InvalidSummary => "native unit summary disagrees with its kind",
                Cause::DuplicateDefinition => "native unit repeats a definition",
                Cause::InvalidAssociation => "native unit has an invalid COMDAT association",
                Cause::NoncanonicalSummary => "native unit summary is not in canonical order",
                Cause::MissingCoRetentionMember => "native group refers to a missing unit",
                Cause::DuplicateCoRetentionGroup => "native index repeats a group",
                Cause::InvalidCoRetentionGroup => "native index has an invalid group",
                Cause::UnsupportedTarget => "native package target is unsupported",
                Cause::MissingIndex => "native units or bindings lack an index",
                Cause::MissingUnit => "native index refers to a missing unit",
                Cause::UnindexedUnit => "native package contains an unindexed unit",
                Cause::InvalidBinding => "native source binding is invalid",
            };

            let mut message = format!("implementation artifact is invalid: {detail}");

            if let Cause::IndexMalformed(kind) = cause {
                message.push_str(&format!(": found {}", format_english_document_parse_kind(*kind)));
            }

            if let Some(unit) = unit {
                message.push_str(&format!(" (unit 0x{})", hex_bytes(unit)));
            }

            if let Some(owner) = owner {
                message.push_str(&format!(" (owner {owner})"));
            }

            if let (Some(expected), Some(actual)) = (expected, actual) {
                message.push_str(&format!(
                    " (expected 0x{}, actual 0x{})",
                    hex_bytes(expected),
                    hex_bytes(actual)
                ));
            }

            if let (Some(expected), Some(actual)) = (expected_target, actual_target) {
                message.push_str(&format!(" (expected {expected}, actual {actual})"));
            }

            if let Some(path) = path {
                message.push_str(&format!(" at {}", path.display()));
            }

            if let Some(kind) = io_error_kind {
                message.push_str(&format!(": {}", format_english_io_error_kind(*kind)));
            }

            message
        }
        Failure::ResourceLimitExceeded { limit, actual, maximum } => format!(
            "package interface requires {} of {actual}, but the configured maximum is {maximum}",
            format_english_interface_limit(*limit)
        ),
    }
}

fn format_malformed(
    context: &bray_diagnostics::DiagnosticInterfaceValidationContext,
    cause: bray_diagnostics::DiagnosticInterfaceMalformedCause,
) -> String {
    use bray_diagnostics::DiagnosticInterfaceMalformedCause as Cause;

    let context = format_context(context);

    match cause {
        Cause::SectionMissing => format!("{context} is missing from the artifact"),
        Cause::Missing { field } => {
            format!("{context} is missing required {}", format_english_interface_field(field))
        }
        Cause::InvalidValueAt { field, index } => {
            format!(
                "{context} has invalid {} at index {index}",
                format_english_interface_field(field)
            )
        }
        Cause::MissingAt { field, index } => {
            format!(
                "{context} is missing required {} at index {index}",
                format_english_interface_field(field)
            )
        }
        Cause::InvalidValue { field } => {
            format!("{context} has invalid {}", format_english_interface_field(field))
        }
        Cause::InvalidDiscriminant { field, actual } => {
            format!("{context} has unknown {} value {actual}", format_english_interface_field(field))
        }
        Cause::CountMismatch { field, expected, actual } => {
            format!(
                "{context} declares {} of {expected}, but contains {actual}",
                format_english_interface_field(field)
            )
        }
        Cause::InvalidReference { field, index, available } => {
            let available = match available {
                0 => "no entries are available".to_owned(),
                1 => "only 1 entry is available".to_owned(),
                count => format!("only {count} entries are available"),
            };

            format!(
                "{context} has {} reference {index}, but {available}",
                format_english_interface_field(field)
            )
        }
        Cause::PositionPastSequence { field, position, count } => {
            let sequence = match count {
                0 => "the end of its empty sequence".to_owned(),
                1 => "the 1 position in its sequence".to_owned(),
                count => format!("the {count} positions in its sequence"),
            };

            format!(
                "{context} has {} {position}, which is past {sequence}",
                format_english_interface_field(field)
            )
        }
        Cause::UndeclaredReference { field, index } => {
            format!(
                "{context} has undeclared {} reference {index}",
                format_english_interface_field(field)
            )
        }
        Cause::Unsupported { field } => format!("{context} has unsupported {}", format_english_interface_field(field)),
        Cause::OrderingViolation { field, previous, actual } => {
            format!(
                "{context} has out-of-order {} values {previous} then {actual}",
                format_english_interface_field(field)
            )
        }
        Cause::DuplicateAt { field, index } => {
            format!("{context} repeats {} at index {index}", format_english_interface_field(field))
        }
        Cause::OrderingViolationAt { field, index } => {
            format!(
                "{context} has {} out of order at index {index}",
                format_english_interface_field(field)
            )
        }
        Cause::Duplicate { field, index } => {
            format!("{context} repeats {} value {index}", format_english_interface_field(field))
        }
        Cause::Cycle { field, index } => format!(
            "{context} has a cycle in {} at record {index}",
            format_english_interface_field(field)
        ),
        Cause::NumericOverflow { field, value, target } => {
            format!(
                "{context} has {} value {value}, which does not fit {}",
                format_english_interface_field(field),
                format_english_integer_target(target)
            )
        }
        Cause::RangeOverflow { offset, length } => {
            format!("{context} has byte range {offset} + {length}, which overflows")
        }
        Cause::RangeOverlap {
            offset,
            length,
            conflicting_offset,
            conflicting_length,
        } => format!(
            "{context} has overlapping byte ranges {offset} + {length} and {conflicting_offset} + {conflicting_length}"
        ),
        Cause::ValueMismatch { field, expected, actual } => {
            format!(
                "{context} has {} value {actual}, but {expected} is required",
                format_english_interface_field(field)
            )
        }
        Cause::InvalidAlignment { field, value, alignment } => {
            format!(
                "{context} has {} value {value}, which is not aligned to {alignment} bytes",
                format_english_interface_field(field)
            )
        }
        Cause::LengthMismatch { field, expected, actual } => {
            format!(
                "{context} declares {} length {expected}, but contains {actual} bytes",
                format_english_interface_field(field)
            )
        }
        Cause::InvalidSemanticValue { field, defect } => format!(
            "{context} has {} {}",
            format_english_interface_field(field),
            format_english_semantic_value_defect(defect)
        ),
        Cause::SemanticRule { rule, subject } => format!(
            "{context} {}{}",
            format_english_interface_semantic_rule(rule),
            subject.map(format_english_interface_semantic_subject).unwrap_or_default()
        ),
        Cause::DeclarationRule { rule, subject } => format!(
            "{context} {}{}",
            format_english_interface_declaration_rule(rule),
            subject.map(format_english_interface_semantic_subject).unwrap_or_default()
        ),
        Cause::TargetPropertyValueKind { property, expected, actual } => format!(
            "{context} gives target property {} {} value, but that property takes {}",
            super::super::source::format_english_quoted_code(property),
            with_article(super::super::target::format_english_target_predicate_value_kind(actual)),
            with_article(super::super::target::format_english_target_predicate_value_kind(expected)),
        ),
        Cause::ExecutableTemplateRule { rule, subject } => format!(
            "{context} {}{}",
            format_english_executable_template_rule(rule),
            subject.map(format_english_interface_semantic_subject).unwrap_or_default()
        ),
        Cause::TemplateRule { rule, subject } => format!(
            "{context} {}{}",
            format_english_interface_template_rule(rule),
            subject.map(format_english_interface_semantic_subject).unwrap_or_default()
        ),
        Cause::UnitRule { rule, site, subject } => format!(
            "{context} {}{}",
            format_english_mir_validation_rule(rule),
            format_english_unit_rule_location(site, subject)
        ),
    }
}

fn format_compression_failure(failure: bray_diagnostics::DiagnosticInterfaceCompressionFailure) -> String {
    use bray_diagnostics::DiagnosticInterfaceCompressionFailure as Failure;

    match failure {
        Failure::Encoding { code } => format!("compression failed (zstd error code {code})"),
        Failure::FrameLength { code } => format!("compressed frame length cannot be read (zstd error code {code})"),
        Failure::FrameLengthMismatch { expected, actual } => {
            format!("compressed frame length is {actual} bytes, but {expected} bytes were declared")
        }
        Failure::ContentSize => "decoded content size cannot be read".to_owned(),
        Failure::ContentSizeMismatch { expected, actual } => match actual {
            Some(actual) => format!("decoded content size is {actual} bytes, but {expected} bytes were declared"),
            None => format!("decoded content size is absent, but {expected} bytes were declared"),
        },
        Failure::MissingHeaderByte { offset } => {
            format!("compressed frame header is missing byte {offset}")
        }
        Failure::InvalidHeaderFlags { descriptor } => {
            format!("compressed frame header has invalid flags 0x{descriptor:02X}")
        }
        Failure::WindowSizeOverflow { descriptor } => {
            format!("compressed frame window overflows for descriptor 0x{descriptor:02X}")
        }
        Failure::WindowSizeExceeded { actual, maximum } => {
            format!("compressed frame window is {actual} bytes, but the configured maximum is {maximum}")
        }
        Failure::Decoding { code } => format!("decompression failed (zstd error code {code})"),
        Failure::DecodedLengthMismatch { expected, actual } => {
            format!("decoded length is {actual} bytes, but {expected} bytes were declared")
        }
    }
}

fn format_utf8_failure(failure: bray_diagnostics::DiagnosticInterfaceUtf8Failure) -> String {
    use bray_diagnostics::DiagnosticInterfaceUtf8Failure as Failure;

    match failure {
        Failure::InvalidSequence { error_length: Some(length) } => format!("invalid byte sequence has length {length}"),
        Failure::InvalidSequence { error_length: None } => "invalid byte sequence length is unavailable".to_owned(),
        Failure::IncompleteSequence => "input ends within a character".to_owned(),
    }
}

fn format_context(context: &bray_diagnostics::DiagnosticInterfaceValidationContext) -> String {
    use bray_diagnostics::DiagnosticInterfaceValidationContext as Context;

    match context {
        Context::Artifact => "package interface".to_owned(),
        Context::Header => "package-interface header".to_owned(),
        Context::Directory => "package-interface section directory".to_owned(),
        Context::DirectoryEntry { index, raw_tag } => {
            format!("package-interface directory entry {index} with section tag {raw_tag}")
        }
        Context::ImplementationEntry { index, raw_kind } => {
            format!("package-interface implementation entry {index} with category {raw_kind}")
        }
        Context::Section(section) => {
            format!("package-interface {} section", format_english_interface_section(*section))
        }
        Context::Record { section, index } => {
            format!(
                "record {index} in package-interface {} section",
                format_english_interface_section(*section)
            )
        }
        Context::SemanticRecord { kind, index } => {
            format!(
                "package-interface {} semantic record {index}",
                format_english_semantic_record_kind(*kind)
            )
        }
        Context::DependencyContract { index } => format!("package-interface dependency contract {index}"),
        Context::ExecutableTemplate => "executable template".to_owned(),
        Context::ExternalSymbolKey { component } => {
            format!("package-interface external symbol key component {component}")
        }
    }
}

fn format_digest_mismatch(
    name: &str,
    expected: &bray_diagnostics::DiagnosticArtifactDigest,
    actual: &bray_diagnostics::DiagnosticArtifactDigest,
) -> String {
    format!(
        "package interface declares {name} {}, but retained content has {}",
        format_english_artifact_digest(expected),
        format_english_artifact_digest(actual),
    )
}

fn format_package_interface_identity(identity: &bray_diagnostics::DiagnosticPackageInterfaceIdentity) -> String {
    format!(
        "{} product '{}/{}' at version '{}' with public surface '{}'",
        format_english_interface_product_kind(identity.product_kind()),
        identity.package(),
        identity.product(),
        identity.version(),
        identity.public_surface(),
    )
}

fn format_interface_dependency(dependency: Option<&bray_diagnostics::DiagnosticInterfaceDependency>) -> String {
    let Some(dependency) = dependency else {
        return "absent".to_owned();
    };

    format!(
        "package product '{}/{}' with content hash 0x{}",
        dependency.package(),
        dependency.product(),
        hex_bytes(dependency.content()),
    )
}

/// Counts bytes in a singular or plural phrase.
fn byte_count(count: u64) -> String {
    if count == 1 {
        "1 byte".to_owned()
    } else {
        format!("{count} bytes")
    }
}

fn hex_bytes(bytes: &[u8]) -> String {
    let mut text = String::with_capacity(bytes.len() * 2);

    for byte in bytes {
        use std::fmt::Write;

        let _ = write!(text, "{byte:02X}");
    }

    text
}

const fn format_english_interface_product_kind(kind: bray_diagnostics::DiagnosticInterfaceProductKind) -> &'static str {
    match kind {
        bray_diagnostics::DiagnosticInterfaceProductKind::Library => "library",
        bray_diagnostics::DiagnosticInterfaceProductKind::Executable => "executable",
        bray_diagnostics::DiagnosticInterfaceProductKind::Test => "test",
    }
}

const fn format_english_integer_target(target: bray_diagnostics::DiagnosticInterfaceIntegerTarget) -> &'static str {
    match target {
        bray_diagnostics::DiagnosticInterfaceIntegerTarget::U16 => "a 16-bit unsigned integer",
        bray_diagnostics::DiagnosticInterfaceIntegerTarget::U32 => "a 32-bit unsigned integer",
        bray_diagnostics::DiagnosticInterfaceIntegerTarget::U64 => "a 64-bit unsigned integer",
        bray_diagnostics::DiagnosticInterfaceIntegerTarget::Usize => "a host-sized unsigned integer",
    }
}

/// Puts the English indefinite article before a value kind phrase.
fn with_article(phrase: &str) -> String {
    let article = if phrase.starts_with(['a', 'e', 'i', 'o', 'u']) {
        "an"
    } else {
        "a"
    };

    format!("{article} {phrase}")
}
