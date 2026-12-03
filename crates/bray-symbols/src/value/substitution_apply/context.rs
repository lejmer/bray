use std::collections::BTreeMap;

use crate::{GenericArgument, GenericParameterSymbolId, GenericSubstitutionData, TypeId};

pub(in crate::value) enum Substitution<'a> {
    Generic(&'a GenericSubstitutionData),
    Types(&'a BTreeMap<TypeId, TypeId>),
}

impl Substitution<'_> {
    pub(super) fn argument_for(
        &self,
        parameter: GenericParameterSymbolId,
    ) -> Option<GenericArgument> {
        match self {
            Self::Generic(generic) => generic.argument_for(parameter),
            Self::Types(_) => None,
        }
    }

    pub(super) fn type_replacement(&self, ty: TypeId) -> Option<TypeId> {
        match self {
            Self::Generic(_) => None,
            Self::Types(types) => types.get(&ty).copied(),
        }
    }

    pub(super) fn generic(&self) -> Option<&GenericSubstitutionData> {
        match self {
            Self::Generic(generic) => Some(generic),
            Self::Types(_) => None,
        }
    }
}

/// Applies one substitution to every ID of a semantic value.
pub(in crate::value) struct SubstitutionMap<'a> {
    pub(in crate::value) store: &'a crate::SemanticValueStore,
    pub(in crate::value) substitution: &'a Substitution<'a>,
}

impl crate::IdMap<crate::SymbolIds, crate::SymbolIds> for SubstitutionMap<'_> {
    type Error = crate::SemanticValueStoreError;

    fn ty(&mut self, id: &TypeId) -> Result<TypeId, Self::Error> {
        self.store.substitute_type_data(*id, self.substitution)
    }

    fn constant_term(&mut self, id: &crate::ConstantTermId) -> Result<crate::ConstantTermId, Self::Error> {
        self.store.substitute_constant_term_data(*id, self.substitution)
    }

    fn substitution(&mut self, id: &crate::GenericSubstitutionId) -> Result<crate::GenericSubstitutionId, Self::Error> {
        self.store.substitute_generic_substitution_data(*id, self.substitution)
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
            self.store.substitute_trait_application_data(id.trait_application(), self.substitution)?,
        ))
    }

    fn static_declaration(&mut self, id: &crate::StaticSymbolId) -> Result<crate::StaticSymbolId, Self::Error> {
        Ok(*id)
    }

    fn static_reference(&mut self, id: &crate::StaticReferenceId) -> Result<crate::StaticReferenceId, Self::Error> {
        let selection = self.store.substitute_static_reference(&self.store.static_reference(*id), self.substitution)?;

        self.store.intern_static_reference(selection)
    }

    fn static_selection(
        &mut self,
        selection: &crate::StaticReferenceSelection,
    ) -> Result<crate::StaticReferenceSelection, Self::Error> {
        self.store.substitute_static_reference(selection, self.substitution)
    }

    fn struct_field(&mut self, id: &crate::StructFieldSymbolId) -> Result<crate::StructFieldSymbolId, Self::Error> {
        Ok(*id)
    }

    fn union_payload_field(
        &mut self,
        id: &crate::UnionPayloadFieldSymbolId,
    ) -> Result<crate::UnionPayloadFieldSymbolId, Self::Error> {
        Ok(*id)
    }

    fn union_variant(&mut self, id: &crate::UnionVariantSymbolId) -> Result<crate::UnionVariantSymbolId, Self::Error> {
        Ok(*id)
    }

    fn default_provider(&mut self, id: &crate::DefaultValueProvider) -> Result<crate::DefaultValueProvider, Self::Error> {
        Ok(*id)
    }

    fn self_context(&mut self, id: &crate::SelfTypeContext) -> Result<crate::SelfTypeContext, Self::Error> {
        Ok(*id)
    }
}
