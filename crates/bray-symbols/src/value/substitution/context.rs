use std::collections::BTreeMap;

use crate::value::{
    CallableInstanceId, ConstantTermData, ConstantTermId, ConstantValueData, ConstantValueId, ConstantValueKind,
    GenericSubstitutionId, ImplementationInstanceId, SemanticValueStore, SemanticValueStoreError,
    TargetSizedIntegerType, TraitApplicationId, TypeData, TypeId,
};
use crate::{
    GenericArgument, GenericOwnerId, GenericParameterSymbolId, GenericSubstitutionData, IdMap,
    ImplementationRequirementKey, SelfTypeContext, SemanticSymbol, SemanticValue, StaticReferenceId,
    StaticReferenceSelection, SymbolIds,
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
pub(in crate::value) struct SubstitutionMap<'a> {
    store: &'a SemanticValueStore,
    substitution: &'a Substitution<'a>,
    /// What was already substituted. Values share their parts, so walking each occurrence can take exponential time.
    types: BTreeMap<TypeId, TypeId>,
    constant_terms: BTreeMap<ConstantTermId, ConstantTermId>,
    constant_values: BTreeMap<ConstantValueId, ConstantValueId>,
}

impl<'a> SubstitutionMap<'a> {
    pub(in crate::value) fn new(store: &'a SemanticValueStore, substitution: &'a Substitution<'a>) -> Self {
        Self {
            store,
            substitution,
            types: BTreeMap::new(),
            constant_terms: BTreeMap::new(),
            constant_values: BTreeMap::new(),
        }
    }

    /// Returns what replaces a whole type, without its parts.
    fn whole_type(&self, data: &TypeData) -> Result<Option<TypeId>, SemanticValueStoreError> {
        if let TypeData::TypeParameter(parameter) = data
            && let Some(GenericArgument::Type(argument)) =
                self.substitution.argument_for(GenericParameterSymbolId::Type(*parameter))
        {
            return Ok(Some(argument));
        }

        let (TypeData::ContextualSelf(context), Some(generic)) = (data, self.substitution.generic()) else {
            return Ok(None);
        };

        if let Some((replaced, subject)) = generic.contextual_self()
            && replaced == *context
        {
            return Ok(Some(subject));
        }

        // A type's own members see its contextual `Self` as the substituted type.
        if let SelfTypeContext::NamedType(definition) = context
            && Some(generic.owner()) == GenericOwnerId::try_new(definition.into_any())
        {
            // The type keeps the substitution, which belongs to the caller here.
            let substitution = self.store.intern_generic_substitution(generic.clone())?;

            return self
                .store
                .intern_type(TypeData::Named { definition: *definition, substitution })
                .map(Some);
        }

        Ok(None)
    }

    /// Returns what replaces a whole constant term, without its parts.
    fn whole_constant_term(&self, data: &ConstantTermData) -> Result<Option<ConstantTermId>, SemanticValueStoreError> {
        match (data, self.substitution) {
            (ConstantTermData::Parameter(parameter), substitution) => {
                match substitution.argument_for(GenericParameterSymbolId::Const(*parameter)) {
                    Some(GenericArgument::Constant(argument)) => Ok(Some(argument)),
                    _ => Ok(None),
                }
            }
            (ConstantTermData::IntegerLiteral { ty, value }, Substitution::TargetIntegers { isize, usize }) => {
                let ty = match ty {
                    TargetSizedIntegerType::Isize => *isize,
                    TargetSizedIntegerType::Usize => *usize,
                };

                // The literal keeps its integer for other targets.
                let value = ConstantValueData::new(ty, ConstantValueKind::Integer(value.clone()));
                let value = self.store.intern_constant_value(value)?;

                self.store.intern_constant_term(ConstantTermData::Value(value)).map(Some)
            }
            _ => Ok(None),
        }
    }
}

impl IdMap<SymbolIds, SymbolIds> for SubstitutionMap<'_> {
    type Error = SemanticValueStoreError;

    fn ty(&mut self, id: &TypeId) -> Result<TypeId, Self::Error> {
        if matches!(self.substitution, Substitution::CallableArgument { .. }) {
            return Ok(*id);
        }

        if let Some(replacement) = self.substitution.type_replacement(*id)
            && replacement != *id
        {
            return Ok(replacement);
        }

        if let Some(ty) = self.types.get(id) {
            return Ok(*ty);
        }

        let data = self.store.type_data(*id);

        if let Some(replacement) = self.whole_type(data)? {
            return Ok(replacement);
        }

        let substituted = data.map_ids(self)?;

        let ty = if substituted == *data {
            *id
        } else {
            let ty = self.store.intern_type(substituted)?;

            self.substitution.type_replacement(ty).unwrap_or(ty)
        };

        self.types.insert(*id, ty);

        Ok(ty)
    }

    fn constant_value(&mut self, id: &ConstantValueId) -> Result<ConstantValueId, Self::Error> {
        if let Some(value) = self.constant_values.get(id) {
            return Ok(*value);
        }

        let data = self.store.constant_value_data(*id).map_ids(self)?;
        let value = self.store.intern_constant_value(data)?;

        self.constant_values.insert(*id, value);

        Ok(value)
    }

    fn constant_term(&mut self, id: &ConstantTermId) -> Result<ConstantTermId, Self::Error> {
        if let Some(replacement) = self.substitution.constant_replacement(*id) {
            return Ok(replacement);
        }

        if let Some(term) = self.constant_terms.get(id) {
            return Ok(*term);
        }

        let data = self.store.constant_term_data(*id);

        if let Some(replacement) = self.whole_constant_term(data)? {
            return Ok(replacement);
        }

        let substituted = data.map_ids(self)?;

        let term = if substituted == *data {
            *id
        } else {
            self.store.intern_constant_term(substituted)?
        };

        self.constant_terms.insert(*id, term);

        Ok(term)
    }

    fn substitution(&mut self, id: &GenericSubstitutionId) -> Result<GenericSubstitutionId, Self::Error> {
        let mut nested = self.store.generic_substitution_data(*id).map_ids(self)?;

        if !nested.choices().is_empty()
            && let Some(outer) = self.substitution.generic()
        {
            let choices = self.store.substitute_choices(nested.choices(), outer);

            nested = nested.with_choices(choices);
        }

        self.store.intern_generic_substitution(nested)
    }

    fn trait_application(&mut self, id: &TraitApplicationId) -> Result<TraitApplicationId, Self::Error> {
        let application = self.store.trait_application_data(*id).map_ids(self)?;

        self.store.intern_trait_application(application)
    }

    fn callable_instance(&mut self, id: &CallableInstanceId) -> Result<CallableInstanceId, Self::Error> {
        let callable = self.store.callable_instance_data(*id).map_ids(self)?;

        self.store.intern_callable_instance(callable)
    }

    fn implementation_instance(
        &mut self,
        id: &ImplementationInstanceId,
    ) -> Result<ImplementationInstanceId, Self::Error> {
        let implementation = self.store.implementation_instance_data(*id).map_ids(self)?;

        self.store.intern_implementation_instance(implementation)
    }

    fn implementation_requirement(
        &mut self,
        id: &ImplementationRequirementKey,
    ) -> Result<ImplementationRequirementKey, Self::Error> {
        Ok(ImplementationRequirementKey::new(
            self.ty(&id.subject())?,
            self.trait_application(&id.trait_application())?,
        ))
    }

    fn symbol<S: SemanticSymbol>(&mut self, id: &S) -> Result<S, Self::Error> {
        Ok(*id)
    }

    fn static_reference(&mut self, id: &StaticReferenceId) -> Result<StaticReferenceId, Self::Error> {
        let selection = self.static_selection(self.store.static_reference(*id))?;

        self.store.intern_static_reference(selection)
    }

    fn static_selection(
        &mut self,
        selection: &StaticReferenceSelection,
    ) -> Result<StaticReferenceSelection, Self::Error> {
        if selection.closed_instance().is_some() {
            return Ok(selection.clone());
        }

        let instance = selection.instance().map_ids(self)?;

        Ok(match self.store.substitution_is_concrete(instance.substitution()) {
            true => StaticReferenceSelection::closed(instance),
            false => StaticReferenceSelection::open(instance),
        })
    }
}
