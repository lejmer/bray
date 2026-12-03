use bray_symbols::{
    CallableInstanceId, ConstantTermId, DefaultValueProvider, GenericSubstitutionId,
    ImplementationInstanceId, ImplementationRequirementKey, SelfTypeContext, SemanticValue,
    SemanticVisitor, StaticReferenceId, StaticSymbolId, StructFieldSymbolId, SymbolIds, TypeId,
    UnionPayloadFieldSymbolId, UnionVariantSymbolId,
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

    /// Digests an ordered sequence of semantic values.
    pub(super) fn values<T: SemanticValue<SymbolIds>>(&mut self, values: &[T]) -> Result<(), FactQueryError> {
        self.length(values.len());

        values.iter().try_for_each(|value| value.visit(self))
    }

    /// Digests a set of semantic values in the order of their structural identities.
    pub(super) fn value_set<T: SemanticValue<SymbolIds>>(&mut self, values: &[T]) -> Result<(), FactQueryError> {
        SemanticVisitor::set(self, values)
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

    fn ty(&mut self, id: &TypeId) -> Result<(), FactQueryError> {
        Encoder::ty(self, *id)
    }

    fn constant_term(&mut self, id: &ConstantTermId) -> Result<(), FactQueryError> {
        Encoder::constant_term(self, *id)
    }

    fn substitution(&mut self, id: &GenericSubstitutionId) -> Result<(), FactQueryError> {
        Encoder::substitution(self, *id)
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

    fn static_declaration(&mut self, id: &StaticSymbolId) -> Result<(), FactQueryError> {
        self.symbol((*id).into())
    }

    fn static_reference(&mut self, id: &StaticReferenceId) -> Result<(), FactQueryError> {
        let reference = self.values.static_reference(*id);

        super::content::static_reference(self, &reference)
    }

    fn struct_field(&mut self, id: &StructFieldSymbolId) -> Result<(), FactQueryError> {
        self.symbol((*id).into())
    }

    fn union_payload_field(&mut self, id: &UnionPayloadFieldSymbolId) -> Result<(), FactQueryError> {
        self.symbol((*id).into())
    }

    fn union_variant(&mut self, id: &UnionVariantSymbolId) -> Result<(), FactQueryError> {
        self.symbol((*id).into())
    }

    fn default_provider(&mut self, id: &DefaultValueProvider) -> Result<(), FactQueryError> {
        self.symbol(id.symbol())
    }

    fn self_context(&mut self, id: &SelfTypeContext) -> Result<(), FactQueryError> {
        self.symbol(id.symbol())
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
