use bray_codegen::{CodegenOptions, DebugInformationMode, OptimizationLevel, RuntimeObservationMode, SizePreference};

impl super::Compilation {
    pub(super) fn package_implementation_configuration(
        &self,
        selected_runtime: Option<bray_runtime_interface::RuntimeIdentity>,
    ) -> Result<bray_package_interface::PackageImplementationConfiguration, bray_codegen::CodegenTargetBuildError> {
        let selected_target = self.selected_target();
        let codegen_target = selected_target.codegen_target()?;

        // The target profile and panic ABI are immutable identity values owned by the bundle.
        Ok(bray_package_interface::PackageImplementationConfiguration::for_mir_target(
            &self.mir_target(),
            selected_runtime,
            codegen_target.panic_abi().clone(),
        ))
    }

    /// Returns the target that the bodies of this compilation are lowered for.
    pub(in crate::compilation) fn mir_target(&self) -> bray_ir::MirTargetContract {
        let target = self.selected_target();

        bray_ir::MirTargetContract::new(target.profile().clone(), target.runtime_abi())
    }
}

/// Coherent generation and linking policy for one native product build.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum BuildConfiguration {
    /// Favor fast generation and source-level debugging.
    #[default]
    Development,
    /// Favor generated-code performance and omit debug information.
    Release,
    /// Favor generated-code performance while retaining independently linked native objects.
    ObjectRelease,
    /// Preserve release behavior while observing generated memory work.
    ObservedRelease,
    /// Preserve release behavior while observing repeated executable-entry work.
    TimedRelease {
        /// Number of entry-body executions included in the observed interval.
        inner_iterations: std::num::NonZeroU64,
    },
}

impl BuildConfiguration {
    /// Returns the stable build-profile name used in metadata and diagnostics.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Development => "debug",
            Self::Release => "release",
            Self::ObjectRelease => "object_release",
            Self::ObservedRelease => "observed_release",
            Self::TimedRelease { .. } => "timed_release",
        }
    }

    /// Returns whether linked debug information uses a companion artifact.
    ///
    /// A Mach-O companion is a dSYM bundle, which no linker writes. Mach-O builds have no linked line tables until a
    /// step after the link creates the bundle.
    pub const fn requires_linked_debug_companion(self, object_format: bray_target::ObjectFormat) -> bool {
        matches!(self, Self::Development) && matches!(object_format, bray_target::ObjectFormat::Coff)
    }

    pub(super) const fn codegen_options(self) -> CodegenOptions {
        match self {
            Self::Development => CodegenOptions::new(
                OptimizationLevel::Basic,
                SizePreference::None,
                DebugInformationMode::LineTables,
                bray_codegen::ReproducibilityLevel::ByteForByte,
                RuntimeObservationMode::None,
            ),
            Self::Release | Self::ObjectRelease => CodegenOptions::new(
                OptimizationLevel::Full,
                SizePreference::None,
                DebugInformationMode::None,
                bray_codegen::ReproducibilityLevel::ByteForByte,
                RuntimeObservationMode::None,
            ),
            Self::ObservedRelease => CodegenOptions::new(
                OptimizationLevel::Full,
                SizePreference::None,
                DebugInformationMode::None,
                bray_codegen::ReproducibilityLevel::ByteForByte,
                RuntimeObservationMode::Memory,
            ),
            Self::TimedRelease { inner_iterations } => CodegenOptions::new(
                OptimizationLevel::Full,
                SizePreference::None,
                DebugInformationMode::None,
                bray_codegen::ReproducibilityLevel::ByteForByte,
                RuntimeObservationMode::PerformanceInterval { inner_iterations },
            ),
        }
    }

    pub(super) const fn preserves_unused_link_content(self) -> bool {
        matches!(self, Self::Development)
    }

    pub(super) const fn uses_thin_lto(self) -> bool {
        matches!(self, Self::Release | Self::ObservedRelease | Self::TimedRelease { .. })
    }
}

#[cfg(test)]
mod tests {
    use bray_codegen::{DebugInformationMode, OptimizationLevel};

    use super::BuildConfiguration;

    #[test]
    fn configurations_select_distinct_codegen_policy() {
        let development = BuildConfiguration::Development.codegen_options();
        let release = BuildConfiguration::Release.codegen_options();
        let object_release = BuildConfiguration::ObjectRelease.codegen_options();
        let observed = BuildConfiguration::ObservedRelease.codegen_options();

        let timed = BuildConfiguration::TimedRelease { inner_iterations: std::num::NonZeroU64::MIN }.codegen_options();

        assert_eq!(development.optimization(), OptimizationLevel::Basic);

        assert_eq!(development.debug_information(), DebugInformationMode::LineTables);

        assert_eq!(release.optimization(), OptimizationLevel::Full);
        assert_eq!(release.debug_information(), DebugInformationMode::None);
        assert_eq!(object_release, release);

        assert!(BuildConfiguration::Release.uses_thin_lto());
        assert!(!BuildConfiguration::ObjectRelease.uses_thin_lto());

        assert_eq!(observed.runtime_observations(), bray_codegen::RuntimeObservationMode::Memory);

        assert_eq!(
            timed.runtime_observations(),
            bray_codegen::RuntimeObservationMode::PerformanceInterval { inner_iterations: std::num::NonZeroU64::MIN }
        );
    }

    #[test]
    fn only_coff_development_builds_require_debug_companions() {
        let development = BuildConfiguration::Development;

        assert!(development.requires_linked_debug_companion(bray_target::ObjectFormat::Coff));
        assert!(!development.requires_linked_debug_companion(bray_target::ObjectFormat::MachO));
        assert!(!development.requires_linked_debug_companion(bray_target::ObjectFormat::Elf));

        assert!(!BuildConfiguration::Release.requires_linked_debug_companion(bray_target::ObjectFormat::Coff));

        assert!(!BuildConfiguration::ObservedRelease.requires_linked_debug_companion(bray_target::ObjectFormat::Coff));

        assert!(
            !BuildConfiguration::TimedRelease { inner_iterations: std::num::NonZeroU64::MIN }
                .requires_linked_debug_companion(bray_target::ObjectFormat::Coff)
        );
    }
}
