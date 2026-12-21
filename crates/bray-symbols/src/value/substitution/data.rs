use std::sync::Arc;

use bray_symbols_derive::SemanticValue;

use crate::{AnySymbolId, GenericParameterSymbolId, SelfTypeContext, SemanticIds, SymbolIds, TypeId, UncheckedIds};

/// A validated symbol that owns an ordered generic parameter list.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct GenericOwnerId(AnySymbolId);

impl GenericOwnerId {
    /// Creates a generic owner when the symbol category can introduce generic parameters.
    pub const fn try_new(symbol: AnySymbolId) -> Option<Self> {
        if symbol.kind().supports_generic_substitutions() {
            return Some(Self(symbol));
        }

        None
    }

    /// Returns the exact symbol retained by this generic-owner adapter.
    pub const fn symbol(self) -> AnySymbolId {
        self.0
    }
}

impl crate::SemanticSymbol for GenericOwnerId {
    fn try_from_symbol(id: AnySymbolId) -> Option<Self> {
        Self::try_new(id)
    }

    fn symbol(self) -> AnySymbolId {
        self.symbol()
    }
}

/// Classifies one generic parameter or argument.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum GenericArgumentKind {
    /// A semantic type argument.
    Type,
    /// An open or closed constant argument.
    Constant,
}

impl GenericArgumentKind {
    /// Returns this argument category's stable machine-readable name.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Type => "type",
            Self::Constant => "constant",
        }
    }
}

/// One ordered argument supplied to a generic owner.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, SemanticValue)]
#[semantic(family = Argument)]
pub enum GenericArgument<I: SemanticIds = SymbolIds> {
    /// A semantic type argument.
    #[semantic(tag = 1)]
    Type(I::Ty),
    /// An open or closed constant argument.
    #[semantic(tag = 2)]
    Constant(I::ConstantTerm),
}

impl<I: SemanticIds> GenericArgument<I> {
    /// Returns this argument's exact category.
    pub const fn kind(self) -> GenericArgumentKind {
        match self {
            Self::Type(_) => GenericArgumentKind::Type,
            Self::Constant(_) => GenericArgumentKind::Constant,
        }
    }
}

/// One parameter-to-argument binding in source parameter order.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, SemanticValue)]
pub struct GenericBinding<I: SemanticIds = SymbolIds> {
    parameter: I::Symbol<GenericParameterSymbolId>,
    argument: GenericArgument<I>,
}

impl<I: SemanticIds> GenericBinding<I> {
    /// Returns the exact generic parameter being substituted.
    pub fn parameter(&self) -> I::Symbol<GenericParameterSymbolId> {
        self.parameter.clone()
    }

    /// Returns the argument supplied for the parameter.
    pub const fn argument(&self) -> GenericArgument<I> {
        self.argument
    }
}

/// Reports malformed ordered generic substitution input.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum GenericSubstitutionShapeError {
    /// Parameter and argument counts differ.
    ArgumentCountMismatch {
        /// Number of declared parameters.
        parameter_count: usize,
        /// Number of supplied arguments.
        argument_count: usize,
    },
    /// One argument category differs from its parameter category.
    ArgumentKindMismatch {
        /// Stable argument ordinal.
        ordinal: u32,
        /// Parameter category.
        expected: GenericArgumentKind,
        /// Argument category.
        actual: GenericArgumentKind,
    },
    /// The parameter list exceeds the compact stable ordinal representation.
    OrdinalOverflow,
}

/// The immutable structural key for one ordered generic substitution.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, SemanticValue)]
pub struct GenericSubstitutionData<I: SemanticIds = SymbolIds> {
    owner: I::Symbol<GenericOwnerId>,
    bindings: Arc<[GenericBinding<I>]>,
    /// The type that a trait's `Self` stands for in a member that the trait declares.
    contextual_self: Option<(I::Symbol<SelfTypeContext>, I::Ty)>,
}

impl<I: SemanticIds> GenericSubstitutionData<I> {
    /// Returns the exact symbol that owns this substitution.
    pub fn owner(&self) -> I::Symbol<GenericOwnerId> {
        self.owner.clone()
    }

    /// Returns the ordered parameter-to-argument bindings.
    pub fn bindings(&self) -> &[GenericBinding<I>] {
        &self.bindings
    }

    /// Returns the `Self` context that this substitution replaces, with its replacement.
    pub fn contextual_self(&self) -> Option<(I::Symbol<SelfTypeContext>, I::Ty)> {
        self.contextual_self.clone()
    }
}

impl<I: UncheckedIds> GenericSubstitutionData<I> {
    /// Creates a substitution from bindings in parameter order, without checking their categories.
    pub fn new(
        owner: I::Symbol<GenericOwnerId>,
        bindings: impl IntoIterator<Item = (I::Symbol<GenericParameterSymbolId>, GenericArgument<I>)>,
    ) -> Self {
        Self {
            owner,
            bindings: bindings
                .into_iter()
                .map(|(parameter, argument)| GenericBinding { parameter, argument })
                .collect(),
            contextual_self: None,
        }
    }
}

impl GenericSubstitutionData {
    /// Creates a substitution after validating arity and argument categories.
    pub fn try_new<P, A>(
        owner: GenericOwnerId,
        parameters: P,
        arguments: A,
    ) -> Result<Self, GenericSubstitutionShapeError>
    where
        P: IntoIterator<Item = GenericParameterSymbolId>,
        A: IntoIterator<Item = GenericArgument>,
    {
        let parameters: Vec<_> = parameters.into_iter().collect();
        let arguments: Vec<_> = arguments.into_iter().collect();

        let maximum_parameter_count = usize::try_from(u32::MAX).unwrap_or(usize::MAX);

        if parameters.len() > maximum_parameter_count {
            return Err(GenericSubstitutionShapeError::OrdinalOverflow);
        }

        if parameters.len() != arguments.len() {
            return Err(GenericSubstitutionShapeError::ArgumentCountMismatch {
                parameter_count: parameters.len(),
                argument_count: arguments.len(),
            });
        }

        let bindings = parameters
            .into_iter()
            .zip(arguments)
            .map(|(parameter, argument)| GenericBinding { parameter, argument })
            .collect();

        Self { owner, bindings, contextual_self: None }.checked()
    }

    /// Rejects an argument whose category differs from its parameter's.
    pub fn checked(self) -> Result<Self, GenericSubstitutionShapeError> {
        for (ordinal, binding) in (0..).zip(self.bindings()) {
            let expected = parameter_kind(binding.parameter);
            let actual = binding.argument.kind();

            if expected != actual {
                return Err(GenericSubstitutionShapeError::ArgumentKindMismatch { ordinal, expected, actual });
            }
        }

        Ok(self)
    }

    /// Returns the argument bound to an exact generic parameter.
    pub fn argument_for(&self, parameter: GenericParameterSymbolId) -> Option<GenericArgument> {
        self.bindings
            .iter()
            .find(|binding| binding.parameter == parameter)
            .map(|binding| binding.argument)
    }

    /// Returns this substitution with `Self` of `context` standing for `subject`.
    #[must_use]
    pub fn with_contextual_self(mut self, context: SelfTypeContext, subject: TypeId) -> Self {
        self.contextual_self = Some((context, subject));

        self
    }

    pub(in crate::value) fn with_owner(&self, owner: GenericOwnerId) -> Self {
        Self {
            owner,
            bindings: Arc::clone(&self.bindings),
            contextual_self: self.contextual_self,
        }
    }
}

const fn parameter_kind(parameter: GenericParameterSymbolId) -> GenericArgumentKind {
    match parameter {
        GenericParameterSymbolId::Type(_) => GenericArgumentKind::Type,
        GenericParameterSymbolId::Const(_) => GenericArgumentKind::Constant,
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        AnySymbolId, ConstantTermData, FunctionSymbolId, GenericArgument, GenericArgumentKind,
        GenericConstParameterSymbolId, GenericParameterSymbolId, GenericSubstitutionData,
        GenericSubstitutionShapeError, GenericTypeParameterSymbolId, SemanticValueStore, StructFieldSymbolId, SymbolId,
    };

    use super::GenericOwnerId;

    #[test]
    fn generic_owners_reject_non_generic_symbol_categories() {
        let symbol = SymbolId::new(3);
        let function = AnySymbolId::from(FunctionSymbolId::from_symbol_id(symbol));
        let field = AnySymbolId::from(StructFieldSymbolId::from_symbol_id(symbol));

        assert!(GenericOwnerId::try_new(function).is_some());
        assert!(GenericOwnerId::try_new(field).is_none());

        assert!(crate::SymbolKind::Trait.supports_generic_substitutions());
    }

    #[test]
    fn generic_parameter_categories_are_exact() {
        let symbol = SymbolId::new(5);

        let type_parameter = GenericParameterSymbolId::from(GenericTypeParameterSymbolId::from_symbol_id(symbol));

        let const_parameter = GenericParameterSymbolId::from(GenericConstParameterSymbolId::from_symbol_id(symbol));

        assert_ne!(type_parameter.kind(), const_parameter.kind());
    }

    #[test]
    fn substitutions_validate_arity_and_argument_categories() {
        let symbol = SymbolId::new(8);
        let function = AnySymbolId::from(FunctionSymbolId::from_symbol_id(symbol));

        let Some(owner) = GenericOwnerId::try_new(function) else {
            panic!("function must support generic substitutions");
        };

        let type_parameter = GenericTypeParameterSymbolId::from_symbol_id(SymbolId::new(9));
        let const_parameter = GenericConstParameterSymbolId::from_symbol_id(SymbolId::new(10));

        let store = match SemanticValueStore::try_new() {
            Ok(store) => store,
            Err(error) => panic!("semantic store creation failed: {error:?}"),
        };

        let term = match store.intern_constant_term(ConstantTermData::Parameter(const_parameter)) {
            Ok(term) => term,
            Err(error) => panic!("constant parameter term interning failed: {error:?}"),
        };

        assert_eq!(
            GenericSubstitutionData::try_new(
                owner,
                [GenericParameterSymbolId::from(type_parameter)],
                std::iter::empty::<GenericArgument>(),
            ),
            Err(GenericSubstitutionShapeError::ArgumentCountMismatch { parameter_count: 1, argument_count: 0 })
        );

        assert_eq!(
            GenericSubstitutionData::try_new(
                owner,
                [GenericParameterSymbolId::from(type_parameter)],
                [GenericArgument::Constant(term)],
            ),
            Err(GenericSubstitutionShapeError::ArgumentKindMismatch {
                ordinal: 0,
                expected: GenericArgumentKind::Type,
                actual: GenericArgumentKind::Constant,
            })
        );
    }
}
