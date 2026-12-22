use std::sync::Arc;

use bray_base::shared_slice;
use bray_symbols::{
    AnySymbolId, CallableInstanceData, CallableParameterSymbolId, DefaultValueProvider, ImplementationRequirementKey,
    StructFieldSymbolId, StructSymbolId, TypeId, UnionPayloadFieldSymbolId, UnionVariantSymbolId,
};

use super::conversion::SelectedConversion;
use super::selected::SelectedTraitView;
use crate::BoundExpressionId;

/// The exact declaration or type-form behavior used for construction.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum ConstructionTarget {
    /// A named struct and its field surface.
    Struct(StructSymbolId),
    /// A union variant and its payload surface.
    UnionVariant(UnionVariantSymbolId),
    /// A selected type-form construction callable and implementation witness.
    TypeForm {
        /// The exact callable that performs construction.
        callable: CallableInstanceData,
        /// The exact implementation requirement selected for the type form.
        requirement: ImplementationRequirementKey,
        /// The exact implementation witness.
        witness: bray_symbols::ImplementationInstanceId,
    },
}

impl ConstructionTarget {
    /// Returns whether this construction selects the provider's declaration category.
    pub const fn accepts_default(self, provider: DefaultValueProvider) -> bool {
        matches!(
            (self, provider),
            (Self::Struct(_), DefaultValueProvider::StructField(_))
                | (Self::UnionVariant(_), DefaultValueProvider::UnionPayload(_))
                | (Self::TypeForm { .. }, DefaultValueProvider::CallableParameter(_))
        )
    }

    /// Returns whether this target owns the supplied construction input category.
    pub const fn accepts_input(self, input: ConstructionInputId) -> bool {
        matches!(
            (self, input),
            (Self::Struct(_), ConstructionInputId::StructField(_))
                | (Self::UnionVariant(_), ConstructionInputId::UnionPayloadField(_))
                | (Self::TypeForm { .. }, ConstructionInputId::CallableParameter(_))
        )
    }
}

/// One exact declaration input initialized by construction.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum ConstructionInputId {
    /// A struct field.
    StructField(StructFieldSymbolId),
    /// A union variant payload field.
    UnionPayloadField(UnionPayloadFieldSymbolId),
    /// A type-form construction parameter.
    CallableParameter(CallableParameterSymbolId),
}

impl ConstructionInputId {
    /// Returns the declaration symbol initialized by this input.
    pub const fn symbol(self) -> AnySymbolId {
        match self {
            Self::StructField(symbol) => AnySymbolId::StructField(symbol),
            Self::UnionPayloadField(symbol) => AnySymbolId::UnionPayloadField(symbol),
            Self::CallableParameter(symbol) => AnySymbolId::CallableParameter(symbol),
        }
    }

    /// Returns whether this input category owns the supplied default provider category.
    pub const fn accepts_default(self, provider: DefaultValueProvider) -> bool {
        matches!(
            (self, provider),
            (Self::StructField(_), DefaultValueProvider::StructField(_))
                | (Self::UnionPayloadField(_), DefaultValueProvider::UnionPayload(_))
                | (Self::CallableParameter(_), DefaultValueProvider::CallableParameter(_))
        )
    }
}

/// One supplied or defaulted construction value in evaluation order.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum SelectedConstructionInput {
    /// A source initializer mapped to its exact declaration input.
    Explicit {
        /// The source expression occurrence.
        expression: BoundExpressionId,
        /// The exact initialized field or parameter.
        input: ConstructionInputId,
        /// The checked adaptation from the supplied value to the declared input.
        conversion: SelectedConversion,
        /// The initialized input's declaration-order ordinal.
        ordinal: u32,
    },
    /// An omitted declaration input supplied by its runtime default.
    Default {
        /// The exact initialized field or parameter.
        input: ConstructionInputId,
        /// The declaration-owned provider evaluated by construction.
        provider: DefaultValueProvider,
        /// The exact expected input type.
        ty: TypeId,
        /// The initialized input's declaration-order ordinal.
        ordinal: u32,
    },
}

impl SelectedConstructionInput {
    /// Returns the declared input type after its checked adaptation.
    pub fn ty(&self) -> TypeId {
        match self {
            Self::Explicit { conversion, .. } => conversion.target_type(),
            Self::Default { ty, .. } => *ty,
        }
    }
}

/// One exact construction target and normalized initializer mapping.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct SelectedConstruction {
    target: ConstructionTarget,
    result_type: TypeId,
    inputs: Arc<[SelectedConstructionInput]>,
    view: Option<Arc<SelectedTraitView>>,
}

impl SelectedConstruction {
    /// Creates a complete construction selection.
    pub fn new(
        target: ConstructionTarget,
        result_type: TypeId,
        inputs: impl IntoIterator<Item = SelectedConstructionInput>,
    ) -> Self {
        Self {
            target,
            result_type,
            inputs: shared_slice(inputs),
            view: None,
        }
    }

    /// Returns this construction of a box as the construction of a box of a trait view.
    pub fn with_view(mut self, view: SelectedTraitView) -> Self {
        self.view = Some(Arc::new(view));

        self
    }

    /// Returns the view through which the constructed box is used, when its type hides the type of the stored value.
    pub fn view(&self) -> Option<&SelectedTraitView> {
        self.view.as_deref()
    }

    /// Returns the exact declaration or type-form construction target.
    pub const fn target(&self) -> ConstructionTarget {
        self.target
    }

    /// Returns the constructed semantic type. A box of a view names the type of the stored value here.
    pub const fn result_type(&self) -> TypeId {
        self.result_type
    }

    /// Returns supplied inputs in source order followed by defaults in declaration order.
    pub fn inputs(&self) -> &[SelectedConstructionInput] {
        &self.inputs
    }
}
