/// Exclusively owned record chain. Handles belong to the linked report provider.
#[repr(C)]
#[derive(Debug, Default)]
pub struct NativeReportRecords {
    /// First record, or zero for an empty chain.
    pub head: usize,
    /// Last record, or zero for an empty chain.
    pub tail: usize,
    /// Number of owned records.
    pub count: usize,
}

#[cfg(test)]
mod tests {
    use super::NativeReportRecords;

    #[test]
    fn report_record_ownership_matches_the_provider_abi() {
        assert_abi_layout!(NativeReportRecords, size: 24, align: 8, fields: {
            head: 0, tail: 8, count: 16,
        });
    }
}
