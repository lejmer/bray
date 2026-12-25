use super::substitution::{Substitution, SubstitutionMap};
use super::{
    GenericSubstitutionId, SelfTypeContext, SemanticValueStore, SemanticValueStoreError, TraitApplicationData,
    TraitApplicationId, TypeData, TypeId,
};
use crate::IdMap;

impl crate::SymbolGraph {
    /// Returns the nearest containing declaration that defines contextual `Self`.
    pub fn enclosing_self_type_context(&self, symbol: crate::AnySymbolId) -> Option<SelfTypeContext> {
        let mut current = self.containing_symbol(symbol);

        while let Some(owner) = current {
            if let Some(context) = SelfTypeContext::try_new(owner) {
                return Some(context);
            }

            current = self.containing_symbol(owner);
        }

        None
    }
}

impl SemanticValueStore {
    /// Replaces one declaration context's `Self` throughout a semantic type.
    pub fn substitute_contextual_self(
        &self,
        ty: TypeId,
        context: SelfTypeContext,
        replacement: TypeId,
    ) -> Result<TypeId, SemanticValueStoreError> {
        let contextual = self.intern_type(TypeData::ContextualSelf(context))?;
        let types = std::collections::BTreeMap::from([(contextual, replacement)]);

        SubstitutionMap::new(self, &Substitution::Types(&types)).ty(&ty)
    }

    /// Replaces one declaration context's `Self` throughout a constant term and its types.
    pub fn substitute_contextual_self_in_constant_term(
        &self,
        term: super::ConstantTermId,
        context: SelfTypeContext,
        replacement: TypeId,
    ) -> Result<super::ConstantTermId, SemanticValueStoreError> {
        let contextual = self.intern_type(TypeData::ContextualSelf(context))?;
        let types = std::collections::BTreeMap::from([(contextual, replacement)]);

        SubstitutionMap::new(self, &Substitution::Types(&types)).constant_term(&term)
    }

    /// Replaces one declaration context's `Self` throughout every type of a semantic value.
    pub fn substitute_contextual_self_in_value<T: crate::SemanticValue<crate::SymbolIds>>(
        &self,
        value: &T,
        context: SelfTypeContext,
        replacement: TypeId,
    ) -> Result<T::Mapped<crate::SymbolIds>, SemanticValueStoreError> {
        let contextual = self.intern_type(TypeData::ContextualSelf(context))?;
        let types = std::collections::BTreeMap::from([(contextual, replacement)]);

        self.substitute_value_data(value, &Substitution::Types(&types))
    }

    /// Replaces one declaration context's `Self` throughout a trait application.
    pub fn substitute_contextual_self_in_application(
        &self,
        application: TraitApplicationId,
        context: SelfTypeContext,
        replacement: TypeId,
    ) -> Result<TraitApplicationId, SemanticValueStoreError> {
        let data = self.trait_application_data(application);

        let substitution =
            self.substitute_contextual_self_in_substitution(data.substitution(), context, replacement)?;

        self.intern_trait_application(TraitApplicationData::new(data.definition(), substitution))
    }

    /// Replaces one declaration context's `Self` throughout a generic substitution.
    pub fn substitute_contextual_self_in_substitution(
        &self,
        substitution: GenericSubstitutionId,
        context: SelfTypeContext,
        replacement: TypeId,
    ) -> Result<GenericSubstitutionId, SemanticValueStoreError> {
        let contextual = self.intern_type(TypeData::ContextualSelf(context))?;
        let types = std::collections::BTreeMap::from([(contextual, replacement)]);

        SubstitutionMap::new(self, &Substitution::Types(&types)).substitution(&substitution)
    }
}

#[cfg(test)]
mod tests {
    use super::SemanticValueStore;
    use crate::{SelfTypeContext, SemanticValueStoreError, StructSymbolId, SymbolId, TraitSymbolId, TypeData};

    #[test]
    fn contextual_self_substitution_reaches_nested_type_layers() {
        let store =
            SemanticValueStore::try_new().unwrap_or_else(|error| panic!("semantic store creation failed: {error:?}"));

        let context = SelfTypeContext::Trait(TraitSymbolId::from_symbol_id(SymbolId::new(1)));

        let replacement = store
            .intern_type(TypeData::tuple([]))
            .unwrap_or_else(|error| panic!("replacement type interning failed: {error:?}"));

        let contextual = store
            .intern_type(TypeData::ContextualSelf(context))
            .unwrap_or_else(|error| panic!("contextual type interning failed: {error:?}"));

        let subject = store
            .intern_type(TypeData::Nullable(contextual))
            .unwrap_or_else(|error| panic!("subject type interning failed: {error:?}"));

        let substituted = store
            .substitute_contextual_self(subject, context, replacement)
            .unwrap_or_else(|error| panic!("contextual substitution failed: {error:?}"));

        let data = store.type_data(substituted);

        assert_eq!(data, &TypeData::Nullable(replacement));
    }

    #[test]
    fn contextual_self_substitution_preserves_other_contexts() {
        let store =
            SemanticValueStore::try_new().unwrap_or_else(|error| panic!("semantic store creation failed: {error:?}"));

        let source = SelfTypeContext::Trait(TraitSymbolId::from_symbol_id(SymbolId::new(1)));

        let other = SelfTypeContext::NamedType(crate::NamedTypeSymbolId::Struct(StructSymbolId::from_symbol_id(
            SymbolId::new(2),
        )));

        let subject = store
            .intern_type(TypeData::ContextualSelf(other))
            .unwrap_or_else(|error| panic!("subject type interning failed: {error:?}"));

        let replacement = store
            .intern_type(TypeData::Error)
            .unwrap_or_else(|error| panic!("replacement type interning failed: {error:?}"));

        let result: Result<_, SemanticValueStoreError> = store.substitute_contextual_self(subject, source, replacement);

        assert_eq!(result, Ok(subject));
    }

    #[test]
    fn a_generic_substitution_replaces_only_the_self_it_carries() {
        let store = SemanticValueStore::try_new().expect("fixture semantic value store must be valid");

        let carried = SelfTypeContext::Trait(TraitSymbolId::from_symbol_id(SymbolId::new(1)));
        let other = SelfTypeContext::Trait(TraitSymbolId::from_symbol_id(SymbolId::new(2)));

        let owner = crate::GenericOwnerId::try_new(crate::AnySymbolId::from(crate::FunctionSymbolId::from_symbol_id(
            SymbolId::new(3),
        )))
        .expect("a function owns generic parameters");

        let replacement = store.intern_type(TypeData::tuple([])).expect("fixture type must be interned");

        let substitution = crate::GenericSubstitutionData::try_new(owner, [], [])
            .expect("an empty substitution has a valid shape")
            .with_contextual_self(carried, replacement);

        let substitution = store
            .intern_generic_substitution(substitution)
            .expect("fixture substitution must be interned");

        let types = [carried, other].map(|context| {
            let contextual = store
                .intern_type(TypeData::ContextualSelf(context))
                .expect("fixture type must be interned");

            store
                .intern_type(TypeData::Nullable(contextual))
                .expect("fixture type must be interned")
        });

        let substituted = types.map(|ty| {
            store
                .substitute_type(ty, substitution)
                .expect("fixture substitution must apply")
        });

        assert_eq!(store.type_data(substituted[0]), &TypeData::Nullable(replacement));
        assert_eq!(substituted[1], types[1]);
    }
}
