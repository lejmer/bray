use bray_symbols::{DependencyStorageEffect, DependencyOwnedResult, DependencyOwnedTransfer};
use std::sync::Arc;

use bray_base::sorted_unique_shared_slice;
use bray_package_interface::{
    InterfaceCallableInstance, InterfaceCallableInstanceId, InterfaceConstantTermId,
    InterfaceDependencyContract, InterfaceDependencyContractId, InterfaceGenericArgument,
    InterfaceGenericBinding, InterfaceGenericSubstitution, InterfaceGenericSubstitutionId, InterfaceIds,
    InterfaceImplementationInstance, InterfaceImplementationInstanceId, InterfaceStaticReference,
    InterfaceSymbolReference, InterfaceTraitApplication, InterfaceTraitApplicationId, InterfaceTypeId,
};
use bray_symbols::{
    CallableInstanceId, ConstantTermId, DefaultValueProvider, DependencyProjection,
    DependencyRequirement, DependencySubject, GenericArgument, GenericSubstitutionId, IdMap,
    ImplementationInstanceId, ImplementationRequirementKey, SelfTypeContext, SemanticValue,
    StaticReferenceId, StaticSymbolId, StructFieldSymbolId, SymbolIds, TraitApplicationId, TypeId,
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

        let requirements = self.dependency_requirements(data.requirements())?;

        let effects = self.dependency_effects(data.effects())?;

        let failures = data.failure_outcomes().map(|rows| self.dependency_failure_outcomes(rows)).transpose()?;

        let contract = InterfaceDependencyContract::new(requirements.iter().cloned())
            .with_failure_outcomes(failures)
            .with_captured_values(self.dependency_captured_bindings(data.captured_values())?)
            .with_effects(effects)
            .with_synchronous_cleanup(self.dependency_requirements(data.synchronous_cleanup())?.iter().cloned())
            .with_normal_completion(data.normal_completion());

        let exported = InterfaceDependencyContractId::new(index(self.dependency_contracts.len())?);

        self.dependency_contracts.push(contract);

        self.dependency_contract_ids.insert(id, exported);

        Ok(exported)
    }

    fn dependency_failure_outcomes(&mut self, rows: &[bray_symbols::CapturedFailureOutcome])
        -> Result<Vec<bray_package_interface::InterfaceFailureOutcome>, PackageInterfaceExportError> {
        self.dependency_order(rows, |encoder, row| encoder.dependency_failure_outcome(row))?
            .into_iter().map(|row| Ok(bray_package_interface::InterfaceFailureOutcome {
                kind: row.kind,
                guard: row.guard.map(|term| self.constant_term_id(term)).transpose()?,
                report: row.report.as_deref().map(|report| self.dependency_requirements(report)).transpose()?,
                effects: row.effects.as_deref().map(|effects| self.dependency_effects(effects).map(sorted_unique_shared_slice)).transpose()?,
                cell_changes: row.cell_changes.as_deref().map(|cells| self.dependency_effects(cells).map(sorted_unique_shared_slice)).transpose()?,
                writes: sorted_unique_shared_slice(self.dependency_bindings(&row.writes)?),
                references: self.dependency_borrow_relations(&row.references)?.into(),
                stored_values: bray_symbols::DependencyStoredValue::normalize(
                    self.dependency_stored_values(&row.stored_values)?,
                ),
            })).collect()
    }

    fn dependency_borrow_relations(
        &mut self,
        borrows: &[bray_symbols::DependencyBorrowRelation],
    ) -> Result<Vec<bray_symbols::DependencyBorrowRelation<DependencySubject<InterfaceIds>, DependencyProjection<InterfaceIds>>>, PackageInterfaceExportError> {
        self
            .dependency_order(borrows, |encoder, item| {
                encoder.dependency_borrow(item)
            })?
            .into_iter()
            .map(|relation| {
                Ok(relation.remap(
                    relation
                        .source_subject()
                        .map(|entry| self.dependency_subject(entry))
                        .transpose()?,
                    self.dependency_subject(relation.exit())?,
                    relation
                        .target_projections()
                        .iter()
                        .map(|projection| self.dependency_projection(projection))
                        .collect::<Result<Vec<_>, _>>()?,
                ))
            })
            .collect::<Result<Vec<_>, PackageInterfaceExportError>>()
    }

    fn dependency_stored_values(
        &mut self,
        values: &[bray_symbols::DependencyStoredValue],
    ) -> Result<Vec<bray_symbols::DependencyStoredValue<DependencySubject<InterfaceIds>>>, PackageInterfaceExportError> {
        self.dependency_order(values, |encoder, stored| encoder.dependency_stored_value(stored))?
                .into_iter().map(|stored| {
                    let sources = self.dependency_order(stored.sources(), |encoder, source| encoder.dependency_stored_value_path(source))?
                        .into_iter().map(|source| Ok(bray_symbols::DependencyStoredValuePath::new(self.dependency_subject(source.subject())?, source.dereferences()))).collect::<Result<Vec<_>, PackageInterfaceExportError>>()?;

                    Ok(bray_symbols::DependencyStoredValue::new(
                        bray_symbols::DependencyStoredValuePath::new(self.dependency_subject(stored.destination().subject())?, stored.destination().dereferences()), sources, stored.is_complete(),
                    ))
                }).collect::<Result<Vec<_>, PackageInterfaceExportError>>()
    }

    fn dependency_effects(
        &mut self,
        effects: &[DependencyStorageEffect],
    ) -> Result<Vec<bray_package_interface::InterfaceStorageEffect>, PackageInterfaceExportError> {
        self.dependency_order(effects, |encoder, effect| encoder.dependency_effect(effect))?
            .into_iter().map(|effect| effect.try_map(
                self,
                Self::dependency_subject,
                |exporter, projections| projections.iter()
                    .map(|projection| exporter.dependency_projection(projection)).collect(),
                Self::type_id,
                |exporter, callable| exporter.callable_instance_id(*callable),
                |exporter, requirement| Ok((
                    exporter.type_id(requirement.subject())?,
                    exporter.trait_application_id(requirement.trait_application())?,
                )),
            )).collect()
    }

    fn dependency_captured_bindings(&mut self, bindings: &[bray_symbols::CapturedValueOutcome]) -> Result<Vec<bray_package_interface::InterfaceNormalOutcome>, PackageInterfaceExportError> {
        self.dependency_order(bindings, |encoder, binding| encoder.dependency_captured_binding(binding))?
            .into_iter().map(|outcome| {
                let guard = outcome.guard.map(|term| self.constant_term_id(term)).transpose()?;

                let report = outcome.report.as_ref().map(|requirements|
                    self.dependency_requirements(requirements)).transpose()?;

                let report_payloads = self.dependency_order(&outcome.report_payloads, |encoder, payload| {
                    encoder.value(&payload.destination)
                })?.into_iter().map(|payload| payload.try_map(
                    self,
                    Self::dependency_subject,
                    |exporter, requirements| exporter.dependency_requirements(requirements),
                )).collect::<Result<Vec<_>, _>>()?;

                let bindings = self.dependency_bindings(&outcome.bindings)?;

        let carriers = self
            .dependency_order(&outcome.carriers, |encoder, item| {
                encoder.dependency_carrier(item)
            })?
            .into_iter()
            .map(|carrier| {
                let support = carrier.support().map(|support| support.try_map(
                    self, Self::dependency_subject,
                    |exporter, address| exporter.constant_term_id(*address),
                )).transpose()?;

                Ok(bray_symbols::DependencyWitnessCarrier::new(
                    self.constant_term_id(carrier.guarantee())?,
                    carrier
                        .path()
                        .iter()
                        .map(|projection| self.dependency_projection(projection))
                        .collect::<Result<Vec<_>, _>>()?,
                ).with_support(support))
            })
            .collect::<Result<Vec<_>, PackageInterfaceExportError>>()?;

                let effects = self.dependency_effects(&outcome.effects)?;

                let cell_changes = outcome.cell_changes.as_deref().map(|cells| {
                    self.dependency_effects(cells).map(sorted_unique_shared_slice)
                }).transpose()?;

                Ok(bray_symbols::CapturedValueOutcome::new(guard, bindings).with_effects(effects).with_cell_changes(cell_changes).with_carriers(carriers).with_report(report)
                    .with_report_payloads(report_payloads)
                    .with_ownership(self.dependency_owned_result(&outcome.ownership)?)
                    .with_storage(self.dependency_borrow_relations(&outcome.references)?,
                        self.dependency_stored_values(&outcome.stored_values)?)
                    .with_inactive_payloads(self.dependency_order(&outcome.inactive_payloads, |encoder, subject| encoder.value(subject))?
                        .into_iter().map(|subject| self.dependency_subject(subject))
                        .collect::<Result<Vec<_>, _>>()?))
            }).collect()
    }

    fn dependency_bindings(
        &mut self,
        bindings: &[(DependencySubject, bray_symbols::CapturedValueTemplate)],
    ) -> Result<Vec<bray_package_interface::InterfaceCapturedBinding>, PackageInterfaceExportError> {
        self.dependency_order(bindings, |encoder, write| encoder.dependency_captured_write(write))?
                    .into_iter().map(|(destination, value)| {
                let mut inputs = std::collections::BTreeMap::new();
                let mut projections = std::collections::BTreeMap::new();

                for input in value.terms() {
                    if !inputs.contains_key(input) { inputs.insert(*input, self.constant_term_id(*input)?); }
                }

                for projection in value.projections() {
                    if !projections.contains_key(projection) { projections.insert(*projection, self.dependency_projection(projection)?); }
                }

                let mut variants = std::collections::BTreeMap::new();

                for variant in value.variants() {
                    if !variants.contains_key(variant) { variants.insert(*variant, self.symbol_reference((*variant).into())?); }
                }

                let mut callees = std::collections::BTreeMap::new();

                for call in value.callees() {
                    if callees.contains_key(call) { continue; }

                    callees.insert(call, bray_package_interface::InterfaceCapturedCallable {
                        instance: self.callable_instance_id(call.instance)?, signature: self.type_id(call.signature)?,
                        receiver: call.receiver.map(|ty| self.type_id(ty)).transpose()?,
                        requirement: call.requirement.map(|r| Ok((self.type_id(r.subject())?, self.trait_application_id(r.trait_application())?))).transpose()?,
                        dispatch: call.dispatch.map(|w| self.implementation_instance_id(w)).transpose()?,
                        witnesses: call.witnesses.iter().map(|w| self.implementation_instance_id(*w)).collect::<Result<_, _>>()?,
                    });
                }

                Ok((self.dependency_subject(destination)?, value.try_map(&mut |input| Ok::<_, PackageInterfaceExportError>(inputs[input]),
                        &mut |projection| Ok(projections[projection].clone()),
                        &mut |root| self.captured_static_reference(root), &mut |callee| Ok(callees[callee].clone()),
                        &mut |variant| Ok(variants[variant].clone()))?))
                }).collect()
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

    fn dependency_owned_result(
        &mut self,
        result: &bray_symbols::DependencyOwnedResult,
    ) -> Result<
        bray_symbols::DependencyOwnedResult<
            bray_package_interface::InterfaceConstantProjection,
            bray_package_interface::InterfaceConstantTermId,
        >,
        PackageInterfaceExportError,
    > {

        match result {
            DependencyOwnedResult::Case { condition, result } => Ok(DependencyOwnedResult::case(
                self.constant_term_id(*condition)?,
                self.dependency_owned_result(result)?,
            )),
            DependencyOwnedResult::Transfer(transfer) => Ok(DependencyOwnedResult::Transfer(
                DependencyOwnedTransfer::new(
                    self.constant_term_id(transfer.input())?,
                    transfer
                        .output()
                        .iter()
                        .copied()
                        .map(|kind| self.constant_projection_kind(kind))
                        .collect::<Result<Vec<_>, _>>()?,
                )
                .with_condition(
                    transfer
                        .condition()
                        .map(|condition| self.constant_term_id(condition))
                        .transpose()?,
                )
                .with_preservation(transfer.preservation().try_map_projections(
                    &mut |projection| self.constant_projection_kind(*projection),
                )?),
            )),
            DependencyOwnedResult::All(values) | DependencyOwnedResult::Choice(values) => {
                let values = self
                    .dependency_order(values, |encoder, result| {
                        encoder.dependency_owned_result(result)
                    })?
                    .into_iter()
                    .map(|result| self.dependency_owned_result(result))
                    .collect::<Result<Vec<_>, _>>()?;

                Ok(if matches!(result, DependencyOwnedResult::All(_)) {
                    DependencyOwnedResult::all(values)
                } else {
                    DependencyOwnedResult::choice(values)
                })
            }
        }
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

    fn dependency_requirements(
        &mut self,
        requirements: &[DependencyRequirement],
    ) -> Result<Arc<[DependencyRequirement<InterfaceIds>]>, PackageInterfaceExportError> {
        ExportMap(self).set(requirements)
    }

    fn dependency_subject(
        &mut self,
        subject: &DependencySubject,
    ) -> Result<DependencySubject<InterfaceIds>, PackageInterfaceExportError> {
        subject.map_ids(&mut ExportMap(self))
    }

    fn dependency_projection(
        &mut self,
        projection: &DependencyProjection,
    ) -> Result<DependencyProjection<InterfaceIds>, PackageInterfaceExportError> {
        projection.map_ids(&mut ExportMap(self))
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
