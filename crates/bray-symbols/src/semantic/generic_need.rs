use bray_symbols_derive::SemanticValue;

use crate::{SemanticIds, SymbolIds};

/// Something that the body of a generic callable needs from its generic arguments, written with its own parameters.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, SemanticValue)]
pub enum GenericNeed<I: SemanticIds = SymbolIds> {
    /// The body holds a value of the type, so the type has a fixed size.
    #[semantic(tag = 1)]
    FixedSize(I::Ty),
    /// The generic declarations and the constant expressions in the type work.
    #[semantic(tag = 2)]
    Type(I::Ty),
    /// The constant expression has a value.
    #[semantic(tag = 3)]
    Constant {
        /// The constant expression.
        term: I::ConstantTerm,
        /// The type of its value.
        ty: I::Ty,
    },
    /// The body calls the callable, whose own needs hold too.
    #[semantic(tag = 4)]
    Call {
        /// The callable with its generic arguments.
        callable: I::CallableInstance,
        /// What selects the implementation, for a call through a constraint.
        dispatch: Option<I::ImplementationRequirement>,
    },
}
