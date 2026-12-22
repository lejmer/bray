use crate::catalog::english;

/// Localized label or status in a build-storage report.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum StorageReportMessage {
    /// Column headings for a storage report.
    Heading,
    /// No managed entries match the selection.
    Empty,
    /// Stable public product artifacts.
    CurrentOutputs,
    /// Current immutable files retained for execution.
    RetainedRerun,
    /// The previous distinct product generation.
    RetainedHistory,
    /// Files protected by a live reader or writer.
    ActiveWork,
    /// Optional cache files within their retention lifetime.
    ReusableCache,
    /// Unpinned files eligible for automatic cleanup.
    Reclaimable,
    /// An active writer prevents stable accounting.
    ChangingBytes,
    /// Cleanup removed the selected files.
    Removed,
    /// Active ownership prevented cleanup.
    KeptActive,
    /// A dry run selected these files for removal.
    WouldRemove,
    /// The report left these files in place.
    Retained,
}

/// Renderer for build-storage report labels and statuses.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct StorageReportMessageRenderer;

impl StorageReportMessageRenderer {
    /// Creates an English renderer.
    pub const fn english() -> Self {
        Self
    }

    /// Renders a report label or status.
    pub const fn render(self, message: StorageReportMessage) -> &'static str {
        english::storage_report_message(message)
    }
}
