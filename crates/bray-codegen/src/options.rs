/// Backend-neutral optimization intent for one code generation request.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum OptimizationLevel {
    /// Preserve the most direct translation and minimize optimization work.
    #[default]
    None,
    /// Apply inexpensive optimizations suitable for development builds.
    Basic,
    /// Apply the production optimization pipeline.
    Full,
}

/// Relative preference for smaller generated code.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum SizePreference {
    /// Do not prefer size over other optimization goals.
    #[default]
    None,
    /// Prefer smaller code when the performance tradeoff is moderate.
    Size,
    /// Minimize generated size even when the performance tradeoff is larger.
    MinimumSize,
}

/// Amount of source-correlated debug information requested from a backend.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum DebugInformationMode {
    /// Do not generate debug information.
    #[default]
    None,
    /// Generate source line tables without full variable information.
    LineTables,
    /// Generate full debug information supported by the selected backend and target.
    Full,
}

/// Runtime event instrumentation requested for one generated artifact.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum RuntimeObservationMode {
    /// Generate no runtime observation calls.
    #[default]
    None,
    /// Observe generated entry work inside one root execution interval.
    PerformanceInterval {
        /// Number of entry-body executions included in the recorded interval.
        inner_iterations: std::num::NonZeroU64,
    },
    /// Observe generated allocation and memory-transfer events.
    Memory,
}

impl RuntimeObservationMode {
    /// Returns runtime calls introduced by this instrumentation policy.
    pub const fn runtime_roles(self) -> &'static [bray_runtime_interface::RuntimeAbiRole] {
        use bray_runtime_interface::RuntimeAbiRole as Role;

        match self {
            Self::None => &[],
            Self::Memory => &[
                Role::MemoryObservationBegin,
                Role::MemoryAllocationObservation,
                Role::MemoryCopyObservation,
            ],
            Self::PerformanceInterval { .. } => &[Role::PerformanceIntervalBegin, Role::PerformanceIntervalEnd],
        }
    }
}

/// Immutable backend-neutral generation policy for one codegen unit.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct CodegenOptions {
    optimization: OptimizationLevel,
    size_preference: SizePreference,
    debug_information: DebugInformationMode,
    reproducibility: crate::ReproducibilityLevel,
    runtime_observations: RuntimeObservationMode,
}

impl CodegenOptions {
    /// Creates code generation policy from typed optimization and debug intent.
    pub const fn new(
        optimization: OptimizationLevel,
        size_preference: SizePreference,
        debug_information: DebugInformationMode,
        reproducibility: crate::ReproducibilityLevel,
        runtime_observations: RuntimeObservationMode,
    ) -> Self {
        Self {
            optimization,
            size_preference,
            debug_information,
            reproducibility,
            runtime_observations,
        }
    }

    /// Returns the requested optimization level.
    pub const fn optimization(self) -> OptimizationLevel {
        self.optimization
    }

    /// Returns the same generation policy with a different optimization level.
    pub const fn with_optimization(mut self, optimization: OptimizationLevel) -> Self {
        self.optimization = optimization;

        self
    }

    /// Returns the requested code-size preference.
    pub const fn size_preference(self) -> SizePreference {
        self.size_preference
    }

    /// Whether the backend optimizes the code and does not only translate it.
    pub const fn runs_backend_optimizations(self) -> bool {
        // Development builds keep Bray's bounded MIR optimizations and skip those of the backend.
        matches!(self.optimization, OptimizationLevel::Full) || !matches!(self.size_preference, SizePreference::None)
    }

    /// Whether a product with these options can link code that a library published with the given options.
    ///
    /// Optimized code behaves like the unoptimized code of the same functions, so a development build links it instead
    /// of compiling the functions again. The debug information of the product then doesn't cover these functions.
    pub fn accepts_published(self, published: Self) -> bool {
        let gains_optimization = !self.runs_backend_optimizations() && published.runs_backend_optimizations();

        self == published || gains_optimization && self.runtime_observations == published.runtime_observations
    }

    /// Returns the requested debug-information mode.
    pub const fn debug_information(self) -> DebugInformationMode {
        self.debug_information
    }

    /// Returns the required reproducibility strength.
    pub const fn reproducibility(self) -> crate::ReproducibilityLevel {
        self.reproducibility
    }

    /// Returns the requested generated-runtime observation mode.
    pub const fn runtime_observations(self) -> RuntimeObservationMode {
        self.runtime_observations
    }
}

#[cfg(test)]
mod tests {
    use super::{CodegenOptions, DebugInformationMode, OptimizationLevel, RuntimeObservationMode, SizePreference};
    use crate::ReproducibilityLevel;

    #[test]
    fn unoptimized_products_accept_optimized_code_without_other_observations() {
        let development = options(OptimizationLevel::Basic, DebugInformationMode::LineTables);
        let release = options(OptimizationLevel::Full, DebugInformationMode::None);

        let observed = CodegenOptions {
            runtime_observations: RuntimeObservationMode::Memory,
            ..release
        };

        assert!(development.accepts_published(development));
        assert!(development.accepts_published(release));
        assert!(!release.accepts_published(development));
        assert!(!development.accepts_published(observed));
        assert!(!development.accepts_published(options(OptimizationLevel::Basic, DebugInformationMode::Full)));
    }

    const fn options(optimization: OptimizationLevel, debug_information: DebugInformationMode) -> CodegenOptions {
        CodegenOptions::new(
            optimization,
            SizePreference::None,
            debug_information,
            ReproducibilityLevel::ByteForByte,
            RuntimeObservationMode::None,
        )
    }
}
