/// Exact compression or framing failure retained by interface validation.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum DiagnosticInterfaceCompressionFailure {
    /// Section compression failed with a zstd error code.
    Encoding {
        /// The zstd error code.
        code: u64,
    },
    /// Frame-length inspection failed with a zstd error code.
    FrameLength {
        /// The zstd error code.
        code: u64,
    },
    /// Frame length disagreed with retained bytes.
    FrameLengthMismatch {
        /// Declared length.
        expected: u64,
        /// Retained length.
        actual: u64,
    },
    /// Frame content-size inspection failed.
    ContentSize,
    /// Declared decoded size disagreed with the frame.
    ContentSizeMismatch {
        /// Declared size.
        expected: u64,
        /// Frame size when present.
        actual: Option<u64>,
    },
    /// Required frame-header byte was absent.
    MissingHeaderByte {
        /// Missing byte offset.
        offset: u64,
    },
    /// Frame-header flags violate the encoding contract.
    InvalidHeaderFlags {
        /// Frame descriptor byte.
        descriptor: u8,
    },
    /// Frame window arithmetic overflowed.
    WindowSizeOverflow {
        /// Frame descriptor byte.
        descriptor: u8,
    },
    /// Frame window exceeds the validation ceiling.
    WindowSizeExceeded {
        /// Declared window size.
        actual: u64,
        /// Configured maximum.
        maximum: u64,
    },
    /// Section decompression failed with a zstd error code.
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
            Self::FrameLength { .. } => "frame_length",
            Self::FrameLengthMismatch { .. } => "frame_length_mismatch",
            Self::ContentSize => "content_size",
            Self::ContentSizeMismatch { .. } => "content_size_mismatch",
            Self::MissingHeaderByte { .. } => "missing_header_byte",
            Self::InvalidHeaderFlags { .. } => "invalid_header_flags",
            Self::WindowSizeOverflow { .. } => "window_size_overflow",
            Self::WindowSizeExceeded { .. } => "window_size_exceeded",
            Self::Decoding { .. } => "decoding",
            Self::DecodedLengthMismatch { .. } => "decoded_length_mismatch",
        }
    }
}
