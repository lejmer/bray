use bray_diagnostics::{
    DiagnosticTestProtocolContext as Context, DiagnosticTestProtocolField as Field,
    DiagnosticTestProtocolLimit as Limit, DiagnosticTestProtocolLimitExceeded, DiagnosticTestProtocolMalformed,
    DiagnosticTestProtocolMalformedCause as Cause, DiagnosticTestProtocolPart as Part,
};

/// Describes a malformed part of the record that `record` names, such as "the test catalog at tests.braytest".
pub(crate) fn format_english_test_protocol_malformed(record: &str, failure: DiagnosticTestProtocolMalformed) -> String {
    format!("{} {}", format_subject(record, failure.context), format_cause(failure.cause))
}

/// Describes a part of the record that `record` names that exceeds a protocol bound.
pub(crate) fn format_english_test_protocol_limit(record: &str, limit: DiagnosticTestProtocolLimitExceeded) -> String {
    let DiagnosticTestProtocolLimitExceeded { context, limit, actual, maximum } = limit;

    let predicate = match limit {
        Limit::RecordBytes => format!("has {}, but at most {} are supported", bytes(actual), maximum),
        Limit::Items(field) => format!(
            "has {} with {actual} items, but at most {maximum} are supported",
            with_article(format_field(field))
        ),
        Limit::Bytes(field) => format!(
            "has {} of {}, but at most {maximum} are supported",
            with_article(format_field(field)),
            bytes(actual)
        ),
    };

    format!("{} {predicate}", format_subject(record, context))
}

fn format_cause(cause: Cause) -> String {
    match cause {
        Cause::Truncated { field, part, required, remaining } => {
            let remaining = match remaining {
                0 => "none remain".to_owned(),
                1 => "only 1 remains".to_owned(),
                count => format!("only {count} remain"),
            };

            let field = format_field(field);

            let part = match part {
                Part::PresenceMarker => format!("the presence marker of its {field}"),
                Part::Length => format!("the length of its {field}"),
                Part::ItemCount => format!("the item count of its {field}"),
                Part::Value => format!("its {field}"),
            };

            format!("needs {} for {part}, but {remaining}", bytes(required))
        }
        Cause::UnexpectedMagic { expected, actual } => {
            format!(
                "starts with record marker {}, but {} is required",
                super::value::format_hex_bytes(&actual),
                super::value::format_hex_bytes(&expected)
            )
        }
        Cause::InvalidDiscriminant { field, actual } => format!("has unknown {} value {actual}", format_field(field)),
        Cause::InvalidPresence { field, actual } => {
            format!("has unknown presence marker {actual} for its {}", format_field(field))
        }
        Cause::LengthMismatch { field, expected, actual } => format!(
            "has {} of {}, but it must have {}",
            with_article(format_field(field)),
            bytes(actual),
            bytes(expected)
        ),
        Cause::Empty { field } => format!("has an empty {}", format_field(field)),
        Cause::InvalidName { field } => {
            format!("has {} that is not spelled as a valid name", with_article(format_field(field)))
        }
        Cause::ReversedSourceRange { start, end } => {
            format!("has a source range that starts at offset {start}, after its end at offset {end}")
        }
        Cause::GeneratedSourceFile { actual } => {
            format!("has source file identity {actual}, which belongs to generated sources")
        }
        Cause::InvalidUtf8 { field, offset } => {
            format!(
                "has {} that is not valid UTF-8 at byte {offset}",
                with_article(format_field(field))
            )
        }
        Cause::TrailingBytes { count } => format!("has {} after its last field", bytes(count)),
        Cause::InheritedStreamBytes { count } => {
            format!("is an inherited stream that carries {}", captured_bytes(count))
        }
        Cause::InheritedStreamDiscardedBytes { count } => {
            format!("is an inherited stream that reports {}", discarded_bytes(count))
        }
        Cause::DiscardedStreamBytes { count } => {
            format!("is a discarded stream that carries {}", captured_bytes(count))
        }
        Cause::DiscardedStreamDiscardedBytes { count } => {
            format!("is a discarded stream that reports {}", discarded_bytes(count))
        }
        Cause::DiscardedStreamFailure => "is a discarded stream that reports a capture failure".to_owned(),
    }
}

fn format_subject(record: &str, context: Context) -> String {
    match context {
        Context::Record => record.to_owned(),
        Context::CatalogEntry { index } => format!("entry {index} of {record}"),
        Context::ModulePathSegment { entry, segment } => {
            format!("segment {segment} of the module path in entry {entry} of {record}")
        }
        Context::Outcome => format!("the outcome in {record}"),
        Context::SuppressedOutcome { index } => format!("suppressed outcome {index} in {record}"),
        Context::StandardOutput => format!("the standard output in {record}"),
        Context::StandardError => format!("the standard error in {record}"),
    }
}

const fn format_field(field: Field) -> &'static str {
    match field {
        Field::Magic => "record marker",
        Field::ProtocolVersion => "protocol version",
        Field::CommandId => "command identity",
        Field::CatalogDigest => "catalog digest",
        Field::EntryId => "catalog entry number",
        Field::TimeoutPolicy => "timeout policy",
        Field::TimeoutLimit => "timeout limit",
        Field::CapturePolicy => "capture policy",
        Field::PerStreamByteLimit => "per-stream capture limit",
        Field::InvocationByteLimit => "per-invocation capture limit",
        Field::ErrorType => "error type identity",
        Field::ControlKind => "control message kind",
        Field::SuppressedOutcomes => "suppressed outcome list",
        Field::OutcomeKind => "outcome kind",
        Field::PanicCause => "panic cause",
        Field::WorkerStage => "worker formation stage",
        Field::WorkerStatusCategory => "worker status category",
        Field::WorkerNativeCode => "worker native code",
        Field::PanicMessage => "panic message",
        Field::FailureMessage => "failure message",
        Field::AssertionMessage => "assertion message",
        Field::FormattedValue => "formatted error value",
        Field::CancellationSource => "cancellation source",
        Field::InfrastructureFailureKind => "infrastructure failure kind",
        Field::ClockStatusCategory => "clock status category",
        Field::ClockNativeCode => "clock native code",
        Field::DetailCode => "detail code",
        Field::HostTermination => "host termination kind",
        Field::ExitCode => "exit code",
        Field::Signal => "signal number",
        Field::StreamPolicy => "stream capture policy",
        Field::CapturedBytes => "captured output",
        Field::DiscardedByteCount => "discarded byte count",
        Field::StreamFailure => "stream capture failure",
        Field::StreamFailureKind => "stream capture failure kind",
        Field::PlatformCode => "platform code",
        Field::Source => "source location",
        Field::SourcePackage => "source package digest",
        Field::SourceFile => "source file identity",
        Field::SourceStart => "source range start",
        Field::SourceEnd => "source range end",
        Field::SourceVersion => "source version",
        Field::PackageName => "package name",
        Field::ProductName => "product name",
        Field::Entries => "entry list",
        Field::ModulePath => "module path",
        Field::ModulePathSegment => "module path segment",
        Field::TestName => "test name",
        Field::Execution => "execution mode",
        Field::ExecutionConstraint => "execution constraint",
        Field::ResultShape => "result shape",
        Field::LimitContext => "exceeded bound location",
        Field::LimitContextIndex => "exceeded bound location index",
        Field::LimitContextSegment => "exceeded bound module path segment",
        Field::LimitKind => "exceeded bound kind",
        Field::LimitField => "exceeded bound field",
        Field::LimitActual => "exceeded bound size",
        Field::LimitMaximum => "exceeded bound maximum",
        Field::CleanupExecutionScopes => "execution scope cleanup failures",
        Field::CleanupThreadAttachments => "thread attachment cleanup failures",
        Field::CleanupRetainedOwners => "retained owner cleanup failures",
        Field::CleanupEntryContinuations => "failed runtime steps around the test entry",
        Field::CleanupProductTaskEntries => "product task entry cleanup failures",
        Field::CleanupTimeoutRegistrations => "timeout registration cleanup failures",
    }
}

fn bytes(count: u64) -> String {
    match count {
        1 => "1 byte".to_owned(),
        count => format!("{count} bytes"),
    }
}

fn captured_bytes(count: u64) -> String {
    match count {
        1 => "1 captured byte".to_owned(),
        count => format!("{count} captured bytes"),
    }
}

fn discarded_bytes(count: u64) -> String {
    match count {
        1 => "1 discarded byte".to_owned(),
        count => format!("{count} discarded bytes"),
    }
}

fn with_article(phrase: &str) -> String {
    let article = if phrase.starts_with(['a', 'e', 'i', 'o', 'u']) {
        "an"
    } else {
        "a"
    };

    format!("{article} {phrase}")
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use bray_diagnostics::{
        DiagnosticTestProtocolContext as Context, DiagnosticTestProtocolField as Field,
        DiagnosticTestProtocolLimit as Limit, DiagnosticTestProtocolLimitExceeded, DiagnosticTestProtocolMalformed,
        DiagnosticTestProtocolMalformedCause as Cause, DiagnosticTestProtocolPart as Part,
    };

    use super::{format_english_test_protocol_limit, format_english_test_protocol_malformed, format_field};

    #[test]
    fn every_field_has_its_own_phrase() {
        let phrases = Field::ALL.iter().map(|field| format_field(*field)).collect::<BTreeSet<_>>();

        assert_eq!(phrases.len(), Field::ALL.len());
    }

    #[test]
    fn every_cause_and_context_renders_its_own_sentence() {
        let malformed = |context, cause| {
            format_english_test_protocol_malformed("the record", DiagnosticTestProtocolMalformed { context, cause })
        };

        let cases = [
            (
                Context::Record,
                Cause::Truncated {
                    field: Field::Magic,
                    part: Part::Value,
                    required: 8,
                    remaining: 0,
                },
                "the record needs 8 bytes for its record marker, but none remain",
            ),
            (
                Context::CatalogEntry { index: 2 },
                Cause::Truncated {
                    field: Field::TestName,
                    part: Part::Value,
                    required: 5,
                    remaining: 1,
                },
                "entry 2 of the record needs 5 bytes for its test name, but only 1 remains",
            ),
            (
                Context::CatalogEntry { index: 2 },
                Cause::Truncated {
                    field: Field::TestName,
                    part: Part::Length,
                    required: 4,
                    remaining: 2,
                },
                "entry 2 of the record needs 4 bytes for the length of its test name, but only 2 remain",
            ),
            (
                Context::Record,
                Cause::Truncated {
                    field: Field::Entries,
                    part: Part::ItemCount,
                    required: 4,
                    remaining: 3,
                },
                "the record needs 4 bytes for the item count of its entry list, but only 3 remain",
            ),
            (
                Context::Outcome,
                Cause::Truncated {
                    field: Field::Source,
                    part: Part::PresenceMarker,
                    required: 1,
                    remaining: 0,
                },
                "the outcome in the record needs 1 byte for the presence marker of its source location, but none \
                 remain",
            ),
            (
                Context::Record,
                Cause::UnexpectedMagic { expected: *b"BRAYTSTC", actual: [0; 8] },
                "the record starts with record marker 0000000000000000, but 4252415954535443 is required",
            ),
            (
                Context::Outcome,
                Cause::InvalidDiscriminant { field: Field::OutcomeKind, actual: 9 },
                "the outcome in the record has unknown outcome kind value 9",
            ),
            (
                Context::SuppressedOutcome { index: 1 },
                Cause::InvalidPresence { field: Field::Source, actual: 2 },
                "suppressed outcome 1 in the record has unknown presence marker 2 for its source location",
            ),
            (
                Context::Record,
                Cause::LengthMismatch { field: Field::CommandId, expected: 32, actual: 31 },
                "the record has a command identity of 31 bytes, but it must have 32 bytes",
            ),
            (
                Context::CatalogEntry { index: 0 },
                Cause::Empty { field: Field::ModulePath },
                "entry 0 of the record has an empty module path",
            ),
            (
                Context::ModulePathSegment { entry: 0, segment: 1 },
                Cause::InvalidName { field: Field::ModulePathSegment },
                "segment 1 of the module path in entry 0 of the record has a module path segment that is not spelled as a valid name",
            ),
            (
                Context::Outcome,
                Cause::ReversedSourceRange { start: 9, end: 3 },
                "the outcome in the record has a source range that starts at offset 9, after its end at offset 3",
            ),
            (
                Context::Outcome,
                Cause::GeneratedSourceFile { actual: 2_147_483_648 },
                "the outcome in the record has source file identity 2147483648, which belongs to generated sources",
            ),
            (
                Context::Outcome,
                Cause::InvalidUtf8 { field: Field::PanicMessage, offset: 4 },
                "the outcome in the record has a panic message that is not valid UTF-8 at byte 4",
            ),
            (
                Context::Record,
                Cause::TrailingBytes { count: 3 },
                "the record has 3 bytes after its last field",
            ),
            (
                Context::StandardOutput,
                Cause::InheritedStreamBytes { count: 5 },
                "the standard output in the record is an inherited stream that carries 5 captured bytes",
            ),
            (
                Context::StandardError,
                Cause::InheritedStreamDiscardedBytes { count: 1 },
                "the standard error in the record is an inherited stream that reports 1 discarded byte",
            ),
            (
                Context::StandardOutput,
                Cause::DiscardedStreamBytes { count: 1 },
                "the standard output in the record is a discarded stream that carries 1 captured byte",
            ),
            (
                Context::StandardError,
                Cause::DiscardedStreamDiscardedBytes { count: 7 },
                "the standard error in the record is a discarded stream that reports 7 discarded bytes",
            ),
            (
                Context::StandardError,
                Cause::DiscardedStreamFailure,
                "the standard error in the record is a discarded stream that reports a capture failure",
            ),
        ];

        for (context, cause, expected) in cases {
            assert_eq!(malformed(context, cause), expected);
        }
    }

    #[test]
    fn every_limit_names_its_subject_and_both_sizes() {
        let limit = |context, limit, actual, maximum| {
            format_english_test_protocol_limit(
                "the record",
                DiagnosticTestProtocolLimitExceeded { context, limit, actual, maximum },
            )
        };

        assert_eq!(
            limit(Context::Record, Limit::RecordBytes, 20_000_000, 16_777_216),
            "the record has 20000000 bytes, but at most 16777216 are supported"
        );

        assert_eq!(
            limit(Context::Record, Limit::Items(Field::Entries), 1_000_001, 1_000_000),
            "the record has an entry list with 1000001 items, but at most 1000000 are supported"
        );

        assert_eq!(
            limit(
                Context::CatalogEntry { index: 4 },
                Limit::Bytes(Field::TestName),
                2_000_000,
                1_048_576
            ),
            "entry 4 of the record has a test name of 2000000 bytes, but at most 1048576 are supported"
        );
    }
}
