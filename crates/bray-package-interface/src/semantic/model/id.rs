macro_rules! define_interface_value_ids {
    ($($name:ident),+ $(,)?) => {
        $(
            #[doc = concat!("Compact artifact-local reference into the `", stringify!($name), "` table.")]
            #[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
            pub struct $name(u32);

            impl $name {
                /// Creates an artifact-local ID from its compact representation.
                pub const fn new(raw: u32) -> Self {
                    Self(raw)
                }

                /// Returns the compact representation.
                pub const fn raw(self) -> u32 {
                    self.0
                }

                pub(crate) fn to_index(self) -> Option<usize> {
                    usize::try_from(self.0).ok()
                }
            }
        )+
    };
}

define_interface_value_ids! {
    InterfaceTypeId,
    InterfaceConstantValueId,
    InterfaceConstantTermId,
    InterfaceGenericSubstitutionId,
    InterfaceTraitApplicationId,
    InterfaceCallableInstanceId,
    InterfaceImplementationInstanceId,
    InterfaceDependencyContractId,
}

/// Artifact-local identities of one package interface.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum InterfaceIds {}

impl bray_symbols::UncheckedIds for InterfaceIds {}

impl bray_symbols::SemanticIds for InterfaceIds {
    type Ty = InterfaceTypeId;
    type ConstantValue = InterfaceConstantValueId;
    type ConstantTerm = InterfaceConstantTermId;
    type Substitution = InterfaceGenericSubstitutionId;
    type TraitApplication = InterfaceTraitApplicationId;
    type DependencyContract = InterfaceDependencyContractId;
    type CallableInstance = InterfaceCallableInstanceId;
    type ImplementationInstance = InterfaceImplementationInstanceId;
    type ImplementationRequirement = (InterfaceTypeId, InterfaceTraitApplicationId);
    type Symbol<S: bray_symbols::SemanticSymbol> = crate::InterfaceSymbolReference;
    type StaticReference = super::InterfaceStaticReference;
    type DeclaredType = InterfaceTypeId;

    fn declared_type(ty: InterfaceTypeId) -> InterfaceTypeId {
        ty
    }

    fn checked_type(ty: &InterfaceTypeId) -> Option<InterfaceTypeId> {
        Some(*ty)
    }

    fn any_symbol<S: bray_symbols::SemanticSymbol>(
        id: &crate::InterfaceSymbolReference,
    ) -> crate::InterfaceSymbolReference {
        id.clone()
    }
}

/// A renumbering of one interface's record tables.
pub(in crate::semantic) trait RenumberIds {
    /// The failure that stops the renumbering.
    type Error;

    fn type_id(&self, id: InterfaceTypeId) -> Result<InterfaceTypeId, Self::Error>;
    fn constant_value_id(&self, id: InterfaceConstantValueId) -> Result<InterfaceConstantValueId, Self::Error>;
    fn constant_term_id(&self, id: InterfaceConstantTermId) -> Result<InterfaceConstantTermId, Self::Error>;
    fn substitution_id(
        &self,
        id: InterfaceGenericSubstitutionId,
    ) -> Result<InterfaceGenericSubstitutionId, Self::Error>;
    fn trait_application_id(&self, id: InterfaceTraitApplicationId)
    -> Result<InterfaceTraitApplicationId, Self::Error>;
    fn dependency_contract_id(
        &self,
        id: InterfaceDependencyContractId,
    ) -> Result<InterfaceDependencyContractId, Self::Error>;
    fn callable_instance_id(&self, id: InterfaceCallableInstanceId)
    -> Result<InterfaceCallableInstanceId, Self::Error>;
    fn implementation_instance_id(
        &self,
        id: InterfaceImplementationInstanceId,
    ) -> Result<InterfaceImplementationInstanceId, Self::Error>;
}

/// Applies a renumbering to semantic values.
pub(in crate::semantic) struct Renumber<'a, T>(pub(in crate::semantic) &'a T);

/// Renumbers every ID of a semantic value.
impl<T: RenumberIds> bray_symbols::IdMap<InterfaceIds, InterfaceIds> for Renumber<'_, T> {
    type Error = T::Error;

    fn ty(&mut self, id: &InterfaceTypeId) -> Result<InterfaceTypeId, Self::Error> {
        self.0.type_id(*id)
    }

    fn constant_value(&mut self, id: &InterfaceConstantValueId) -> Result<InterfaceConstantValueId, Self::Error> {
        self.0.constant_value_id(*id)
    }

    fn constant_term(&mut self, id: &InterfaceConstantTermId) -> Result<InterfaceConstantTermId, Self::Error> {
        self.0.constant_term_id(*id)
    }

    fn substitution(
        &mut self,
        id: &InterfaceGenericSubstitutionId,
    ) -> Result<InterfaceGenericSubstitutionId, Self::Error> {
        self.0.substitution_id(*id)
    }

    fn trait_application(
        &mut self,
        id: &InterfaceTraitApplicationId,
    ) -> Result<InterfaceTraitApplicationId, Self::Error> {
        self.0.trait_application_id(*id)
    }

    fn dependency_contract(
        &mut self,
        id: &InterfaceDependencyContractId,
    ) -> Result<InterfaceDependencyContractId, Self::Error> {
        self.0.dependency_contract_id(*id)
    }

    fn callable_instance(
        &mut self,
        id: &InterfaceCallableInstanceId,
    ) -> Result<InterfaceCallableInstanceId, Self::Error> {
        self.0.callable_instance_id(*id)
    }

    fn implementation_instance(
        &mut self,
        id: &InterfaceImplementationInstanceId,
    ) -> Result<InterfaceImplementationInstanceId, Self::Error> {
        self.0.implementation_instance_id(*id)
    }

    fn implementation_requirement(
        &mut self,
        (subject, application): &(InterfaceTypeId, InterfaceTraitApplicationId),
    ) -> Result<(InterfaceTypeId, InterfaceTraitApplicationId), Self::Error> {
        Ok((self.0.type_id(*subject)?, self.0.trait_application_id(*application)?))
    }

    fn symbol<S: bray_symbols::SemanticSymbol>(
        &mut self,
        id: &crate::InterfaceSymbolReference,
    ) -> Result<crate::InterfaceSymbolReference, Self::Error> {
        // Interface references are Arc-backed.
        Ok(id.clone())
    }

    fn static_reference(
        &mut self,
        id: &crate::InterfaceStaticReference,
    ) -> Result<crate::InterfaceStaticReference, Self::Error> {
        bray_symbols::SemanticValue::map_ids(id, self)
    }
}
