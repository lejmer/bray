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

/// The layout of one type on the target that checked a result.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, SemanticValue)]
#[semantic(family = Declaration, check = validate)]
pub struct TargetLayoutDependency<I: SemanticIds = SymbolIds> {
    ty: I::Ty,
    size: u64,
    alignment: u64,
    trailing: Option<TargetTrailingLayout>,
}

impl<I: SemanticIds> TargetLayoutDependency<I> {
    /// Creates the layout of one type.
    pub const fn new(ty: I::Ty, size: u64, alignment: u64, trailing: Option<TargetTrailingLayout>) -> Self {
        Self { ty, size, alignment, trailing }
    }

    /// Returns the type.
    pub fn ty(&self) -> I::Ty {
        self.ty
    }

    /// Returns the size in bytes, which is also the distance between array elements.
    pub const fn size(&self) -> u64 {
        self.size
    }

    /// Returns the alignment in bytes.
    pub const fn alignment(&self) -> u64 {
        self.alignment
    }

    /// Returns where the trailing storage starts and its element stride, if the type has any.
    pub const fn trailing(&self) -> Option<TargetTrailingLayout> {
        self.trailing
    }

    /// Checks that the numbers can describe a layout. A size is also the stride of an array element.
    const fn validate(&self) -> Result<(), bray_diagnostics::DiagnosticSemanticValueDefect> {
        if !self.alignment.is_power_of_two() {
            return Err(bray_diagnostics::DiagnosticSemanticValueDefect::LayoutAlignment);
        }

        if !self.size.is_multiple_of(self.alignment) {
            return Err(bray_diagnostics::DiagnosticSemanticValueDefect::LayoutSize);
        }

        Ok(())
    }
}

/// The trailing storage of a type: its byte offset and the byte stride of its elements.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, SemanticValue)]
#[semantic(family = Declaration)]
pub struct TargetTrailingLayout {
    offset: u64,
    stride: u64,
}

impl TargetTrailingLayout {
    /// Creates the trailing storage layout.
    pub const fn new(offset: u64, stride: u64) -> Self {
        Self { offset, stride }
    }

    /// Returns the byte offset of the first element.
    pub const fn offset(&self) -> u64 {
        self.offset
    }

    /// Returns the byte stride of the elements.
    pub const fn stride(&self) -> u64 {
        self.stride
    }
}

/// One target fact and the value that a record requires from it.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, SemanticValue)]
pub enum TargetDependency<I: SemanticIds = SymbolIds> {
    /// A compiler-known `target.*` property and its value.
    #[semantic(tag = 1)]
    Property(TargetPropertyDependency<I>),
    /// The layout of a type.
    #[semantic(tag = 2)]
    Layout(TargetLayoutDependency<I>),
}

impl Copy for TargetDependency {}

impl<I: SemanticIds> TargetDependency<I> {
    /// Returns the target fact without its value.
    pub fn input(&self) -> TargetInput<I> {
        match self {
            Self::Property(property) => TargetInput::Property(property.property()),
            Self::Layout(layout) => TargetInput::Layout(layout.ty()),
        }
    }
}

/// One target fact that a constant result or a proof read.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, SemanticValue)]
pub enum TargetInput<I: SemanticIds = SymbolIds> {
    /// The value of a compiler-known `target.*` property.
    #[semantic(tag = 1)]
    Property(I::Symbol<ConstantSymbolId>),
    /// The size, alignment and stride of a type.
    #[semantic(tag = 2)]
    Layout(I::Ty),
}

/// The sorted target inputs of one result. The empty set shares no allocation.
#[derive(Clone, Debug, Default, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct TargetInputs(Option<Arc<[TargetInput]>>);

impl TargetInputs {
    /// The set of a result that reads no target fact.
    pub const EMPTY: Self = Self(None);

    /// Collects target inputs into their canonical order.
    pub fn new(inputs: impl IntoIterator<Item = TargetInput>) -> Self {
        let inputs = sorted_unique_shared_slice(inputs);

        Self((!inputs.is_empty()).then_some(inputs))
    }

    /// Returns the inputs in canonical order.
    pub fn as_slice(&self) -> &[TargetInput] {
        self.0.as_deref().unwrap_or_default()
    }

    /// Returns whether the result reads no target fact.
    pub const fn is_empty(&self) -> bool {
        self.0.is_none()
    }

    /// Returns the inputs of both sets, sharing an operand that already holds them all.
    pub fn union(&self, other: &Self) -> Self {
        if other
            .as_slice()
            .iter()
            .all(|input| self.as_slice().binary_search(input).is_ok())
        {
            return self.clone();
        }

        if self
            .as_slice()
            .iter()
            .all(|input| other.as_slice().binary_search(input).is_ok())
        {
            return other.clone();
        }

        Self::new(self.as_slice().iter().chain(other.as_slice()).copied())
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
    pub fn new(enabled: bool, dependencies: impl IntoIterator<Item = TargetPropertyDependency>) -> Self {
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
