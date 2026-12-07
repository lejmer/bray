use bray_ir::MirRuntimeReference;
use bray_symbols::{
    AnySymbolId, CallableInstanceData, CallableInstanceId, ConstantTermId, ConstantValueId,
    DependencyContractTemplateId, GenericSubstitutionId, ImplementationInstanceId, ImplementationRequirementKey,
    SemanticSymbol, SemanticVisitor, StaticReferenceId, SymbolIds, TraitApplicationId, TypeId,
};

use crate::semantic::write_symbol_reference;

use super::super::support::{TemplateTable, write_count};
use super::unit::{Encoder, ExecutableTemplateEncodeContext, ExecutableTemplateEncodeError};

/// Writes semantic values with this template's references to interface records.
///
/// The values inside a template name callables and statics only through dependency contracts.
impl<C: ExecutableTemplateEncodeContext> SemanticVisitor<SymbolIds> for Encoder<'_, C> {
    type Error = ExecutableTemplateEncodeError<C::Error>;

    fn variant(&mut self, tag: u32) -> Result<(), Self::Error> {
        self.word(tag)
    }

    fn word(&mut self, value: u32) -> Result<(), Self::Error> {
        self.wire.write_u32(value);

        Ok(())
    }

    fn count(&mut self, count: usize) -> Result<(), Self::Error> {
        write_count(&mut self.wire, count);

        Ok(())
    }

    fn ty(&mut self, id: &TypeId) -> Result<(), Self::Error> {
        self.ty(*id)
    }

    fn constant_value(&mut self, id: &ConstantValueId) -> Result<(), Self::Error> {
        self.constant_value(*id)
    }

    fn constant_term(&mut self, id: &ConstantTermId) -> Result<(), Self::Error> {
        self.constant_term(*id)
    }

    fn substitution(&mut self, id: &GenericSubstitutionId) -> Result<(), Self::Error> {
        self.substitution(*id)
    }

    fn trait_application(&mut self, id: &TraitApplicationId) -> Result<(), Self::Error> {
        self.trait_application(*id)
    }

    fn dependency_contract(&mut self, id: &DependencyContractTemplateId) -> Result<(), Self::Error> {
        let id = Self::semantic(self.context.dependency_contract_id(*id))?;

        self.references[TemplateTable::DependencyContract.index()].insert(id.raw());

        self.word(id.raw())
    }

    fn callable_instance(&mut self, id: &CallableInstanceId) -> Result<(), Self::Error> {
        unreachable!("template values do not name {id:?}")
    }

    fn implementation_instance(&mut self, id: &ImplementationInstanceId) -> Result<(), Self::Error> {
        self.implementation(*id)
    }

    fn implementation_requirement(&mut self, id: &ImplementationRequirementKey) -> Result<(), Self::Error> {
        self.ty(id.subject())?;

        self.trait_application(id.trait_application())
    }

    fn symbol<S: SemanticSymbol>(&mut self, id: &S) -> Result<(), Self::Error> {
        self.symbol(id.symbol())
    }

    fn static_reference(&mut self, id: &StaticReferenceId) -> Result<(), Self::Error> {
        unreachable!("template values do not name {id:?}")
    }
}

impl<C: ExecutableTemplateEncodeContext> Encoder<'_, C> {
    pub(super) fn semantic<T>(result: Result<T, C::Error>) -> Result<T, ExecutableTemplateEncodeError<C::Error>> {
        result.map_err(ExecutableTemplateEncodeError::Semantic)
    }

    pub(super) fn ty(&mut self, id: TypeId) -> Result<(), ExecutableTemplateEncodeError<C::Error>> {
        let id = Self::semantic(self.context.type_id(id))?;

        self.references[TemplateTable::Type.index()].insert(id.raw());
        self.wire.write_u32(id.raw());

        Ok(())
    }

    pub(super) fn constant_value(
        &mut self,
        id: ConstantValueId,
    ) -> Result<(), ExecutableTemplateEncodeError<C::Error>> {
        let id = Self::semantic(self.context.constant_value_id(id))?;

        self.references[TemplateTable::ConstantValue.index()].insert(id.raw());
        self.wire.write_u32(id.raw());

        Ok(())
    }

    pub(super) fn constant_term(&mut self, id: ConstantTermId) -> Result<(), ExecutableTemplateEncodeError<C::Error>> {
        let id = Self::semantic(self.context.constant_term_id(id))?;

        self.references[TemplateTable::ConstantTerm.index()].insert(id.raw());
        self.wire.write_u32(id.raw());

        Ok(())
    }

    pub(super) fn substitution(
        &mut self,
        id: GenericSubstitutionId,
    ) -> Result<(), ExecutableTemplateEncodeError<C::Error>> {
        let id = Self::semantic(self.context.substitution_id(id))?;

        self.references[TemplateTable::Substitution.index()].insert(id.raw());
        self.wire.write_u32(id.raw());

        Ok(())
    }

    fn trait_application(&mut self, id: TraitApplicationId) -> Result<(), ExecutableTemplateEncodeError<C::Error>> {
        let id = Self::semantic(self.context.trait_application_id(id))?;

        self.references[TemplateTable::TraitApplication.index()].insert(id.raw());
        self.wire.write_u32(id.raw());

        Ok(())
    }

    pub(super) fn trait_dispatch(
        &mut self,
        dispatch: bray_symbols::TraitConstraintDispatch,
    ) -> Result<(), ExecutableTemplateEncodeError<C::Error>> {
        match dispatch {
            bray_symbols::TraitConstraintDispatch::Constraint { owner, ordinal } => {
                self.wire.write_u32(0);
                self.symbol(owner.symbol())?;
                self.wire.write_u32(ordinal.raw());
            }
            bray_symbols::TraitConstraintDispatch::TraitDefault(requirement) => {
                self.wire.write_u32(1);
                self.implementation_requirement(requirement)?;
            }
        }

        Ok(())
    }

    pub(super) fn implementation(
        &mut self,
        id: ImplementationInstanceId,
    ) -> Result<(), ExecutableTemplateEncodeError<C::Error>> {
        let id = Self::semantic(self.context.implementation_instance_id(id))?;

        self.references[TemplateTable::ImplementationInstance.index()].insert(id.raw());
        self.wire.write_u32(id.raw());

        Ok(())
    }

    pub(super) fn symbol(&mut self, id: AnySymbolId) -> Result<(), ExecutableTemplateEncodeError<C::Error>> {
        let reference = Self::semantic(self.context.symbol_reference(id))?;

        write_symbol_reference(&mut self.wire, &reference);

        Ok(())
    }

    pub(super) fn callable_instance(
        &mut self,
        instance: CallableInstanceData,
    ) -> Result<(), ExecutableTemplateEncodeError<C::Error>> {
        self.symbol(instance.definition().symbol())?;

        self.substitution(instance.substitution())
    }

    pub(super) fn implementation_requirement(
        &mut self,
        requirement: bray_symbols::ImplementationRequirementKey,
    ) -> Result<(), ExecutableTemplateEncodeError<C::Error>> {
        self.ty(requirement.subject())?;

        self.trait_application(requirement.trait_application())
    }

    pub(super) fn runtime_reference(&mut self, reference: MirRuntimeReference) {
        let role = bray_runtime_interface::RuntimeAbiRole::ALL
            .iter()
            .position(|role| *role == reference.role())
            .and_then(|index| u32::try_from(index).ok())
            .unwrap_or_else(|| unreachable!("every runtime role has a stable ordinal"));

        self.wire.write_u32(role);
        self.wire.write_u16(reference.abi_version().major());
        self.wire.write_u16(reference.abi_version().minor());
    }
}
