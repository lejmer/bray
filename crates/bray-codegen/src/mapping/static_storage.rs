use std::sync::Arc;

use bray_runtime_interface::BinarySymbolName;
use bray_symbols::{ConstantValueId, StaticStorageDuration};

use crate::CodegenInstanceKey;

/// Stable same-product identity of one closed Bray-owned static realization.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct CodegenStaticInstanceKey {
    structural_key: Arc<[u8]>,
    target: [u8; 32],
    duration: StaticStorageDuration,
}

/// One exact native relocation retained by a closed static initializer.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct CodegenStaticRelocation {
    value: ConstantValueId,
    instance: CodegenStaticInstanceKey,
    symbol: BinarySymbolName,
}

impl CodegenStaticRelocation {
    /// Creates one initializer value to static-storage relocation.
    pub fn new(value: ConstantValueId, instance: CodegenStaticInstanceKey, symbol: BinarySymbolName) -> Self {
        Self { value, instance, symbol }
    }

    /// Returns the initializer leaf represented by this relocation.
    pub const fn value(&self) -> ConstantValueId {
        self.value
    }

    /// Returns the exact target static instance.
    pub const fn instance(&self) -> &CodegenStaticInstanceKey {
        &self.instance
    }

    /// Returns the target storage symbol.
    pub const fn symbol(&self) -> &BinarySymbolName {
        &self.symbol
    }
}

impl CodegenStaticInstanceKey {
    /// Creates one canonical target realization identity.
    ///
    /// Packages built for different CPUs share their statics, so the CPU is not part of the identity.
    pub fn new(
        structural_key: Arc<[u8]>,
        target: &bray_ir::MirTargetContract,
        duration: StaticStorageDuration,
    ) -> Self {
        Self {
            structural_key,
            target: target.compatibility_digest(),
            duration,
        }
    }

    /// Returns the stable structural identity and cleanup ordering key.
    pub fn order_key(&self) -> &[u8] {
        &self.structural_key
    }

    /// Returns the storage owner domain.
    pub const fn duration(&self) -> StaticStorageDuration {
        self.duration
    }
}

/// Native realization of a static definition or a use in a concrete MIR instance.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct CodegenStaticStorageMapping {
    owner: CodegenInstanceKey,
    storage: Option<bray_ir::MirStorageId>,
    ty: bray_symbols::TypeId,
    instance: CodegenStaticInstanceKey,
    symbol: BinarySymbolName,
    native_binding: Option<bray_symbols::NativeSymbolBinding>,
    initial_value: ConstantValueId,
    relocations: Arc<[CodegenStaticRelocation]>,
    outgoing_requirements: Arc<[crate::CodegenCleanupRequirement]>,
    finalize: Option<CodegenInstanceKey>,
    destroy: Option<CodegenInstanceKey>,
}

impl CodegenStaticStorageMapping {
    /// Creates a definition without a MIR storage root, or a use with its exact root.
    #[expect(
        clippy::too_many_arguments,
        reason = "static storage construction retains symbol, initializer, relocation, and lifecycle contracts"
    )]
    pub fn new(
        owner: CodegenInstanceKey,
        storage: Option<bray_ir::MirStorageId>,
        ty: bray_symbols::TypeId,
        instance: CodegenStaticInstanceKey,
        symbol: BinarySymbolName,
        native_binding: Option<bray_symbols::NativeSymbolBinding>,
        initial_value: ConstantValueId,
        relocations: impl IntoIterator<Item = CodegenStaticRelocation>,
        outgoing_requirements: impl IntoIterator<Item = crate::CodegenCleanupRequirement>,
        finalize: Option<CodegenInstanceKey>,
        destroy: Option<CodegenInstanceKey>,
    ) -> Self {
        Self {
            owner,
            storage,
            ty,
            instance,
            symbol,
            native_binding,
            initial_value,
            relocations: bray_base::shared_slice(relocations),
            outgoing_requirements: bray_base::shared_slice(outgoing_requirements),
            finalize,
            destroy,
        }
    }

    /// Returns concrete local obligations for every initialized owner in this static.
    pub fn outgoing_requirements(&self) -> &[crate::CodegenCleanupRequirement] {
        &self.outgoing_requirements
    }

    /// Returns the concrete MIR instance containing the use.
    pub const fn owner(&self) -> &CodegenInstanceKey {
        &self.owner
    }

    /// Returns the unit-local use, or `None` for the semantic definition.
    pub const fn storage(&self) -> Option<bray_ir::MirStorageId> {
        self.storage
    }

    /// Returns the MIR template type stored by this instance.
    pub const fn ty(&self) -> bray_symbols::TypeId {
        self.ty
    }

    /// Returns the canonical same-product static identity.
    pub const fn instance(&self) -> &CodegenStaticInstanceKey {
        &self.instance
    }

    /// Returns the deterministic internal realization symbol.
    pub const fn symbol(&self) -> &BinarySymbolName {
        &self.symbol
    }

    /// Returns the native export strength selected for this storage.
    pub const fn native_binding(&self) -> Option<bray_symbols::NativeSymbolBinding> {
        self.native_binding
    }

    /// Returns whether this unit owns the storage definition.
    pub const fn defines_storage(&self) -> bool {
        self.storage.is_none()
    }

    /// Returns the product-formed constant value stored before execution begins.
    pub const fn initial_value(&self) -> ConstantValueId {
        self.initial_value
    }

    /// Returns exact native address relocations retained by the initializer.
    pub fn relocations(&self) -> &[CodegenStaticRelocation] {
        &self.relocations
    }

    /// Returns the relocation represented by one initializer value.
    pub fn relocation(&self, value: ConstantValueId) -> Option<&CodegenStaticRelocation> {
        self.relocations
            .binary_search_by_key(&value, CodegenStaticRelocation::value)
            .ok()
            .and_then(|index| self.relocations.get(index))
    }

    /// Returns the generated synchronous finalizer for this storage when its type defines one.
    /// A static's type is disposable, so finalization never suspends and never returns an error.
    pub const fn finalize(&self) -> Option<&CodegenInstanceKey> {
        self.finalize.as_ref()
    }

    /// Returns destruction for this storage when its representation requires it.
    pub const fn destroy(&self) -> Option<&CodegenInstanceKey> {
        self.destroy.as_ref()
    }

    /// Returns whether ending this storage runs cleanup: a finalizer, destruction, or
    /// outgoing obligations of its initialized owners.
    pub fn has_lifecycle(&self) -> bool {
        self.finalize.is_some() || self.destroy.is_some() || !self.outgoing_requirements.is_empty()
    }

    /// Returns the coalesced accessor symbol of exact-thread storage, which each thread initializes when it first
    /// reaches it. Code refers to the other storages by their own symbol.
    pub fn accessor_name(&self) -> Option<String> {
        (self.instance.duration() == bray_symbols::StaticStorageDuration::ExactThread)
            .then(|| format!("{}.access", self.symbol.as_str()))
    }

    /// Returns the linked host-table record paired with this static realization.
    pub fn host_name(&self) -> String {
        Self::host_name_for(&self.symbol)
    }

    /// Returns the host-table record name before a storage-use mapping exists.
    pub fn host_name_for(symbol: &BinarySymbolName) -> String {
        format!("bray.static.host.{}", symbol.as_str())
    }

    /// Returns the attachment identity cell paired with exact-thread storage.
    pub fn attachment_name(&self) -> String {
        format!("{}.attachment", self.symbol.as_str())
    }

    /// Returns the cleanup preparation entry paired with this storage symbol.
    pub fn prepare_name(&self) -> String {
        format!("{}.prepare", self.symbol.as_str())
    }

    /// Returns the finalization entry paired with this storage symbol.
    pub fn finalize_name(&self) -> String {
        format!("{}.finalize", self.symbol.as_str())
    }

    /// Returns the destruction entry paired with this storage symbol.
    pub fn destroy_name(&self) -> String {
        format!("{}.destroy", self.symbol.as_str())
    }

    /// Returns the exact-thread detach entry paired with this storage symbol.
    pub fn detach_name(&self) -> String {
        format!("{}.detach", self.symbol.as_str())
    }
}

#[cfg(test)]
mod tests {
    use bray_ir::MirTargetContract;
    use bray_runtime_interface::RuntimeAbiVersion;
    use bray_symbols::StaticStorageDuration;
    use bray_target::{BuildTarget, NativeTarget, TargetCpu};

    use super::CodegenStaticInstanceKey;

    #[test]
    fn packages_for_different_cpus_share_their_statics() {
        let key = |target: BuildTarget| {
            CodegenStaticInstanceKey::new(
                [1].into(),
                &MirTargetContract::new(target.profile(), RuntimeAbiVersion::new(1, 0)),
                StaticStorageDuration::Product,
            )
        };

        let linux = NativeTarget::X86_64LinuxGnu;
        let newer = BuildTarget::try_new(linux, TargetCpu::X86_64V3).expect("x86-64 has a newer CPU");

        assert_eq!(key(linux.into()), key(newer));
        assert_ne!(key(linux.into()), key(NativeTarget::X86_64WindowsMsvc.into()));
    }
}
