use bray_symbols_derive::SemanticValue;

use crate::{AnySymbolId, SemanticIds, SymbolIds};

/// The function that a callable value stands for.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, SemanticValue)]
pub enum ConstantCallable<I: SemanticIds = SymbolIds> {
    /// A declared function with its generic arguments.
    #[semantic(tag = 1)]
    Declaration {
        /// The function with its generic arguments.
        callable: I::CallableInstance,
        /// The implementation that keeps the function's body from the trait.
        implementation: Option<I::ImplementationInstance>,
    },
    /// A lambda expression with the generic arguments of the declaration around it.
    #[semantic(tag = 2)]
    Code(ConstantCode<I>),
}

/// Code inside a declaration that a constant evaluation can run, named by its place there. It's a lambda expression or a
/// constant expression that waits for the generic arguments of the declaration.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, SemanticValue)]
pub struct ConstantCode<I: SemanticIds = SymbolIds> {
    /// The declaration that the code is written in.
    pub owner: I::Symbol<AnySymbolId>,
    /// The number of the code among the syntax nodes of the declaration.
    pub ordinal: u32,
    /// The callable type of the code for its generic arguments. A constant expression has no parameters.
    pub ty: I::Ty,
    /// The generic arguments of the declaration around the code.
    pub substitution: I::Substitution,
    /// What `Self` stands for in the code of a trait.
    pub subject: Option<I::Ty>,
}
