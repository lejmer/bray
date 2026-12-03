use std::sync::Arc;

use bray_base::sorted_unique_shared_slice;

use crate::{ConstantSymbolId, SemanticIds, SemanticValue, SymbolIds};

/// One exact compiler-known target property and the value required from it.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, SemanticValue)]
#[semantic(family = Declaration)]
pub struct TargetPropertyDependency<I: SemanticIds = SymbolIds> {
    property: I::Symbol<ConstantSymbolId>,
    value: I::ConstantValue,
}

impl Copy for TargetPropertyDependency {}

impl<I: SemanticIds> TargetPropertyDependency<I> {
    /// Creates one target-property dependency.
    pub const fn new(property: I::Symbol<ConstantSymbolId>, value: I::ConstantValue) -> Self {
        Self { property, value }
    }

    /// Returns the compiler-known target property declaration.
    pub fn property(&self) -> I::Symbol<ConstantSymbolId> {
        self.property.clone()
    }

    /// Returns the required canonical value.
    pub const fn value(&self) -> I::ConstantValue {
        self.value
    }
}

/// The selected product and target result for one source module contribution.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct ModuleContributionGate {
    enabled: bool,
    dependencies: Arc<[TargetPropertyDependency]>,
}

impl ModuleContributionGate {
    /// Creates a contribution gate from its result and observed target properties.
    pub fn new(
        enabled: bool,
        dependencies: impl IntoIterator<Item = TargetPropertyDependency>,
    ) -> Self {
        Self {
            enabled,
            dependencies: sorted_unique_shared_slice(dependencies),
        }
    }

    /// Returns whether the module contribution participates in the selected product.
    pub const fn is_enabled(&self) -> bool {
        self.enabled
    }

    /// Returns the exact target properties observed while evaluating the gate.
    pub fn dependencies(&self) -> &[TargetPropertyDependency] {
        &self.dependencies
    }
}
