use super::encoding::{OrderKey, sequence};
use super::values::OrderEncoder;
use crate::compilation::CodegenPreparationError;
use bray_symbols::{
    CallableInstanceId, ConstantTermId, DefaultValueProvider, GenericSubstitutionId,
    ImplementationInstanceId, ImplementationRequirementKey, SelfTypeContext, SemanticValue,
    SemanticVisitor, StaticReferenceId, StaticReferenceSelection, StaticSymbolId, StructFieldSymbolId, SymbolIds, TypeId,
    UnionPayloadFieldSymbolId, UnionVariantSymbolId,
};

impl OrderEncoder<'_, '_> {
    /// Orders a set of semantic values by structure, independent of ID allocation.
    pub(super) fn value_set<T: SemanticValue<SymbolIds>>(
        &self,
        values: &[T],
    ) -> Result<OrderKey, CodegenPreparationError> {
        let mut keys = values
            .iter()
            .map(|value| self.value(value))
            .collect::<Result<Vec<_>, _>>()?;

        keys.sort_unstable();

        Ok(sequence(keys))
    }

    fn value<T: SemanticValue<SymbolIds>>(&self, value: &T) -> Result<OrderKey, CodegenPreparationError> {
        let mut key = OrderKeyBuilder { encoder: self, parts: Vec::new() };

        value.visit(&mut key)?;

        Ok(sequence(key.parts))
    }
}

/// Collects the self-delimiting keys of one value's traversal.
struct OrderKeyBuilder<'a, 'context, 'compilation> {
    encoder: &'a OrderEncoder<'context, 'compilation>,
    parts: Vec<OrderKey>,
}

impl OrderKeyBuilder<'_, '_, '_> {
    fn push(&mut self, key: Result<OrderKey, CodegenPreparationError>) -> Result<(), CodegenPreparationError> {
        self.parts.push(key?);

        Ok(())
    }

    fn word_key(value: u64) -> OrderKey {
        value.to_be_bytes().to_vec().into()
    }
}

impl SemanticVisitor<SymbolIds> for OrderKeyBuilder<'_, '_, '_> {
    type Error = CodegenPreparationError;

    fn variant(&mut self, index: u32) -> Result<(), CodegenPreparationError> {
        self.word(index)
    }

    fn word(&mut self, value: u32) -> Result<(), CodegenPreparationError> {
        self.push(Ok(Self::word_key(value.into())))
    }

    fn count(&mut self, count: usize) -> Result<(), CodegenPreparationError> {
        self.push(Ok(Self::word_key(u64::try_from(count).expect("sequence lengths fit u64"))))
    }

    fn ty(&mut self, id: &TypeId) -> Result<(), CodegenPreparationError> {
        self.push(self.encoder.ty(*id))
    }

    fn constant_term(&mut self, id: &ConstantTermId) -> Result<(), CodegenPreparationError> {
        self.push(self.encoder.constant(*id))
    }

    fn substitution(&mut self, id: &GenericSubstitutionId) -> Result<(), CodegenPreparationError> {
        self.push(self.encoder.substitution(*id))
    }

    fn callable_instance(&mut self, id: &CallableInstanceId) -> Result<(), CodegenPreparationError> {
        let callable = self.encoder.compilation.semantic_value_store()?.callable_instance_data(*id);

        self.push(Ok(sequence([
            self.encoder.symbol(callable.definition().symbol())?,
            self.encoder.substitution(callable.substitution())?,
        ])))
    }

    fn implementation_instance(&mut self, id: &ImplementationInstanceId) -> Result<(), CodegenPreparationError> {
        self.push(self.encoder.implementation(*id))
    }

    fn implementation_requirement(&mut self, id: &ImplementationRequirementKey) -> Result<(), CodegenPreparationError> {
        self.push(self.encoder.ty(id.subject()))?;

        self.push(self.encoder.trait_application(id.trait_application()))
    }

    fn static_declaration(&mut self, id: &StaticSymbolId) -> Result<(), CodegenPreparationError> {
        self.push(self.encoder.symbol((*id).into()))
    }

    fn static_reference(&mut self, id: &StaticReferenceId) -> Result<(), CodegenPreparationError> {
        let reference = self.encoder.compilation.semantic_value_store()?.static_reference(*id);

        self.static_selection(&reference)
    }

    fn static_selection(&mut self, reference: &StaticReferenceSelection) -> Result<(), CodegenPreparationError> {
        let witnesses = reference
            .selected_witnesses()
            .iter()
            .map(|witness| self.encoder.implementation(*witness))
            .collect::<Result<Vec<_>, _>>()?;

        self.push(Ok(sequence([
            self.encoder.symbol(reference.template().declaration().into())?,
            self.encoder.substitution(reference.substitution())?,
            reference.target().as_str().as_bytes().to_vec().into(),
            vec![u8::from(reference.closed_instance().is_some())].into(),
            sequence(witnesses),
        ])))
    }

    fn struct_field(&mut self, id: &StructFieldSymbolId) -> Result<(), CodegenPreparationError> {
        self.push(self.encoder.symbol((*id).into()))
    }

    fn union_payload_field(&mut self, id: &UnionPayloadFieldSymbolId) -> Result<(), CodegenPreparationError> {
        self.push(self.encoder.symbol((*id).into()))
    }

    fn union_variant(&mut self, id: &UnionVariantSymbolId) -> Result<(), CodegenPreparationError> {
        self.push(self.encoder.symbol((*id).into()))
    }

    fn default_provider(&mut self, id: &DefaultValueProvider) -> Result<(), CodegenPreparationError> {
        self.push(self.encoder.symbol(id.symbol()))
    }

    fn self_context(&mut self, id: &SelfTypeContext) -> Result<(), CodegenPreparationError> {
        self.push(self.encoder.symbol(id.symbol()))
    }

    fn set<T: SemanticValue<SymbolIds>>(&mut self, items: &[T]) -> Result<(), CodegenPreparationError> {
        self.push(self.encoder.value_set(items))
    }
}
