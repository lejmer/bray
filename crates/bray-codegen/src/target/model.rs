use std::sync::Arc;

use bray_base::NonEmptySharedStr;
use bray_runtime_interface::PanicAbiIdentity;
use bray_target::{CodeModel, RelocationModel, TargetIdentity, TargetMachineProperties, TargetProfile};

use super::{TargetAbi, TargetCompatibility, TargetDataLayout, TargetSymbolConvention};

/// Complete target semantics that no backend may rediscover or override.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct TargetContract {
    data_layout: TargetDataLayout,
    abi: TargetAbi,
    panic_abi: PanicAbiIdentity,
    symbols: TargetSymbolConvention,
    compatibility: TargetCompatibility,
}

impl TargetContract {
    /// Composes independently validated layout, ABI, symbol, and compatibility contracts.
    pub const fn new(
        data_layout: TargetDataLayout,
        abi: TargetAbi,
        panic_abi: PanicAbiIdentity,
        symbols: TargetSymbolConvention,
        compatibility: TargetCompatibility,
    ) -> Self {
        Self {
            data_layout,
            abi,
            panic_abi,
            symbols,
            compatibility,
        }
    }
}

/// Backend-private machine selection that does not change language-visible target semantics.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct TargetMachineSelection {
    relocation_model: RelocationModel,
    code_model: CodeModel,
}

impl TargetMachineSelection {
    /// Creates a machine selection from its independent policies.
    pub const fn new(relocation_model: RelocationModel, code_model: CodeModel) -> Self {
        Self { relocation_model, code_model }
    }
}

/// Code generation targets are named by their canonical target triple.
impl bray_diagnostics::DiagnosticNameSource for CodegenTarget {
    fn diagnostic_name(&self) -> std::borrow::Cow<'_, str> {
        std::borrow::Cow::Borrowed(self.triple())
    }
}

/// Validated backend-neutral target configuration for code generation.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct CodegenTarget {
    profile: TargetProfile,
    triple: NonEmptySharedStr,
    contract: TargetContract,
    selection: TargetMachineSelection,
}

impl CodegenTarget {
    /// Creates a complete target from validated semantic and machine-selection components.
    pub fn try_new(
        profile: TargetProfile,
        triple: impl Into<Arc<str>>,
        contract: TargetContract,
        selection: TargetMachineSelection,
    ) -> Result<Self, CodegenTargetBuildError> {
        let Some(triple) = NonEmptySharedStr::try_new(triple) else {
            return Err(CodegenTargetBuildError::EmptyTriple);
        };

        Ok(Self { profile, triple, contract, selection })
    }

    /// Returns the stable target identity used by codegen inputs and artifacts.
    pub const fn identity(&self) -> &TargetIdentity {
        self.profile.identity()
    }

    /// Returns the language-level target profile used by code generation.
    pub const fn profile(&self) -> &TargetProfile {
        &self.profile
    }

    /// Returns the canonical target triple.
    pub fn triple(&self) -> &str {
        self.triple.as_str()
    }

    /// Returns validated pointer, alignment, platform, and byte-order properties.
    pub const fn machine(&self) -> &TargetMachineProperties {
        self.profile.machine()
    }

    /// Returns validated scalar, aggregate, and address-space layout rules.
    pub const fn data_layout(&self) -> &TargetDataLayout {
        &self.contract.data_layout
    }

    /// Returns exact callable ABI mappings.
    pub const fn abi(&self) -> &TargetAbi {
        &self.contract.abi
    }

    /// Returns the exact panic ABI selected for generated code.
    pub const fn panic_abi(&self) -> &PanicAbiIdentity {
        &self.contract.panic_abi
    }

    /// Returns target symbol spelling and linkage rules.
    pub const fn symbols(&self) -> &TargetSymbolConvention {
        &self.contract.symbols
    }

    /// Returns target-profile and backend-contract compatibility metadata.
    pub const fn compatibility(&self) -> &TargetCompatibility {
        &self.contract.compatibility
    }

    /// Returns the selected relocation policy.
    pub const fn relocation_model(&self) -> RelocationModel {
        self.selection.relocation_model
    }

    /// Returns the selected code model.
    pub const fn code_model(&self) -> CodeModel {
        self.selection.code_model
    }

    pub(crate) fn matches_mir_target(&self, target: &bray_ir::MirTargetContract) -> bool {
        target.identity() == self.identity() && target.machine() == self.machine()
    }
}

/// A contract violation that prevents creation of a codegen target.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum CodegenTargetBuildError {
    /// The selected profile is not a native toolchain target.
    UnsupportedProfile,
    /// The canonical target triple is empty.
    EmptyTriple,
}
