use crate::semantic::codec::missing_slot;
use crate::{
    InterfaceCallableInstance, InterfaceCallableInstanceId, InterfaceConstantTerm, InterfaceConstantTermId,
    InterfaceConstantValue, InterfaceConstantValueId, InterfaceGenericSubstitution, InterfaceGenericSubstitutionId,
    InterfaceSemantics, InterfaceTraitApplication, InterfaceTraitApplicationId, InterfaceType, InterfaceTypeId,
    InterfaceValidationError, InterfaceValidationField,
};

/// Looks up one table slot, or reports the slot that the table does not hold.
fn slot<T>(
    table: &[T],
    raw: u32,
    index: Option<usize>,
    field: InterfaceValidationField,
) -> Result<&T, InterfaceValidationError> {
    index
        .and_then(|index| table.get(index))
        .ok_or_else(|| missing_slot(field, raw, table.len()))
}

impl InterfaceSemantics {
    pub(in crate::semantic::validation) fn constant_term_at(
        &self,
        id: InterfaceConstantTermId,
    ) -> Result<&InterfaceConstantTerm, InterfaceValidationError> {
        slot(
            &self.constant_terms,
            id.raw(),
            id.to_index(),
            InterfaceValidationField::ConstantTerm,
        )
    }

    pub(in crate::semantic::validation) fn constant_value_at(
        &self,
        id: InterfaceConstantValueId,
    ) -> Result<&InterfaceConstantValue, InterfaceValidationError> {
        slot(
            &self.constant_values,
            id.raw(),
            id.to_index(),
            InterfaceValidationField::ConstantValue,
        )
    }

    pub(in crate::semantic::validation) fn type_at(
        &self,
        id: InterfaceTypeId,
    ) -> Result<&InterfaceType, InterfaceValidationError> {
        slot(&self.types, id.raw(), id.to_index(), InterfaceValidationField::Type)
    }

    pub(in crate::semantic::validation) fn substitution_at(
        &self,
        id: InterfaceGenericSubstitutionId,
    ) -> Result<&InterfaceGenericSubstitution, InterfaceValidationError> {
        slot(
            &self.substitutions,
            id.raw(),
            id.to_index(),
            InterfaceValidationField::Substitution,
        )
    }

    pub(in crate::semantic::validation) fn callable_instance_at(
        &self,
        id: InterfaceCallableInstanceId,
    ) -> Result<&InterfaceCallableInstance, InterfaceValidationError> {
        slot(
            &self.callable_instances,
            id.raw(),
            id.to_index(),
            InterfaceValidationField::CallableInstance,
        )
    }

    pub(in crate::semantic::validation) fn trait_application_at(
        &self,
        id: InterfaceTraitApplicationId,
    ) -> Result<&InterfaceTraitApplication, InterfaceValidationError> {
        slot(
            &self.trait_applications,
            id.raw(),
            id.to_index(),
            InterfaceValidationField::TraitApplication,
        )
    }
}

/// Names a local declaration as the subject of a broken rule. Other packages' declarations have no local number.
pub(in crate::semantic::validation) const fn declaration_subject(
    reference: &crate::InterfaceSymbolReference,
) -> Option<bray_diagnostics::DiagnosticInterfaceSemanticSubject> {
    match reference {
        crate::InterfaceSymbolReference::Local(symbol) => {
            Some(bray_diagnostics::DiagnosticInterfaceSemanticSubject::Declaration(symbol.raw()))
        }
        crate::InterfaceSymbolReference::Dependency { .. } | crate::InterfaceSymbolReference::CompilerKnown(_) => None,
    }
}
