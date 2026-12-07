use std::sync::Arc;

use bray_ir::{MirBlockId, MirRuntimeReference, MirStorageId, MirValueId};
use bray_runtime_interface::{ProtectedAsyncFrameId, RuntimeAbiRole, RuntimeAbiVersion};
use bray_symbols::{
    AnySymbolId, CallableDefinitionId, CallableInstanceData, CallableInstanceId, ConstantTermId,
    DependencyContractTemplateId, ExactSymbolId, GenericOwnerId, GenericSubstitutionId, ImplementationInstanceId,
    ImplementationRequirementKey, SemanticDecoder, SemanticSymbol, StaticReferenceId, SymbolIds, SymbolOrdinal,
    TraitApplicationId, TraitConstraintDispatch, TypeId,
};

use crate::semantic::read_symbol_reference;
use crate::{
    ExecutableTemplateField, ImportedSemantics, InterfaceMalformedCause, InterfaceSectionTag,
    InterfaceSemanticInternError, InterfaceSymbolReference, InterfaceSymbolResolver, InterfaceValidationContext,
    InterfaceValidationError, InterfaceValidationField,
};

use super::super::support::{TemplateTable, malformed, read_u32, slot_index, unknown_tag, wire_error};
use super::unit::{Decoder, ExecutableTemplateDecodeError};

/// Reads semantic values written through the executable template encoder.
impl<R: InterfaceSymbolResolver> SemanticDecoder<SymbolIds> for Decoder<'_, '_, R> {
    type Error = ExecutableTemplateDecodeError;

    fn variant(&mut self) -> Result<u32, Self::Error> {
        self.word()
    }

    fn unknown_variant(&mut self, tag: u32) -> Self::Error {
        unknown_tag(ExecutableTemplateField::SemanticValue, tag)
    }

    fn word(&mut self) -> Result<u32, Self::Error> {
        Ok(read_u32(&mut self.reader, ExecutableTemplateField::SemanticValue)?)
    }

    fn sequence<T>(
        &mut self,
        mut item: impl FnMut(&mut Self) -> Result<T, Self::Error>,
    ) -> Result<Vec<T>, Self::Error> {
        let count = self.count(ExecutableTemplateField::SemanticValueCount)?;
        let mut items = self.items(count)?;

        for _ in 0..count {
            items.push(item(self)?);
        }

        Ok(items)
    }

    fn text(&mut self) -> Result<Arc<str>, Self::Error> {
        Err(unsupported(ExecutableTemplateField::TextValue))
    }

    fn bytes(&mut self) -> Result<Arc<[u8]>, Self::Error> {
        Err(unsupported(ExecutableTemplateField::ByteValue))
    }

    fn allocate(&mut self, bytes: usize) -> Result<(), Self::Error> {
        Ok(self.semantic.charge_items::<u8>(bytes)?)
    }

    // bray-symbols reports these value-domain failures without naming the value.
    fn invalid(&mut self) -> Self::Error {
        malformed(InterfaceMalformedCause::InvalidValue {
            field: ExecutableTemplateField::SemanticValue.into(),
        })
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
        self.table_item(TemplateTable::DependencyContract, ImportedSemantics::dependency_contracts)
    }

    fn callable_instance(&mut self) -> Result<CallableInstanceId, Self::Error> {
        Err(unsupported(ExecutableTemplateField::CallableInstanceValue))
    }

    fn implementation_instance(&mut self) -> Result<ImplementationInstanceId, Self::Error> {
        self.implementation()
    }

    fn implementation_requirement(&mut self) -> Result<ImplementationRequirementKey, Self::Error> {
        self.implementation_requirement()
    }

    fn symbol<S: SemanticSymbol>(&mut self) -> Result<S, Self::Error> {
        self.symbol_as(S::try_from_symbol)
    }

    fn static_reference(&mut self) -> Result<StaticReferenceId, Self::Error> {
        Err(unsupported(ExecutableTemplateField::StaticReferenceValue))
    }
}

impl<R: InterfaceSymbolResolver> Decoder<'_, '_, R> {
    pub(super) fn runtime_reference(&mut self) -> Result<MirRuntimeReference, ExecutableTemplateDecodeError> {
        let raw = read_u32(&mut self.reader, ExecutableTemplateField::RuntimeRole)?;

        let role = RuntimeAbiRole::ALL
            .get(slot_index(raw))
            .copied()
            .ok_or_else(|| unknown_tag::<ExecutableTemplateDecodeError>(ExecutableTemplateField::RuntimeRole, raw))?;

        let version = self.runtime_version()?;

        Ok(MirRuntimeReference::new(role, version))
    }

    pub(super) fn runtime_version(&mut self) -> Result<RuntimeAbiVersion, ExecutableTemplateDecodeError> {
        let field = InterfaceValidationField::from(ExecutableTemplateField::RuntimeVersion);

        let major = self.reader.read_u16().map_err(|error| wire_error(field, error))?;

        let minor = self.reader.read_u16().map_err(|error| wire_error(field, error))?;

        Ok(RuntimeAbiVersion::new(major, minor))
    }

    pub(super) fn slots(&mut self, field: ExecutableTemplateField) -> Result<Vec<u32>, ExecutableTemplateDecodeError> {
        let count = self.count(field)?;
        let mut slots = self.items(count)?;

        for _ in 0..count {
            slots.push(read_u32(&mut self.reader, field)?);
        }

        Ok(slots)
    }

    /// Reads one interface slot of `table` and maps it into the graph selected for this template.
    pub(super) fn slot(&mut self, table: TemplateTable) -> Result<usize, ExecutableTemplateDecodeError> {
        let slot = read_u32(&mut self.reader, table.field())?;

        let slot = match self.slots {
            Some(slots) => slots.slot(table, slot).ok_or_else(|| {
                malformed::<ExecutableTemplateDecodeError>(InterfaceMalformedCause::UndeclaredReference {
                    field: table.field().into(),
                    index: u64::from(slot),
                })
            })?,
            None => slot,
        };

        Ok(slot_index(slot))
    }

    /// Reads one interface slot of `table` and resolves it in the imported semantic graph.
    pub(super) fn table_item<T: Copy>(
        &mut self,
        table: TemplateTable,
        items: impl FnOnce(&ImportedSemantics) -> &[T],
    ) -> Result<T, ExecutableTemplateDecodeError> {
        let slot = self.slot(table)?;
        let items = items(self.semantics);

        items.get(slot).copied().ok_or_else(|| {
            malformed(InterfaceMalformedCause::InvalidReference {
                field: table.field().into(),
                index: slot as u64,
                available: items.len() as u64,
            })
        })
    }

    pub(super) fn ty(&mut self) -> Result<bray_symbols::TypeId, ExecutableTemplateDecodeError> {
        self.table_item(TemplateTable::Type, ImportedSemantics::types)
    }

    pub(super) fn constant_value(&mut self) -> Result<bray_symbols::ConstantValueId, ExecutableTemplateDecodeError> {
        self.table_item(TemplateTable::ConstantValue, ImportedSemantics::constant_values)
    }

    pub(super) fn constant_term(&mut self) -> Result<bray_symbols::ConstantTermId, ExecutableTemplateDecodeError> {
        self.table_item(TemplateTable::ConstantTerm, ImportedSemantics::constant_terms)
    }

    pub(super) fn substitution(
        &mut self,
    ) -> Result<bray_symbols::GenericSubstitutionId, ExecutableTemplateDecodeError> {
        self.table_item(TemplateTable::Substitution, ImportedSemantics::substitutions)
    }

    fn trait_application(&mut self) -> Result<bray_symbols::TraitApplicationId, ExecutableTemplateDecodeError> {
        self.table_item(TemplateTable::TraitApplication, ImportedSemantics::trait_applications)
    }

    pub(super) fn implementation(
        &mut self,
    ) -> Result<bray_symbols::ImplementationInstanceId, ExecutableTemplateDecodeError> {
        self.table_item(
            TemplateTable::ImplementationInstance,
            ImportedSemantics::implementation_instances,
        )
    }

    fn resolved_symbol(&mut self) -> Result<(InterfaceSymbolReference, AnySymbolId), ExecutableTemplateDecodeError> {
        let reference = read_symbol_reference(&mut self.reader, &mut self.semantic).map_err(in_template)?;

        match self.symbols.resolve(&reference) {
            Some(symbol) => Ok((reference, symbol)),
            None => Err(InterfaceSemanticInternError::UnresolvedSymbol(reference).into()),
        }
    }

    /// Reads a symbol whose category `convert` accepts.
    pub(super) fn symbol_as<T>(
        &mut self,
        convert: impl FnOnce(AnySymbolId) -> Option<T>,
    ) -> Result<T, ExecutableTemplateDecodeError> {
        let (reference, symbol) = self.resolved_symbol()?;

        convert(symbol).ok_or_else(|| InterfaceSemanticInternError::InvalidSymbolKind(reference).into())
    }

    pub(super) fn exact_symbol<I: ExactSymbolId>(&mut self) -> Result<I, ExecutableTemplateDecodeError> {
        self.symbol_as(I::try_from_any)
    }

    fn callable_definition(&mut self) -> Result<CallableDefinitionId, ExecutableTemplateDecodeError> {
        self.symbol_as(CallableDefinitionId::try_new)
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
        let field = ExecutableTemplateField::TraitDispatch;

        match read_u32(&mut self.reader, field)? {
            0 => {
                let owner = self.symbol_as(GenericOwnerId::try_new)?;

                let ordinal =
                    SymbolOrdinal::new(read_u32(&mut self.reader, ExecutableTemplateField::TraitConstraintOrdinal)?);

                Ok(TraitConstraintDispatch::new(owner, ordinal))
            }
            1 => Ok(TraitConstraintDispatch::trait_default(self.implementation_requirement()?)),
            other => Err(unknown_tag(field, other)),
        }
    }

    pub(super) fn frame_id(&mut self) -> Result<ProtectedAsyncFrameId, ExecutableTemplateDecodeError> {
        let digest = self
            .reader
            .read_array::<32>()
            .map_err(|error| wire_error(ExecutableTemplateField::ProtectedFrame.into(), error))?;

        Ok(ProtectedAsyncFrameId::new(digest))
    }

    pub(super) fn block_id(&mut self) -> Result<MirBlockId, ExecutableTemplateDecodeError> {
        Ok(MirBlockId::from_slot(
            self.unit,
            read_u32(&mut self.reader, ExecutableTemplateField::BlockSlot)?,
        ))
    }

    pub(super) fn storage_id(&mut self) -> Result<MirStorageId, ExecutableTemplateDecodeError> {
        Ok(MirStorageId::from_slot(
            self.unit,
            read_u32(&mut self.reader, ExecutableTemplateField::StorageSlot)?,
        ))
    }

    pub(super) fn value_id(&mut self) -> Result<MirValueId, ExecutableTemplateDecodeError> {
        Ok(MirValueId::from_slot(
            self.unit,
            read_u32(&mut self.reader, ExecutableTemplateField::ValueSlot)?,
        ))
    }
}

/// Places a failure of the shared symbol-reference codec in the executable template it was read from.
/// That codec names the semantic record directory, but here it reads from the template payload.
fn in_template(error: InterfaceValidationError) -> InterfaceValidationError {
    let directory = InterfaceValidationContext::Section(InterfaceSectionTag::SemanticRecordDirectory);
    let template = InterfaceValidationContext::ExecutableTemplate;

    match error {
        InterfaceValidationError::Malformed { context, cause } if context == directory => {
            InterfaceValidationError::Malformed { context: template, cause }
        }
        InterfaceValidationError::Truncated {
            context,
            field,
            offset,
            expected_length,
            actual_length,
        } if context == directory => InterfaceValidationError::Truncated {
            context: template,
            field,
            offset,
            expected_length,
            actual_length,
        },
        InterfaceValidationError::InvalidUtf8 { context, field, offset, length, cause } if context == directory => {
            InterfaceValidationError::InvalidUtf8 { context: template, field, offset, length, cause }
        }
        other => other,
    }
}

fn unsupported(field: ExecutableTemplateField) -> ExecutableTemplateDecodeError {
    malformed(InterfaceMalformedCause::Unsupported { field: field.into() })
}
