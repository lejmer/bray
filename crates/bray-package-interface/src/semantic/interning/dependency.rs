use bray_symbols::{
    CallableInstanceId, ConstantTermId, DefaultValueProvider, DependencyContractTemplateData,
    DependencyProjection, DependencyStorageEffect, DependencySubject, GenericSubstitutionId, IdMap,
    ImplementationInstanceId, ImplementationRequirementKey, SelfTypeContext, SemanticValue,
    SemanticValueStore, StaticReferenceId, StaticSymbolId, StructFieldSymbolId, SymbolIds, TypeId,
    UnionPayloadFieldSymbolId, UnionVariantSymbolId,
};

use crate::{
    InterfaceCallableInstanceId, InterfaceConstantTermId, InterfaceGenericSubstitutionId, InterfaceIds,
    InterfaceImplementationInstanceId, InterfaceSemantics, InterfaceStaticReference,
    InterfaceSymbolReference, InterfaceTraitApplicationId, InterfaceTypeId,
};

use super::common::{resolve_exact, resolve_family};
use super::{InterfaceSemanticInternError, InterfaceSymbolResolver, InternState};

impl InternState<'_> {
    fn convert_captured_static(&self, root: &crate::InterfaceStaticReference, symbols: &impl InterfaceSymbolResolver)
        -> Result<bray_symbols::StaticReferenceSelection, Option<InterfaceSemanticInternError>>
    {
        let declaration = resolve_exact::<bray_symbols::StaticSymbolId>(symbols, &root.declaration).map_err(Some)?;
        let substitution = self.substitution_id(root.substitution).ok_or(None)?;

        let witnesses = root.selected_witnesses.iter().map(|witness| self.implementation_instance_id(*witness).ok_or(None))
            .collect::<Result<Vec<_>, _>>()?;

        let template = bray_symbols::StaticInstanceTemplateId::new(declaration);

        Ok(if root.closed {
            bray_symbols::StaticReferenceSelection::Closed(bray_symbols::StaticInstanceKey::new(template, substitution, witnesses, root.target.clone()))
        } else {
            bray_symbols::StaticReferenceSelection::open(template, substitution, witnesses, root.target.clone())
        })
    }

    pub(super) fn intern_dependency_contracts(
        &mut self,
        semantics: &InterfaceSemantics,
        store: &SemanticValueStore,
        symbols: &impl InterfaceSymbolResolver,
    ) -> Result<(), InterfaceSemanticInternError> {
        for (index, input) in semantics.dependency_contracts.iter().enumerate() {
            if self.dependency_contracts[index].is_some() {
                continue;
            }

            let Some(requirements) =
                self.convert_values(&input.requirements, symbols)?
            else {
                continue;
            };

            let failures = match input.failure_outcomes.as_deref().map(|rows| self.convert_failure_outcomes(rows, symbols)).transpose() {
                Ok(failures) => failures,
                Err(None) => continue,
                Err(Some(error)) => return Err(error),
            };

            let Some(effects) = self.convert_dependency_effects(&input.effects, symbols)? else {
                continue;
            };

            let Some(synchronous_cleanup) =
                self.convert_values(&input.synchronous_cleanup, symbols)?
            else {
                continue;
            };

            let captured_values = input.captured_values.iter().map(|outcome| {
                let guard = outcome.guard.map(|term| self.constant_term_id(term).ok_or(None)).transpose()?;

                let report = outcome.report.as_ref().map(|requirements|
                    self.convert_values(requirements, symbols).map_err(Some)?.map(bray_base::sorted_unique_shared_slice).ok_or(None))
                    .transpose()?;

                let report_payloads = outcome.report_payloads.iter().map(|payload| payload.try_map(
                    &mut (),
                    |_, destination| self.convert_value(destination, symbols).map_err(Some)?.ok_or(None),
                    |_, requirements| self.convert_values(requirements, symbols).map_err(Some)?
                        .map(bray_base::sorted_unique_shared_slice).ok_or(None),
                )).collect::<Result<Vec<_>, _>>()?;

                let bindings = self.convert_captured_bindings(&outcome.bindings, symbols)?;

                let owned_result = outcome.ownership.try_map(
                &mut |transfer| {
                    let term = self.constant_term_id(transfer.input()).ok_or(None)?;

                    let condition = transfer
                        .condition()
                        .map(|condition| self.constant_term_id(condition).ok_or(None))
                        .transpose()?;

                    let output = transfer
                        .output()
                        .iter()
                        .map(|projection| self.convert_constant_projection(projection, symbols))
                        .collect::<Result<Option<Vec<_>>, _>>()
                        .map_err(Some)?
                        .ok_or(None)?;

                    Ok(bray_symbols::DependencyOwnedResult::Transfer(
                        bray_symbols::DependencyOwnedTransfer::new(term, output)
                            .with_preservation(transfer.preservation().try_map_projections(&mut |projection| {
                                self.convert_constant_projection(projection, symbols)
                                    .map_err(Some)?
                                    .ok_or(None)
                            })?)
                            .with_condition(condition),
                    ))
                },
                &mut |condition| self.constant_term_id(*condition).map(Some).ok_or(None),
            )?;

                let carriers = outcome.carriers.iter().map(|carrier| {
                    let path = self.convert_values(carrier.path(), symbols).map_err(Some)?.ok_or(None)?;

                    let support = carrier.support().map(|support| support.try_map(
                        &mut (),
                        |_, owner| self.convert_value(owner, symbols).map_err(Some)?.ok_or(None),
                        |_, address| self.constant_term_id(*address).ok_or(None),
                    )).transpose()?;

                    Ok(bray_symbols::DependencyWitnessCarrier::new(
                        self.constant_term_id(carrier.guarantee()).ok_or(None)?, path).with_support(support))
                }).collect::<Result<Vec<_>, Option<crate::InterfaceSemanticInternError>>>()?;

                let (references, stored_values) = self.convert_dependency_storage(&outcome.references, &outcome.stored_values, symbols)
                    .map_err(Some)?.ok_or(None)?;

                let inactive_payloads = outcome.inactive_payloads.iter().map(|payload|
                    self.convert_value(payload, symbols).map_err(Some)?.ok_or(None))
                    .collect::<Result<Vec<_>, _>>()?;

                let effects = self.convert_dependency_effects(&outcome.effects, symbols).map_err(Some)?.ok_or(None)?;

                let cell_changes = outcome.cell_changes.as_deref().map(|cells| {
                    self.convert_dependency_effects(cells, symbols).map_err(Some)?
                        .map(bray_base::sorted_unique_shared_slice).ok_or(None)
                }).transpose()?;

                Ok(bray_symbols::CapturedValueOutcome::new(guard, bindings).with_effects(effects).with_cell_changes(cell_changes).with_carriers(carriers).with_report(report)
                    .with_report_payloads(report_payloads)
                    .with_ownership(owned_result).with_storage(references, stored_values)
                    .with_inactive_payloads(inactive_payloads))
            }).collect::<Result<Vec<_>, Option<InterfaceSemanticInternError>>>();

            let captured_values = match captured_values {
                Ok(values) => values,
                Err(None) => continue,
                Err(Some(error)) => return Err(error),
            };

            self.dependency_contracts[index] = Some(
                store.intern_dependency_contract_template(
                    DependencyContractTemplateData::new(requirements)
                        .with_failure_outcomes(failures)
                        .with_captured_values(captured_values)
                        .with_possible_effects(effects)
                        .with_synchronous_cleanup(synchronous_cleanup)
                        .with_normal_completion(input.normal_completion),
                )?,
            );
        }

        Ok(())
    }

    fn convert_failure_outcomes(
        &self,
        rows: &[crate::InterfaceFailureOutcome],
        symbols: &impl InterfaceSymbolResolver,
    ) -> Result<Vec<bray_symbols::CapturedFailureOutcome>, Option<InterfaceSemanticInternError>> {
        rows.iter().map(|row| {
            let (references, stored_values) = self.convert_dependency_storage(
                &row.references, &row.stored_values, symbols,
            ).map_err(Some)?.ok_or(None)?;

            Ok(bray_symbols::CapturedFailureOutcome {
                kind: row.kind,
                guard: row.guard.map(|term| self.constant_term_id(term).ok_or(None)).transpose()?,
                report: row.report.as_deref().map(|report|
                    self.convert_values(report, symbols).map_err(Some)?.map(bray_base::sorted_unique_shared_slice).ok_or(None)).transpose()?,
                effects: row.effects.as_deref().map(|effects|
                    self.convert_dependency_effects(effects, symbols).map_err(Some)?.map(bray_base::sorted_unique_shared_slice).ok_or(None)).transpose()?,
                cell_changes: row.cell_changes.as_deref().map(|cells|
                    self.convert_dependency_effects(cells, symbols).map_err(Some)?.map(bray_base::sorted_unique_shared_slice).ok_or(None)).transpose()?,
                writes: bray_base::sorted_unique_shared_slice(self.convert_captured_bindings(&row.writes, symbols)?),
                references: references.into(),
                stored_values: stored_values.into(),
            })
        }).collect()
    }

    fn convert_captured_bindings(
        &self,
        bindings: &[crate::InterfaceCapturedBinding],
        symbols: &impl InterfaceSymbolResolver,
    ) -> Result<Vec<(DependencySubject, bray_symbols::CapturedValueTemplate)>, Option<InterfaceSemanticInternError>> {
        bindings.iter().map(|(destination, value)| {
                let destination = self.convert_value(destination, symbols).map_err(Some)?.ok_or(None)?;

                let value = value.try_map(&mut |input| self.constant_term_id(*input).ok_or(None), &mut |projection| {
                    self.convert_value(projection, symbols).map_err(Some)?.ok_or(None)
                }, &mut |root| self.convert_captured_static(root, symbols), &mut |call| Ok(bray_symbols::CapturedCallable {
                    instance: self.callable_instance_id(call.instance).ok_or(None)?, signature: self.type_id(call.signature).ok_or(None)?,
                    receiver: call.receiver.map(|ty| self.type_id(ty).ok_or(None)).transpose()?,
                    requirement: call.requirement.map(|(ty, app)| Ok::<_, Option<InterfaceSemanticInternError>>(bray_symbols::ImplementationRequirementKey::new(
                        self.type_id(ty).ok_or(None)?, self.trait_application_id(app).ok_or(None)?))).transpose()?,
                    dispatch: call.dispatch.map(|w| self.implementation_instance_id(w).ok_or(None)).transpose()?,
                    witnesses: call.witnesses.iter().map(|w| self.implementation_instance_id(*w).ok_or(None)).collect::<Result<_, _>>()?,
                }), &mut |variant| resolve_exact(symbols, variant).map_err(Some))?;

                Ok((destination, value))
                }).collect()
    }

    fn convert_dependency_storage(
        &self,
        references: &[bray_symbols::DependencyBorrowRelation<DependencySubject<crate::InterfaceIds>, DependencyProjection<crate::InterfaceIds>>],
        stored_values: &[bray_symbols::DependencyStoredValue<DependencySubject<crate::InterfaceIds>>],
        symbols: &impl InterfaceSymbolResolver,
    ) -> Result<Option<(Vec<bray_symbols::DependencyBorrowRelation>, Vec<bray_symbols::DependencyStoredValue>)>, InterfaceSemanticInternError> {
        let mut origins = Vec::with_capacity(references.len());

        for relation in references {
            let entry = match relation.source_subject() {
                Some(entry) => {
                    let Some(entry) = self.convert_value(entry, symbols)? else { return Ok(None); };

                    Some(entry)
                }
                None => None,
            };

            let Some(exit) = self.convert_value(relation.exit(), symbols)? else { return Ok(None); };

            let Some(projections) = self.convert_values(relation.target_projections(), symbols)? else { return Ok(None); };

            origins.push(relation.remap(entry, exit, projections));
        }

        let mut values = Vec::with_capacity(stored_values.len());

        for stored in stored_values {
            let Some(destination) = self.convert_value(stored.destination().subject(), symbols)? else { return Ok(None); };

            let destination = bray_symbols::DependencyStoredValuePath::new(destination, stored.destination().dereferences());
            let mut sources = Vec::with_capacity(stored.sources().len());

            for source in stored.sources() {
                let Some(subject) = self.convert_value(source.subject(), symbols)? else { return Ok(None); };

                sources.push(bray_symbols::DependencyStoredValuePath::new(subject, source.dereferences()));
            }

            values.push(bray_symbols::DependencyStoredValue::new(destination, sources, stored.is_complete()));
        }

        Ok(Some((origins, values)))
    }

    /// Interns one semantic value. `Ok(None)` means a record it references is not interned yet.
    pub(super) fn convert_value<T: SemanticValue<InterfaceIds>>(
        &self,
        value: &T,
        symbols: &impl InterfaceSymbolResolver,
    ) -> Result<Option<T::Mapped<SymbolIds>>, InterfaceSemanticInternError> {
        ready(value.map_ids(&mut InternMap { state: self, symbols }))
    }

    pub(super) fn convert_values<T: SemanticValue<InterfaceIds>>(
        &self,
        values: &[T],
        symbols: &impl InterfaceSymbolResolver,
    ) -> Result<Option<Vec<T::Mapped<SymbolIds>>>, InterfaceSemanticInternError> {
        let mut map = InternMap { state: self, symbols };

        ready(values.iter().map(|value| value.map_ids(&mut map)).collect())
    }

    fn convert_dependency_effects(
        &self,
        input: &[crate::InterfaceStorageEffect],
        symbols: &impl InterfaceSymbolResolver,
    ) -> Result<Option<Vec<DependencyStorageEffect>>, InterfaceSemanticInternError> {
        input.iter().map(|effect| effect.try_map(
            &mut (),
            |_, subject| self.convert_value(subject, symbols).map_err(Some)?.ok_or(None),
            |_, projections| self.convert_values(projections, symbols)
                .map_err(Some)?.map(std::sync::Arc::from).ok_or(None),
            |_, ty| self.type_id(ty).ok_or(None),
            |_, callable| self.callable_instance_id(*callable).ok_or(None),
            |_, (subject, application)| match (self.type_id(*subject), self.trait_application_id(*application)) {
                (Some(subject), Some(application)) => Ok(bray_symbols::ImplementationRequirementKey::new(subject, application)),
                _ => Err(None),
            },
        )).collect::<Result<Vec<_>, _>>().map(Some).or_else(|error| match error {
            Some(error) => Err(error),
            None => Ok(None),
        })
    }
}

/// Maps artifact-local IDs to the compiler IDs this load has interned.
///
/// The error `None` means a referenced record is not interned yet, so the caller retries it.
struct InternMap<'a, 'store, R> {
    state: &'a InternState<'store>,
    symbols: &'a R,
}

type InternResult<T> = Result<T, Option<InterfaceSemanticInternError>>;

impl<R: InterfaceSymbolResolver> IdMap<InterfaceIds, SymbolIds> for InternMap<'_, '_, R> {
    type Error = Option<InterfaceSemanticInternError>;

    fn ty(&mut self, id: &InterfaceTypeId) -> InternResult<TypeId> {
        self.state.type_id(*id).ok_or(None)
    }

    fn constant_term(&mut self, id: &InterfaceConstantTermId) -> InternResult<ConstantTermId> {
        self.state.constant_term_id(*id).ok_or(None)
    }

    fn substitution(&mut self, id: &InterfaceGenericSubstitutionId) -> InternResult<GenericSubstitutionId> {
        self.state.substitution_id(*id).ok_or(None)
    }

    fn callable_instance(&mut self, id: &InterfaceCallableInstanceId) -> InternResult<CallableInstanceId> {
        self.state.callable_instance_id(*id).ok_or(None)
    }

    fn implementation_instance(
        &mut self,
        id: &InterfaceImplementationInstanceId,
    ) -> InternResult<ImplementationInstanceId> {
        self.state.implementation_instance_id(*id).ok_or(None)
    }

    fn implementation_requirement(
        &mut self,
        (subject, application): &(InterfaceTypeId, InterfaceTraitApplicationId),
    ) -> InternResult<ImplementationRequirementKey> {
        Ok(ImplementationRequirementKey::new(
            self.ty(subject)?,
            self.state.trait_application_id(*application).ok_or(None)?,
        ))
    }

    fn static_declaration(&mut self, id: &InterfaceSymbolReference) -> InternResult<StaticSymbolId> {
        resolve_exact(self.symbols, id).map_err(Some)
    }

    fn static_reference(&mut self, id: &InterfaceStaticReference) -> InternResult<StaticReferenceId> {
        let reference = self.state.convert_captured_static(id, self.symbols)?;

        self.state.store.intern_static_reference(reference).map_err(|error| Some(error.into()))
    }

    fn struct_field(&mut self, id: &InterfaceSymbolReference) -> InternResult<StructFieldSymbolId> {
        resolve_exact(self.symbols, id).map_err(Some)
    }

    fn union_payload_field(&mut self, id: &InterfaceSymbolReference) -> InternResult<UnionPayloadFieldSymbolId> {
        resolve_exact(self.symbols, id).map_err(Some)
    }

    fn union_variant(&mut self, id: &InterfaceSymbolReference) -> InternResult<UnionVariantSymbolId> {
        resolve_exact(self.symbols, id).map_err(Some)
    }

    fn default_provider(&mut self, id: &InterfaceSymbolReference) -> InternResult<DefaultValueProvider> {
        resolve_family(self.symbols, id).map_err(Some)
    }

    fn self_context(&mut self, id: &InterfaceSymbolReference) -> InternResult<SelfTypeContext> {
        resolve_family(self.symbols, id).map_err(Some)
    }
}

/// Separates a record that is not interned yet from a failure.
fn ready<T>(result: InternResult<T>) -> Result<Option<T>, InterfaceSemanticInternError> {
    match result {
        Ok(value) => Ok(Some(value)),
        Err(None) => Ok(None),
        Err(Some(error)) => Err(error),
    }
}
