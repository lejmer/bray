use super::encoding::{OrderKey, integer, real, sequence};
use super::values::OrderEncoder;
use crate::compilation::CodegenPreparationError;
use bray_symbols::{
    CallableInstanceId, ConstantTermId, ConstantValueId, GenericSubstitutionId,
    ImplementationInstanceId, ImplementationRequirementKey, IntegerConstant, RealConstantBits,
    SemanticValue, SemanticVisitor, StaticReferenceId, StaticReferenceSelection, SymbolIds, TypeId,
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

    pub(super) fn value<T: SemanticValue<SymbolIds>>(&self, value: &T) -> Result<OrderKey, CodegenPreparationError> {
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

    fn bytes(&mut self, bytes: &[u8]) -> Result<(), CodegenPreparationError> {
        self.push(Ok(bytes.to_vec().into()))
    }

    fn integer(&mut self, value: &IntegerConstant) -> Result<(), CodegenPreparationError> {
        self.push(Ok(integer(value)))
    }

    fn real(&mut self, value: RealConstantBits) -> Result<(), CodegenPreparationError> {
        self.push(Ok(real(value)))
    }

    fn ty(&mut self, id: &TypeId) -> Result<(), CodegenPreparationError> {
        self.push(self.encoder.ty(*id))
    }

    fn constant_value(&mut self, id: &ConstantValueId) -> Result<(), CodegenPreparationError> {
        self.push(self.encoder.constant_value(*id))
    }

    fn constant_term(&mut self, id: &ConstantTermId) -> Result<(), CodegenPreparationError> {
        self.push(self.encoder.constant(*id))
    }

    fn substitution(&mut self, id: &GenericSubstitutionId) -> Result<(), CodegenPreparationError> {
        self.push(self.encoder.substitution(*id))
    }

    fn trait_application(&mut self, id: &bray_symbols::TraitApplicationId) -> Result<(), Self::Error> {
        self.push(self.encoder.trait_application(*id))
    }

    fn dependency_contract(&mut self, id: &bray_symbols::DependencyContractTemplateId) -> Result<(), Self::Error> {
        let contract = self.encoder.compilation.semantic_value_store()?.dependency_contract_template_data(*id);

        self.push(self.encoder.value(contract))
    }

    fn callable_instance(&mut self, id: &CallableInstanceId) -> Result<(), CodegenPreparationError> {
        self.push(self.encoder.value(self.encoder.compilation.semantic_value_store()?.callable_instance_data(*id)))
    }

    fn implementation_instance(&mut self, id: &ImplementationInstanceId) -> Result<(), CodegenPreparationError> {
        self.push(self.encoder.implementation(*id))
    }

    fn implementation_requirement(&mut self, id: &ImplementationRequirementKey) -> Result<(), CodegenPreparationError> {
        self.push(self.encoder.ty(id.subject()))?;

        self.push(self.encoder.trait_application(id.trait_application()))
    }

    fn symbol<S: bray_symbols::SemanticSymbol>(&mut self, id: &S) -> Result<(), Self::Error> {
        self.push(self.encoder.symbol(id.symbol()))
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

    fn set<T: SemanticValue<SymbolIds>>(&mut self, items: &[T]) -> Result<(), CodegenPreparationError> {
        self.push(self.encoder.value_set(items))
    }
}
