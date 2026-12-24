use std::sync::Arc;

use super::{
    InterfaceAbiDependency, InterfaceCallFacts, InterfaceCallableContract, InterfaceCallableInstance,
    InterfaceCallableParameterDefault, InterfaceCallableSignature, InterfaceCoherenceRecord, InterfaceConstantTerm,
    InterfaceConstantValue, InterfaceConstraint, InterfaceDeclarationTemplate, InterfaceDeclaredType,
    InterfaceGenericDeclaration, InterfaceGenericNeeds, InterfaceGenericSubstitution, InterfaceImplementationInstance,
    InterfaceImplementationRecord, InterfacePredicateDefinition, InterfaceRuntimeRequirement, InterfaceSemanticRecord,
    InterfaceSemanticRecordKind, InterfaceSourceProvenance, InterfaceTargetPropertyDependency,
    InterfaceTraitApplication, InterfaceTraitRefinement, InterfaceType, InterfaceTypeRepresentation,
    InterfaceTypeRequirements,
};

/// Complete immutable semantic record tables ready for package-interface encoding.
#[derive(Clone, Debug, Default, Eq, Hash, PartialEq)]
pub struct InterfaceSemantics {
    pub(crate) substitutions: Arc<[InterfaceGenericSubstitution]>,
    pub(crate) trait_applications: Arc<[InterfaceTraitApplication]>,
    pub(crate) callable_instances: Arc<[InterfaceCallableInstance]>,
    pub(crate) implementation_instances: Arc<[InterfaceImplementationInstance]>,
    pub(crate) types: Arc<[InterfaceType]>,
    pub(crate) constant_values: Arc<[InterfaceConstantValue]>,
    pub(crate) constant_terms: Arc<[InterfaceConstantTerm]>,
    pub(crate) constraints: Arc<[InterfaceConstraint]>,
    pub(crate) callable_contracts: Arc<[InterfaceCallableContract]>,
    pub(crate) call_facts: Arc<[InterfaceCallFacts]>,
    pub(crate) type_requirements: Arc<[InterfaceTypeRequirements]>,
    pub(crate) trait_refinements: Arc<[InterfaceTraitRefinement]>,
    pub(crate) generic_needs: Arc<[InterfaceGenericNeeds]>,
    pub(crate) callable_signatures: Arc<[InterfaceCallableSignature]>,
    pub(crate) generic_declarations: Arc<[InterfaceGenericDeclaration]>,
    pub(crate) callable_parameter_defaults: Arc<[InterfaceCallableParameterDefault]>,
    pub(crate) predicate_definitions: Arc<[InterfacePredicateDefinition]>,
    pub(crate) declared_types: Arc<[InterfaceDeclaredType]>,
    pub(crate) type_representations: Arc<[InterfaceTypeRepresentation]>,
    pub(crate) declaration_templates: Arc<[InterfaceDeclarationTemplate]>,
    pub(crate) implementations: Arc<[InterfaceImplementationRecord]>,
    pub(crate) coherence: Arc<[InterfaceCoherenceRecord]>,
    pub(crate) target_dependencies: Arc<[InterfaceTargetPropertyDependency]>,
    pub(crate) abi_dependencies: Arc<[InterfaceAbiDependency]>,
    pub(crate) runtime_requirements: Arc<[InterfaceRuntimeRequirement]>,
    pub(crate) provenance: Arc<[InterfaceSourceProvenance]>,
}

impl InterfaceSemantics {
    /// Creates an empty semantic record bundle.
    pub fn new() -> Self {
        Self::default()
    }

    /// Replaces substitutions and applied declaration instances.
    pub fn with_applications(
        mut self,
        substitutions: impl IntoIterator<Item = InterfaceGenericSubstitution>,
        trait_applications: impl IntoIterator<Item = InterfaceTraitApplication>,
        callable_instances: impl IntoIterator<Item = InterfaceCallableInstance>,
        implementation_instances: impl IntoIterator<Item = InterfaceImplementationInstance>,
    ) -> Self {
        self.substitutions = substitutions.into_iter().collect();
        self.trait_applications = trait_applications.into_iter().collect();
        self.callable_instances = callable_instances.into_iter().collect();
        self.implementation_instances = implementation_instances.into_iter().collect();

        self
    }

    /// Replaces canonical types, constants, and portable dependency contracts.
    pub fn with_values(
        mut self,
        types: impl IntoIterator<Item = InterfaceType>,
        constant_values: impl IntoIterator<Item = InterfaceConstantValue>,
        constant_terms: impl IntoIterator<Item = InterfaceConstantTerm>,
    ) -> Self {
        self.types = types.into_iter().collect();
        self.constant_values = constant_values.into_iter().collect();
        self.constant_terms = constant_terms.into_iter().collect();

        self
    }

    /// Replaces declaration-owned constraint and callable-contract semantics.
    pub fn with_contracts(
        mut self,
        constraints: impl IntoIterator<Item = InterfaceConstraint>,
        callable_contracts: impl IntoIterator<Item = InterfaceCallableContract>,
    ) -> Self {
        self.constraints = constraints.into_iter().collect();
        self.callable_contracts = callable_contracts.into_iter().collect();

        self
    }

    /// Replaces what callers know about visible bodies, in canonical owner order.
    pub fn with_call_facts(mut self, call_facts: impl IntoIterator<Item = InterfaceCallFacts>) -> Self {
        self.call_facts = call_facts.into_iter().collect();

        self
    }

    /// Replaces what is true of every value of types, in canonical owner order.
    pub fn with_type_requirements(
        mut self,
        type_requirements: impl IntoIterator<Item = InterfaceTypeRequirements>,
    ) -> Self {
        self.type_requirements = type_requirements.into_iter().collect();

        self
    }

    /// Replaces the trait applications that refinements refine, in canonical owner order.
    pub fn with_trait_refinements(
        mut self,
        trait_refinements: impl IntoIterator<Item = InterfaceTraitRefinement>,
    ) -> Self {
        self.trait_refinements = trait_refinements.into_iter().collect();

        self
    }

    /// Replaces what the bodies of generic callables need from their arguments, in canonical owner order.
    pub fn with_generic_needs(mut self, generic_needs: impl IntoIterator<Item = InterfaceGenericNeeds>) -> Self {
        self.generic_needs = generic_needs.into_iter().collect();

        self
    }

    /// Replaces source-independent declaration signature, default, and predicate semantics.
    pub fn with_declarations(
        mut self,
        callable_signatures: impl IntoIterator<Item = InterfaceCallableSignature>,
        generic_declarations: impl IntoIterator<Item = InterfaceGenericDeclaration>,
        callable_parameter_defaults: impl IntoIterator<Item = InterfaceCallableParameterDefault>,
        predicate_definitions: impl IntoIterator<Item = InterfacePredicateDefinition>,
    ) -> Self {
        self.callable_signatures = callable_signatures.into_iter().collect();
        self.generic_declarations = generic_declarations.into_iter().collect();
        self.callable_parameter_defaults = callable_parameter_defaults.into_iter().collect();
        self.predicate_definitions = predicate_definitions.into_iter().collect();

        self
    }

    /// Replaces declared type representation contracts in canonical owner order.
    pub fn with_type_representations(
        mut self,
        type_representations: impl IntoIterator<Item = InterfaceTypeRepresentation>,
    ) -> Self {
        self.type_representations = type_representations.into_iter().collect();

        self
    }

    /// Replaces declaration-owned checked types in canonical owner order.
    pub fn with_declared_types(mut self, declared_types: impl IntoIterator<Item = InterfaceDeclaredType>) -> Self {
        self.declared_types = declared_types.into_iter().collect();

        self
    }

    /// Replaces declaration-owned checked templates in canonical owner order.
    pub fn with_templates(
        mut self,
        declaration_templates: impl IntoIterator<Item = InterfaceDeclarationTemplate>,
    ) -> Self {
        self.declaration_templates = declaration_templates.into_iter().collect();

        self
    }

    /// Replaces implementation and coherence semantics.
    pub fn with_implementations(
        mut self,
        implementations: impl IntoIterator<Item = InterfaceImplementationRecord>,
        coherence: impl IntoIterator<Item = InterfaceCoherenceRecord>,
    ) -> Self {
        self.implementations = implementations.into_iter().collect();
        self.coherence = coherence.into_iter().collect();

        self
    }

    /// Replaces target and ABI compatibility semantics.
    pub fn with_target_dependencies(
        mut self,
        target_dependencies: impl IntoIterator<Item = InterfaceTargetPropertyDependency>,
        abi_dependencies: impl IntoIterator<Item = InterfaceAbiDependency>,
    ) -> Self {
        self.target_dependencies = target_dependencies.into_iter().collect();
        self.abi_dependencies = abi_dependencies.into_iter().collect();

        self
    }

    /// Replaces portable runtime compatibility requirements in canonical owner order.
    pub fn with_runtime_requirements(
        mut self,
        runtime_requirements: impl IntoIterator<Item = InterfaceRuntimeRequirement>,
    ) -> Self {
        self.runtime_requirements = runtime_requirements.into_iter().collect();

        self
    }

    /// Replaces optional source provenance excluded from semantic identity.
    pub fn with_provenance(mut self, provenance: impl IntoIterator<Item = InterfaceSourceProvenance>) -> Self {
        self.provenance = provenance.into_iter().collect();

        self
    }

    /// Returns the canonical semantic type table.
    pub fn types(&self) -> &[InterfaceType] {
        &self.types
    }

    /// Returns the canonical constant value table.
    pub fn constant_values(&self) -> &[InterfaceConstantValue] {
        &self.constant_values
    }

    /// Returns the canonical constant term table.
    pub fn constant_terms(&self) -> &[InterfaceConstantTerm] {
        &self.constant_terms
    }

    /// Returns generic constraints in canonical owner and ordinal order.
    pub fn constraints(&self) -> &[InterfaceConstraint] {
        &self.constraints
    }

    /// Returns callable contracts in canonical owner order.
    pub fn callable_contracts(&self) -> &[InterfaceCallableContract] {
        &self.callable_contracts
    }

    /// Returns what callers know about visible bodies, in canonical owner order.
    pub fn call_facts(&self) -> &[InterfaceCallFacts] {
        &self.call_facts
    }

    /// Returns what is true of every value of types, in canonical owner order.
    pub fn type_requirements(&self) -> &[InterfaceTypeRequirements] {
        &self.type_requirements
    }

    /// Returns the trait applications that refinements refine, in canonical owner order.
    pub fn trait_refinements(&self) -> &[InterfaceTraitRefinement] {
        &self.trait_refinements
    }

    /// Returns what the bodies of generic callables need from their arguments, in canonical owner order.
    pub fn generic_needs(&self) -> &[InterfaceGenericNeeds] {
        &self.generic_needs
    }

    /// Returns callable signatures in canonical owner order.
    pub fn callable_signatures(&self) -> &[InterfaceCallableSignature] {
        &self.callable_signatures
    }

    /// Returns generic declarations in canonical owner order.
    pub fn generic_declarations(&self) -> &[InterfaceGenericDeclaration] {
        &self.generic_declarations
    }

    /// Returns callable parameter defaults in canonical parameter order.
    pub fn callable_parameter_defaults(&self) -> &[InterfaceCallableParameterDefault] {
        &self.callable_parameter_defaults
    }

    /// Returns predicate definition states in canonical owner order.
    pub fn predicate_definitions(&self) -> &[InterfacePredicateDefinition] {
        &self.predicate_definitions
    }

    /// Returns declared type representation contracts in canonical owner order.
    pub fn type_representations(&self) -> &[InterfaceTypeRepresentation] {
        &self.type_representations
    }

    /// Returns declaration-owned checked types in canonical owner order.
    pub fn declared_types(&self) -> &[InterfaceDeclaredType] {
        &self.declared_types
    }

    /// Returns declaration-owned template semantics in canonical owner order.
    pub fn declaration_templates(&self) -> &[InterfaceDeclarationTemplate] {
        &self.declaration_templates
    }

    /// Returns public implementation records in canonical order.
    pub fn implementations(&self) -> &[InterfaceImplementationRecord] {
        &self.implementations
    }

    /// Returns coherence records in canonical key order.
    pub fn coherence(&self) -> &[InterfaceCoherenceRecord] {
        &self.coherence
    }

    /// Returns target-property dependencies in canonical record order.
    pub fn target_dependencies(&self) -> &[InterfaceTargetPropertyDependency] {
        &self.target_dependencies
    }

    /// Returns ABI dependencies in canonical symbol order.
    pub fn abi_dependencies(&self) -> &[InterfaceAbiDependency] {
        &self.abi_dependencies
    }

    /// Returns portable runtime compatibility requirements in canonical owner order.
    pub fn runtime_requirements(&self) -> &[InterfaceRuntimeRequirement] {
        &self.runtime_requirements
    }

    /// Returns optional source provenance.
    pub fn provenance(&self) -> &[InterfaceSourceProvenance] {
        &self.provenance
    }

    /// Returns the canonical symbol-record directory.
    pub fn semantic_directory(&self) -> Arc<[InterfaceSemanticRecord]> {
        // References retain Arc-backed external keys so directory ownership stays shallow.
        let constraints = self
            .constraints
            .iter()
            .enumerate()
            .map(|(index, record)| InterfaceSemanticRecord {
                owner: record.owner.clone(),
                kind: InterfaceSemanticRecordKind::GenericConstraint,
                section: crate::InterfaceSectionTag::Contracts,
                record: checked_record(index),
            });

        let callable_contracts =
            self.callable_contracts
                .iter()
                .enumerate()
                .map(|(index, record)| InterfaceSemanticRecord {
                    owner: record.owner.clone(),
                    kind: InterfaceSemanticRecordKind::CallableContracts,
                    section: crate::InterfaceSectionTag::Contracts,
                    record: checked_record(index),
                });

        let call_facts = self
            .call_facts
            .iter()
            .enumerate()
            .map(|(index, record)| InterfaceSemanticRecord {
                owner: record.owner.clone(),
                kind: InterfaceSemanticRecordKind::CallFacts,
                section: crate::InterfaceSectionTag::Contracts,
                record: checked_record(index),
            });

        let type_requirements =
            self.type_requirements
                .iter()
                .enumerate()
                .map(|(index, record)| InterfaceSemanticRecord {
                    owner: record.owner.clone(),
                    kind: InterfaceSemanticRecordKind::TypeRequirements,
                    section: crate::InterfaceSectionTag::Contracts,
                    record: checked_record(index),
                });

        let trait_refinements =
            self.trait_refinements
                .iter()
                .enumerate()
                .map(|(index, record)| InterfaceSemanticRecord {
                    owner: record.owner.clone(),
                    kind: InterfaceSemanticRecordKind::TraitRefinement,
                    section: crate::InterfaceSectionTag::Contracts,
                    record: checked_record(index),
                });

        let generic_needs = self
            .generic_needs
            .iter()
            .enumerate()
            .map(|(index, record)| InterfaceSemanticRecord {
                owner: record.owner.clone(),
                kind: InterfaceSemanticRecordKind::GenericNeeds,
                section: crate::InterfaceSectionTag::Contracts,
                record: checked_record(index),
            });

        let callable_signatures =
            self.callable_signatures
                .iter()
                .enumerate()
                .map(|(index, record)| InterfaceSemanticRecord {
                    owner: record.owner.clone(),
                    kind: InterfaceSemanticRecordKind::CallableSignature,
                    section: crate::InterfaceSectionTag::DeclarationSemantics,
                    record: checked_record(index),
                });

        let generic_declarations =
            self.generic_declarations
                .iter()
                .enumerate()
                .map(|(index, record)| InterfaceSemanticRecord {
                    owner: record.owner.clone(),
                    kind: InterfaceSemanticRecordKind::GenericDeclaration,
                    section: crate::InterfaceSectionTag::DeclarationSemantics,
                    record: checked_record(index),
                });

        let callable_parameter_defaults =
            self.callable_parameter_defaults
                .iter()
                .enumerate()
                .map(|(index, record)| InterfaceSemanticRecord {
                    owner: record.parameter.clone(),
                    kind: InterfaceSemanticRecordKind::CallableParameterDefault,
                    section: crate::InterfaceSectionTag::DeclarationSemantics,
                    record: checked_record(index),
                });

        let predicate_definitions =
            self.predicate_definitions
                .iter()
                .enumerate()
                .map(|(index, record)| InterfaceSemanticRecord {
                    owner: record.signature().owner(),
                    kind: InterfaceSemanticRecordKind::PredicateDefinition,
                    section: crate::InterfaceSectionTag::DeclarationSemantics,
                    record: checked_record(index),
                });

        let type_representations =
            self.type_representations
                .iter()
                .enumerate()
                .map(|(index, record)| InterfaceSemanticRecord {
                    owner: record.subject(),
                    kind: InterfaceSemanticRecordKind::TypeRepresentation,
                    section: crate::InterfaceSectionTag::DeclarationSemantics,
                    record: checked_record(index),
                });

        let declared_types = self
            .declared_types
            .iter()
            .enumerate()
            .map(|(index, record)| InterfaceSemanticRecord {
                owner: record.owner.clone(),
                kind: InterfaceSemanticRecordKind::DeclaredType,
                section: crate::InterfaceSectionTag::DeclarationSemantics,
                record: checked_record(index),
            });

        let declaration_templates =
            self.declaration_templates
                .iter()
                .enumerate()
                .map(|(index, record)| InterfaceSemanticRecord {
                    owner: record.owner().clone(),
                    kind: InterfaceSemanticRecordKind::DeclarationTemplate,
                    section: crate::InterfaceSectionTag::DeclarationTemplates,
                    record: checked_record(index),
                });

        let implementations = self
            .implementations
            .iter()
            .enumerate()
            .map(|(index, record)| InterfaceSemanticRecord {
                owner: record.implementation.clone(),
                kind: InterfaceSemanticRecordKind::Implementation,
                section: crate::InterfaceSectionTag::Implementations,
                record: checked_record(index),
            });

        let targets = self
            .target_dependencies
            .iter()
            .enumerate()
            .map(|(index, record)| InterfaceSemanticRecord {
                owner: record.owner.clone(),
                kind: InterfaceSemanticRecordKind::TargetProperty,
                section: crate::InterfaceSectionTag::TargetDependencies,
                record: checked_record(index),
            });

        let abis = self
            .abi_dependencies
            .iter()
            .enumerate()
            .map(|(index, record)| InterfaceSemanticRecord {
                owner: record.symbol.clone(),
                kind: InterfaceSemanticRecordKind::Abi,
                section: crate::InterfaceSectionTag::TargetDependencies,
                record: checked_record(index),
            });

        let runtime = self
            .runtime_requirements
            .iter()
            .enumerate()
            .map(|(index, record)| InterfaceSemanticRecord {
                owner: record.owner.clone(),
                kind: InterfaceSemanticRecordKind::Runtime,
                section: crate::InterfaceSectionTag::TargetDependencies,
                record: checked_record(index),
            });

        let mut entries: Vec<_> = constraints
            .chain(callable_contracts)
            .chain(call_facts)
            .chain(type_requirements)
            .chain(trait_refinements)
            .chain(generic_needs)
            .chain(callable_signatures)
            .chain(generic_declarations)
            .chain(callable_parameter_defaults)
            .chain(predicate_definitions)
            .chain(declared_types)
            .chain(type_representations)
            .chain(declaration_templates)
            .chain(implementations)
            .chain(targets)
            .chain(abis)
            .chain(runtime)
            .collect();

        entries.sort();

        entries.into()
    }
}

fn checked_record(index: usize) -> u32 {
    match u32::try_from(index) {
        Ok(index) => index,
        Err(_) => unreachable!("validated interface record counts fit the wire representation"),
    }
}
