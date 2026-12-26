use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use bray_runtime_abi::{NativeProductIdentity, NativeStaticIdentity};
use bray_runtime_interface::BinarySymbolName;
use bray_symbols::StaticStorageDuration;

use crate::CodegenUnitKey;

/// The descriptor shared by all static packages in one linked image.
pub const LINKED_PRODUCT_HOST_SYMBOL: &str = "bray_linked_product_host";

/// One static-entry identity referenced by a product-host descriptor.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct CodegenProductHostStatic {
    host_symbol: BinarySymbolName,
    identity: NativeStaticIdentity,
    duration: StaticStorageDuration,
    order: u64,
    dependencies: Arc<[NativeStaticIdentity]>,
}

impl CodegenProductHostStatic {
    /// Creates one ordered static-host contribution.
    pub fn new(
        host_symbol: BinarySymbolName,
        identity: NativeStaticIdentity,
        duration: StaticStorageDuration,
        order: u64,
        dependencies: impl IntoIterator<Item = NativeStaticIdentity>,
    ) -> Self {
        let mut dependencies: Vec<_> = dependencies.into_iter().collect();

        dependencies.sort_unstable();
        dependencies.dedup();

        Self {
            host_symbol,
            identity,
            duration,
            order,
            dependencies: dependencies.into(),
        }
    }

    /// Returns the linked static-entry record symbol.
    pub const fn host_symbol(&self) -> &BinarySymbolName {
        &self.host_symbol
    }

    /// Returns the exact static identity.
    pub const fn identity(&self) -> NativeStaticIdentity {
        self.identity
    }

    /// Returns the storage owner category.
    pub const fn duration(&self) -> StaticStorageDuration {
        self.duration
    }

    /// Returns the deterministic cleanup ordinal.
    pub const fn order(&self) -> u64 {
        self.order
    }

    /// Returns direct lifecycle dependency identities.
    pub fn dependencies(&self) -> &[NativeStaticIdentity] {
        &self.dependencies
    }
}

/// Complete backend-neutral mapping for one compiler-generated product host.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct CodegenProductHostMapping {
    owner: CodegenUnitKey,
    identity: NativeProductIdentity,
    descriptor_symbol: BinarySymbolName,
    control_symbol: BinarySymbolName,
    statics: Arc<[CodegenProductHostStatic]>,
    final_image: bool,
    independent: bool,
    unattached: bool,
    records_start: bool,
}

impl CodegenProductHostMapping {
    /// Creates one validated product-host mapping.
    pub fn try_new(
        owner: CodegenUnitKey,
        identity: NativeProductIdentity,
        descriptor_symbol: BinarySymbolName,
        control_symbol: BinarySymbolName,
        statics: impl IntoIterator<Item = CodegenProductHostStatic>,
    ) -> Option<Self> {
        if descriptor_symbol == control_symbol {
            return None;
        }

        let mut statics: Vec<_> = statics.into_iter().collect();

        statics.sort_unstable_by_key(CodegenProductHostStatic::order);

        let identities = statics.iter().map(CodegenProductHostStatic::identity).collect::<BTreeSet<_>>();

        let orders = statics.iter().map(CodegenProductHostStatic::order).collect::<BTreeSet<_>>();

        let symbols = statics
            .iter()
            .map(CodegenProductHostStatic::host_symbol)
            .collect::<BTreeSet<_>>();

        if identities.len() != statics.len() || orders.len() != statics.len() || symbols.len() != statics.len() {
            return None;
        }

        let by_identity = statics
            .iter()
            .map(|entry| (entry.identity(), entry.order()))
            .collect::<BTreeMap<_, _>>();

        for entry in &statics {
            if entry.dependencies().iter().any(|dependency| {
                by_identity
                    .get(dependency)
                    .is_none_or(|dependency_order| *dependency_order <= entry.order())
            }) {
                return None;
            }
        }

        Some(Self {
            owner,
            identity,
            descriptor_symbol,
            control_symbol,
            statics: statics.into(),
            final_image: false,
            independent: false,
            unattached: false,
            records_start: false,
        })
    }

    /// Marks the descriptor as the complete final-image definition.
    pub const fn with_final_image(mut self, final_image: bool) -> Self {
        self.final_image = final_image;

        self
    }

    /// Selects separate activation ownership for a dynamically loaded final image.
    pub const fn with_independent_load(mut self, independent: bool) -> Self {
        self.independent = independent;

        self
    }

    /// Returns whether this final image has its own provider activation.
    pub const fn is_independent(&self) -> bool {
        self.independent
    }

    /// Leaves the statics to the entry of a program that forms no host.
    pub const fn with_unattached_statics(mut self, unattached: bool) -> Self {
        self.unattached = unattached;

        self
    }

    /// Returns whether the program entry admits and cleans the statics without a host.
    pub const fn has_unattached_statics(&self) -> bool {
        self.unattached
    }

    /// Lets the first entry into the product record the process state.
    pub const fn with_start_record(mut self, records_start: bool) -> Self {
        self.records_start = records_start;

        self
    }

    /// Returns whether the first entry into the product records the process state.
    pub const fn records_start(&self) -> bool {
        self.records_start
    }

    /// Returns whether this is the complete descriptor rather than a library contribution.
    pub const fn is_final_image(&self) -> bool {
        self.final_image
    }

    /// Returns whether entry and closure must resolve static or provider ownership.
    pub fn requires_control(&self) -> bool {
        !self.unattached && (!self.final_image || self.independent || !self.statics.is_empty())
    }

    /// Returns whether published callbacks must retain a separately loaded provider.
    pub const fn requires_provider_reference(&self) -> bool {
        !self.final_image || self.independent
    }

    /// Returns the code generation unit that defines the descriptor and control surface.
    pub const fn owner(&self) -> &CodegenUnitKey {
        &self.owner
    }

    /// Returns the stable loaded-product identity.
    pub const fn identity(&self) -> NativeProductIdentity {
        self.identity
    }

    /// Returns the unique descriptor symbol.
    pub const fn descriptor_symbol(&self) -> &BinarySymbolName {
        &self.descriptor_symbol
    }

    /// Returns the unique control symbol.
    pub const fn control_symbol(&self) -> &BinarySymbolName {
        &self.control_symbol
    }

    /// Returns static contributions in deterministic cleanup order.
    pub fn statics(&self) -> &[CodegenProductHostStatic] {
        &self.statics
    }
}

#[cfg(test)]
mod tests {
    use bray_runtime_abi::{NativeProductIdentity, NativeStaticIdentity};
    use bray_runtime_interface::BinarySymbolName;

    use super::{CodegenProductHostMapping, CodegenProductHostStatic};

    #[test]
    fn product_host_mappings_require_dependency_order() {
        let owner = crate::test_support::codegen_unit_key(1);
        let first = NativeStaticIdentity::new([1; 32]);
        let second = NativeStaticIdentity::new([2; 32]);

        let symbol = |name| BinarySymbolName::try_new(name).unwrap_or_else(|| panic!("test symbol must be valid"));

        for (first_order, second_order, valid) in [(0, 1, true), (1, 0, false)] {
            let mapping = CodegenProductHostMapping::try_new(
                owner.clone(),
                NativeProductIdentity::new([3; 32]),
                symbol("descriptor"),
                symbol("control"),
                [
                    CodegenProductHostStatic::new(
                        symbol("first"),
                        first,
                        bray_symbols::StaticStorageDuration::Product,
                        first_order,
                        [second],
                    ),
                    CodegenProductHostStatic::new(
                        symbol("second"),
                        second,
                        bray_symbols::StaticStorageDuration::Product,
                        second_order,
                        [],
                    ),
                ],
            );

            assert_eq!(mapping.is_some(), valid);
        }
    }
}
