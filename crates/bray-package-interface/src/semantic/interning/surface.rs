use bray_symbols::{
    CallableInstanceId, ConstantTermId, ConstantValueId, DependencyContractTemplateId, GenericSubstitutionId,
    ImplementationCoherenceEvidence, ImplementationCoherenceEvidenceError, ImplementationCoherenceParticipant,
    ImplementationInstanceId, ImplementationRequirementKey, ImplementationSubject, ImplementationSymbolId,
    SemanticValue, SymbolIds, TraitApplicationId, TypeId,
};

use crate::{
    InterfaceCallableInstanceId, InterfaceConstantTermId, InterfaceConstantValueId, InterfaceDependencyContractId,
    InterfaceGenericSubstitutionId, InterfaceIds, InterfaceImplementationInstanceId, InterfaceSemantics,
    InterfaceTraitApplicationId, InterfaceTypeId,
};

use super::common::{finish_table, invalid_symbol, lookup, resolve_symbol, resolve_symbol_key};
use super::{
    ImportedImplementation, ImportedRuntimeRequirement, ImportedSemantics, ImportedSourceProvenance,
    InterfaceSemanticInternError, InterfaceSymbolResolver, InternState,
};
use crate::semantic::model::{ImportedConstraint, ImportedTargetProperty};

impl InternState<'_> {
    pub(super) fn finish(
        self,
        semantics: &InterfaceSemantics,
        symbols: &impl InterfaceSymbolResolver,
    ) -> Result<ImportedSemantics, InterfaceSemanticInternError> {
        let constraints = self.convert_records(&semantics.constraints, symbols)?;
        let callable_signatures = self.convert_records(&semantics.callable_signatures, symbols)?;

        let generic_declarations = self.convert_generic_declarations(semantics, symbols, &constraints)?;

        let callable_parameter_defaults = self.convert_records(&semantics.callable_parameter_defaults, symbols)?;

        let predicate_definitions = self.convert_records(&semantics.predicate_definitions, symbols)?;
        let declared_types = self.convert_records(&semantics.declared_types, symbols)?;
        let type_representations = self.convert_records(&semantics.type_representations, symbols)?;

        let callable_contracts = self.convert_records(&semantics.callable_contracts, symbols)?;
        let call_facts = self.convert_records(&semantics.call_facts, symbols)?;
        let type_requirements = self.convert_records(&semantics.type_requirements, symbols)?;
        let coherence = self.convert_coherence(semantics, symbols)?;
        let target_dependencies = self.convert_records(&semantics.target_dependencies, symbols)?;

        let implementations =
            self.convert_implementations(semantics, symbols, &coherence, &constraints, &target_dependencies)?;

        let abi_dependencies = self.convert_records(&semantics.abi_dependencies, symbols)?;
        let runtime_requirements = self.convert_runtime_requirements(semantics, symbols)?;
        let provenance = self.convert_provenance(semantics, symbols)?;
        let declaration_templates = self.convert_declaration_templates(semantics, symbols)?;

        Ok(ImportedSemantics {
            interface_semantics: std::sync::Arc::new(semantics.clone()),
            types: finish_table(self.types)?,
            constant_values: finish_table(self.constant_values)?,
            constant_terms: finish_table(self.constant_terms)?,
            dependency_contracts: finish_table(self.dependency_contracts)?,
            trait_applications: finish_table(self.trait_applications)?,
            substitutions: finish_table(self.substitutions)?,
            implementation_instances: finish_table(self.implementation_instances)?,
            callable_instances: finish_table(self.callable_instances)?,
            callable_signatures: callable_signatures.into(),
            generic_declarations: generic_declarations.into(),
            callable_parameter_defaults: callable_parameter_defaults.into(),
            predicate_definitions: predicate_definitions.into(),
            declared_types: declared_types.into(),
            type_representations: type_representations.into(),
            declaration_templates: declaration_templates.into(),
            constraints: constraints.into(),
            callable_contracts: callable_contracts.into(),
            call_facts: call_facts.into(),
            type_requirements: type_requirements.into(),
            implementations: implementations.into(),
            coherence: coherence.into(),
            target_dependencies: target_dependencies.into(),
            abi_dependencies: abi_dependencies.into(),
            runtime_requirements: runtime_requirements.into(),
            provenance: provenance.into(),
        })
    }

    /// Interns a record whose referenced values are all interned.
    pub(super) fn convert_record<T: SemanticValue<InterfaceIds>>(
        &self,
        record: &T,
        symbols: &impl InterfaceSymbolResolver,
    ) -> Result<T::Mapped<SymbolIds>, InterfaceSemanticInternError> {
        self.convert_value(record, symbols)?
            .ok_or(InterfaceSemanticInternError::UnresolvedValueGraph)
    }

    pub(super) fn convert_records<T: SemanticValue<InterfaceIds>>(
        &self,
        records: &[T],
        symbols: &impl InterfaceSymbolResolver,
    ) -> Result<Vec<T::Mapped<SymbolIds>>, InterfaceSemanticInternError> {
        records.iter().map(|record| self.convert_record(record, symbols)).collect()
    }

    pub(super) fn convert_implementations(
        &self,
        semantics: &InterfaceSemantics,
        symbols: &impl InterfaceSymbolResolver,
        coherence: &[ImplementationCoherenceEvidence],
        constraints: &[ImportedConstraint],
        target_dependencies: &[ImportedTargetProperty],
    ) -> Result<Vec<ImportedImplementation>, InterfaceSemanticInternError> {
        semantics
            .implementations
            .iter()
            .map(|input| {
                let record = self.convert_record(input, symbols)?;

                let (implementation, trait_application) = (record.implementation, record.trait_application);

                if matches!(implementation, ImplementationSymbolId::Inherent(_)) != trait_application.is_none() {
                    return Err(invalid_symbol(&input.implementation));
                }

                let subject = ImplementationSubject::new(record.subject);

                // Header semantics retain shallow Arc-backed semantic values independently.
                let coherence = trait_application
                    .and_then(|trait_application| {
                        coherence.iter().find(|evidence| {
                            evidence.key() == ImplementationRequirementKey::new(subject.ty(), trait_application)
                                && evidence
                                    .participants()
                                    .iter()
                                    .any(|candidate| candidate.implementation() == implementation)
                        })
                    })
                    .cloned();

                if trait_application.is_some() != coherence.is_some() {
                    return Err(InterfaceSemanticInternError::UnresolvedValueGraph);
                }

                let owner = implementation.into_any();

                let constraints = constraints
                    .iter()
                    .filter(|constraint| constraint.owner.symbol() == owner)
                    .map(|constraint| constraint.constraint)
                    .collect::<Vec<_>>()
                    .into();

                // Header semantics retain shallow copies of shared semantic values independently.
                let target_dependencies = target_dependencies
                    .iter()
                    .filter(|dependency| dependency.owner == owner)
                    .map(|dependency| dependency.dependency)
                    .collect::<Vec<_>>()
                    .into();

                Ok(ImportedImplementation {
                    implementation,
                    subject,
                    trait_application,
                    coherence,
                    constraints,
                    target_dependencies,
                })
            })
            .collect()
    }

    pub(super) fn convert_coherence(
        &self,
        semantics: &InterfaceSemantics,
        symbols: &impl InterfaceSymbolResolver,
    ) -> Result<Vec<ImplementationCoherenceEvidence>, InterfaceSemanticInternError> {
        semantics
            .coherence
            .iter()
            .map(|input| {
                let record = self.convert_record(input, symbols)?;

                let implementations = input
                    .implementations
                    .iter()
                    .zip(record.implementations.iter().copied())
                    .map(|(reference, implementation)| {
                        if matches!(implementation, ImplementationSymbolId::Inherent(_)) {
                            return Err(invalid_symbol(reference));
                        }

                        let key = resolve_symbol_key(symbols, reference)?;

                        Ok(ImplementationCoherenceParticipant::new(key, implementation))
                    })
                    .collect::<Result<Vec<_>, _>>()?;

                ImplementationCoherenceEvidence::try_new(
                    ImplementationRequirementKey::new(record.subject, record.trait_application),
                    implementations,
                )
                .map_err(|error| match error {
                    ImplementationCoherenceEvidenceError::NoImplementations => {
                        unreachable!("interface validation rejects coherence evidence without implementations")
                    }
                    ImplementationCoherenceEvidenceError::ConflictingParticipantKey => {
                        InterfaceSemanticInternError::ConflictingCoherenceParticipant
                    }
                })
            })
            .collect()
    }

    pub(super) fn convert_runtime_requirements(
        &self,
        semantics: &InterfaceSemantics,
        symbols: &impl InterfaceSymbolResolver,
    ) -> Result<Vec<ImportedRuntimeRequirement>, InterfaceSemanticInternError> {
        semantics
            .runtime_requirements
            .iter()
            .map(|input| {
                // Runtime requirements and frame identities use shared immutable storage, so
                // these clones are shallow.
                let requirements = input.requirements.clone();

                Ok(ImportedRuntimeRequirement {
                    owner: resolve_symbol(symbols, &input.owner)?,
                    frames: input.frames.clone(),
                    requirements,
                })
            })
            .collect()
    }

    pub(super) fn convert_provenance(
        &self,
        semantics: &InterfaceSemantics,
        symbols: &impl InterfaceSymbolResolver,
    ) -> Result<Vec<ImportedSourceProvenance>, InterfaceSemanticInternError> {
        semantics
            .provenance
            .iter()
            .map(|input| {
                Ok(ImportedSourceProvenance {
                    symbol: resolve_symbol(symbols, &input.symbol)?,
                    // Imported semantics retain the Arc-backed document identity independently.
                    document: input.document.clone(),
                    start: input.start,
                    end: input.end,
                })
            })
            .collect()
    }

    pub(super) fn type_id(&self, id: InterfaceTypeId) -> Option<TypeId> {
        lookup(&self.types, id.to_index())
    }

    pub(super) fn constant_value_id(&self, id: InterfaceConstantValueId) -> Option<ConstantValueId> {
        lookup(&self.constant_values, id.to_index())
    }

    pub(super) fn constant_term_id(&self, id: InterfaceConstantTermId) -> Option<ConstantTermId> {
        lookup(&self.constant_terms, id.to_index())
    }

    pub(super) fn dependency_contract_id(
        &self,
        id: InterfaceDependencyContractId,
    ) -> Option<DependencyContractTemplateId> {
        lookup(&self.dependency_contracts, id.to_index())
    }

    pub(super) fn substitution_id(&self, id: InterfaceGenericSubstitutionId) -> Option<GenericSubstitutionId> {
        lookup(&self.substitutions, id.to_index())
    }

    pub(super) fn trait_application_id(&self, id: InterfaceTraitApplicationId) -> Option<TraitApplicationId> {
        lookup(&self.trait_applications, id.to_index())
    }

    pub(super) fn callable_instance_id(&self, id: InterfaceCallableInstanceId) -> Option<CallableInstanceId> {
        lookup(&self.callable_instances, id.to_index())
    }

    pub(super) fn implementation_instance_id(
        &self,
        id: InterfaceImplementationInstanceId,
    ) -> Option<ImplementationInstanceId> {
        lookup(&self.implementation_instances, id.to_index())
    }
}
