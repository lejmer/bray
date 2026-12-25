use std::collections::BTreeSet;
use std::sync::Arc;

use bray_bound_tree::CheckedTemplate;
use bray_compiler_known::CompilerKnownDeclarationKey;
use bray_symbols::{
    AnySymbolId, CallableInstanceId, CheckedConstraint, ConstantTermId, ConstantValueId, GenericDeclarationTemplate,
    GenericOwnerId, GenericSubstitutionId, GenericSubstitutionShapeError, ImplementationCoherenceEvidence,
    ImplementationInstanceId, ImplementationSubject, ImplementationSymbolId, SemanticValueStore,
    SemanticValueStoreError, SymbolKeyData, TraitApplicationId, TypeId,
};

use crate::{InterfaceSemanticRecordKind, InterfaceSemantics, InterfaceSymbolReference};

use super::InternState;
use crate::semantic::model::{
    ImportedAbiDependency, ImportedCallFacts, ImportedCallableContract, ImportedCallableParameterDefault,
    ImportedCallableSignature, ImportedConstraint, ImportedDeclarationTemplate, ImportedDeclaredType,
    ImportedGenericNeeds, ImportedPredicateDefinition, ImportedTargetProperty, ImportedTraitRefinement,
    ImportedTypeRequirements,
};

/// Resolves artifact-local and dependency symbol references into one compilation snapshot.
pub trait InterfaceSymbolResolver {
    /// Resolves one validated interface symbol reference.
    fn resolve(&self, reference: &InterfaceSymbolReference) -> Option<AnySymbolId>;

    /// Resolves one validated interface symbol reference to its stable semantic identity.
    fn symbol_key(&self, reference: &InterfaceSymbolReference) -> Option<bray_symbols::SymbolKey>;
}

/// Failure while publishing decoded interface semantics into a compilation.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum InterfaceSemanticInternError {
    /// A validated interface reference was not present in the imported symbol maps.
    UnresolvedSymbol(InterfaceSymbolReference),
    /// A resolved symbol had a category incompatible with the semantic record.
    InvalidSymbolKind(InterfaceSymbolReference),
    /// The decoded semantic graph cannot be represented by the current canonical store.
    UnresolvedValueGraph,
    /// A generic substitution's arguments do not match its owner's parameters.
    InvalidSubstitution(GenericSubstitutionShapeError),
    /// Coherence evidence names conflicting implementations under one stable key.
    ConflictingCoherenceParticipant,
    /// The canonical semantic store rejected a decoded value.
    SemanticStore(SemanticValueStoreError),
}

impl From<SemanticValueStoreError> for InterfaceSemanticInternError {
    fn from(error: SemanticValueStoreError) -> Self {
        Self::SemanticStore(error)
    }
}

/// Immutable compilation-local IDs produced from one decoded semantic interface graph.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct ImportedSemantics {
    pub(super) interface_semantics: Arc<InterfaceSemantics>,
    pub(super) types: Arc<[TypeId]>,
    pub(super) constant_values: Arc<[ConstantValueId]>,
    pub(super) constant_terms: Arc<[ConstantTermId]>,
    pub(super) trait_applications: Arc<[TraitApplicationId]>,
    pub(super) substitutions: Arc<[GenericSubstitutionId]>,
    pub(super) implementation_instances: Arc<[ImplementationInstanceId]>,
    pub(super) callable_instances: Arc<[CallableInstanceId]>,
    pub(super) callable_signatures: Arc<[ImportedCallableSignature]>,
    pub(super) generic_declarations: Arc<[ImportedGenericDeclaration]>,
    pub(super) callable_parameter_defaults: Arc<[ImportedCallableParameterDefault]>,
    pub(super) predicate_definitions: Arc<[ImportedPredicateDefinition]>,
    pub(super) declared_types: Arc<[ImportedDeclaredType]>,
    pub(super) type_representations: Arc<[bray_symbols::DeclaredTypeRepresentation]>,
    pub(super) declaration_templates: Arc<[ImportedDeclarationTemplate]>,
    pub(super) constraints: Arc<[ImportedConstraint]>,
    pub(super) callable_contracts: Arc<[ImportedCallableContract]>,
    pub(super) call_facts: Arc<[ImportedCallFacts]>,
    pub(super) type_requirements: Arc<[ImportedTypeRequirements]>,
    pub(super) trait_refinements: Arc<[ImportedTraitRefinement]>,
    pub(super) generic_needs: Arc<[ImportedGenericNeeds]>,
    pub(super) implementations: Arc<[ImportedImplementation]>,
    pub(super) coherence: Arc<[ImplementationCoherenceEvidence]>,
    pub(super) target_dependencies: Arc<[ImportedTargetProperty]>,
    pub(super) abi_dependencies: Arc<[ImportedAbiDependency]>,
    pub(super) runtime_requirements: Arc<[ImportedRuntimeRequirement]>,
}

/// One exact imported symbol-owned semantic record.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub enum ImportedSemanticRecord {
    /// One callable signature template.
    CallableSignature(ImportedCallableSignature),
    /// One generic declaration template.
    GenericDeclaration(ImportedGenericDeclaration),
    /// One callable parameter default template.
    CallableParameterDefault(ImportedCallableParameterDefault),
    /// One predicate definition state.
    PredicateDefinition(ImportedPredicateDefinition),
    /// One declaration-owned checked type.
    DeclaredType(ImportedDeclaredType),
    /// One declared type representation contract.
    TypeRepresentation(bray_symbols::DeclaredTypeRepresentation),
    /// One checked generic constraint.
    GenericConstraint(ImportedConstraint),
    /// One complete callable contract set.
    CallableContracts(ImportedCallableContract),
    /// What callers know about one visible body.
    CallFacts(ImportedCallFacts),
    /// What is true of every value of one type.
    TypeRequirements(ImportedTypeRequirements),
    /// The trait application that one refinement refines.
    TraitRefinement(ImportedTraitRefinement),
    /// What the body of one generic callable needs from its arguments.
    GenericNeeds(ImportedGenericNeeds),
    /// One source-independent checked declaration-owned template.
    DeclarationTemplate(ImportedDeclarationTemplate),
    /// One public implementation surface.
    Implementation(ImportedImplementation),
    /// One required target property value.
    TargetProperty(bray_symbols::TargetDependency),
    /// One required callable ABI.
    Abi(ImportedAbiDependency),
    /// One required private runtime ABI surface.
    Runtime(ImportedRuntimeRequirement),
}

impl ImportedSemanticRecord {
    /// Returns the stable semantic record category retained by this imported value.
    pub const fn kind(&self) -> crate::InterfaceSemanticRecordKind {
        use crate::InterfaceSemanticRecordKind as Kind;

        match self {
            Self::CallableSignature(_) => Kind::CallableSignature,
            Self::GenericDeclaration(_) => Kind::GenericDeclaration,
            Self::CallableParameterDefault(_) => Kind::CallableParameterDefault,
            Self::PredicateDefinition(_) => Kind::PredicateDefinition,
            Self::DeclaredType(_) => Kind::DeclaredType,
            Self::TypeRepresentation(_) => Kind::TypeRepresentation,
            Self::GenericConstraint(_) => Kind::GenericConstraint,
            Self::CallableContracts(_) => Kind::CallableContracts,
            Self::CallFacts(_) => Kind::CallFacts,
            Self::TypeRequirements(_) => Kind::TypeRequirements,
            Self::TraitRefinement(_) => Kind::TraitRefinement,
            Self::GenericNeeds(_) => Kind::GenericNeeds,
            Self::DeclarationTemplate(_) => Kind::DeclarationTemplate,
            Self::Implementation(_) => Kind::Implementation,
            Self::TargetProperty(_) => Kind::TargetProperty,
            Self::Abi(_) => Kind::Abi,
            Self::Runtime(_) => Kind::Runtime,
        }
    }
}

/// One imported generic declaration template and its exact owner.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct ImportedGenericDeclaration {
    pub(super) owner: GenericOwnerId,
    pub(super) declaration: GenericDeclarationTemplate,
}

impl ImportedGenericDeclaration {
    /// Returns the generic declaration that owns this template.
    pub const fn owner(&self) -> GenericOwnerId {
        self.owner
    }

    /// Returns the source-independent generic declaration template.
    pub const fn declaration(&self) -> &GenericDeclarationTemplate {
        &self.declaration
    }
}

/// One imported implementation surface.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct ImportedImplementation {
    pub(super) implementation: ImplementationSymbolId,
    pub(super) subject: ImplementationSubject,
    pub(super) trait_application: Option<TraitApplicationId>,
    pub(super) coherence: Option<ImplementationCoherenceEvidence>,
    pub(super) constraints: Arc<[CheckedConstraint]>,
    pub(super) target_dependencies: Arc<[bray_symbols::TargetDependency]>,
}

impl ImportedImplementation {
    /// Returns the implementation declaration.
    pub const fn implementation(&self) -> ImplementationSymbolId {
        self.implementation
    }

    /// Returns the implemented subject type.
    pub const fn subject(&self) -> ImplementationSubject {
        self.subject
    }

    /// Returns the implemented trait application for trait implementations.
    pub const fn trait_application(&self) -> Option<TraitApplicationId> {
        self.trait_application
    }

    /// Returns the exported coherence set containing this trait implementation.
    pub const fn coherence(&self) -> Option<&ImplementationCoherenceEvidence> {
        self.coherence.as_ref()
    }

    /// Returns the implementation's checked generic constraints.
    pub fn constraints(&self) -> &[CheckedConstraint] {
        &self.constraints
    }

    /// Returns the target semantics required by this implementation header.
    pub fn target_dependencies(&self) -> &[bray_symbols::TargetDependency] {
        &self.target_dependencies
    }
}

/// One imported runtime requirement and its exact semantic owner.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct ImportedRuntimeRequirement {
    pub(super) owner: AnySymbolId,
    pub(super) frames: Arc<[bray_runtime_interface::ProtectedAsyncFrameId]>,
    pub(super) requirements: bray_runtime_interface::RuntimeRequirements,
}

impl ImportedRuntimeRequirement {
    /// Returns the semantic declaration or support entity that owns this requirement.
    pub const fn owner(&self) -> AnySymbolId {
        self.owner
    }

    /// Returns the hidden protected-frame identities in canonical order.
    pub fn frames(&self) -> &[bray_runtime_interface::ProtectedAsyncFrameId] {
        &self.frames
    }

    /// Returns target-specific private runtime requirements.
    pub const fn requirements(&self) -> &bray_runtime_interface::RuntimeRequirements {
        &self.requirements
    }
}

impl ImportedSemantics {
    /// Resolves one separately stored checked template against this imported semantic graph.
    pub fn intern_checked_template(
        &self,
        template: &crate::InterfaceCheckedTemplate,
        symbols: &impl InterfaceSymbolResolver,
        store: &SemanticValueStore,
    ) -> Result<CheckedTemplate, InterfaceSemanticInternError> {
        InternState::from_imported(self, store).convert_template(template, symbols)
    }

    /// Validates one separately stored checked template against this imported semantic graph.
    pub fn validate_checked_template(
        &self,
        surface: &crate::PackageInterfaceSurface,
        template: &crate::InterfaceCheckedTemplate,
        limits: crate::InterfaceValidationLimits,
    ) -> Result<(), crate::InterfaceValidationError> {
        self.interface_semantics.validate_checked_template(surface, template, limits)
    }

    /// Returns the exact semantics selected by symbol owner and category.
    pub fn symbol_semantics(
        &self,
        owner: AnySymbolId,
        kind: InterfaceSemanticRecordKind,
    ) -> Vec<ImportedSemanticRecord> {
        // Exact results own shallow Arc-backed record views independently of the shared graph.
        match kind {
            InterfaceSemanticRecordKind::CallableSignature => self
                .callable_signatures
                .iter()
                .filter(|record| record.owner().into_any() == owner)
                .cloned()
                .map(ImportedSemanticRecord::CallableSignature)
                .collect(),
            InterfaceSemanticRecordKind::GenericDeclaration => self
                .generic_declarations
                .iter()
                .filter(|record| record.owner().symbol() == owner)
                .cloned()
                .map(ImportedSemanticRecord::GenericDeclaration)
                .collect(),
            InterfaceSemanticRecordKind::CallableParameterDefault => self
                .callable_parameter_defaults
                .iter()
                .filter(|record| AnySymbolId::from(*record.parameter()) == owner)
                .cloned()
                .map(ImportedSemanticRecord::CallableParameterDefault)
                .collect(),
            InterfaceSemanticRecordKind::PredicateDefinition => self
                .predicate_definitions
                .iter()
                .filter(|record| record.signature().owner().into_any() == owner)
                .cloned()
                .map(ImportedSemanticRecord::PredicateDefinition)
                .collect(),
            InterfaceSemanticRecordKind::DeclaredType => self
                .declared_types
                .iter()
                .filter(|record| *record.owner() == owner)
                .cloned()
                .map(ImportedSemanticRecord::DeclaredType)
                .collect(),
            InterfaceSemanticRecordKind::TypeRepresentation => self
                .type_representations
                .iter()
                .filter(|record| record.subject().into_any() == owner)
                .cloned()
                .map(ImportedSemanticRecord::TypeRepresentation)
                .collect(),
            InterfaceSemanticRecordKind::GenericConstraint => self
                .constraints
                .iter()
                .filter(|record| record.owner().symbol() == owner)
                .cloned()
                .map(ImportedSemanticRecord::GenericConstraint)
                .collect(),
            InterfaceSemanticRecordKind::CallableContracts => self
                .callable_contracts
                .iter()
                .filter(|record| record.owner().into_any() == owner)
                .cloned()
                .map(ImportedSemanticRecord::CallableContracts)
                .collect(),
            InterfaceSemanticRecordKind::CallFacts => self
                .call_facts
                .iter()
                .filter(|record| *record.owner() == owner)
                .cloned()
                .map(ImportedSemanticRecord::CallFacts)
                .collect(),
            InterfaceSemanticRecordKind::TypeRequirements => self
                .type_requirements
                .iter()
                .filter(|record| *record.owner() == owner)
                .cloned()
                .map(ImportedSemanticRecord::TypeRequirements)
                .collect(),
            InterfaceSemanticRecordKind::TraitRefinement => self
                .trait_refinements
                .iter()
                .filter(|record| *record.owner() == owner)
                .cloned()
                .map(ImportedSemanticRecord::TraitRefinement)
                .collect(),
            InterfaceSemanticRecordKind::GenericNeeds => self
                .generic_needs
                .iter()
                .filter(|record| record.owner().into_any() == owner)
                .cloned()
                .map(ImportedSemanticRecord::GenericNeeds)
                .collect(),
            InterfaceSemanticRecordKind::DeclarationTemplate => self
                .declaration_templates
                .iter()
                .filter(|record| *record.owner() == owner)
                .cloned()
                .map(ImportedSemanticRecord::DeclarationTemplate)
                .collect(),
            InterfaceSemanticRecordKind::Implementation => self
                .implementations
                .iter()
                .filter(|record| record.implementation().into_any() == owner)
                .cloned()
                .map(ImportedSemanticRecord::Implementation)
                .collect(),
            InterfaceSemanticRecordKind::TargetProperty => self
                .target_dependencies
                .iter()
                .filter(|record| *record.owner() == owner)
                .map(|record| *record.dependency())
                .map(ImportedSemanticRecord::TargetProperty)
                .collect(),
            InterfaceSemanticRecordKind::Abi => self
                .abi_dependencies
                .iter()
                .filter(|record| record.symbol().into_any() == owner)
                .cloned()
                .map(ImportedSemanticRecord::Abi)
                .collect(),
            InterfaceSemanticRecordKind::Runtime => self
                .runtime_requirements
                .iter()
                .filter(|record| record.owner() == owner)
                .cloned()
                .map(ImportedSemanticRecord::Runtime)
                .collect(),
        }
    }

    /// Returns canonical semantic types in interface table order.
    pub fn types(&self) -> &[TypeId] {
        &self.types
    }

    /// Returns canonical constant values in interface table order.
    pub fn constant_values(&self) -> &[ConstantValueId] {
        &self.constant_values
    }

    /// Returns the durable constant values corresponding to the imported IDs.
    pub(crate) fn interface_constant_values(&self) -> &[crate::InterfaceConstantValue] {
        self.interface_semantics.constant_values()
    }

    /// Returns canonical assembly elements for a tuple or the language unit type.
    pub(crate) fn assembly_value_element_types(&self, ty: TypeId) -> Option<Vec<TypeId>> {
        let elements = match self.interface_type(ty)? {
            crate::InterfaceType::Tuple(elements) => elements,
            crate::InterfaceType::Named {
                definition: crate::InterfaceSymbolReference::CompilerKnown(reference),
                ..
            } if matches!(
                reference.key().data(),
                SymbolKeyData::CompilerKnownDeclaration { key, .. }
                    if CompilerKnownDeclarationKey::try_new("Unit").as_ref() == Some(key)
            ) =>
            {
                return Some(Vec::new());
            }
            _ => return None,
        };

        self.resolve_interface_types(elements)
    }

    /// Returns the exact element types when `ty` is a structural tuple.
    pub(crate) fn tuple_element_types(&self, ty: TypeId) -> Option<Vec<TypeId>> {
        let crate::InterfaceType::Tuple(elements) = self.interface_type(ty)? else {
            return None;
        };

        self.resolve_interface_types(elements)
    }

    /// Returns the contained type when `ty` is structurally nullable.
    pub(crate) fn nullable_element_type(&self, ty: TypeId) -> Option<TypeId> {
        let crate::InterfaceType::Nullable(element) = self.interface_type(ty)? else {
            return None;
        };

        self.types.get(element.to_index()?).copied()
    }

    /// Returns whether `ty` names one exact compiler-known declaration.
    pub(crate) fn is_compiler_known_type(&self, ty: TypeId, expected: &CompilerKnownDeclarationKey) -> bool {
        let Some(crate::InterfaceType::Named {
            definition: crate::InterfaceSymbolReference::CompilerKnown(reference),
            ..
        }) = self.interface_type(ty)
        else {
            return false;
        };

        matches!(
            reference.key().data(),
            SymbolKeyData::CompilerKnownDeclaration { key, .. }
                if key == expected
        )
    }

    pub(crate) fn compiler_known_type_argument(
        &self,
        ty: TypeId,
        expected: &CompilerKnownDeclarationKey,
    ) -> Option<TypeId> {
        let crate::InterfaceType::Named { definition, substitution } = self.interface_type(ty)? else {
            return None;
        };

        let crate::InterfaceSymbolReference::CompilerKnown(reference) = definition else {
            return None;
        };

        if !matches!(
            reference.key().data(),
            SymbolKeyData::CompilerKnownDeclaration { key, .. } if key == expected
        ) {
            return None;
        }

        let substitution = self.interface_semantics.substitutions.get(substitution.to_index()?)?;

        if substitution.owner() != *definition {
            return None;
        }

        let [binding] = substitution.bindings() else {
            return None;
        };

        let crate::InterfaceGenericArgument::Type(argument) = binding.argument() else {
            return None;
        };

        self.types.get(argument.to_index()?).copied()
    }

    pub(crate) fn borrow_target(&self, ty: TypeId, expected: bray_symbols::BorrowKind) -> Option<TypeId> {
        let crate::InterfaceType::Borrow { kind, target } = self.interface_type(ty)? else {
            return None;
        };

        if *kind != expected {
            return None;
        }

        self.types.get(target.to_index()?).copied()
    }

    fn interface_type(&self, ty: TypeId) -> Option<&crate::InterfaceType> {
        let slot = self.types.iter().position(|candidate| *candidate == ty)?;

        self.interface_semantics.types().get(slot)
    }

    fn resolve_interface_types(&self, types: &[crate::InterfaceTypeId]) -> Option<Vec<TypeId>> {
        types.iter().map(|ty| self.types.get(ty.to_index()?).copied()).collect()
    }

    /// Returns canonical open constant terms in interface table order.
    pub fn constant_terms(&self) -> &[ConstantTermId] {
        &self.constant_terms
    }

    /// Returns canonical trait applications in interface table order.
    pub fn trait_applications(&self) -> &[TraitApplicationId] {
        &self.trait_applications
    }

    /// Returns canonical generic substitutions in interface table order.
    pub fn substitutions(&self) -> &[GenericSubstitutionId] {
        &self.substitutions
    }

    /// Returns canonical implementation instances in interface table order.
    pub fn implementation_instances(&self) -> &[ImplementationInstanceId] {
        &self.implementation_instances
    }

    /// Returns canonical callable instances in interface table order.
    pub fn callable_instances(&self) -> &[CallableInstanceId] {
        &self.callable_instances
    }

    /// Returns imported callable signatures in interface order.
    pub fn callable_signatures(&self) -> &[ImportedCallableSignature] {
        &self.callable_signatures
    }

    /// Returns imported generic declaration templates in interface order.
    pub fn generic_declarations(&self) -> &[ImportedGenericDeclaration] {
        &self.generic_declarations
    }

    /// Returns imported callable parameter defaults in interface order.
    pub fn callable_parameter_defaults(&self) -> &[ImportedCallableParameterDefault] {
        &self.callable_parameter_defaults
    }

    /// Returns imported predicate definition states in interface order.
    pub fn predicate_definitions(&self) -> &[ImportedPredicateDefinition] {
        &self.predicate_definitions
    }

    /// Returns imported declaration-owned checked types in interface order.
    pub fn declared_types(&self) -> &[ImportedDeclaredType] {
        &self.declared_types
    }

    /// Returns imported declared type representation contracts in interface order.
    pub fn type_representations(&self) -> &[bray_symbols::DeclaredTypeRepresentation] {
        &self.type_representations
    }

    /// Returns imported declaration-owned templates in canonical interface order.
    pub fn declaration_templates(&self) -> &[ImportedDeclarationTemplate] {
        &self.declaration_templates
    }

    /// Returns imported constraints in interface order.
    pub fn constraints(&self) -> &[ImportedConstraint] {
        &self.constraints
    }

    /// Returns imported callable contracts in interface order.
    pub fn callable_contracts(&self) -> &[ImportedCallableContract] {
        &self.callable_contracts
    }

    /// Returns what callers know about imported visible bodies, in interface order.
    pub fn call_facts(&self) -> &[ImportedCallFacts] {
        &self.call_facts
    }

    /// Returns what is true of every value of imported types, in interface order.
    pub fn type_requirements(&self) -> &[ImportedTypeRequirements] {
        &self.type_requirements
    }

    /// Returns the trait applications that imported refinements refine, in interface order.
    pub fn trait_refinements(&self) -> &[ImportedTraitRefinement] {
        &self.trait_refinements
    }

    /// Returns what the bodies of imported generic callables need from their arguments, in interface order.
    pub fn generic_needs(&self) -> &[ImportedGenericNeeds] {
        &self.generic_needs
    }

    /// Returns imported implementation surfaces in canonical order.
    pub fn implementations(&self) -> &[ImportedImplementation] {
        &self.implementations
    }

    /// Returns imported coherence semantics in canonical order.
    pub fn coherence(&self) -> &[ImplementationCoherenceEvidence] {
        &self.coherence
    }

    /// Returns imported target-property dependencies in canonical order.
    pub fn target_dependencies(&self) -> &[ImportedTargetProperty] {
        &self.target_dependencies
    }

    /// Returns imported ABI dependencies in canonical order.
    pub fn abi_dependencies(&self) -> &[ImportedAbiDependency] {
        &self.abi_dependencies
    }

    /// Returns imported private runtime requirements in canonical owner order.
    pub fn runtime_requirements(&self) -> &[ImportedRuntimeRequirement] {
        &self.runtime_requirements
    }
}

impl InterfaceSemantics {
    /// Returns whether a generic instance in this graph states what satisfies its trait constraints.
    pub fn states_choices(&self) -> bool {
        self.substitutions.iter().any(|substitution| !substitution.choices().is_empty())
    }

    /// Resolves and validates this complete semantic graph into canonical semantic values. A generic
    /// instance keeps the implementations that it states for its trait constraints, except those that are
    /// `participating` in the package that reads it, because that package selects them anyway.
    pub fn intern(
        &self,
        store: &SemanticValueStore,
        symbols: &impl InterfaceSymbolResolver,
        participating: &BTreeSet<ImplementationSymbolId>,
    ) -> Result<ImportedSemantics, InterfaceSemanticInternError> {
        let mut state = InternState::new(self, store);

        while state.has_pending() {
            let before = state.resolved_count();

            state.intern_pass(self, store, symbols, participating)?;

            if state.resolved_count() == before {
                return Err(InterfaceSemanticInternError::UnresolvedValueGraph);
            }
        }

        state.finish(self, symbols)
    }
}
