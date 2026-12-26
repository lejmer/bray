use std::path::{Path, PathBuf};
use std::sync::Arc;

use bray_linker::{BinarySymbolName, LinkInputSpec, LinkPolicy, LinkSearchPath, LinkTarget};
use bray_runtime_interface::RuntimeArtifactSelection;

/// Already resolved product, target, and host inputs needed for native link planning.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct ProductLinkInputs {
    pub(super) target: LinkTarget,
    pub(super) policy: LinkPolicy,
    pub(super) startup_inputs: Arc<[LinkInputSpec]>,
    pub(super) native_inputs: Arc<[LinkInputSpec]>,
    pub(super) termination_inputs: Arc<[LinkInputSpec]>,
    pub(super) runtime: Option<RuntimeArtifactSelection>,
    pub(super) runtime_object_archive: Option<PathBuf>,
    pub(super) entry_point: Option<BinarySymbolName>,
    pub(super) exported_symbols: Arc<[BinarySymbolName]>,
    pub(super) retained_symbols: Arc<[BinarySymbolName]>,
    pub(super) optional_symbols: Arc<[BinarySymbolName]>,
    pub(super) search_paths: Arc<[LinkSearchPath]>,
}

impl ProductLinkInputs {
    /// Returns runtime units selected by native demand resolution.
    pub const fn runtime(&self) -> Option<&RuntimeArtifactSelection> {
        self.runtime.as_ref()
    }

    /// Creates product link inputs from the selected target and platform policy.
    pub fn new(target: LinkTarget, policy: LinkPolicy) -> Self {
        Self {
            target,
            policy,
            startup_inputs: Arc::from([]),
            native_inputs: Arc::from([]),
            termination_inputs: Arc::from([]),
            runtime: None,
            runtime_object_archive: None,
            entry_point: None,
            exported_symbols: Arc::from([]),
            retained_symbols: Arc::from([]),
            optional_symbols: Arc::from([]),
            search_paths: Arc::from([]),
        }
    }

    /// Supplies target startup inputs in driver-visible order.
    pub fn with_startup_inputs(mut self, inputs: impl IntoIterator<Item = LinkInputSpec>) -> Self {
        self.startup_inputs = inputs.into_iter().collect::<Vec<_>>().into();

        self
    }

    /// Supplies native units, archives, libraries, and frameworks in resolved order.
    pub fn with_native_inputs(mut self, inputs: impl IntoIterator<Item = LinkInputSpec>) -> Self {
        self.native_inputs = inputs.into_iter().collect::<Vec<_>>().into();

        self
    }

    /// Adds selected package object and bitcode units to the resolved native input set.
    pub fn with_additional_native_inputs(mut self, inputs: impl IntoIterator<Item = LinkInputSpec>) -> Self {
        self.native_inputs = self.native_inputs.iter().cloned().chain(inputs).collect::<Vec<_>>().into();

        self
    }

    /// Supplies target termination inputs in driver-visible order.
    pub fn with_termination_inputs(mut self, inputs: impl IntoIterator<Item = LinkInputSpec>) -> Self {
        self.termination_inputs = inputs.into_iter().collect::<Vec<_>>().into();

        self
    }

    /// Supplies the exact selected runtime archive and compatibility contract.
    pub fn with_runtime(mut self, runtime: RuntimeArtifactSelection) -> Self {
        self.runtime = Some(runtime);

        self
    }

    /// Links the selected runtime objects from an archive that holds all of them instead of from their own files.
    pub fn with_runtime_object_archive(mut self, archive: impl AsRef<Path>) -> Self {
        self.runtime_object_archive = Some(archive.as_ref().to_path_buf());

        self
    }

    /// Supplies the selected native entry point.
    pub fn with_entry_point(mut self, entry_point: BinarySymbolName) -> Self {
        self.entry_point = Some(entry_point);

        self
    }

    /// Supplies exported binary symbols.
    pub fn with_exported_symbols(mut self, symbols: impl IntoIterator<Item = BinarySymbolName>) -> Self {
        self.exported_symbols = symbols.into_iter().collect::<Vec<_>>().into();

        self
    }

    /// Supplies binary definitions that dead stripping must retain.
    pub fn with_retained_symbols(mut self, symbols: impl IntoIterator<Item = BinarySymbolName>) -> Self {
        self.retained_symbols = symbols.into_iter().collect::<Vec<_>>().into();

        self
    }

    /// Returns the binary definitions that dead stripping must retain.
    pub fn retained_symbols(&self) -> &[BinarySymbolName] {
        &self.retained_symbols
    }

    /// Supplies the binary imports that may have no definition.
    pub fn with_optional_symbols(mut self, symbols: impl IntoIterator<Item = BinarySymbolName>) -> Self {
        self.optional_symbols = symbols.into_iter().collect::<Vec<_>>().into();

        self
    }

    /// Returns the binary imports that may have no definition.
    pub fn optional_symbols(&self) -> &[BinarySymbolName] {
        &self.optional_symbols
    }

    /// Supplies library and framework search paths in driver-visible order.
    pub fn with_search_paths(mut self, search_paths: impl IntoIterator<Item = LinkSearchPath>) -> Self {
        self.search_paths = search_paths.into_iter().collect::<Vec<_>>().into();

        self
    }

    /// Appends library and framework search paths after the selected product paths.
    pub fn with_additional_search_paths(mut self, search_paths: impl IntoIterator<Item = LinkSearchPath>) -> Self {
        let mut combined = self.search_paths.to_vec();

        combined.extend(search_paths);
        self.search_paths = combined.into();

        self
    }
}
