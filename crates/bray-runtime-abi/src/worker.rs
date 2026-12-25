/// Specific target failure preserved across worker admission.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub struct NativeWorkerFailure {
    /// Allocation, native creation, attachment, or closed admission.
    pub stage: u32,
    /// Status category reported by the failed admission stage.
    pub category: u32,
    /// Original platform error code, if supplied by the target.
    pub native_code: i64,
}

#[cfg(all(test, target_pointer_width = "64"))]
mod tests {
    use super::NativeWorkerFailure;

    #[test]
    fn worker_boundaries_match_the_source_layout() {
        assert_abi_layout!(NativeWorkerFailure, size: 16, align: 8, fields: {
            stage: 0, category: 4, native_code: 8,
        });
    }
}
