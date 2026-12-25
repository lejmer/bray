use std::collections::BTreeMap;

use crate::semantic::model::{
    InterfaceAbiDependency, InterfaceCallFacts, InterfaceCallableContract, InterfaceCallableInstance,
    InterfaceCallableParameterDefault, InterfaceCallableSignature, InterfaceCoherenceRecord, InterfaceConstantTerm,
    InterfaceConstantValue, InterfaceConstraint, InterfaceDeclarationTemplate, InterfaceDeclaredType,
    InterfaceGenericDeclaration, InterfaceGenericNeeds, InterfaceGenericSubstitution, InterfaceImplementationInstance,
    InterfaceImplementationRecord, InterfacePredicateDefinition, InterfaceRuntimeRequirement,
    InterfaceTargetPropertyDependency, InterfaceTraitApplication, InterfaceTraitRefinement, InterfaceType,
    InterfaceTypeRepresentation, InterfaceTypeRequirements,
};

pub(super) struct RecordSet<T> {
    values: BTreeMap<u32, T>,
}

impl<T> RecordSet<T> {
    pub(super) const fn new() -> Self {
        Self { values: BTreeMap::new() }
    }

    pub(super) fn insert(&mut self, index: u32, value: T) {
        self.values.insert(index, value);
    }

    pub(super) const fn values(&self) -> &BTreeMap<u32, T> {
        &self.values
    }

    pub(super) fn into_values(self) -> impl Iterator<Item = T> {
        self.values.into_values()
    }
}

pub(super) struct SelectedRecords {
    pub(super) type_representations: RecordSet<InterfaceTypeRepresentation>,
    pub(super) substitutions: RecordSet<InterfaceGenericSubstitution>,
    pub(super) trait_applications: RecordSet<InterfaceTraitApplication>,
    pub(super) callable_instances: RecordSet<InterfaceCallableInstance>,
    pub(super) implementation_instances: RecordSet<InterfaceImplementationInstance>,
    pub(super) types: RecordSet<InterfaceType>,
    pub(super) constant_values: RecordSet<InterfaceConstantValue>,
    pub(super) constant_terms: RecordSet<InterfaceConstantTerm>,
    pub(super) constraints: RecordSet<InterfaceConstraint>,
    pub(super) callable_signatures: RecordSet<InterfaceCallableSignature>,
    pub(super) callable_contracts: RecordSet<InterfaceCallableContract>,
    pub(super) call_facts: RecordSet<InterfaceCallFacts>,
    pub(super) type_requirements: RecordSet<InterfaceTypeRequirements>,
    pub(super) trait_refinements: RecordSet<InterfaceTraitRefinement>,
    pub(super) generic_needs: RecordSet<InterfaceGenericNeeds>,
    pub(super) generic_declarations: RecordSet<InterfaceGenericDeclaration>,
    pub(super) callable_parameter_defaults: RecordSet<InterfaceCallableParameterDefault>,
    pub(super) predicate_definitions: RecordSet<InterfacePredicateDefinition>,
    pub(super) declared_types: RecordSet<InterfaceDeclaredType>,
    pub(super) implementations: RecordSet<InterfaceImplementationRecord>,
    pub(super) coherence: RecordSet<InterfaceCoherenceRecord>,
    pub(super) target_dependencies: RecordSet<InterfaceTargetPropertyDependency>,
    pub(super) abi_dependencies: RecordSet<InterfaceAbiDependency>,
    pub(super) runtime_requirements: RecordSet<InterfaceRuntimeRequirement>,
    pub(super) declaration_templates: RecordSet<InterfaceDeclarationTemplate>,
}

impl SelectedRecords {
    pub(super) const fn new() -> Self {
        Self {
            type_representations: RecordSet::new(),
            substitutions: RecordSet::new(),
            trait_applications: RecordSet::new(),
            callable_instances: RecordSet::new(),
            implementation_instances: RecordSet::new(),
            types: RecordSet::new(),
            constant_values: RecordSet::new(),
            constant_terms: RecordSet::new(),
            constraints: RecordSet::new(),
            callable_signatures: RecordSet::new(),
            callable_contracts: RecordSet::new(),
            call_facts: RecordSet::new(),
            type_requirements: RecordSet::new(),
            trait_refinements: RecordSet::new(),
            generic_needs: RecordSet::new(),
            generic_declarations: RecordSet::new(),
            callable_parameter_defaults: RecordSet::new(),
            predicate_definitions: RecordSet::new(),
            declared_types: RecordSet::new(),
            implementations: RecordSet::new(),
            coherence: RecordSet::new(),
            target_dependencies: RecordSet::new(),
            abi_dependencies: RecordSet::new(),
            runtime_requirements: RecordSet::new(),
            declaration_templates: RecordSet::new(),
        }
    }
}
