use bray_symbols::{
    CallableInstanceId, ConstantTermId, DefaultValueProvider, DependencyContractTemplateData,
    GenericSubstitutionId, IdMap,
    ImplementationInstanceId, ImplementationRequirementKey, SelfTypeContext, SemanticValue,
    SemanticValueStore, StaticReferenceId, StaticSymbolId, StructFieldSymbolId, SymbolIds, TypeId,
    UnionPayloadFieldSymbolId, UnionVariantSymbolId,
};

use crate::{
    InterfaceCallableInstanceId, InterfaceConstantTermId, InterfaceGenericSubstitutionId, InterfaceIds,
    InterfaceImplementationInstanceId, InterfaceSemantics, InterfaceStaticReference,
    InterfaceSymbolReference, InterfaceTraitApplicationId, InterfaceTypeId,
};

use super::common::{resolve_exact, resolve_family};
use super::{InterfaceSemanticInternError, InterfaceSymbolResolver, InternState};

impl InternState<'_> {
    fn convert_captured_static(&self, root: &crate::InterfaceStaticReference, symbols: &impl InterfaceSymbolResolver)
        -> Result<bray_symbols::StaticReferenceSelection, Option<InterfaceSemanticInternError>>
    {
        let declaration = resolve_exact::<bray_symbols::StaticSymbolId>(symbols, &root.declaration).map_err(Some)?;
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

            let Some(contract) = self.convert_dependency_contract(input, symbols)? else {
                continue;
            };

            self.dependency_contracts[index] = Some(store.intern_dependency_contract_template(contract)?);
        }

        Ok(())
    }

    /// Converts one contract. `Ok(None)` means a record it references is not interned yet.
    fn convert_dependency_contract(
        &self,
        input: &crate::InterfaceDependencyContract,
        symbols: &impl InterfaceSymbolResolver,
    ) -> Result<Option<DependencyContractTemplateData>, InterfaceSemanticInternError> {
        let (Some(requirements), Some(synchronous_cleanup), Some(effects), Some(captured_values)) = (
            self.convert_values(&input.requirements, symbols)?,
            self.convert_values(&input.synchronous_cleanup, symbols)?,
            self.convert_values(&input.effects, symbols)?,
            self.convert_values(&input.captured_values, symbols)?,
        ) else {
            return Ok(None);
        };

        let failures = match input.failure_outcomes.as_deref() {
            Some(rows) => match self.convert_values(rows, symbols)? {
                Some(rows) => Some(rows),
                None => return Ok(None),
            },
            None => None,
        };

        // Distinct interface values can intern to the same compiler value.
        Ok(Some(DependencyContractTemplateData::new(requirements)
            .with_failure_outcomes(failures)
            .with_captured_values(captured_values.into_iter().map(bray_symbols::CapturedValueOutcome::canonical))
            .with_possible_effects(effects)
            .with_synchronous_cleanup(synchronous_cleanup)
            .with_normal_completion(input.normal_completion)))
    }

    /// Interns semantic values. `Ok(None)` means a record they reference is not interned yet.
    pub(super) fn convert_values<T: SemanticValue<InterfaceIds>>(
        &self,
        values: &[T],
        symbols: &impl InterfaceSymbolResolver,
    ) -> Result<Option<Vec<T::Mapped<SymbolIds>>>, InterfaceSemanticInternError> {
        let mut map = InternMap { state: self, symbols };

        ready(values.iter().map(|value| value.map_ids(&mut map)).collect())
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

    fn constant_term(&mut self, id: &InterfaceConstantTermId) -> InternResult<ConstantTermId> {
        self.state.constant_term_id(*id).ok_or(None)
    }

    fn substitution(&mut self, id: &InterfaceGenericSubstitutionId) -> InternResult<GenericSubstitutionId> {
        self.state.substitution_id(*id).ok_or(None)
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

    fn static_declaration(&mut self, id: &InterfaceSymbolReference) -> InternResult<StaticSymbolId> {
        resolve_exact(self.symbols, id).map_err(Some)
    }

    fn static_reference(&mut self, id: &InterfaceStaticReference) -> InternResult<StaticReferenceId> {
        let reference = self.static_selection(id)?;

        self.state.store.intern_static_reference(reference).map_err(|error| Some(error.into()))
    }

    fn static_selection(&mut self, id: &InterfaceStaticReference) -> InternResult<bray_symbols::StaticReferenceSelection> {
        self.state.convert_captured_static(id, self.symbols)
    }

    fn struct_field(&mut self, id: &InterfaceSymbolReference) -> InternResult<StructFieldSymbolId> {
        resolve_exact(self.symbols, id).map_err(Some)
    }

    fn union_payload_field(&mut self, id: &InterfaceSymbolReference) -> InternResult<UnionPayloadFieldSymbolId> {
        resolve_exact(self.symbols, id).map_err(Some)
    }

    fn union_variant(&mut self, id: &InterfaceSymbolReference) -> InternResult<UnionVariantSymbolId> {
        resolve_exact(self.symbols, id).map_err(Some)
    }

    fn default_provider(&mut self, id: &InterfaceSymbolReference) -> InternResult<DefaultValueProvider> {
        resolve_family(self.symbols, id).map_err(Some)
    }

    fn self_context(&mut self, id: &InterfaceSymbolReference) -> InternResult<SelfTypeContext> {
        resolve_family(self.symbols, id).map_err(Some)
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
