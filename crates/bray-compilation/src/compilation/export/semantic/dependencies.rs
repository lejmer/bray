use std::sync::Arc;

use bray_base::sorted_unique_shared_slice;
use bray_package_interface::{
    InterfaceCallableInstance, InterfaceCallableInstanceId, InterfaceConstantTermId,
    InterfaceDependencyContract, InterfaceDependencyContractId, InterfaceFailureOutcome, InterfaceGenericArgument,
    InterfaceGenericBinding, InterfaceGenericSubstitution, InterfaceGenericSubstitutionId, InterfaceIds,
    InterfaceImplementationInstance, InterfaceImplementationInstanceId, InterfaceNormalOutcome, InterfaceStaticReference,
    InterfaceSymbolReference, InterfaceTraitApplication, InterfaceTraitApplicationId, InterfaceTypeId,
};
use bray_symbols::{
    CallableInstanceId, ConstantTermId, DefaultValueProvider,
    GenericArgument, GenericSubstitutionId, IdMap,
    ImplementationInstanceId, ImplementationRequirementKey, SelfTypeContext, SemanticValue,
    StaticReferenceId, StaticReferenceSelection, StaticSymbolId, StructFieldSymbolId, SymbolIds, TraitApplicationId, TypeId,
    UnionPayloadFieldSymbolId, UnionVariantSymbolId,
};

use super::super::PackageInterfaceExportError;

use super::context::{SemanticExporter, export_acyclic_semantic_value};
use super::templates::index;
use crate::compilation::product::StructuralValueEncoder;

impl<'a> SemanticExporter<'a> {
    pub(in crate::compilation::export) fn dependency_contract_id(
        &mut self,
        id: bray_symbols::DependencyContractTemplateId,
    ) -> Result<InterfaceDependencyContractId, PackageInterfaceExportError> {
        if let Some(id) = self.dependency_contract_ids.get(&id) {
            return Ok(*id);
        }

        let data = self.values.dependency_contract_template_data(id);
        let mut map = ExportMap(self);
        let failures = data.failure_outcomes().map(|rows| map.set(rows)).transpose()?;

        // Indices change order, so outcomes merge again as the interface defines them.
        let contract = InterfaceDependencyContract::new(map.set(data.requirements())?.iter().cloned())
            .with_failure_outcomes(failures.map(|rows| rows.iter().cloned().map(InterfaceFailureOutcome::canonical).collect::<Vec<_>>()))
            .with_captured_values(map.set(data.captured_values())?.iter().cloned().map(InterfaceNormalOutcome::canonical))
            .with_effects(map.set(data.effects())?.iter().cloned())
            .with_synchronous_cleanup(map.set(data.synchronous_cleanup())?.iter().cloned())
            .with_normal_completion(data.normal_completion());

        let exported = InterfaceDependencyContractId::new(index(self.dependency_contracts.len())?);

        self.dependency_contracts.push(contract);

        self.dependency_contract_ids.insert(id, exported);

        Ok(exported)
    }

    fn captured_static_reference(&mut self, root: &bray_symbols::StaticReferenceSelection)
        -> Result<bray_package_interface::InterfaceStaticReference, PackageInterfaceExportError>
    {
        let witnesses = root.selected_witnesses().iter().map(|witness| self.implementation_instance_id(*witness))
            .collect::<Result<Vec<_>, _>>()?;

        Ok(bray_package_interface::InterfaceStaticReference::new(
            self.symbol_reference(root.template().declaration().into())?, self.substitution_id(root.substitution())?,
            witnesses, root.target().clone(), root.closed_instance().is_some(),
        ))
    }

    fn dependency_order<'item, T>(
        &self,
        items: &'item [T],
        encode: impl Fn(
            &mut StructuralValueEncoder<'_, '_>,
            &T,
        ) -> Result<(), crate::fact::FactQueryError>,
    ) -> Result<Vec<&'item T>, PackageInterfaceExportError> {
        if items.len() <= 1 {
            return Ok(items.iter().collect());
        }

        let context = self
            .compilation
            .binding_context(&self.compilation.state.cancellation)
            .map_err(super::super::fact_query_export_error)?;

        crate::compilation::product::structural_dependency_order(
            self.values,
            &context,
            items,
            encode,
        )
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
                let data = self.values.generic_substitution_data(id);

                let bindings = data
                    .bindings()
                    .iter()
                    .map(|binding| {
                        let argument = match binding.argument() {
                            GenericArgument::Type(ty) => {
                                InterfaceGenericArgument::Type(self.type_id(ty)?)
                            }
                            GenericArgument::Constant(term) => {
                                InterfaceGenericArgument::Constant(self.constant_term_id(term)?)
                            }
                        };

                        Ok(InterfaceGenericBinding::new(
                            self.symbol_reference(binding.parameter().into_any())?,
                            argument,
                        ))
                    })
                    .collect::<Result<Vec<_>, _>>()?;

                let exported =
                    InterfaceGenericSubstitutionId::new(index(self.substitutions.len())?);

                self.substitutions.push(InterfaceGenericSubstitution::new(
                    self.symbol_reference(data.owner().symbol())?,
                    bindings,
                ));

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

        let data = self.values.trait_application_data(id);

        let application = InterfaceTraitApplication::new(
            self.symbol_reference(data.definition().into())?,
            self.substitution_id(data.substitution())?,
        );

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

        let data = self.values.callable_instance_data(id);

        let instance = InterfaceCallableInstance::new(
            self.symbol_reference(data.definition().symbol())?,
            self.substitution_id(data.substitution())?,
        );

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

        let data = self.values.implementation_instance_data(id);

        let instance = InterfaceImplementationInstance::new(
            self.symbol_reference(data.definition().into_any())?,
            self.substitution_id(data.substitution())?,
        );

        let exported =
            InterfaceImplementationInstanceId::new(index(self.implementation_instances.len())?);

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

    fn constant_term(&mut self, id: &ConstantTermId) -> Result<InterfaceConstantTermId, Self::Error> {
        self.0.constant_term_id(*id)
    }

    fn substitution(&mut self, id: &GenericSubstitutionId) -> Result<InterfaceGenericSubstitutionId, Self::Error> {
        self.0.substitution_id(*id)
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
        Ok((self.0.type_id(id.subject())?, self.0.trait_application_id(id.trait_application())?))
    }

    fn static_declaration(&mut self, id: &StaticSymbolId) -> Result<InterfaceSymbolReference, Self::Error> {
        self.0.symbol_reference((*id).into())
    }

    fn static_reference(&mut self, id: &StaticReferenceId) -> Result<InterfaceStaticReference, Self::Error> {
        let reference = self.0.values.static_reference(*id);

        self.0.captured_static_reference(&reference)
    }

    fn static_selection(&mut self, selection: &StaticReferenceSelection) -> Result<InterfaceStaticReference, Self::Error> {
        self.0.captured_static_reference(selection)
    }

    fn struct_field(&mut self, id: &StructFieldSymbolId) -> Result<InterfaceSymbolReference, Self::Error> {
        self.0.symbol_reference((*id).into())
    }

    fn union_payload_field(&mut self, id: &UnionPayloadFieldSymbolId) -> Result<InterfaceSymbolReference, Self::Error> {
        self.0.symbol_reference((*id).into())
    }

    fn union_variant(&mut self, id: &UnionVariantSymbolId) -> Result<InterfaceSymbolReference, Self::Error> {
        self.0.symbol_reference((*id).into())
    }

    fn default_provider(&mut self, id: &DefaultValueProvider) -> Result<InterfaceSymbolReference, Self::Error> {
        self.0.symbol_reference(id.symbol())
    }

    fn self_context(&mut self, id: &SelfTypeContext) -> Result<InterfaceSymbolReference, Self::Error> {
        self.0.symbol_reference(id.symbol())
    }

    /// Assigns portable indices in structural order, so they do not depend on source allocation.
    fn set<T: SemanticValue<SymbolIds>>(
        &mut self,
        items: &[T],
    ) -> Result<Arc<[T::Mapped<InterfaceIds>]>, Self::Error> {
        let mapped = self
            .0
            .dependency_order(items, |encoder, item| encoder.value(item))?
            .into_iter()
            .map(|item| item.map_ids(self))
            .collect::<Result<Vec<_>, _>>()?;

        Ok(sorted_unique_shared_slice(mapped))
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use bray_package_interface::{InterfaceDependencyContract, InterfaceDependencyContractId};
    use bray_symbols::{
        CallableAbi, CallableConstness, CallableDependencyContracts, CallableTrust,
        CallableTypeData, ConstantTermData, DependencyBorrowRelation,
        DependencyContractTemplateData, DependencyGuard, DependencyProjection,
        DependencyReferenceKind, DependencyRequirement, DependencyRequirementKind,
        DependencyStorageEffect, DependencySubject, DependencySubjectRoot,
        DependencyWitnessCarrier, SymbolOrdinal, TypeData,
    };

    use super::super::context::SemanticExporter;

    #[test]
    fn dependency_export_order_ignores_source_value_allocation_order() {
        for category in ["requirements", "borrows", "carriers", "effects"] {
            let mut exported = Vec::new();

            for ordinals in [[1, 2], [2, 1]] {
                let compilation = crate::test_support::compilation("module app;");

                let values = compilation
                    .semantic_value_store()
                    .expect("fixture compilation must provide its semantic value store");

                let graph = compilation
                    .symbol_graph()
                    .expect("fixture compilation must build its symbol graph");

                let bundle =
                    bray_package_interface::test_support::package_interface_export_bundle();

                let keys = BTreeMap::new();

                let mut export =
                    SemanticExporter::new(&compilation, graph, bundle.surface(), &keys, values);

                let unit = values
                    .intern_type(TypeData::Tuple([].into()))
                    .expect("fixture type must be interned");

                let mut requirements = Vec::new();
                let mut borrows = Vec::new();
                let mut carriers = Vec::new();
                let mut effects = Vec::new();

                for ordinal in ordinals {
                    let index = values
                        .intern_constant_term(ConstantTermData::CallableArgument(
                            SymbolOrdinal::new(ordinal),
                        ))
                        .expect("fixture constant term must be interned");

                    let subject = DependencySubject::new(
                        DependencySubjectRoot::Parameter(SymbolOrdinal::new(0)),
                        [DependencyProjection::Element(index)],
                    );

                    let ty = values
                        .intern_type(TypeData::Tuple(
                            vec![
                                unit;
                                usize::try_from(ordinal)
                                    .expect("fixture dependencies must close successfully")
                            ]
                            .into(),
                        ))
                        .expect("fixture type must be interned");

                    requirements.push(DependencyRequirement::direct(
                        subject.clone(),
                        DependencyRequirementKind::StorageAlive,
                    ));

                    borrows.push(DependencyBorrowRelation::new(
                        Some(subject),
                        DependencySubject::root(DependencySubjectRoot::Result),
                        DependencyReferenceKind::Borrow,
                    ));

                    carriers.push(DependencyWitnessCarrier::new(index, []));
                    effects.push(DependencyStorageEffect::UnboundedMutation { kind: bray_symbols::DependencyMutationKind::Dispose(ty), access_type: None, ambient: false });
                }

                let data = match category {
                    "requirements" => {
                        let guarded = DependencyRequirement::guarded(
                            DependencyGuard::NullablePresent(DependencySubject::root(
                                DependencySubjectRoot::Parameter(SymbolOrdinal::new(3)),
                            )),
                            requirements.iter().cloned(),
                        );

                        let equations = DependencyRequirement::fixed_point(
                            [requirements.iter().cloned()],
                            requirements.iter().cloned(),
                        );

                        DependencyContractTemplateData::new(requirements)
                            .with_completion_reports([guarded])
                            .with_abnormal_reports([equations])
                    }
                    "borrows" => DependencyContractTemplateData::new([]).with_captured_values([
                        bray_symbols::CapturedValueOutcome::new(None, [])
                            .with_effects(DependencyStorageEffect::opaque_call()).with_storage(borrows, []),
                    ]),
                    "carriers" => DependencyContractTemplateData::new([]).with_captured_values([bray_symbols::CapturedValueOutcome::new(None, []).with_carriers(carriers)]),
                    "effects" => DependencyContractTemplateData::new([]).with_possible_effects(effects),
                    _ => unreachable!(),
                };

                let contract = values
                    .intern_dependency_contract_template(data)
                    .expect("fixture dependency contract must be interned");

                export
                    .dependency_contract_id(contract)
                    .expect("fixture `dependency_contract_id` call must succeed");

                exported.push((
                    export.types,
                    export.constant_terms,
                    export.dependency_contracts,
                ));
            }

            assert_eq!(exported[0], exported[1], "{category}");
        }
    }

    #[test]
    fn nested_callable_contracts_receive_distinct_export_indices() {
        let compilation = crate::test_support::compilation("module app;");

        let values = compilation
            .semantic_value_store()
            .expect("fixture compilation must provide its semantic value store");

        let graph = compilation
            .symbol_graph()
            .expect("fixture compilation must build its symbol graph");

        let bundle = bray_package_interface::test_support::package_interface_export_bundle();
        let keys = BTreeMap::new();

        let mut export =
            SemanticExporter::new(&compilation, graph, bundle.surface(), &keys, values);

        let nested = values
            .empty_dependency_contract_template()
            .expect("fixture `empty_dependency_contract_template` call must succeed");

        let unit = values
            .intern_type(TypeData::Tuple([].into()))
            .expect("fixture type must be interned");

        let callable = values
            .intern_type(TypeData::Callable(CallableTypeData::new(
                [],
                unit,
                CallableConstness::Runtime,
                CallableTrust::Safe,
                CallableAbi::Bray,
                CallableDependencyContracts::synchronous(nested),
            )))
            .expect("fixture type must be interned");

        let outer = values
            .intern_dependency_contract_template(
                DependencyContractTemplateData::new([])
                    .with_possible_effects([DependencyStorageEffect::UnboundedMutation { kind: bray_symbols::DependencyMutationKind::Dispose(callable), access_type: None, ambient: false }])
                    .with_normal_completion(false),
            )
            .expect("fixture dependency contract must be interned");

        let outer_id = export
            .dependency_contract_id(outer)
            .expect("fixture `dependency_contract_id` call must succeed");

        let nested_id = export
            .dependency_contract_id(nested)
            .expect("fixture `dependency_contract_id` call must succeed");

        let callable_id = export
            .type_id(callable)
            .expect("fixture `type_id` call must succeed");

        assert_eq!(
            (nested_id, outer_id, export.dependency_contracts),
            (
                InterfaceDependencyContractId::new(0),
                InterfaceDependencyContractId::new(1),
                vec![
                    InterfaceDependencyContract::new([]),
                    InterfaceDependencyContract::new([])
                        .with_effects([DependencyStorageEffect::UnboundedMutation { kind: bray_symbols::DependencyMutationKind::Dispose(callable_id), access_type: None, ambient: false }])
                        .with_normal_completion(false),
                ],
            )
        );
    }
}
