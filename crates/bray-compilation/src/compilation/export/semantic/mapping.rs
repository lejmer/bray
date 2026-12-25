use std::sync::Arc;

use bray_base::sorted_unique_shared_slice;
use bray_package_interface::{
    InterfaceCallableInstanceId, InterfaceConstantTermId, InterfaceGenericSubstitutionId, InterfaceIds,
    InterfaceImplementationInstanceId, InterfaceStaticReference, InterfaceSymbolReference, InterfaceTraitApplicationId,
    InterfaceTypeId,
};
use bray_symbols::{
    CallableInstanceId, ConstantTermId, GenericSubstitutionId, IdMap, ImplementationInstanceId,
    ImplementationRequirementKey, SemanticValue, StaticReferenceId, SymbolIds, TraitApplicationId,
    TypeExpressionTemplate, TypeId,
};

use super::super::PackageInterfaceExportError;

use super::context::{SemanticExporter, export_acyclic_semantic_value};
use super::templates::index;
use crate::compilation::product::StructuralValueEncoder;

impl<'a> SemanticExporter<'a> {
    /// Exports a semantic value, assigning portable indices to the IDs it refers to.
    pub(in crate::compilation::export) fn value<T: SemanticValue<SymbolIds>>(
        &mut self,
        value: &T,
    ) -> Result<T::Mapped<InterfaceIds>, PackageInterfaceExportError> {
        value.map_ids(&mut ExportMap(self))
    }

    fn dependency_order<'item, T>(
        &self,
        items: &'item [T],
        encode: impl Fn(&mut StructuralValueEncoder<'_, '_>, &T) -> Result<(), crate::fact::FactQueryError>,
    ) -> Result<Vec<&'item T>, PackageInterfaceExportError> {
        if items.len() <= 1 {
            return Ok(items.iter().collect());
        }

        let context = self
            .compilation
            .binding_context(&self.compilation.state.cancellation)
            .map_err(super::super::fact_query_export_error)?;

        crate::compilation::product::structural_dependency_order(self.values, &context, items, encode)
            .map_err(super::super::fact_query_export_error)
    }

    pub(in crate::compilation::export) fn substitution_id(
        &mut self,
        id: GenericSubstitutionId,
    ) -> Result<InterfaceGenericSubstitutionId, PackageInterfaceExportError> {
        if let Some(id) = self.substitution_ids.get(&id) {
            return Ok(*id);
        }

        export_acyclic_semantic_value!(
            self,
            active_substitutions,
            id,
            bray_package_interface::InterfaceSemanticTableKind::GenericSubstitution,
            {
                let choices = self
                    .compilation
                    .stated_choices(id, &self.compilation.state.cancellation)
                    .map_err(super::super::fact_query_export_error)?;

                let substitution = self.values.generic_substitution_data(id);

                let substitution = if choices.is_empty() {
                    self.value(substitution)?
                } else {
                    self.value(&substitution.clone().with_choices(choices))?
                };

                let exported = InterfaceGenericSubstitutionId::new(index(self.substitutions.len())?);

                self.substitutions.push(substitution);
                self.substitution_ids.insert(id, exported);

                Ok(exported)
            }
        )
    }

    pub(in crate::compilation::export) fn trait_application_id(
        &mut self,
        id: TraitApplicationId,
    ) -> Result<InterfaceTraitApplicationId, PackageInterfaceExportError> {
        if let Some(id) = self.trait_application_ids.get(&id) {
            return Ok(*id);
        }

        let application = self.value(self.values.trait_application_data(id))?;
        let exported = InterfaceTraitApplicationId::new(index(self.trait_applications.len())?);

        self.trait_applications.push(application);
        self.trait_application_ids.insert(id, exported);

        Ok(exported)
    }

    pub(super) fn callable_instance_id(
        &mut self,
        id: CallableInstanceId,
    ) -> Result<InterfaceCallableInstanceId, PackageInterfaceExportError> {
        if let Some(id) = self.callable_instance_ids.get(&id) {
            return Ok(*id);
        }

        let instance = self.value(self.values.callable_instance_data(id))?;
        let exported = InterfaceCallableInstanceId::new(index(self.callable_instances.len())?);

        self.callable_instances.push(instance);
        self.callable_instance_ids.insert(id, exported);

        Ok(exported)
    }

    pub(in crate::compilation::export) fn implementation_instance_id(
        &mut self,
        id: ImplementationInstanceId,
    ) -> Result<InterfaceImplementationInstanceId, PackageInterfaceExportError> {
        if let Some(id) = self.implementation_instance_ids.get(&id) {
            return Ok(*id);
        }

        let instance = self.value(self.values.implementation_instance_data(id))?;

        let exported = InterfaceImplementationInstanceId::new(index(self.implementation_instances.len())?);

        self.implementation_instances.push(instance);
        self.implementation_instance_ids.insert(id, exported);

        Ok(exported)
    }
}

/// Exports the IDs a semantic value refers to, assigning portable indices on first use.
struct ExportMap<'e, 'a>(&'e mut SemanticExporter<'a>);

impl IdMap<SymbolIds, InterfaceIds> for ExportMap<'_, '_> {
    type Error = PackageInterfaceExportError;

    fn ty(&mut self, id: &TypeId) -> Result<InterfaceTypeId, Self::Error> {
        self.0.type_id(*id)
    }

    fn constant_value(
        &mut self,
        id: &bray_symbols::ConstantValueId,
    ) -> Result<bray_package_interface::InterfaceConstantValueId, Self::Error> {
        self.0.constant_value_id(*id)
    }

    fn constant_term(&mut self, id: &ConstantTermId) -> Result<InterfaceConstantTermId, Self::Error> {
        self.0.constant_term_id(*id)
    }

    fn substitution(&mut self, id: &GenericSubstitutionId) -> Result<InterfaceGenericSubstitutionId, Self::Error> {
        self.0.substitution_id(*id)
    }

    fn trait_application(
        &mut self,
        id: &bray_symbols::TraitApplicationId,
    ) -> Result<bray_package_interface::InterfaceTraitApplicationId, Self::Error> {
        self.0.trait_application_id(*id)
    }

    fn callable_instance(&mut self, id: &CallableInstanceId) -> Result<InterfaceCallableInstanceId, Self::Error> {
        self.0.callable_instance_id(*id)
    }

    fn implementation_instance(
        &mut self,
        id: &ImplementationInstanceId,
    ) -> Result<InterfaceImplementationInstanceId, Self::Error> {
        self.0.implementation_instance_id(*id)
    }

    fn implementation_requirement(
        &mut self,
        id: &ImplementationRequirementKey,
    ) -> Result<(InterfaceTypeId, InterfaceTraitApplicationId), Self::Error> {
        Ok((
            self.0.type_id(id.subject())?,
            self.0.trait_application_id(id.trait_application())?,
        ))
    }

    fn symbol<S: bray_symbols::SemanticSymbol>(&mut self, id: &S) -> Result<InterfaceSymbolReference, Self::Error> {
        self.0.symbol_reference(id.symbol())
    }

    fn static_reference(&mut self, id: &StaticReferenceId) -> Result<InterfaceStaticReference, Self::Error> {
        let reference = self.0.values.static_reference(*id);

        reference.map_ids(self)
    }

    fn declared_type(&mut self, ty: &TypeExpressionTemplate) -> Result<InterfaceTypeId, Self::Error> {
        let owner = self
            .0
            .declaration
            .expect("only a declaration's own exporter maps its declared types");

        let ty = self.0.resolve_type_template(owner, ty)?;

        self.0.type_id(ty)
    }

    /// Assigns portable indices in structural order, so they do not depend on source allocation.
    fn set<T: SemanticValue<SymbolIds>>(&mut self, items: &[T]) -> Result<Arc<[T::Mapped<InterfaceIds>]>, Self::Error> {
        let mapped = self
            .0
            .dependency_order(items, |encoder, item| encoder.value(item))?
            .into_iter()
            .map(|item| item.map_ids(self))
            .collect::<Result<Vec<_>, _>>()?;

        Ok(sorted_unique_shared_slice(mapped))
    }
}
