use super::super::super::DiagnosticProblemJson;
use super::super::identity::{DiagnosticProblemFieldJson, DiagnosticProblemFieldValueJson};
use super::problem::{interface_symbol_graph_problem_json, problem, problem_count_u64, problem_text};

pub(in crate::output::diagnostic::json) fn interface_validation_failure_json(
    failure: &bray_diagnostics::DiagnosticInterfaceValidationFailure,
) -> DiagnosticProblemJson {
    use bray_diagnostics::DiagnosticInterfaceValidationFailure as Failure;

    match failure {
        Failure::InvalidMagic { actual } => problem(failure.as_str(), [problem_text("actual", hex_bytes(actual))]),
        Failure::UnsupportedFormatRevision { expected, actual }
        | Failure::UnsupportedLanguageRevision { expected, actual } => problem(
            failure.as_str(),
            [
                problem_count_u64("expected", *expected),
                problem_count_u64("actual", *actual),
            ],
        ),
        Failure::UnsupportedByteOrder { expected, actual } => problem(
            failure.as_str(),
            [
                problem_count_u64("expected", u64::from(*expected)),
                problem_count_u64("actual", u64::from(*actual)),
            ],
        ),
        Failure::UnsupportedRequiredFlags { actual } => {
            problem(failure.as_str(), [problem_count_u64("actual", *actual)])
        }
        Failure::Truncated {
            context,
            field,
            offset,
            expected_length,
            actual_length,
        } => problem(
            failure.as_str(),
            validation_context_fields(context).into_iter().chain([
                problem_text("field", field.as_str()),
                problem_count_u64("offset", *offset),
                problem_count_u64("expected_length", *expected_length),
                problem_count_u64("actual_length", *actual_length),
            ]),
        ),
        Failure::TrailingBytes { context, offset, count } => problem(
            failure.as_str(),
            validation_context_fields(context).into_iter().chain([
                problem_count_u64("offset", *offset),
                problem_count_u64("count", *count),
            ]),
        ),
        Failure::Malformed { context, cause } => problem(
            failure.as_str(),
            validation_context_fields(context)
                .into_iter()
                .chain(malformed_cause_fields(*cause)),
        ),
        Failure::InvalidUtf8 { context, field, offset, length, cause } => problem(
            failure.as_str(),
            validation_context_fields(context)
                .into_iter()
                .chain([
                    problem_text("field", field.as_str()),
                    problem_count_u64("offset", *offset),
                    problem_count_u64("length", *length),
                    problem_text("cause", cause.as_str()),
                ])
                .chain(utf8_failure_fields(*cause)),
        ),
        Failure::Compression { context, cause } => problem(
            failure.as_str(),
            validation_context_fields(context)
                .into_iter()
                .chain(compression_failure_fields(*cause)),
        ),
        Failure::DigestUnavailable { context, field } => problem(
            failure.as_str(),
            validation_context_fields(context)
                .into_iter()
                .chain([problem_text("field", field.as_str())]),
        ),
        Failure::AllocationUnavailable { context, field, requested } => problem(
            failure.as_str(),
            validation_context_fields(context).into_iter().chain([
                problem_text("field", field.as_str()),
                problem_count_u64("requested", *requested),
            ]),
        ),
        Failure::SurfaceBuild { cause } => problem(
            failure.as_str(),
            [DiagnosticProblemFieldJson {
                name: "cause",
                value: DiagnosticProblemFieldValueJson::Problem(Box::new(interface_symbol_graph_problem_json(cause))),
            }],
        ),
        Failure::ArtifactHashMismatch { expected, actual }
        | Failure::ContentHashMismatch { expected, actual }
        | Failure::RuntimeRequirementsIdentityMismatch { expected, actual } => {
            problem(failure.as_str(), digest_fields(expected, actual))
        }
        Failure::PayloadChecksumMismatch { context, expected, actual }
        | Failure::PayloadContentHashMismatch { context, expected, actual } => problem(
            failure.as_str(),
            validation_context_fields(context)
                .into_iter()
                .chain(digest_fields(expected, actual)),
        ),
        Failure::SpecializationKeyMismatch { expected, actual }
        | Failure::ImplementationConfigurationMismatch { expected, actual }
        | Failure::ExecutableTemplateTargetMismatch { expected, actual } => problem(
            failure.as_str(),
            [
                problem_text("expected", hex_bytes(expected)),
                problem_text("actual", hex_bytes(actual)),
            ],
        ),
        Failure::InvalidPackageVersion { context, text } => problem(
            failure.as_str(),
            validation_context_fields(context)
                .into_iter()
                .chain([problem_text("text", text.as_ref())]),
        ),
        Failure::ImplementationInterfaceIdentityMismatch { expected, actual } => problem(
            failure.as_str(),
            [
                nested_problem("expected", package_interface_identity_json(expected)),
                nested_problem("actual", package_interface_identity_json(actual)),
            ],
        ),
        Failure::ImplementationDependencyMismatch { index, expected, actual } => problem(
            failure.as_str(),
            [
                problem_count_u64("index", *index),
                nested_problem("expected", interface_dependency_json(expected.as_deref())),
                nested_problem("actual", interface_dependency_json(actual.as_deref())),
            ],
        ),
        Failure::SectionChecksumMismatch { section, expected, actual }
        | Failure::SectionContentHashMismatch { section, expected, actual } => problem(
            failure.as_str(),
            [problem_text("section", section.as_str())]
                .into_iter()
                .chain(digest_fields(expected, actual)),
        ),
        Failure::UnknownSectionChecksumMismatch { raw_tag, expected, actual } => problem(
            failure.as_str(),
            [problem_count_u64("raw_tag", u64::from(*raw_tag))]
                .into_iter()
                .chain(digest_fields(expected, actual)),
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
            let mut fields = vec![problem_text("cause", cause.as_str())];

            if let Some(unit) = unit {
                fields.push(problem_text("unit", hex_bytes(unit)));
            }

            if let Some(expected) = expected {
                fields.push(problem_text("expected", hex_bytes(expected)));
            }

            if let Some(actual) = actual {
                fields.push(problem_text("actual", hex_bytes(actual)));
            }

            if let Some(owner) = owner {
                fields.push(problem_count_u64("owner", u64::from(*owner)));
            }

            if let Some(target) = expected_target {
                fields.push(problem_text("expected_target", target.as_str()));
            }

            if let Some(target) = actual_target {
                fields.push(problem_text("actual_target", target.as_str()));
            }

            if let Some(path) = path {
                fields.push(problem_text("path", path.display().to_string()));
            }

            if let Some(kind) = io_error_kind {
                fields.push(problem_text("io_error_kind", kind.as_str()));
            }

            problem(failure.as_str(), fields)
        }
        Failure::ResourceLimitExceeded { limit, actual, maximum } => problem(
            failure.as_str(),
            [
                problem_text("limit", limit.as_str()),
                problem_count_u64("actual", *actual),
                problem_count_u64("maximum", *maximum),
            ],
        ),
    }
}

fn validation_context_fields(
    context: &bray_diagnostics::DiagnosticInterfaceValidationContext,
) -> Vec<DiagnosticProblemFieldJson> {
    use bray_diagnostics::DiagnosticInterfaceValidationContext as Context;

    let mut fields = vec![problem_text("context", context.as_str())];

    match context {
        Context::Artifact | Context::Header | Context::Directory | Context::ExecutableTemplate => {}
        Context::DirectoryEntry { index, raw_tag } => {
            fields.push(problem_count_u64("directory_index", *index));
            fields.push(problem_count_u64("raw_tag", u64::from(*raw_tag)));
        }
        Context::ImplementationEntry { index, raw_kind } => {
            fields.push(problem_count_u64("implementation_index", *index));
            fields.push(problem_count_u64("raw_kind", u64::from(*raw_kind)));
        }
        Context::Section(section) => fields.push(problem_text("section", section.as_str())),
        Context::Record { section, index } => {
            fields.push(problem_text("section", section.as_str()));
            fields.push(problem_count_u64("record", *index));
        }
        Context::SemanticRecord { kind, index } => {
            fields.push(problem_text("record_kind", kind.as_str()));
            fields.push(problem_count_u64("record", *index));
        }
        Context::DependencyContract { index } => fields.push(problem_count_u64("dependency_contract", *index)),
        Context::ExternalSymbolKey { component } => {
            fields.push(problem_count_u64("component", *component));
        }
    }

    fields
}

fn package_interface_identity_json(
    identity: &bray_diagnostics::DiagnosticPackageInterfaceIdentity,
) -> DiagnosticProblemJson {
    problem(
        "package_interface_identity",
        [
            problem_text("package", (identity.package()).as_str()),
            problem_text("version", (identity.version()).as_str()),
            problem_text("product", (identity.product()).as_str()),
            problem_text("product_kind", identity.product_kind().as_str()),
            problem_text("public_surface", (identity.public_surface()).as_str()),
        ],
    )
}

fn interface_dependency_json(
    dependency: Option<&bray_diagnostics::DiagnosticInterfaceDependency>,
) -> DiagnosticProblemJson {
    let Some(dependency) = dependency else {
        return problem("absent", []);
    };

    problem(
        "interface_dependency",
        [
            problem_text("package", (dependency.package()).as_str()),
            problem_text("product", (dependency.product()).as_str()),
            problem_text("content", hex_bytes(dependency.content())),
        ],
    )
}

fn nested_problem(name: &'static str, value: DiagnosticProblemJson) -> DiagnosticProblemFieldJson {
    DiagnosticProblemFieldJson {
        name,
        value: DiagnosticProblemFieldValueJson::Problem(Box::new(value)),
    }
}

fn malformed_cause_fields(
    cause: bray_diagnostics::DiagnosticInterfaceMalformedCause,
) -> Vec<DiagnosticProblemFieldJson> {
    use bray_diagnostics::DiagnosticInterfaceMalformedCause as Cause;

    let mut fields = vec![problem_text("cause", cause.as_str())];

    match cause {
        Cause::SectionMissing => {}
        Cause::Missing { field } | Cause::InvalidValue { field } | Cause::Unsupported { field } => {
            fields.push(problem_text("field", field.as_str()));
        }
        Cause::InvalidDiscriminant { field, actual } => {
            fields.push(problem_text("field", field.as_str()));
            fields.push(problem_count_u64("actual", actual));
        }
        Cause::CountMismatch { field, expected, actual } | Cause::LengthMismatch { field, expected, actual } => {
            fields.push(problem_text("field", field.as_str()));
            fields.push(problem_count_u64("expected", expected));
            fields.push(problem_count_u64("actual", actual));
        }
        Cause::MissingAt { field, index }
        | Cause::InvalidValueAt { field, index }
        | Cause::OrderingViolationAt { field, index }
        | Cause::DuplicateAt { field, index }
        | Cause::UndeclaredReference { field, index } => {
            fields.push(problem_text("field", field.as_str()));
            fields.push(problem_count_u64("index", index));
        }
        Cause::InvalidReference { field, index, available } => {
            fields.push(problem_text("field", field.as_str()));
            fields.push(problem_count_u64("index", index));
            fields.push(problem_count_u64("available", available));
        }
        Cause::PositionPastSequence { field, position, count } => {
            fields.push(problem_text("field", field.as_str()));
            fields.push(problem_count_u64("position", position));
            fields.push(problem_count_u64("count", count));
        }
        Cause::OrderingViolation { field, previous, actual } => {
            fields.push(problem_text("field", field.as_str()));
            fields.push(problem_count_u64("previous", previous));
            fields.push(problem_count_u64("actual", actual));
        }
        Cause::Duplicate { field, index } | Cause::Cycle { field, index } => {
            fields.push(problem_text("field", field.as_str()));
            fields.push(problem_count_u64("index", index));
        }
        Cause::NumericOverflow { field, value, target } => {
            fields.push(problem_text("field", field.as_str()));
            fields.push(problem_count_u64("value", value));
            fields.push(problem_text("target", target.as_str()));
        }
        Cause::RangeOverflow { offset, length } => {
            fields.push(problem_count_u64("offset", offset));
            fields.push(problem_count_u64("length", length));
        }
        Cause::RangeOverlap {
            offset,
            length,
            conflicting_offset,
            conflicting_length,
        } => {
            fields.push(problem_count_u64("offset", offset));
            fields.push(problem_count_u64("length", length));
            fields.push(problem_count_u64("conflicting_offset", conflicting_offset));
            fields.push(problem_count_u64("conflicting_length", conflicting_length));
        }
        Cause::InvalidSemanticValue { field, defect } => {
            fields.push(problem_text("field", field.as_str()));
            fields.push(problem_text("defect", defect.as_str()));
        }
        Cause::SemanticRule { rule, subject } => push_rule(&mut fields, rule.as_str(), subject),
        Cause::DeclarationRule { rule, subject } => push_rule(&mut fields, rule.as_str(), subject),
        Cause::TemplateRule { rule, subject } => push_rule(&mut fields, rule.as_str(), subject),
        Cause::TargetPropertyValueKind { property, expected, actual } => {
            fields.push(problem_text("property", property));
            fields.push(problem_text("expected", expected.as_str()));
            fields.push(problem_text("actual", actual.as_str()));
        }
        Cause::ExecutableTemplateRule { rule, subject } => push_rule(&mut fields, rule.as_str(), subject),
        Cause::UnitRule { rule, site, subject } => {
            fields.push(problem_text("rule", rule.as_str()));
            fields.push(problem_text("site", site.as_str()));

            if let Some(slot) = site.slot() {
                fields.push(problem_count_u64("site_slot", u64::from(slot)));
            }

            if let Some(subject) = subject {
                fields.push(problem_text("subject", subject.as_str()));
                fields.push(problem_count_u64("subject_slot", u64::from(subject.slot())));
            }
        }
        Cause::ValueMismatch { field, expected, actual } => {
            fields.push(problem_text("field", field.as_str()));
            fields.push(problem_count_u64("expected", expected));
            fields.push(problem_count_u64("actual", actual));
        }
        Cause::InvalidAlignment { field, value, alignment } => {
            fields.push(problem_text("field", field.as_str()));
            fields.push(problem_count_u64("value", value));
            fields.push(problem_count_u64("alignment", alignment));
        }
    }

    fields
}

fn push_rule(
    fields: &mut Vec<DiagnosticProblemFieldJson>,
    rule: &'static str,
    subject: Option<bray_diagnostics::DiagnosticInterfaceSemanticSubject>,
) {
    fields.push(problem_text("rule", rule));

    if let Some(subject) = subject {
        fields.push(problem_text("subject", subject.as_str()));
        fields.push(problem_count_u64("subject_slot", u64::from(subject.slot())));
    }
}

fn compression_failure_fields(
    failure: bray_diagnostics::DiagnosticInterfaceCompressionFailure,
) -> Vec<DiagnosticProblemFieldJson> {
    use bray_diagnostics::DiagnosticInterfaceCompressionFailure as Failure;

    let mut fields = vec![problem_text("cause", failure.as_str())];

    match failure {
        Failure::FrameLengthMismatch { expected, actual } | Failure::DecodedLengthMismatch { expected, actual } => {
            fields.push(problem_count_u64("expected", expected));
            fields.push(problem_count_u64("actual", actual));
        }
        Failure::ContentSizeMismatch { expected, actual } => {
            fields.push(problem_count_u64("expected", expected));

            if let Some(actual) = actual {
                fields.push(problem_count_u64("actual", actual));
            }
        }
        Failure::FrameLength { code } | Failure::Encoding { code } | Failure::Decoding { code } => {
            fields.push(problem_count_u64("zstd_error_code", code));
        }
        Failure::MissingHeaderByte { offset } => {
            fields.push(problem_count_u64("offset", offset));
        }
        Failure::InvalidHeaderFlags { descriptor } | Failure::WindowSizeOverflow { descriptor } => {
            fields.push(problem_count_u64("descriptor", u64::from(descriptor)));
        }
        Failure::WindowSizeExceeded { actual, maximum } => {
            fields.push(problem_count_u64("actual", actual));
            fields.push(problem_count_u64("maximum", maximum));
        }
        Failure::ContentSize => {}
    }

    fields
}

fn utf8_failure_fields(failure: bray_diagnostics::DiagnosticInterfaceUtf8Failure) -> Vec<DiagnosticProblemFieldJson> {
    match failure {
        bray_diagnostics::DiagnosticInterfaceUtf8Failure::InvalidSequence { error_length: Some(length) } => {
            vec![problem_count_u64("error_length", length)]
        }
        bray_diagnostics::DiagnosticInterfaceUtf8Failure::InvalidSequence { error_length: None }
        | bray_diagnostics::DiagnosticInterfaceUtf8Failure::IncompleteSequence => Vec::new(),
    }
}

fn digest_fields(
    expected: &bray_diagnostics::DiagnosticArtifactDigest,
    actual: &bray_diagnostics::DiagnosticArtifactDigest,
) -> [DiagnosticProblemFieldJson; 2] {
    [
        problem_text("expected", digest_text(expected)),
        problem_text("actual", digest_text(actual)),
    ]
}

fn digest_text(digest: &bray_diagnostics::DiagnosticArtifactDigest) -> String {
    format!("{}:{}", digest.algorithm().as_str(), hex_bytes(digest.bytes()))
}

fn hex_bytes(bytes: &[u8]) -> String {
    let mut text = String::with_capacity(bytes.len() * 2);

    for byte in bytes {
        use std::fmt::Write;

        let _ = write!(text, "{byte:02x}");
    }

    text
}

#[cfg(test)]
mod tests {
    use bray_diagnostics::{
        DiagnosticInterfaceMalformedCause, DiagnosticInterfaceValidationContext, DiagnosticInterfaceValidationFailure,
        DiagnosticMirValidationRule, DiagnosticMirValidationSite, DiagnosticMirValidationSubject,
    };

    use super::interface_validation_failure_json;

    #[test]
    fn invalid_semantic_values_serialize_their_field_and_defect() {
        let value = interface_validation_failure_json(&DiagnosticInterfaceValidationFailure::Malformed {
            context: DiagnosticInterfaceValidationContext::ExecutableTemplate,
            cause: DiagnosticInterfaceMalformedCause::InvalidSemanticValue {
                field: bray_diagnostics::DiagnosticInterfaceValidationField::Constant,
                defect: bray_diagnostics::DiagnosticSemanticValueDefect::IntegerNegativeZero,
            },
        });

        let value = serde_json::to_value(value).expect("fixture JSON must serialize");

        assert_eq!(
            value,
            serde_json::json!({
                "reason": "malformed",
                "context": [
                    {"name": "context", "value": {"kind": "text", "value": "executable_template"}},
                    {"name": "cause", "value": {"kind": "text", "value": "invalid_semantic_value"}},
                    {"name": "field", "value": {"kind": "text", "value": "constant"}},
                    {"name": "defect", "value": {"kind": "text", "value": "integer_negative_zero"}}
                ]
            })
        );
    }

    #[test]
    fn broken_declaration_rules_serialize_their_cause_kind_rule_key_and_subject() {
        let value = interface_validation_failure_json(&DiagnosticInterfaceValidationFailure::Malformed {
            context: DiagnosticInterfaceValidationContext::ExecutableTemplate,
            cause: DiagnosticInterfaceMalformedCause::DeclarationRule {
                rule: bray_diagnostics::DiagnosticInterfaceDeclarationRule::SignatureOwnerNotCallable,
                subject: Some(bray_diagnostics::DiagnosticInterfaceSemanticSubject::Declaration(4)),
            },
        });

        let value = serde_json::to_value(value).expect("fixture JSON must serialize");

        assert_eq!(
            value,
            serde_json::json!({
                "reason": "malformed",
                "context": [
                    {"name": "context", "value": {"kind": "text", "value": "executable_template"}},
                    {"name": "cause", "value": {"kind": "text", "value": "declaration_rule"}},
                    {"name": "rule", "value": {"kind": "text", "value": "signature_owner_not_callable"}},
                    {"name": "subject", "value": {"kind": "text", "value": "declaration"}},
                    {"name": "subject_slot", "value": {"kind": "count", "value": 4}}
                ]
            })
        );
    }

    #[test]
    fn broken_unit_rules_serialize_their_rule_key_site_and_subject() {
        let value = interface_validation_failure_json(&DiagnosticInterfaceValidationFailure::Malformed {
            context: DiagnosticInterfaceValidationContext::ExecutableTemplate,
            cause: DiagnosticInterfaceMalformedCause::UnitRule {
                rule: DiagnosticMirValidationRule::EdgeArgumentType,
                site: DiagnosticMirValidationSite::BlockEnd(3),
                subject: Some(DiagnosticMirValidationSubject::Block(7)),
            },
        });

        let value = serde_json::to_value(value).expect("fixture JSON must serialize");

        assert_eq!(
            value,
            serde_json::json!({
                "reason": "malformed",
                "context": [
                    {"name": "context", "value": {"kind": "text", "value": "executable_template"}},
                    {"name": "cause", "value": {"kind": "text", "value": "unit_rule"}},
                    {"name": "rule", "value": {"kind": "text", "value": "edge_argument_type"}},
                    {"name": "site", "value": {"kind": "text", "value": "block_end"}},
                    {"name": "site_slot", "value": {"kind": "count", "value": 3}},
                    {"name": "subject", "value": {"kind": "text", "value": "block"}},
                    {"name": "subject_slot", "value": {"kind": "count", "value": 7}}
                ]
            })
        );
    }
}
