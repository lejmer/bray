use bray_symbols::{
    CallableInstanceId, ConstantTermId, GenericSubstitutionId, ImplementationInstanceId,
    ImplementationRequirementKey, SemanticValue, SemanticVisitor, StaticReferenceId,
    StaticReferenceSelection, SymbolIds, TypeId,
};

use super::encoding::StructuralValueEncoder;
use crate::fact::FactQueryError;

type Encoder<'a, 'b> = StructuralValueEncoder<'a, 'b>;

impl Encoder<'_, '_> {
    /// Digests one semantic value by its structure, independent of ID allocation.
    pub(in crate::compilation) fn value<T: SemanticValue<SymbolIds>>(
        &mut self,
        value: &T,
    ) -> Result<(), FactQueryError> {
        value.visit(self)
    }
}

impl SemanticVisitor<SymbolIds> for Encoder<'_, '_> {
    type Error = FactQueryError;

    fn variant(&mut self, index: u32) -> Result<(), FactQueryError> {
        self.word(index)
    }

    fn word(&mut self, value: u32) -> Result<(), FactQueryError> {
        self.ordinal(bray_symbols::SymbolOrdinal::new(value));

        Ok(())
    }

    fn count(&mut self, count: usize) -> Result<(), FactQueryError> {
        self.length(count);

        Ok(())
    }

    fn bytes(&mut self, bytes: &[u8]) -> Result<(), FactQueryError> {
        Encoder::bytes(self, bytes);

        Ok(())
    }

    fn ty(&mut self, id: &TypeId) -> Result<(), FactQueryError> {
        Encoder::ty(self, *id)
    }

    fn constant_value(&mut self, id: &bray_symbols::ConstantValueId) -> Result<(), FactQueryError> {
        Encoder::constant_value(self, *id)
    }

    fn constant_term(&mut self, id: &ConstantTermId) -> Result<(), FactQueryError> {
        Encoder::constant_term(self, *id)
    }

    fn substitution(&mut self, id: &GenericSubstitutionId) -> Result<(), FactQueryError> {
        Encoder::substitution(self, *id)
    }

    fn trait_application(&mut self, id: &bray_symbols::TraitApplicationId) -> Result<(), Self::Error> {
        Encoder::trait_application(self, *id)
    }

    fn dependency_contract(&mut self, id: &bray_symbols::DependencyContractTemplateId) -> Result<(), Self::Error> {
        Encoder::dependency_contract(self, *id)
    }

    fn callable_instance(&mut self, id: &CallableInstanceId) -> Result<(), FactQueryError> {
        Encoder::callable_instance(self, *id)
    }

    fn implementation_instance(&mut self, id: &ImplementationInstanceId) -> Result<(), FactQueryError> {
        Encoder::implementation_instance(self, *id)
    }

    fn implementation_requirement(&mut self, id: &ImplementationRequirementKey) -> Result<(), FactQueryError> {
        Encoder::ty(self, id.subject())?;

        self.trait_application(id.trait_application())
    }

    fn symbol<S: bray_symbols::SemanticSymbol>(&mut self, id: &S) -> Result<(), Self::Error> {
        Encoder::symbol(self, id.symbol())
    }

    fn static_reference(&mut self, id: &StaticReferenceId) -> Result<(), FactQueryError> {
        let reference = self.values.static_reference(*id);

        super::content::static_reference(self, &reference)
    }

    fn static_selection(&mut self, selection: &StaticReferenceSelection) -> Result<(), FactQueryError> {
        super::content::static_reference(self, selection)
    }

    fn set<T: SemanticValue<SymbolIds>>(&mut self, items: &[T]) -> Result<(), FactQueryError> {
        let identities = items
            .iter()
            .map(|item| self.item_identity(item, |encoder, item| item.visit(encoder)))
            .collect::<Result<Vec<_>, _>>()?;

        self.unordered_identities(identities);

        Ok(())
    }
}
