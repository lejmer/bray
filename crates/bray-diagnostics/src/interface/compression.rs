/// Exact compression failure retained by interface validation.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum DiagnosticInterfaceCompressionFailure {
    /// Payload compression failed with a zstd error code.
    Encoding {
        /// The zstd error code.
        code: u64,
    },
    /// Payload decompression failed with a zstd error code.
    Decoding {
        /// The zstd error code.
        code: u64,
    },
    /// Decoded bytes disagree with the committed length.
    DecodedLengthMismatch {
        /// Committed length.
        expected: u64,
        /// Decoded length.
        actual: u64,
    },
}

impl DiagnosticInterfaceCompressionFailure {
    /// Returns the stable machine key for this compression failure.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Encoding { .. } => "encoding",
            Self::Decoding { .. } => "decoding",
            Self::DecodedLengthMismatch { .. } => "decoded_length_mismatch",
        }
    }
}
