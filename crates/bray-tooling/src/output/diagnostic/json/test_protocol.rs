use bray_diagnostics::{
    DiagnosticTestProtocolContext, DiagnosticTestProtocolLimitExceeded, DiagnosticTestProtocolMalformed,
    DiagnosticTestProtocolMalformedCause,
};
use serde::Serialize;

/// Returns the JSON form of a malformed test catalog or test host message.
pub fn test_protocol_malformed_json(failure: DiagnosticTestProtocolMalformed) -> serde_json::Value {
    serde_json::to_value(DiagnosticTestProtocolMalformedJson::from_failure(failure))
        .expect("test protocol JSON has only string keys")
}

/// Returns the JSON form of a test catalog or test host message that exceeds a protocol bound.
pub fn test_protocol_limit_json(limit: DiagnosticTestProtocolLimitExceeded) -> serde_json::Value {
    serde_json::to_value(DiagnosticTestProtocolLimitExceededJson::from_limit(limit))
        .expect("test protocol JSON has only string keys")
}

#[derive(Serialize)]
pub(in crate::output::diagnostic::json) struct DiagnosticTestProtocolContextJson {
    kind: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    index: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    segment: Option<u64>,
}

impl DiagnosticTestProtocolContextJson {
    const fn from_context(context: DiagnosticTestProtocolContext) -> Self {
        Self {
            kind: context.as_str(),
            index: context.index(),
            segment: context.segment(),
        }
    }
}

#[derive(Serialize)]
pub(in crate::output::diagnostic::json) struct DiagnosticTestProtocolMalformedJson {
    context: DiagnosticTestProtocolContextJson,
    cause: DiagnosticTestProtocolMalformedCauseJson,
}

impl DiagnosticTestProtocolMalformedJson {
    pub(in crate::output::diagnostic::json) fn from_failure(failure: DiagnosticTestProtocolMalformed) -> Self {
        Self {
            context: DiagnosticTestProtocolContextJson::from_context(failure.context),
            cause: DiagnosticTestProtocolMalformedCauseJson::from_cause(failure.cause),
        }
    }
}

#[derive(Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum DiagnosticTestProtocolMalformedCauseJson {
    Truncated {
        field: &'static str,
        part: &'static str,
        required: u64,
        remaining: u64,
    },
    UnexpectedMagic {
        expected: String,
        actual: String,
    },
    InvalidDiscriminant {
        field: &'static str,
        actual: u64,
    },
    InvalidPresence {
        field: &'static str,
        actual: u64,
    },
    LengthMismatch {
        field: &'static str,
        expected: u64,
        actual: u64,
    },
    Empty {
        field: &'static str,
    },
    InvalidName {
        field: &'static str,
    },
    ReversedSourceRange {
        start: u32,
        end: u32,
    },
    GeneratedSourceFile {
        actual: u32,
    },
    InvalidUtf8 {
        field: &'static str,
        offset: u64,
    },
    TrailingBytes {
        count: u64,
    },
    InheritedStreamBytes {
        count: u64,
    },
    InheritedStreamDiscardedBytes {
        count: u64,
    },
    DiscardedStreamBytes {
        count: u64,
    },
    DiscardedStreamDiscardedBytes {
        count: u64,
    },
    DiscardedStreamFailure,
}

impl DiagnosticTestProtocolMalformedCauseJson {
    fn from_cause(cause: DiagnosticTestProtocolMalformedCause) -> Self {
        use DiagnosticTestProtocolMalformedCause as Cause;

        match cause {
            Cause::Truncated { field, part, required, remaining } => Self::Truncated {
                field: field.as_str(),
                part: part.as_str(),
                required,
                remaining,
            },
            Cause::UnexpectedMagic { expected, actual } => Self::UnexpectedMagic {
                expected: bray_base::lowercase_hex(&expected),
                actual: bray_base::lowercase_hex(&actual),
            },
            Cause::InvalidDiscriminant { field, actual } => Self::InvalidDiscriminant { field: field.as_str(), actual },
            Cause::InvalidPresence { field, actual } => Self::InvalidPresence { field: field.as_str(), actual },
            Cause::LengthMismatch { field, expected, actual } => {
                Self::LengthMismatch { field: field.as_str(), expected, actual }
            }
            Cause::Empty { field } => Self::Empty { field: field.as_str() },
            Cause::InvalidName { field } => Self::InvalidName { field: field.as_str() },
            Cause::ReversedSourceRange { start, end } => Self::ReversedSourceRange { start, end },
            Cause::GeneratedSourceFile { actual } => Self::GeneratedSourceFile { actual },
            Cause::InvalidUtf8 { field, offset } => Self::InvalidUtf8 { field: field.as_str(), offset },
            Cause::TrailingBytes { count } => Self::TrailingBytes { count },
            Cause::InheritedStreamBytes { count } => Self::InheritedStreamBytes { count },
            Cause::InheritedStreamDiscardedBytes { count } => Self::InheritedStreamDiscardedBytes { count },
            Cause::DiscardedStreamBytes { count } => Self::DiscardedStreamBytes { count },
            Cause::DiscardedStreamDiscardedBytes { count } => Self::DiscardedStreamDiscardedBytes { count },
            Cause::DiscardedStreamFailure => Self::DiscardedStreamFailure,
        }
    }
}

#[derive(Serialize)]
pub(in crate::output::diagnostic::json) struct DiagnosticTestProtocolLimitExceededJson {
    context: DiagnosticTestProtocolContextJson,
    limit: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    field: Option<&'static str>,
    actual: u64,
    maximum: u64,
}

impl DiagnosticTestProtocolLimitExceededJson {
    pub(in crate::output::diagnostic::json) fn from_limit(limit: DiagnosticTestProtocolLimitExceeded) -> Self {
        Self {
            context: DiagnosticTestProtocolContextJson::from_context(limit.context),
            limit: limit.limit.as_str(),
            field: limit.limit.field().map(bray_diagnostics::DiagnosticTestProtocolField::as_str),
            actual: limit.actual,
            maximum: limit.maximum,
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use bray_diagnostics::{
        DiagnosticTestProtocolContext as Context, DiagnosticTestProtocolField as Field,
        DiagnosticTestProtocolLimit as Limit, DiagnosticTestProtocolLimitExceeded, DiagnosticTestProtocolMalformed,
        DiagnosticTestProtocolMalformedCause as Cause, DiagnosticTestProtocolPart as Part,
    };
    use serde_json::json;

    use super::{test_protocol_limit_json, test_protocol_malformed_json};

    #[test]
    fn every_field_has_its_own_json_key() {
        let keys = Field::ALL.iter().map(|field| field.as_str()).collect::<BTreeSet<_>>();

        assert_eq!(keys.len(), Field::ALL.len());
    }

    #[test]
    fn every_cause_serializes_under_its_key_with_its_values() {
        let field = Field::TestName;

        let cases = [
            (
                Cause::Truncated {
                    field,
                    part: Part::Length,
                    required: 4,
                    remaining: 1,
                },
                json!({ "kind": "truncated", "field": "test_name", "part": "length", "required": 4, "remaining": 1 }),
            ),
            (
                Cause::UnexpectedMagic { expected: [1; 8], actual: [2; 8] },
                json!({ "kind": "unexpected_magic", "expected": "0101010101010101", "actual": "0202020202020202" }),
            ),
            (
                Cause::InvalidDiscriminant { field, actual: 3 },
                json!({ "kind": "invalid_discriminant", "field": "test_name", "actual": 3 }),
            ),
            (
                Cause::InvalidPresence { field, actual: 4 },
                json!({ "kind": "invalid_presence", "field": "test_name", "actual": 4 }),
            ),
            (
                Cause::LengthMismatch { field, expected: 32, actual: 31 },
                json!({ "kind": "length_mismatch", "field": "test_name", "expected": 32, "actual": 31 }),
            ),
            (Cause::Empty { field }, json!({ "kind": "empty", "field": "test_name" })),
            (
                Cause::InvalidName { field },
                json!({ "kind": "invalid_name", "field": "test_name" }),
            ),
            (
                Cause::ReversedSourceRange { start: 9, end: 3 },
                json!({ "kind": "reversed_source_range", "start": 9, "end": 3 }),
            ),
            (
                Cause::GeneratedSourceFile { actual: 7 },
                json!({ "kind": "generated_source_file", "actual": 7 }),
            ),
            (
                Cause::InvalidUtf8 { field, offset: 5 },
                json!({ "kind": "invalid_utf8", "field": "test_name", "offset": 5 }),
            ),
            (
                Cause::TrailingBytes { count: 2 },
                json!({ "kind": "trailing_bytes", "count": 2 }),
            ),
            (
                Cause::InheritedStreamBytes { count: 1 },
                json!({ "kind": "inherited_stream_bytes", "count": 1 }),
            ),
            (
                Cause::InheritedStreamDiscardedBytes { count: 1 },
                json!({ "kind": "inherited_stream_discarded_bytes", "count": 1 }),
            ),
            (
                Cause::DiscardedStreamBytes { count: 1 },
                json!({ "kind": "discarded_stream_bytes", "count": 1 }),
            ),
            (
                Cause::DiscardedStreamDiscardedBytes { count: 1 },
                json!({ "kind": "discarded_stream_discarded_bytes", "count": 1 }),
            ),
            (Cause::DiscardedStreamFailure, json!({ "kind": "discarded_stream_failure" })),
        ];

        for (cause, expected) in cases {
            let json = test_protocol_malformed_json(DiagnosticTestProtocolMalformed {
                context: Context::ModulePathSegment { entry: 6, segment: 2 },
                cause,
            });

            assert_eq!(json["cause"], expected);

            assert_eq!(
                json["context"],
                json!({ "kind": "module_path_segment", "index": 6, "segment": 2 })
            );
        }
    }

    #[test]
    fn limits_serialize_their_bound_field_and_sizes() {
        assert_eq!(
            test_protocol_limit_json(DiagnosticTestProtocolLimitExceeded {
                context: Context::CatalogEntry { index: 1 },
                limit: Limit::Bytes(Field::TestName),
                actual: 2_000_000,
                maximum: 1_048_576,
            }),
            serde_json::json!({
                "context": { "kind": "catalog_entry", "index": 1 },
                "limit": "bytes",
                "field": "test_name",
                "actual": 2_000_000,
                "maximum": 1_048_576,
            })
        );
    }
}
