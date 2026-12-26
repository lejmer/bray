use crate::performance::model::WorkloadCategory;

pub(in crate::performance) const CORPUS_REVISION: u32 = 1;
pub(in crate::performance) const CALIBRATION_SEED_INNER_ITERATIONS: u64 = 1_000_000;
pub(in crate::performance) const CALIBRATION_SAMPLE_COUNT: u32 = 3;
pub(in crate::performance) const CALIBRATION_TARGET_NANOSECONDS: u64 = 100_000_000;

pub(in crate::performance) struct Workload {
    pub id: &'static str,
    pub category: WorkloadCategory,
    pub scale: u64,
    pub units: &'static str,
    pub batching: BatchingPolicy,
    pub source: &'static str,
    pub expected_output: ExpectedOutput,
    pub expected_side_effects: ExpectedSideEffects,
    pub platform_operations: &'static [&'static str],
    pub retention: RetentionContract,
    pub storage: Option<StorageExpectation>,
}

impl Workload {
    /// Counts the operations that join a relative path with the start directory, each in one allocation.
    ///
    /// Only Windows joins them. The storage expectation leaves these allocations out, because their size depends on
    /// the directory in which the program starts.
    pub(in crate::performance) fn start_directory_joins(&self, target: bray_target::NativeTarget) -> u64 {
        if target.object_format() != bray_target::ObjectFormat::Coff {
            return 0;
        }

        match self.id {
            // The program opens the file once and removes it twice.
            "file_output" => 3,
            // Each of the 8 rounds has 8 operations with a path.
            "filesystem_reused_paths" => 8 * 8,
            _ => 0,
        }
    }

    pub(in crate::performance) fn storage_expectation(
        &self,
        target: bray_target::NativeTarget,
    ) -> Option<StorageExpectation> {
        if self.id == "filesystem_reused_paths" {
            let windows = target.object_format() == bray_target::ObjectFormat::Coff;

            let lengths =
                "bray-performance-path-a".len() + "bray-performance-path-b".len() + "bray-performance-path-dir".len();

            let directory_length = "bray-performance-path-dir".len() as u64;
            let lengths = lengths as u64;

            return Some(if windows {
                StorageExpectation {
                    allocation_count: 6 + 8 * 2,
                    // Each directory owns a 624-byte native iterator and a UTF-16 wildcard path.
                    allocated_bytes: 4 * lengths + 9 + 8 * (624 + 2 * (directory_length + 3)),
                    copied_bytes: 8 * 2 * directory_length,
                }
            } else {
                StorageExpectation {
                    allocation_count: 6,
                    allocated_bytes: 2 * lengths + 3,
                    copied_bytes: lengths,
                }
            });
        }

        if self.id != "file_output" {
            return self.storage;
        }

        let ExpectedSideEffects::AbsentPath(path) = self.expected_side_effects else {
            panic!("file output must identify its frozen path");
        };

        let unit_bytes = if target.object_format() == bray_target::ObjectFormat::Coff {
            2
        } else {
            1
        };

        let path_bytes = path.len() as u64 * unit_bytes;

        // Native path construction reserves its terminator once, and filesystem calls reuse it.
        // UTF-8 construction copies the input. Reserving counts as an allocation only.
        let terminator_reserve = if unit_bytes == 2 {
            3
        } else {
            1
        };

        Some(StorageExpectation {
            allocation_count: 3,
            allocated_bytes: 256 + 2 * path_bytes + terminator_reserve,
            copied_bytes: if unit_bytes == 1 {
                path_bytes
            } else {
                0
            },
        })
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(in crate::performance) enum BatchingPolicy {
    SingleExecution,
    Calibrated,
}

pub(in crate::performance) struct RetentionContract {
    pub required_symbols: &'static [&'static str],
    pub forbidden_symbols: &'static [&'static str],
    pub forbidden_provenance: &'static [&'static str],
}

pub(in crate::performance) const NO_RETENTION_CONTRACT: RetentionContract = RetentionContract {
    required_symbols: &[],
    forbidden_symbols: &[],
    forbidden_provenance: &[],
};

// A program whose statics need cleanup, such as one that keeps its process context, still needs no host.
pub(in crate::performance) const NO_HOST_RETENTION_CONTRACT: RetentionContract = RetentionContract {
    required_symbols: &[],
    forbidden_symbols: &[
        "bray_runtime_product_host_control",
        "bray_runtime_synchronous_root_execution",
        "bray_runtime_structured_shutdown",
    ],
    forbidden_provenance: &[],
};

pub(in crate::performance) const NO_CALLBACK_RETENTION_CONTRACT: RetentionContract = RetentionContract {
    required_symbols: &[],
    forbidden_symbols: &["bray_runtime_foreign_callback_execution"],
    forbidden_provenance: &[],
};

#[derive(Clone, Copy)]
pub(in crate::performance) enum ExpectedOutput {
    Empty,
    Exact(&'static [u8]),
    Repeated {
        byte: u8,
        count: u64,
    },
}

#[derive(Clone, Copy)]
pub(in crate::performance) enum ExpectedSideEffects {
    None,
    AbsentPath(&'static str),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(in crate::performance) struct StorageExpectation {
    pub allocation_count: u64,
    pub allocated_bytes: u64,
    pub copied_bytes: u64,
}
