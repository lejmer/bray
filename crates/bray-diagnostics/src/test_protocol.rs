macro_rules! define_test_protocol_fields {
    ($($variant:ident => $key:literal, $documentation:literal;)+) => {
        /// Field of a test catalog or test host message.
        #[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
        pub enum DiagnosticTestProtocolField {
            $(#[doc = $documentation] $variant,)+
        }

        impl DiagnosticTestProtocolField {
            /// Every field of the test protocol.
            pub const ALL: &'static [Self] = &[$(Self::$variant,)+];

            /// Returns the stable machine key for this field.
            pub const fn as_str(self) -> &'static str {
                match self {
                    $(Self::$variant => $key,)+
                }
            }
        }
    };
}

define_test_protocol_fields! {
    Magic => "magic", "Marker that identifies the kind of record.";
    ProtocolVersion => "protocol_version", "Protocol version of the record.";
    CommandId => "command_id", "Identity of a host command.";
    CatalogDigest => "catalog_digest", "Digest of the test catalog that a host message belongs to.";
    EntryId => "entry_id", "Catalog entry that a host command runs.";
    TimeoutPolicy => "timeout_policy", "Kind of timeout policy.";
    TimeoutLimit => "timeout_limit", "Timeout limit in nanoseconds.";
    CapturePolicy => "capture_policy", "Kind of output capture policy.";
    PerStreamByteLimit => "per_stream_byte_limit", "Capture limit of one output stream.";
    InvocationByteLimit => "invocation_byte_limit", "Capture limit of one invocation.";
    ErrorType => "error_type", "Identity of a recoverable error type.";
    ControlKind => "control_kind", "Kind of host control message.";
    SuppressedOutcomes => "suppressed_outcomes", "List of outcomes that a primary outcome suppressed.";
    OutcomeKind => "outcome_kind", "Kind of test outcome.";
    PanicCause => "panic_cause", "Cause of a test panic.";
    WorkerStage => "worker_stage", "Worker formation stage that failed.";
    WorkerStatusCategory => "worker_status_category", "Status category of a worker formation failure.";
    WorkerNativeCode => "worker_native_code", "Native code of a worker formation failure.";
    PanicMessage => "panic_message", "Message of a test panic.";
    FailureMessage => "failure_message", "Message of an explicit test failure.";
    AssertionMessage => "assertion_message", "Message of a failed assertion.";
    FormattedValue => "formatted_value", "Formatted value of a returned error.";
    CancellationSource => "cancellation_source", "Source of a test cancellation.";
    InfrastructureFailureKind => "infrastructure_failure_kind", "Kind of infrastructure failure.";
    ClockStatusCategory => "clock_status_category", "Status category of a failed timeout clock.";
    ClockNativeCode => "clock_native_code", "Native code of a failed timeout clock.";
    DetailCode => "detail_code", "Detail code of an infrastructure failure.";
    HostTermination => "host_termination", "Kind of host termination.";
    ExitCode => "exit_code", "Exit code of a host.";
    Signal => "signal", "Signal that terminated a host.";
    StreamPolicy => "stream_policy", "Capture policy of an output stream.";
    CapturedBytes => "captured_bytes", "Bytes captured from an output stream.";
    DiscardedByteCount => "discarded_byte_count", "Number of bytes an output stream discarded.";
    StreamFailure => "stream_failure", "Capture failure of an output stream.";
    StreamFailureKind => "stream_failure_kind", "Kind of capture failure of an output stream.";
    PlatformCode => "platform_code", "Platform code of a capture failure.";
    Source => "source", "Source location of a test or failure.";
    SourcePackage => "source_package", "Package digest of a source location.";
    SourceFile => "source_file", "Source file identity of a source location.";
    SourceStart => "source_start", "Start offset of a source range.";
    SourceEnd => "source_end", "End offset of a source range.";
    SourceVersion => "source_version", "Source version of a source location.";
    PackageName => "package_name", "Package name of a test product.";
    ProductName => "product_name", "Product name of a test product.";
    Entries => "entries", "List of test catalog entries.";
    ModulePath => "module_path", "Module path of a test.";
    ModulePathSegment => "module_path_segment", "Segment of a test module path.";
    TestName => "test_name", "Name of a test.";
    Execution => "execution", "Execution mode of a test.";
    ExecutionConstraint => "execution_constraint", "Execution constraint of a test.";
    ResultShape => "result_shape", "Result shape of a test.";
    LimitContext => "limit_context", "Part of a result that a reported protocol bound concerns.";
    LimitContextIndex => "limit_context_index", "Position of the part that a reported protocol bound concerns.";
    LimitContextSegment => "limit_context_segment", "Module path segment that a reported protocol bound concerns.";
    LimitKind => "limit_kind", "Kind of a reported protocol bound.";
    LimitField => "limit_field", "Field that a reported protocol bound concerns.";
    LimitActual => "limit_actual", "Size that exceeded a reported protocol bound.";
    LimitMaximum => "limit_maximum", "Largest size a reported protocol bound supports.";
    CleanupExecutionScopes => "cleanup_execution_scopes", "Failed execution scope cleanups.";
    CleanupThreadAttachments => "cleanup_thread_attachments", "Failed thread attachment cleanups.";
    CleanupRetainedOwners => "cleanup_retained_owners", "Failed retained owner cleanups.";
    CleanupEntryContinuations => "cleanup_entry_continuations", "Failed runtime steps around the test entry.";
    CleanupProductTaskEntries => "cleanup_product_task_entries", "Failed product task entry cleanups.";
    CleanupTimeoutRegistrations => "cleanup_timeout_registrations", "Failed timeout registration cleanups.";
}

/// Part of a test catalog or test host message that a failure concerns.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum DiagnosticTestProtocolContext {
    /// The record as a whole, outside any repeated part.
    Record,
    /// One entry of a test catalog.
    CatalogEntry {
        /// Zero-based entry position.
        index: u64,
    },
    /// One module path segment of a test catalog entry.
    ModulePathSegment {
        /// Zero-based entry position.
        entry: u64,
        /// Zero-based segment position.
        segment: u64,
    },
    /// The primary outcome of a host result.
    Outcome,
    /// One suppressed outcome of a host result.
    SuppressedOutcome {
        /// Zero-based position among the suppressed outcomes.
        index: u64,
    },
    /// The standard output stream of a host result.
    StandardOutput,
    /// The standard error stream of a host result.
    StandardError,
}

impl DiagnosticTestProtocolContext {
    /// Returns the stable machine key for this context.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Record => "record",
            Self::CatalogEntry { .. } => "catalog_entry",
            Self::ModulePathSegment { .. } => "module_path_segment",
            Self::Outcome => "outcome",
            Self::SuppressedOutcome { .. } => "suppressed_outcome",
            Self::StandardOutput => "standard_output",
            Self::StandardError => "standard_error",
        }
    }

    /// Returns the position of a repeated part, or of the catalog entry that holds a module path segment.
    pub const fn index(self) -> Option<u64> {
        match self {
            Self::CatalogEntry { index } | Self::SuppressedOutcome { index } => Some(index),
            Self::ModulePathSegment { entry, .. } => Some(entry),
            Self::Record | Self::Outcome | Self::StandardOutput | Self::StandardError => None,
        }
    }

    /// Returns the position of a module path segment.
    pub const fn segment(self) -> Option<u64> {
        match self {
            Self::ModulePathSegment { segment, .. } => Some(segment),
            Self::Record
            | Self::CatalogEntry { .. }
            | Self::Outcome
            | Self::SuppressedOutcome { .. }
            | Self::StandardOutput
            | Self::StandardError => None,
        }
    }
}

/// Encoded part of a field that a record can end inside.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum DiagnosticTestProtocolPart {
    /// Marker that says whether an optional field is present.
    PresenceMarker,
    /// Length prefix of a byte or text field.
    Length,
    /// Item count prefix of a list field.
    ItemCount,
    /// The field's value.
    Value,
}

impl DiagnosticTestProtocolPart {
    /// Returns the stable machine key for this part.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::PresenceMarker => "presence_marker",
            Self::Length => "length",
            Self::ItemCount => "item_count",
            Self::Value => "value",
        }
    }
}

/// Bound of the test protocol that a record or one of its fields exceeds.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum DiagnosticTestProtocolLimit {
    /// Number of bytes of the whole record.
    RecordBytes,
    /// Number of items in a list field.
    Items(DiagnosticTestProtocolField),
    /// Number of bytes of a byte or text field.
    Bytes(DiagnosticTestProtocolField),
}

impl DiagnosticTestProtocolLimit {
    /// Returns the stable machine key for this limit.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::RecordBytes => "record_bytes",
            Self::Items(_) => "items",
            Self::Bytes(_) => "bytes",
        }
    }

    /// Returns the field that the limit bounds.
    pub const fn field(self) -> Option<DiagnosticTestProtocolField> {
        match self {
            Self::RecordBytes => None,
            Self::Items(field) | Self::Bytes(field) => Some(field),
        }
    }
}

/// Exact reason a test catalog or test host message does not follow the protocol encoding.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum DiagnosticTestProtocolMalformedCause {
    /// The record ends before a part of a field is complete.
    Truncated {
        /// Incomplete field.
        field: DiagnosticTestProtocolField,
        /// Incomplete part of the field.
        part: DiagnosticTestProtocolPart,
        /// Number of bytes the field needs.
        required: u64,
        /// Number of bytes left in the record.
        remaining: u64,
    },
    /// The record starts with the marker of another kind of record.
    UnexpectedMagic {
        /// Marker of the expected kind of record.
        expected: [u8; 8],
        /// Marker the record starts with.
        actual: [u8; 8],
    },
    /// A closed tag has an unknown value.
    InvalidDiscriminant {
        /// Field that holds the tag.
        field: DiagnosticTestProtocolField,
        /// Unknown value.
        actual: u64,
    },
    /// The marker that says whether an optional field is present has an unknown value.
    InvalidPresence {
        /// Optional field.
        field: DiagnosticTestProtocolField,
        /// Unknown marker value.
        actual: u64,
    },
    /// A fixed-length field has another length.
    LengthMismatch {
        /// Fixed-length field.
        field: DiagnosticTestProtocolField,
        /// Required number of bytes.
        expected: u64,
        /// Number of bytes the record holds.
        actual: u64,
    },
    /// A field that must not be empty is empty.
    Empty {
        /// Empty field.
        field: DiagnosticTestProtocolField,
    },
    /// A name field is not spelled as a valid package identity, module path segment or symbol name.
    InvalidName {
        /// Name field.
        field: DiagnosticTestProtocolField,
    },
    /// A source range starts after its end.
    ReversedSourceRange {
        /// Start offset.
        start: u32,
        /// End offset.
        end: u32,
    },
    /// A source file identity is in the range reserved for generated sources.
    GeneratedSourceFile {
        /// Raw source file identity.
        actual: u32,
    },
    /// A text field is not valid UTF-8.
    InvalidUtf8 {
        /// Text field.
        field: DiagnosticTestProtocolField,
        /// Byte offset of the first invalid byte in the field.
        offset: u64,
    },
    /// Bytes remain after the record's last field.
    TrailingBytes {
        /// Number of bytes after the last field.
        count: u64,
    },
    /// An inherited output stream carries captured bytes.
    InheritedStreamBytes {
        /// Number of captured bytes.
        count: u64,
    },
    /// An inherited output stream reports discarded bytes.
    InheritedStreamDiscardedBytes {
        /// Number of discarded bytes.
        count: u64,
    },
    /// A discarded output stream carries captured bytes.
    DiscardedStreamBytes {
        /// Number of captured bytes.
        count: u64,
    },
    /// A discarded output stream reports discarded bytes.
    DiscardedStreamDiscardedBytes {
        /// Number of discarded bytes.
        count: u64,
    },
    /// A discarded output stream reports a capture failure.
    DiscardedStreamFailure,
}

/// Malformed test catalog or test host message with the part it concerns.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct DiagnosticTestProtocolMalformed {
    /// Part of the record that holds the defect.
    pub context: DiagnosticTestProtocolContext,
    /// Exact defect.
    pub cause: DiagnosticTestProtocolMalformedCause,
}

/// Test catalog or test host message that exceeds a protocol bound.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct DiagnosticTestProtocolLimitExceeded {
    /// Part of the record that exceeds the bound.
    pub context: DiagnosticTestProtocolContext,
    /// Exceeded bound.
    pub limit: DiagnosticTestProtocolLimit,
    /// Size the record declares or holds.
    pub actual: u64,
    /// Largest size the protocol supports.
    pub maximum: u64,
}
