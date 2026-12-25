use std::collections::BTreeMap;
use std::sync::Arc;

use bray_symbols_derive::SemanticValue;

use crate::{
    AnySymbolId, GenericParameterSymbolId, ImplementationSymbolId, SelfTypeContext, SemanticIds, SymbolIds, TypeId,
    UncheckedIds,
};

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

/// One trait constraint of a generic declaration.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, SemanticValue)]
pub struct ConstraintReference<I: SemanticIds = SymbolIds> {
    declaration: I::Symbol<GenericOwnerId>,
    position: u32,
}

impl<I: SemanticIds> ConstraintReference<I> {
    /// Creates a reference from the position of a constraint among the trait constraints of a declaration.
    pub const fn new(declaration: I::Symbol<GenericOwnerId>, position: u32) -> Self {
        Self { declaration, position }
    }

    /// Returns the declaration that states the constraint.
    pub fn declaration(&self) -> I::Symbol<GenericOwnerId> {
        self.declaration.clone()
    }
}

/// How a generic instance satisfies one of its trait constraints, where that can differ from what the current package
/// would select.
///
/// This names definitions instead of instances, because the type arguments of an instance can contain the type that the
/// implementation belongs to. Matching the header of the implementation with the constraint gives them again.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, SemanticValue)]
pub struct SatisfiedConstraint<I: SemanticIds = SymbolIds> {
    constraint: ConstraintReference<I>,
    choice: ConstraintChoice<I>,
}

impl<I: SemanticIds> SatisfiedConstraint<I> {
    /// Creates the choice for one constraint.
    pub const fn new(constraint: ConstraintReference<I>, choice: ConstraintChoice<I>) -> Self {
        Self { constraint, choice }
    }

    /// Returns the constraint that is satisfied.
    pub const fn constraint(&self) -> &ConstraintReference<I> {
        &self.constraint
    }

    /// Returns what satisfies the constraint.
    pub const fn choice(&self) -> &ConstraintChoice<I> {
        &self.choice
    }
}

/// What satisfies a trait constraint.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, SemanticValue)]
pub enum ConstraintChoice<I: SemanticIds = SymbolIds> {
    /// An implementation, with the choices for its own constraints.
    #[semantic(tag = 1)]
    Implementation {
        /// The selected implementation.
        implementation: I::Symbol<ImplementationSymbolId>,
        /// The choices for the constraints of the implementation, in constraint order.
        nested: Arc<[SatisfiedConstraint<I>]>,
    },
    /// The same as what satisfies a constraint of the generic declaration that contains the instance.
    #[semantic(tag = 2)]
    Constraint {
        /// The constraint of the containing declaration.
        constraint: ConstraintReference<I>,
        /// A generic parameter that the constraint is about. An argument for it decides what satisfies the constraint.
        parameter: I::Symbol<GenericParameterSymbolId>,
    },
}

fn find_choice<'choices, I: SemanticIds>(
    choices: &'choices [SatisfiedConstraint<I>],
    constraint: &ConstraintReference<I>,
) -> Option<&'choices ConstraintChoice<I>> {
    choices
        .iter()
        .find(|satisfied| satisfied.constraint == *constraint)
        .map(|satisfied| &satisfied.choice)
}

/// Collects the choices that make a type with generic parameters equal to another type.
#[derive(Clone, Debug, Default)]
pub struct InferredChoices(BTreeMap<ConstraintReference, Option<ConstraintChoice>>);

impl InferredChoices {
    /// Compares the choices of two instances of one declaration, and records what the constraints that `pattern` refers
    /// to stand for. Returns whether nothing contradicts that the instances are equal.
    pub fn match_choices(&mut self, pattern: &[SatisfiedConstraint], actual: &[SatisfiedConstraint]) -> bool {
        let is_expected = actual
            .iter()
            .all(|satisfied| find_choice(pattern, &satisfied.constraint).is_some());

        // Every constraint is compared, so that an inequality doesn't hide what the others stand for.
        pattern.iter().fold(is_expected, |is_equal, satisfied| {
            let actual = find_choice(actual, &satisfied.constraint);

            let matches = match (&satisfied.choice, actual) {
                (ConstraintChoice::Constraint { constraint, .. }, actual) => self.record(*constraint, actual),
                (
                    ConstraintChoice::Implementation { implementation: pattern, nested: pattern_nested },
                    Some(ConstraintChoice::Implementation { implementation, nested }),
                ) => pattern == implementation && self.match_choices(pattern_nested, nested),
                (ConstraintChoice::Implementation { .. }, _) => false,
            };

            is_equal && matches
        })
    }

    fn record(&mut self, constraint: ConstraintReference, choice: Option<&ConstraintChoice>) -> bool {
        // The nested choices are shared.
        let recorded = self.0.entry(constraint).or_insert_with(|| choice.cloned());

        recorded.as_ref() == choice
    }

    /// Returns the choices for the constraints of the declarations that contain the pattern.
    pub fn into_choices(self) -> impl Iterator<Item = SatisfiedConstraint> {
        self.0
            .into_iter()
            .filter_map(|(constraint, choice)| Some(SatisfiedConstraint::new(constraint, choice?)))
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
    /// What satisfies the trait constraints of the owner and of the declaration that contains it, in constraint order. A
    /// constraint that isn't here has the implementation that the current package selects. Few instances state a choice,
    /// so the others have no list instead of an empty one, which every mapping would allocate again.
    choices: Option<Arc<[SatisfiedConstraint<I>]>>,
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

    /// Returns what satisfies the trait constraints of the owner and of the declaration that contains it, except where
    /// the current package selects the implementation.
    pub fn choices(&self) -> &[SatisfiedConstraint<I>] {
        self.choices.as_deref().unwrap_or_default()
    }

    /// Returns what satisfies a constraint, unless the current package selects it.
    pub fn choice(&self, constraint: &ConstraintReference<I>) -> Option<&ConstraintChoice<I>> {
        find_choice(self.choices(), constraint)
    }

    /// Returns this substitution with other choices.
    #[must_use]
    pub fn with_choices(mut self, choices: impl IntoIterator<Item = SatisfiedConstraint<I>>) -> Self {
        let mut choices = choices.into_iter().collect::<Vec<_>>();

        choices.sort_unstable();
        choices.dedup();

        self.choices = (!choices.is_empty()).then(|| choices.into());

        self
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
            choices: None,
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

        Self {
            owner,
            bindings,
            contextual_self: None,
            choices: None,
        }
        .checked()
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

    /// Returns this substitution with other arguments for the same parameters.
    pub fn with_arguments(
        &self,
        arguments: impl IntoIterator<Item = GenericArgument>,
    ) -> Result<Self, GenericSubstitutionShapeError> {
        let parameters = self.bindings.iter().map(GenericBinding::parameter);

        Ok(Self {
            bindings: Self::try_new(self.owner, parameters, arguments)?.bindings,
            ..self.clone()
        })
    }

    pub(in crate::value) fn with_owner(&self, owner: GenericOwnerId) -> Self {
        Self {
            owner,
            bindings: Arc::clone(&self.bindings),
            contextual_self: self.contextual_self,
            choices: self.choices.clone(),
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
