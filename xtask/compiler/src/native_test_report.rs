use bray_test_protocol::TestHostTermination;
use serde::Deserialize;

#[derive(Deserialize)]
pub(crate) struct NativeTestReport {
    pub(crate) format: u32,
    pub(crate) build: NativeTestBuildProvenance,
    pub(crate) selection: NativeSelection,
    pub(crate) products: Vec<NativeProductReport>,
    pub(crate) summary: NativeSummary,
    pub(crate) duration_nanoseconds: Option<u64>,
}

#[derive(Debug, Deserialize)]
pub(crate) struct NativeTestBuildProvenance {
    pub(crate) reused: bool,
    pub(crate) compilation: bool,
    pub(crate) emission: bool,
    pub(crate) linking: bool,
    pub(crate) products: Vec<NativeTestProductGeneration>,
}

#[derive(Debug, Deserialize)]
pub(crate) struct NativeTestProductGeneration {
    pub(crate) product: String,
    pub(crate) generation: String,
}

#[derive(Deserialize)]
pub(crate) struct NativeSelection {
    pub(crate) discovered: usize,
    pub(crate) selected: usize,
    pub(crate) filtered_out: usize,
}

#[derive(Deserialize)]
pub(crate) struct NativeSummary {
    pub(crate) passed: usize,
    pub(crate) failed: usize,
}

#[derive(Deserialize)]
pub(crate) struct NativeProductReport {
    pub(crate) package: String,
    pub(crate) product: String,
    pub(crate) catalog_digest: String,
    pub(crate) tests: Vec<NativeTestResult>,
}

#[derive(Deserialize)]
pub(crate) struct NativeTestResult {
    pub(crate) identity: String,
    pub(crate) outcome: NativeOutcome,
    pub(crate) stdout: NativeStream,
    pub(crate) stderr: NativeStream,
    pub(crate) duration_nanoseconds: Option<u64>,
}

#[derive(Debug, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub(crate) enum NativeOutcome {
    Passed,
    ReturnedError {
        error_type: String,
        formatted_value: Option<String>,
    },
    ExplicitFailure {
        source: Option<NativeSourceAnchor>,
        message: String,
    },
    AssertionFailure {
        source: NativeSourceAnchor,
        message: Option<String>,
    },
    Panicked {
        cause: String,
        source: Option<NativeSourceAnchor>,
        message: String,
    },
    TimedOut {
        nanoseconds: u64,
    },
    Cancelled {
        #[serde(rename = "source")]
        _source: String,
    },
    InfrastructureFailed {
        failure: String,
        detail_code: Option<u64>,
        host_termination: Option<TestHostTermination>,
    },
}

#[derive(Clone, Debug, Deserialize)]
pub(crate) struct NativeSourceAnchor {
    pub(crate) package: String,
    pub(crate) source: u32,
    pub(crate) start: u32,
    pub(crate) end: u32,
    pub(crate) version: u64,
}

impl NativeSourceAnchor {
    pub(crate) fn is_valid(&self) -> bool {
        self.package.len() == 64
            && bray_base::is_lowercase_hex(&self.package)
            && self.start < self.end
            && self.version == 0
    }
}

impl NativeOutcome {
    pub(crate) const fn kind(&self) -> &'static str {
        match self {
            Self::Passed => "passed",
            Self::ReturnedError { .. } => "returned_error",
            Self::ExplicitFailure { .. } => "explicit_failure",
            Self::AssertionFailure { .. } => "assertion_failure",
            Self::Panicked { .. } => "panicked",
            Self::TimedOut { .. } => "timed_out",
            Self::Cancelled { .. } => "cancelled",
            Self::InfrastructureFailed { .. } => "infrastructure_failed",
        }
    }
}

#[derive(Deserialize)]
pub(crate) struct NativeStream {
    pub(crate) policy: String,
    pub(crate) bytes: Vec<u8>,
    pub(crate) truncated: bool,
    pub(crate) discarded_byte_count: u64,
    pub(crate) failure: Option<serde_json::Value>,
}

impl NativeStream {
    pub(crate) fn captured_exactly(&self, expected: &[u8]) -> bool {
        self.policy == "captured"
            && self.bytes == expected
            && !self.truncated
            && self.discarded_byte_count == 0
            && self.failure.is_none()
    }

    /// Whether the stream holds exactly this many reports of errors that no code could receive.
    pub(crate) fn holds_cleanup_reports(&self, reports: usize) -> bool {
        let written = std::str::from_utf8(&self.bytes).unwrap_or_default();

        self.captured_exactly(&self.bytes)
            && written.lines().count() == reports
            && written.lines().all(|line| line.starts_with("cleanup failed: error "))
    }
}
