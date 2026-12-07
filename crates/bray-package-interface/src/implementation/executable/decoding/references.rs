use std::sync::Arc;

use bray_ir::{MirBlockId, MirRuntimeReference, MirStorageId, MirValueId};
use bray_runtime_interface::{ProtectedAsyncFrameId, RuntimeAbiRole, RuntimeAbiVersion};
use bray_symbols::{
    AnySymbolId, CallableDefinitionId, CallableInstanceData, CallableInstanceId, ConstantTermId,
    DependencyContractTemplateId, ExactSymbolId, GenericOwnerId, GenericSubstitutionId, ImplementationInstanceId,
    ImplementationRequirementKey, SemanticDecoder, SemanticSymbol, StaticReferenceId, SymbolIds, SymbolOrdinal,
    TraitApplicationId, TraitConstraintDispatch, TypeId,
};

use crate::InterfaceSymbolResolver;
use crate::semantic::read_symbol_reference;

use super::super::support::{TemplateTable, read_u32};
use super::unit::{Decoder, ExecutableTemplateDecodeError, index};

/// Reads semantic values written through the executable template encoder.
impl<R: InterfaceSymbolResolver> SemanticDecoder<SymbolIds> for Decoder<'_, '_, R> {
    type Error = ExecutableTemplateDecodeError;

    fn variant(&mut self) -> Result<u32, Self::Error> {
        self.word()
    }

    fn unknown_variant(&mut self, _tag: u32) -> Self::Error {
        self.invalid()
    }

    fn word(&mut self) -> Result<u32, Self::Error> {
        Ok(read_u32(&mut self.reader)?)
    }

    fn sequence<T>(
        &mut self,
        mut item: impl FnMut(&mut Self) -> Result<T, Self::Error>,
    ) -> Result<Vec<T>, Self::Error> {
        let count = self.count()?;
        let mut items = self.items(count)?;

        for _ in 0..count {
            items.push(item(self)?);
        }

        Ok(items)
    }

    fn text(&mut self) -> Result<Arc<str>, Self::Error> {
        Err(self.invalid())
    }

    fn bytes(&mut self) -> Result<Arc<[u8]>, Self::Error> {
        Err(self.invalid())
    }

    fn allocate(&mut self, bytes: usize) -> Result<(), Self::Error> {
        Ok(self.semantic.charge_items::<u8>(bytes)?)
    }

    fn invalid(&mut self) -> Self::Error {
        ExecutableTemplateDecodeError::Malformed
    }

    fn ty(&mut self) -> Result<TypeId, Self::Error> {
        self.ty()
    }

    fn constant_value(&mut self) -> Result<bray_symbols::ConstantValueId, Self::Error> {
        self.constant_value()
    }

    fn constant_term(&mut self) -> Result<ConstantTermId, Self::Error> {
        self.constant_term()
    }

    fn substitution(&mut self) -> Result<GenericSubstitutionId, Self::Error> {
        self.substitution()
    }

    fn trait_application(&mut self) -> Result<TraitApplicationId, Self::Error> {
        self.trait_application()
    }

    fn dependency_contract(&mut self) -> Result<DependencyContractTemplateId, Self::Error> {
        let slot = self.slot(TemplateTable::DependencyContract)?;

        self.semantics
            .dependency_contracts()
            .get(slot)
            .copied()
            .ok_or(ExecutableTemplateDecodeError::Malformed)
    }

    fn callable_instance(&mut self) -> Result<CallableInstanceId, Self::Error> {
        Err(self.invalid())
    }

    fn implementation_instance(&mut self) -> Result<ImplementationInstanceId, Self::Error> {
        self.implementation()
    }

    fn implementation_requirement(&mut self) -> Result<ImplementationRequirementKey, Self::Error> {
        self.implementation_requirement()
    }

    fn symbol<S: SemanticSymbol>(&mut self) -> Result<S, Self::Error> {
        S::try_from_symbol(self.symbol()?).ok_or(ExecutableTemplateDecodeError::Malformed)
    }

    fn static_reference(&mut self) -> Result<StaticReferenceId, Self::Error> {
        Err(self.invalid())
    }
}

impl<R: InterfaceSymbolResolver> Decoder<'_, '_, R> {
    pub(super) fn runtime_reference(&mut self) -> Result<MirRuntimeReference, ExecutableTemplateDecodeError> {
        let role = RuntimeAbiRole::ALL
            .get(index(read_u32(&mut self.reader)?)?)
            .copied()
            .ok_or(ExecutableTemplateDecodeError::Malformed)?;

        let version = self.runtime_version()?;

        Ok(MirRuntimeReference::new(role, version))
    }

    pub(super) fn runtime_version(&mut self) -> Result<RuntimeAbiVersion, ExecutableTemplateDecodeError> {
        let major = self.reader.read_u16().map_err(|_| ExecutableTemplateDecodeError::Malformed)?;

        let minor = self.reader.read_u16().map_err(|_| ExecutableTemplateDecodeError::Malformed)?;

        Ok(RuntimeAbiVersion::new(major, minor))
    }

    pub(super) fn slots(&mut self) -> Result<Vec<u32>, ExecutableTemplateDecodeError> {
        let count = self.count()?;
        let mut slots = self.items(count)?;

        for _ in 0..count {
            slots.push(read_u32(&mut self.reader)?);
        }

        Ok(slots)
    }

    pub(super) fn slot(&mut self, table: TemplateTable) -> Result<usize, ExecutableTemplateDecodeError> {
        let slot = read_u32(&mut self.reader)?;

        let slot = match self.slots {
            Some(slots) => slots.slot(table, slot).ok_or(ExecutableTemplateDecodeError::Malformed)?,
            None => slot,
        };

        index(slot)
    }

    pub(super) fn ty(&mut self) -> Result<bray_symbols::TypeId, ExecutableTemplateDecodeError> {
        let slot = self.slot(TemplateTable::Type)?;

        self.semantics
            .types()
            .get(slot)
            .copied()
            .ok_or(ExecutableTemplateDecodeError::Malformed)
    }

    pub(super) fn constant_value(&mut self) -> Result<bray_symbols::ConstantValueId, ExecutableTemplateDecodeError> {
        let slot = self.slot(TemplateTable::ConstantValue)?;

        self.semantics
            .constant_values()
            .get(slot)
            .copied()
            .ok_or(ExecutableTemplateDecodeError::Malformed)
    }

    pub(super) fn constant_term(&mut self) -> Result<bray_symbols::ConstantTermId, ExecutableTemplateDecodeError> {
        let slot = self.slot(TemplateTable::ConstantTerm)?;

        self.semantics
            .constant_terms()
            .get(slot)
            .copied()
            .ok_or(ExecutableTemplateDecodeError::Malformed)
    }

    pub(super) fn substitution(
        &mut self,
    ) -> Result<bray_symbols::GenericSubstitutionId, ExecutableTemplateDecodeError> {
        let slot = self.slot(TemplateTable::Substitution)?;

        self.semantics
            .substitutions()
            .get(slot)
            .copied()
            .ok_or(ExecutableTemplateDecodeError::Malformed)
    }

    fn trait_application(&mut self) -> Result<bray_symbols::TraitApplicationId, ExecutableTemplateDecodeError> {
        let slot = self.slot(TemplateTable::TraitApplication)?;

        self.semantics
            .trait_applications()
            .get(slot)
            .copied()
            .ok_or(ExecutableTemplateDecodeError::Malformed)
    }

    pub(super) fn implementation(
        &mut self,
    ) -> Result<bray_symbols::ImplementationInstanceId, ExecutableTemplateDecodeError> {
        let slot = self.slot(TemplateTable::ImplementationInstance)?;

        self.semantics
            .implementation_instances()
            .get(slot)
            .copied()
            .ok_or(ExecutableTemplateDecodeError::Malformed)
    }

    pub(super) fn symbol(&mut self) -> Result<AnySymbolId, ExecutableTemplateDecodeError> {
        let reference = read_symbol_reference(&mut self.reader, &mut self.semantic)?;

        self.symbols.resolve(&reference).ok_or(ExecutableTemplateDecodeError::Malformed)
    }

    pub(super) fn exact_symbol<I: ExactSymbolId>(&mut self) -> Result<I, ExecutableTemplateDecodeError> {
        I::try_from_any(self.symbol()?).ok_or(ExecutableTemplateDecodeError::Malformed)
    }

    fn callable_definition(&mut self) -> Result<CallableDefinitionId, ExecutableTemplateDecodeError> {
        CallableDefinitionId::try_new(self.symbol()?).ok_or(ExecutableTemplateDecodeError::Malformed)
    }

    pub(super) fn callable_instance(&mut self) -> Result<CallableInstanceData, ExecutableTemplateDecodeError> {
        Ok(CallableInstanceData::new(self.callable_definition()?, self.substitution()?))
    }

    pub(super) fn implementation_requirement(
        &mut self,
    ) -> Result<ImplementationRequirementKey, ExecutableTemplateDecodeError> {
        Ok(ImplementationRequirementKey::new(self.ty()?, self.trait_application()?))
    }

    pub(super) fn trait_dispatch(&mut self) -> Result<TraitConstraintDispatch, ExecutableTemplateDecodeError> {
        match read_u32(&mut self.reader)? {
            0 => {
                let owner = GenericOwnerId::try_new(self.symbol()?).ok_or(ExecutableTemplateDecodeError::Malformed)?;

                let ordinal = SymbolOrdinal::new(read_u32(&mut self.reader)?);

                Ok(TraitConstraintDispatch::new(owner, ordinal))
            }
            1 => Ok(TraitConstraintDispatch::trait_default(self.implementation_requirement()?)),
            _ => Err(ExecutableTemplateDecodeError::Malformed),
        }
    }

    pub(super) fn frame_id(&mut self) -> Result<ProtectedAsyncFrameId, ExecutableTemplateDecodeError> {
        let digest = self
            .reader
            .read_array::<32>()
            .map_err(|_| ExecutableTemplateDecodeError::Malformed)?;

        Ok(ProtectedAsyncFrameId::new(digest))
    }

    pub(super) fn block_id(&mut self) -> Result<MirBlockId, ExecutableTemplateDecodeError> {
        Ok(MirBlockId::from_slot(self.unit, read_u32(&mut self.reader)?))
    }

    pub(super) fn storage_id(&mut self) -> Result<MirStorageId, ExecutableTemplateDecodeError> {
        Ok(MirStorageId::from_slot(self.unit, read_u32(&mut self.reader)?))
    }

    pub(super) fn value_id(&mut self) -> Result<MirValueId, ExecutableTemplateDecodeError> {
        Ok(MirValueId::from_slot(self.unit, read_u32(&mut self.reader)?))
    }
}
