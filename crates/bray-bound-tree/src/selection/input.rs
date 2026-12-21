use bray_symbols::DefaultValueProvider;
use bray_symbols::{SymbolOrdinal, TypeId};

use super::{
    SelectedArgument, SelectedConstructionInput, SelectedConversion, SelectedOperation, SelectedReceiver,
    SemanticSelection,
};
use crate::{BoundExpressionId, BoundReferenceTarget};

/// One evaluated invocation input, borrowing its existing checked selection.
#[derive(Clone, Copy, Debug)]
pub enum SelectedInput<'a> {
    /// An implicit instance receiver.
    Receiver(&'a SelectedReceiver),
    /// An ordinary callable parameter.
    Argument(&'a SelectedArgument),
    /// A construction field, payload, or type-form parameter.
    Construction(&'a SelectedConstructionInput),
}

impl<'a> SelectedInput<'a> {
    /// Returns the evaluated source, or none for a declaration-owned default.
    pub fn expression(self) -> Option<BoundExpressionId> {
        match self {
            Self::Receiver(receiver) => Some(receiver.expression()),
            Self::Argument(SelectedArgument::Explicit { expression, .. })
            | Self::Construction(SelectedConstructionInput::Explicit { expression, .. }) => Some(*expression),
            Self::Argument(SelectedArgument::Default { .. })
            | Self::Construction(SelectedConstructionInput::Default { .. }) => None,
        }
    }

    /// Returns the exact declaration-owned default selected for this input.
    pub fn default_provider(self) -> Option<DefaultValueProvider> {
        match self {
            Self::Argument(SelectedArgument::Default { provider, .. }) => {
                Some(DefaultValueProvider::CallableParameter(*provider))
            }
            Self::Construction(SelectedConstructionInput::Default { provider, .. }) => Some(*provider),
            _ => None,
        }
    }

    /// Returns the selected source adaptation, when the input has one.
    pub fn conversion(self) -> Option<&'a SelectedConversion> {
        match self {
            Self::Argument(SelectedArgument::Explicit { conversion, .. })
            | Self::Construction(SelectedConstructionInput::Explicit { conversion, .. }) => Some(conversion),
            _ => None,
        }
    }

    /// Returns the type passed to the selected operation.
    pub fn ty(self, values: &bray_symbols::SemanticValueStore) -> TypeId {
        match self {
            Self::Receiver(receiver) => receiver.input_type(values).expect("checked receiver has its passed type"),
            Self::Argument(SelectedArgument::Explicit { conversion, .. }) => conversion.target_type(),
            Self::Argument(SelectedArgument::Default { ty, .. }) => *ty,
            Self::Construction(input) => input.ty(),
        }
    }

    /// Returns the declaration input named by clauses or default evaluation.
    pub fn reference(self) -> Option<BoundReferenceTarget> {
        let symbol = match self {
            Self::Receiver(receiver) => receiver.parameter().into(),
            Self::Argument(SelectedArgument::Explicit { parameter, .. }) => (*parameter)?.into(),
            Self::Argument(SelectedArgument::Default { parameter, .. }) => (*parameter).into(),
            Self::Construction(
                SelectedConstructionInput::Explicit { input, .. } | SelectedConstructionInput::Default { input, .. },
            ) => input.symbol(),
        };

        Some(BoundReferenceTarget::Surface(symbol))
    }
}

impl SemanticSelection {
    /// Visits checked receiver and supplied inputs in evaluation order, followed by omitted defaults.
    pub fn inputs(&self) -> impl Iterator<Item = SelectedInput<'_>> {
        let (call, construction) = match self {
            Self::Call(call) => (Some(call), None),
            Self::Operation(SelectedOperation::Construction(construction)) => (None, Some(construction)),
            _ => (None, None),
        };

        call.and_then(|call| call.receiver())
            .into_iter()
            .map(SelectedInput::Receiver)
            .chain(call.into_iter().flat_map(|call| call.arguments()).map(SelectedInput::Argument))
            .chain(
                construction
                    .into_iter()
                    .flat_map(|construction| construction.inputs())
                    .map(SelectedInput::Construction),
            )
    }

    /// Whether this invocation evaluates an omitted declaration-owned default.
    pub fn evaluates_defaults(&self) -> bool {
        self.inputs().any(|input| input.default_provider().is_some())
    }

    /// Whether checked input values are captured before runtime admission.
    /// Intrinsic constructions retain their established default-input staging.
    pub fn stages_inputs(&self) -> bool {
        match self {
            Self::Call(call) => call.stages_inputs(),
            Self::Operation(SelectedOperation::Construction(_)) => self.evaluates_defaults(),
            _ => false,
        }
    }

    /// Returns an input's receiver-first ordinal.
    pub fn input_ordinal(&self, input: SelectedInput<'_>) -> SymbolOrdinal {
        let parameter = match input {
            SelectedInput::Receiver(_) => return SymbolOrdinal::new(0),
            SelectedInput::Argument(
                SelectedArgument::Explicit { ordinal, .. } | SelectedArgument::Default { ordinal, .. },
            )
            | SelectedInput::Construction(
                SelectedConstructionInput::Explicit { ordinal, .. }
                | SelectedConstructionInput::Default { ordinal, .. },
            ) => *ordinal,
        };

        match self {
            Self::Call(call) => call.parameter_ordinal(parameter),
            _ => SymbolOrdinal::new(parameter),
        }
    }
}
