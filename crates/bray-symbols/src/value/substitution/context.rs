use std::collections::BTreeMap;

use crate::{
    ConstantTermId, GenericArgument, GenericParameterSymbolId, GenericSubstitutionData, SemanticValue, TypeId,
};

pub(in crate::value) enum Substitution<'a> {
    Generic(&'a GenericSubstitutionData),
    Types(&'a BTreeMap<TypeId, TypeId>),
    /// Replaces the type members and constants of a trait by what they stand for in an implementation.
    Members {
        types: &'a BTreeMap<TypeId, TypeId>,
        constants: &'a BTreeMap<ConstantTermId, ConstantTermId>,
    },
    /// Replaces an argument or the result of a callable. Types have none of them: a callable type in a condition numbers
    /// its own.
    CallableArgument {
        argument: ConstantTermId,
        replacement: ConstantTermId,
    },
    /// Replaces each target-sized integer literal with a value of the selected target's `isize` or `usize` type.
    TargetIntegers {
        isize: TypeId,
        usize: TypeId,
    },
}

impl Substitution<'_> {
    pub(super) fn argument_for(&self, parameter: GenericParameterSymbolId) -> Option<GenericArgument> {
        match self {
            Self::Generic(generic) => generic.argument_for(parameter),
            Self::Types(_) | Self::Members { .. } | Self::CallableArgument { .. } | Self::TargetIntegers { .. } => None,
        }
    }

    pub(super) fn type_replacement(&self, ty: TypeId) -> Option<TypeId> {
        match self {
            Self::Generic(_) | Self::CallableArgument { .. } | Self::TargetIntegers { .. } => None,
            Self::Types(types) | Self::Members { types, .. } => types.get(&ty).copied(),
        }
    }

    pub(super) fn constant_replacement(&self, term: ConstantTermId) -> Option<ConstantTermId> {
        match self {
            Self::Members { constants, .. } => constants.get(&term).copied(),
            Self::CallableArgument { argument, replacement } => (term == *argument).then_some(*replacement),
            Self::Generic(_) | Self::Types(_) | Self::TargetIntegers { .. } => None,
        }
    }

    pub(super) fn generic(&self) -> Option<&GenericSubstitutionData> {
        match self {
            Self::Generic(generic) => Some(generic),
            Self::Types(_) | Self::Members { .. } | Self::CallableArgument { .. } | Self::TargetIntegers { .. } => None,
        }
    }
}

/// Applies one substitution to every ID of a semantic value.
pub(super) struct SubstitutionMap<'a> {
    store: &'a crate::SemanticValueStore,
    substitution: &'a Substitution<'a>,
    /// The values already substituted, since constant values share their parts.
    constant_values: BTreeMap<crate::ConstantValueId, crate::ConstantValueId>,
}

impl<'a> SubstitutionMap<'a> {
    pub(super) fn new(store: &'a crate::SemanticValueStore, substitution: &'a Substitution<'a>) -> Self {
        Self {
            store,
            substitution,
            constant_values: BTreeMap::new(),
        }
    }
}

impl crate::IdMap<crate::SymbolIds, crate::SymbolIds> for SubstitutionMap<'_> {
    type Error = crate::SemanticValueStoreError;

    fn ty(&mut self, id: &TypeId) -> Result<TypeId, Self::Error> {
        self.store.substitute_type_data(*id, self.substitution)
    }

    fn constant_value(&mut self, id: &crate::ConstantValueId) -> Result<crate::ConstantValueId, Self::Error> {
        if let Some(value) = self.constant_values.get(id) {
            return Ok(*value);
        }

        let data = self.store.constant_value_data(*id).map_ids(self)?;
        let value = self.store.intern_constant_value(data)?;

        self.constant_values.insert(*id, value);

        Ok(value)
    }

    fn constant_term(&mut self, id: &crate::ConstantTermId) -> Result<crate::ConstantTermId, Self::Error> {
        self.store.substitute_constant_term_data(*id, self.substitution)
    }

    fn substitution(&mut self, id: &crate::GenericSubstitutionId) -> Result<crate::GenericSubstitutionId, Self::Error> {
        self.store.substitute_generic_substitution_data(*id, self.substitution)
    }

    fn trait_application(&mut self, id: &crate::TraitApplicationId) -> Result<crate::TraitApplicationId, Self::Error> {
        self.store.substitute_trait_application_data(*id, self.substitution)
    }

    fn callable_instance(&mut self, id: &crate::CallableInstanceId) -> Result<crate::CallableInstanceId, Self::Error> {
        self.store.substitute_callable_instance_data(*id, self.substitution)
    }

    fn implementation_instance(
        &mut self,
        id: &crate::ImplementationInstanceId,
    ) -> Result<crate::ImplementationInstanceId, Self::Error> {
        self.store.substitute_implementation_instance_data(*id, self.substitution)
    }

    fn implementation_requirement(
        &mut self,
        id: &crate::ImplementationRequirementKey,
    ) -> Result<crate::ImplementationRequirementKey, Self::Error> {
        Ok(crate::ImplementationRequirementKey::new(
            self.store.substitute_type_data(id.subject(), self.substitution)?,
            self.store
                .substitute_trait_application_data(id.trait_application(), self.substitution)?,
        ))
    }

    fn symbol<S: crate::SemanticSymbol>(&mut self, id: &S) -> Result<S, Self::Error> {
        Ok(*id)
    }

    fn static_reference(&mut self, id: &crate::StaticReferenceId) -> Result<crate::StaticReferenceId, Self::Error> {
        let selection = self
            .store
            .substitute_static_reference(self.store.static_reference(*id), self.substitution)?;

        self.store.intern_static_reference(selection)
    }

    fn static_selection(
        &mut self,
        selection: &crate::StaticReferenceSelection,
    ) -> Result<crate::StaticReferenceSelection, Self::Error> {
        self.store.substitute_static_reference(selection, self.substitution)
    }
}
