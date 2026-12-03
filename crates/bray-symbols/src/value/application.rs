use bray_symbols_derive::SemanticValue;

use crate::{
    AnySymbolId, CallableSymbolId, ImplementationSymbolId, PredicateDefinitionSymbolId,
    SemanticIds, SymbolIds, TraitSymbolId,
};

/// A validated symbol definition that can produce a callable value.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct CallableDefinitionId(CallableSymbolId);

impl CallableDefinitionId {
    /// Creates a callable definition from an exact supported symbol category.
    pub fn try_new(symbol: AnySymbolId) -> Option<Self> {
        CallableSymbolId::try_from_any(symbol).map(Self)
    }

    /// Returns the exact symbol retained by this callable-definition adapter.
    pub fn symbol(self) -> AnySymbolId {
        self.0.into_any()
    }

    /// Returns the callable-family identity represented by this definition.
    pub const fn callable_symbol(self) -> CallableSymbolId {
        self.0
    }
}

impl crate::SemanticSymbol for CallableDefinitionId {
    fn try_from_symbol(id: AnySymbolId) -> Option<Self> {
        Self::try_new(id)
    }

    fn symbol(self) -> AnySymbolId {
        self.symbol()
    }
}

/// The immutable structural key for one applied trait.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, SemanticValue)]
pub struct TraitApplicationData<I: SemanticIds = SymbolIds> {
    definition: I::Symbol<TraitSymbolId>,
    substitution: I::Substitution,
}

impl<I: SemanticIds> TraitApplicationData<I> {
    /// Creates a trait application from its definition and ordered substitution.
    pub const fn new(definition: I::Symbol<TraitSymbolId>, substitution: I::Substitution) -> Self {
        Self {
            definition,
            substitution,
        }
    }

    /// Returns the applied trait definition.
    pub fn definition(&self) -> I::Symbol<TraitSymbolId> {
        self.definition.clone()
    }

    /// Returns the ordered generic substitution.
    pub const fn substitution(&self) -> I::Substitution {
        self.substitution
    }
}

/// The immutable structural key for one substituted callable definition.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, SemanticValue)]
pub struct CallableInstanceData<I: SemanticIds = SymbolIds> {
    definition: I::Symbol<CallableDefinitionId>,
    substitution: I::Substitution,
}

impl<I: SemanticIds> CallableInstanceData<I> {
    /// Creates a callable instance from its definition and ordered substitution.
    pub const fn new(definition: I::Symbol<CallableDefinitionId>, substitution: I::Substitution) -> Self {
        Self {
            definition,
            substitution,
        }
    }

    /// Returns the exact callable definition.
    pub fn definition(&self) -> I::Symbol<CallableDefinitionId> {
        self.definition.clone()
    }

    /// Returns the ordered generic substitution.
    pub const fn substitution(&self) -> I::Substitution {
        self.substitution
    }
}

/// The immutable structural key for one substituted predicate definition.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, SemanticValue)]
pub struct PredicateInstanceData<I: SemanticIds = SymbolIds> {
    definition: I::Symbol<PredicateDefinitionSymbolId>,
    substitution: I::Substitution,
}

impl<I: SemanticIds> PredicateInstanceData<I> {
    /// Creates one predicate instance from its definition and ordered substitution.
    pub const fn new(definition: I::Symbol<PredicateDefinitionSymbolId>, substitution: I::Substitution) -> Self {
        Self {
            definition,
            substitution,
        }
    }

    /// Returns the exact predicate definition.
    pub fn definition(&self) -> I::Symbol<PredicateDefinitionSymbolId> {
        self.definition.clone()
    }

    /// Returns the ordered generic substitution.
    pub const fn substitution(&self) -> I::Substitution {
        self.substitution
    }
}

/// The immutable structural key for one selected implementation witness.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, SemanticValue)]
pub struct ImplementationInstanceData<I: SemanticIds = SymbolIds> {
    definition: I::Symbol<ImplementationSymbolId>,
    substitution: I::Substitution,
}

impl<I: SemanticIds> ImplementationInstanceData<I> {
    /// Creates an implementation instance from its definition and ordered substitution.
    pub const fn new(definition: I::Symbol<ImplementationSymbolId>, substitution: I::Substitution) -> Self {
        Self {
            definition,
            substitution,
        }
    }

    /// Returns the selected implementation definition.
    pub fn definition(&self) -> I::Symbol<ImplementationSymbolId> {
        self.definition.clone()
    }

    /// Returns the ordered generic substitution.
    pub const fn substitution(&self) -> I::Substitution {
        self.substitution
    }
}
