use bray_symbols::{
    CallableInstanceId, ConstantTermId, GenericSubstitutionId, IdMap, ImplementationInstanceId,
    ImplementationRequirementKey, SemanticValue, SemanticValueStore, StaticReferenceId, SymbolIds,
    TypeId,
};

use crate::{
    InterfaceCallableInstanceId, InterfaceConstantTermId, InterfaceGenericSubstitutionId,
    InterfaceIds, InterfaceImplementationInstanceId, InterfaceSemantics, InterfaceStaticReference,
    InterfaceSymbolReference, InterfaceTraitApplicationId, InterfaceTypeId,
};

use super::common::resolve;
use super::{InterfaceSemanticInternError, InterfaceSymbolResolver, InternState};

impl InternState<'_> {
    fn convert_captured_static(&self, root: &crate::InterfaceStaticReference, symbols: &impl InterfaceSymbolResolver)
        -> Result<bray_symbols::StaticReferenceSelection, Option<InterfaceSemanticInternError>>
    {
        let declaration = resolve::<bray_symbols::StaticSymbolId>(symbols, &root.declaration).map_err(Some)?;
        let substitution = self.substitution_id(root.substitution).ok_or(None)?;

        let witnesses = root.selected_witnesses.iter().map(|witness| self.implementation_instance_id(*witness).ok_or(None))
            .collect::<Result<Vec<_>, _>>()?;

        let template = bray_symbols::StaticInstanceTemplateId::new(declaration);

        Ok(if root.closed {
            bray_symbols::StaticReferenceSelection::Closed(bray_symbols::StaticInstanceKey::new(template, substitution, witnesses, root.target.clone()))
        } else {
            bray_symbols::StaticReferenceSelection::open(template, substitution, witnesses, root.target.clone())
        })
    }

    pub(super) fn intern_dependency_contracts(
        &mut self,
        semantics: &InterfaceSemantics,
        store: &SemanticValueStore,
        symbols: &impl InterfaceSymbolResolver,
    ) -> Result<(), InterfaceSemanticInternError> {
        for (index, input) in semantics.dependency_contracts.iter().enumerate() {
            if self.dependency_contracts[index].is_some() {
                continue;
            }

            let Some(contract) = self.convert_value(input, symbols)? else {
                continue;
            };

            // Distinct interface values can intern to the same compiler value.
            let contract = contract.canonical();

            self.dependency_contracts[index] = Some(store.intern_dependency_contract_template(contract)?);
        }

        Ok(())
    }

    /// Interns a semantic value. `Ok(None)` means a record it references is not interned yet.
    pub(super) fn convert_value<T: SemanticValue<InterfaceIds>>(
        &self,
        value: &T,
        symbols: &impl InterfaceSymbolResolver,
    ) -> Result<Option<T::Mapped<SymbolIds>>, InterfaceSemanticInternError> {
        ready(value.map_ids(&mut InternMap { state: self, symbols }))
    }
}

/// Maps artifact-local IDs to the compiler IDs this load has interned.
///
/// The error `None` means a referenced record is not interned yet, so the caller retries it.
struct InternMap<'a, 'store, R> {
    state: &'a InternState<'store>,
    symbols: &'a R,
}

type InternResult<T> = Result<T, Option<InterfaceSemanticInternError>>;

impl<R: InterfaceSymbolResolver> IdMap<InterfaceIds, SymbolIds> for InternMap<'_, '_, R> {
    type Error = Option<InterfaceSemanticInternError>;

    fn ty(&mut self, id: &InterfaceTypeId) -> InternResult<TypeId> {
        self.state.type_id(*id).ok_or(None)
    }

    fn constant_value(&mut self, id: &crate::InterfaceConstantValueId) -> InternResult<bray_symbols::ConstantValueId> {
        self.state.constant_value_id(*id).ok_or(None)
    }

    fn constant_term(&mut self, id: &InterfaceConstantTermId) -> InternResult<ConstantTermId> {
        self.state.constant_term_id(*id).ok_or(None)
    }

    fn substitution(&mut self, id: &InterfaceGenericSubstitutionId) -> InternResult<GenericSubstitutionId> {
        self.state.substitution_id(*id).ok_or(None)
    }

    fn trait_application(&mut self, id: &InterfaceTraitApplicationId) -> InternResult<bray_symbols::TraitApplicationId> {
        self.state.trait_application_id(*id).ok_or(None)
    }

    fn dependency_contract(
        &mut self,
        id: &crate::InterfaceDependencyContractId,
    ) -> InternResult<bray_symbols::DependencyContractTemplateId> {
        self.state.dependency_contract_id(*id).ok_or(None)
    }

    fn callable_instance(&mut self, id: &InterfaceCallableInstanceId) -> InternResult<CallableInstanceId> {
        self.state.callable_instance_id(*id).ok_or(None)
    }

    fn implementation_instance(
        &mut self,
        id: &InterfaceImplementationInstanceId,
    ) -> InternResult<ImplementationInstanceId> {
        self.state.implementation_instance_id(*id).ok_or(None)
    }

    fn implementation_requirement(
        &mut self,
        (subject, application): &(InterfaceTypeId, InterfaceTraitApplicationId),
    ) -> InternResult<ImplementationRequirementKey> {
        Ok(ImplementationRequirementKey::new(
            self.ty(subject)?,
            self.state.trait_application_id(*application).ok_or(None)?,
        ))
    }

    fn symbol<S: bray_symbols::SemanticSymbol>(&mut self, id: &InterfaceSymbolReference) -> InternResult<S> {
        resolve(self.symbols, id).map_err(Some)
    }

    fn static_reference(&mut self, id: &InterfaceStaticReference) -> InternResult<StaticReferenceId> {
        let reference = self.static_selection(id)?;

        self.state.store.intern_static_reference(reference).map_err(|error| Some(error.into()))
    }

    fn static_selection(&mut self, id: &InterfaceStaticReference) -> InternResult<bray_symbols::StaticReferenceSelection> {
        self.state.convert_captured_static(id, self.symbols)
    }
}

/// Separates a record that is not interned yet from a failure.
fn ready<T>(result: InternResult<T>) -> Result<Option<T>, InterfaceSemanticInternError> {
    match result {
        Ok(value) => Ok(Some(value)),
        Err(None) => Ok(None),
        Err(Some(error)) => Err(error),
    }
}
