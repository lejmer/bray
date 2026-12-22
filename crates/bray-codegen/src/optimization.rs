use bray_base::Cancellation;

use crate::{ArtifactContent, CodegenFailure};

/// Result of preparing bitcode for thin link-time optimization.
pub enum BackendBitcodeOptimizationOutcome {
    /// Summary-bearing immutable bitcode was formed successfully.
    Complete(ArtifactContent),
    /// Cancellation ended the operation without publishing content.
    Cancelled,
}

/// Compiler-host boundary for bitcode operations that the backend library does not offer for every target.
pub trait BackendBitcodeOptimizer: Send + Sync {
    /// Adds the module summary required for thin link-time optimization import planning.
    fn add_thin_lto_summary(
        &self,
        bitcode: &ArtifactContent,
        cancellation: &dyn Cancellation,
    ) -> Result<BackendBitcodeOptimizationOutcome, CodegenFailure>;
}
