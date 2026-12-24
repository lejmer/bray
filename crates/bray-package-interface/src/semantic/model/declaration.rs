use std::sync::Arc;

use bray_base::shared_slice;
use bray_bound_tree::{CheckedTemplate, CheckedTemplateKind};
use bray_symbols::{
    AnySymbolId, CallFacts, CallableAbi, CallableContractSet, CallableParameterSymbolId, CallableSignatureTemplate,
    CallableSymbolId, CheckedConstraint, DeclaredTypeRepresentation, GenericNeed, GenericOwnerId,
    GenericParameterSymbolId, ImplementationSymbolId, PredicateDefinitionState, PredicateSemanticSummary,
    PredicateSignatureTemplate, SemanticIds, SemanticValue, SymbolIds, SymbolOrdinal, TargetDependency,
    UnevaluatedDefaultTemplate,
};

use super::InterfaceIds;

/// A checked type of one declaration.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, SemanticValue)]
#[semantic(family = Declaration)]
pub struct DeclaredTypeRecord<I: SemanticIds = SymbolIds> {
    pub(crate) owner: I::Symbol<AnySymbolId>,
    pub(crate) ty: I::Ty,
}

/// A `DeclaredTypeRecord` with artifact-local identities.
pub type InterfaceDeclaredType = DeclaredTypeRecord<InterfaceIds>;

/// A `DeclaredTypeRecord` loaded into a compilation.
pub type ImportedDeclaredType = DeclaredTypeRecord;

impl<I: SemanticIds> DeclaredTypeRecord<I> {
    /// Creates the record.
    pub const fn new(owner: I::Symbol<AnySymbolId>, ty: I::Ty) -> Self {
        Self { owner, ty }
    }

    /// Returns the declaration owning this type.
    pub const fn owner(&self) -> &I::Symbol<AnySymbolId> {
        &self.owner
    }

    /// Returns the checked declared type.
    pub const fn ty(&self) -> I::Ty {
        self.ty
    }
}

/// The storage and layout of one declared type in a package interface.
pub type InterfaceTypeRepresentation = DeclaredTypeRepresentation<InterfaceIds>;

/// One callable declaration signature.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, SemanticValue)]
#[semantic(family = Declaration)]
pub struct CallableSignatureRecord<I: SemanticIds = SymbolIds> {
    pub(crate) owner: I::Symbol<CallableSymbolId>,
    pub(crate) signature: CallableSignatureTemplate<I>,
}

/// A `CallableSignatureRecord` with artifact-local identities.
pub type InterfaceCallableSignature = CallableSignatureRecord<InterfaceIds>;

/// A `CallableSignatureRecord` loaded into a compilation.
pub type ImportedCallableSignature = CallableSignatureRecord;

impl<I: SemanticIds> CallableSignatureRecord<I> {
    /// Creates the record.
    pub const fn new(owner: I::Symbol<CallableSymbolId>, signature: CallableSignatureTemplate<I>) -> Self {
        Self { owner, signature }
    }

    /// Returns the callable that owns this signature.
    pub const fn owner(&self) -> &I::Symbol<CallableSymbolId> {
        &self.owner
    }

    /// Returns the source-independent callable signature.
    pub const fn signature(&self) -> &CallableSignatureTemplate<I> {
        &self.signature
    }

    /// Returns how many values a call passes, counting the receiver.
    pub(crate) fn input_count(&self) -> usize {
        self.signature.parameters().len() + usize::from(self.signature.receiver().is_some())
    }
}

/// The generic parameters of one declaration, in declaration order.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, SemanticValue)]
#[semantic(family = Declaration)]
pub struct GenericDeclarationRecord<I: SemanticIds = SymbolIds> {
    pub(crate) owner: I::Symbol<GenericOwnerId>,
    pub(crate) parameters: Arc<[I::Symbol<GenericParameterSymbolId>]>,
}

/// A `GenericDeclarationRecord` with artifact-local identities.
pub type InterfaceGenericDeclaration = GenericDeclarationRecord<InterfaceIds>;

impl<I: SemanticIds> GenericDeclarationRecord<I> {
    /// Creates the record.
    pub fn new(
        owner: I::Symbol<GenericOwnerId>,
        parameters: impl IntoIterator<Item = I::Symbol<GenericParameterSymbolId>>,
    ) -> Self {
        Self { owner, parameters: shared_slice(parameters) }
    }

    /// Returns the declaration that owns the parameters.
    pub const fn owner(&self) -> &I::Symbol<GenericOwnerId> {
        &self.owner
    }

    /// Returns generic parameters in declaration order.
    pub fn parameters(&self) -> &[I::Symbol<GenericParameterSymbolId>] {
        &self.parameters
    }
}

/// Whether one callable parameter has a default.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, SemanticValue)]
#[semantic(family = Declaration)]
pub struct CallableParameterDefaultRecord<I: SemanticIds = SymbolIds> {
    pub(crate) parameter: I::Symbol<CallableParameterSymbolId>,
    pub(crate) is_present: bool,
}

/// A `CallableParameterDefaultRecord` with artifact-local identities.
pub type InterfaceCallableParameterDefault = CallableParameterDefaultRecord<InterfaceIds>;

/// A `CallableParameterDefaultRecord` loaded into a compilation.
pub type ImportedCallableParameterDefault = CallableParameterDefaultRecord;

impl<I: SemanticIds> CallableParameterDefaultRecord<I> {
    /// Creates the record.
    pub const fn new(parameter: I::Symbol<CallableParameterSymbolId>, is_present: bool) -> Self {
        Self { parameter, is_present }
    }

    /// Returns the exact callable parameter.
    pub const fn parameter(&self) -> &I::Symbol<CallableParameterSymbolId> {
        &self.parameter
    }

    /// Returns whether the declaration provides a default template.
    pub const fn is_present(&self) -> bool {
        self.is_present
    }

    /// Returns the source-independent default template.
    pub const fn default(&self) -> UnevaluatedDefaultTemplate {
        if self.is_present {
            UnevaluatedDefaultTemplate::Resolved
        } else {
            UnevaluatedDefaultTemplate::Absent
        }
    }
}

/// One predicate declaration and what is known about its definition.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, SemanticValue)]
#[semantic(family = Declaration)]
pub struct PredicateDefinitionRecord<I: SemanticIds = SymbolIds> {
    pub(crate) signature: PredicateSignatureTemplate<I>,
    pub(crate) state: PredicateDefinitionState<I>,
}

/// A `PredicateDefinitionRecord` with artifact-local identities.
pub type InterfacePredicateDefinition = PredicateDefinitionRecord<InterfaceIds>;

/// A `PredicateDefinitionRecord` loaded into a compilation.
pub type ImportedPredicateDefinition = PredicateDefinitionRecord;

impl<I: SemanticIds> PredicateDefinitionRecord<I> {
    /// Creates the record.
    pub const fn new(signature: PredicateSignatureTemplate<I>, state: PredicateDefinitionState<I>) -> Self {
        Self { signature, state }
    }

    /// Returns the predicate's owner and parameters.
    pub const fn signature(&self) -> &PredicateSignatureTemplate<I> {
        &self.signature
    }

    /// Returns the predicate's definition state.
    pub const fn state(&self) -> &PredicateDefinitionState<I> {
        &self.state
    }
}

/// One generic constraint and its declaration.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, SemanticValue)]
pub struct GenericConstraintRecord<I: SemanticIds = SymbolIds> {
    pub(crate) owner: I::Symbol<GenericOwnerId>,
    pub(crate) constraint: CheckedConstraint<I>,
}

/// A `GenericConstraintRecord` with artifact-local identities.
pub type InterfaceConstraint = GenericConstraintRecord<InterfaceIds>;

/// A `GenericConstraintRecord` loaded into a compilation.
pub type ImportedConstraint = GenericConstraintRecord;

impl<I: SemanticIds> GenericConstraintRecord<I> {
    /// Creates the record.
    pub const fn new(owner: I::Symbol<GenericOwnerId>, constraint: CheckedConstraint<I>) -> Self {
        Self { owner, constraint }
    }

    /// Returns the declaration that owns this constraint.
    pub const fn owner(&self) -> &I::Symbol<GenericOwnerId> {
        &self.owner
    }

    /// Returns the checked constraint.
    pub const fn constraint(&self) -> &CheckedConstraint<I> {
        &self.constraint
    }
}

/// The checked contracts of one callable.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, SemanticValue)]
pub struct CallableContractRecord<I: SemanticIds = SymbolIds> {
    pub(crate) owner: I::Symbol<CallableSymbolId>,
    pub(crate) contract: CallableContractSet<I>,
}

/// A `CallableContractRecord` with artifact-local identities.
pub type InterfaceCallableContract = CallableContractRecord<InterfaceIds>;

/// A `CallableContractRecord` loaded into a compilation.
pub type ImportedCallableContract = CallableContractRecord;

impl<I: SemanticIds> CallableContractRecord<I> {
    /// Creates the record.
    pub const fn new(owner: I::Symbol<CallableSymbolId>, contract: CallableContractSet<I>) -> Self {
        Self { owner, contract }
    }

    /// Returns the callable that owns this contract.
    pub const fn owner(&self) -> &I::Symbol<CallableSymbolId> {
        &self.owner
    }

    /// Returns the checked contract surface.
    pub const fn contract(&self) -> &CallableContractSet<I> {
        &self.contract
    }

    /// Whether execution validation must check this contract against its signature.
    pub(crate) fn has_execution_semantics(&self) -> bool {
        !self.contract.execution_contract().domains.is_empty()
            || !self.contract.execution_contract().conditional.is_empty()
            || self.contract.phase_behaviors().promises_execution()
    }
}

/// What is known about the body of one `const` function, default value or static.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, SemanticValue)]
pub struct CallFactsRecord<I: SemanticIds = SymbolIds> {
    pub(crate) owner: I::Symbol<AnySymbolId>,
    pub(crate) facts: CallFacts<I>,
}

/// A `CallFactsRecord` with artifact-local identities.
pub type InterfaceCallFacts = CallFactsRecord<InterfaceIds>;

/// A `CallFactsRecord` loaded into a compilation.
pub type ImportedCallFacts = CallFactsRecord;

impl<I: SemanticIds> CallFactsRecord<I> {
    /// Creates the record.
    pub const fn new(owner: I::Symbol<AnySymbolId>, facts: CallFacts<I>) -> Self {
        Self { owner, facts }
    }

    /// Returns the function, the provider of the default value or the static.
    pub const fn owner(&self) -> &I::Symbol<AnySymbolId> {
        &self.owner
    }

    /// Returns what holds after a call.
    pub const fn facts(&self) -> &CallFacts<I> {
        &self.facts
    }
}

/// What is true of every value of one type, or of every value whose type implements one trait.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, SemanticValue)]
pub struct TypeRequirementsRecord<I: SemanticIds = SymbolIds> {
    pub(crate) owner: I::Symbol<AnySymbolId>,
    pub(crate) requirements: Arc<[PredicateSemanticSummary<I>]>,
}

/// A `TypeRequirementsRecord` with artifact-local identities.
pub type InterfaceTypeRequirements = TypeRequirementsRecord<InterfaceIds>;

/// A `TypeRequirementsRecord` loaded into a compilation.
pub type ImportedTypeRequirements = TypeRequirementsRecord;

impl<I: SemanticIds> TypeRequirementsRecord<I> {
    /// Creates the record.
    pub fn new(
        owner: I::Symbol<AnySymbolId>,
        requirements: impl IntoIterator<Item = PredicateSemanticSummary<I>>,
    ) -> Self {
        Self { owner, requirements: shared_slice(requirements) }
    }

    /// Returns the type or the trait.
    pub const fn owner(&self) -> &I::Symbol<AnySymbolId> {
        &self.owner
    }

    /// Returns the conditions in source order, over the value as their only argument.
    pub const fn requirements(&self) -> &Arc<[PredicateSemanticSummary<I>]> {
        &self.requirements
    }
}

/// The trait application that one trait refinement refines.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, SemanticValue)]
pub struct TraitRefinementRecord<I: SemanticIds = SymbolIds> {
    pub(crate) owner: I::Symbol<AnySymbolId>,
    pub(crate) application: I::TraitApplication,
}

/// A `TraitRefinementRecord` with artifact-local identities.
pub type InterfaceTraitRefinement = TraitRefinementRecord<InterfaceIds>;

/// A `TraitRefinementRecord` loaded into a compilation.
pub type ImportedTraitRefinement = TraitRefinementRecord;

impl<I: SemanticIds> TraitRefinementRecord<I> {
    /// Creates the record.
    pub const fn new(owner: I::Symbol<AnySymbolId>, application: I::TraitApplication) -> Self {
        Self { owner, application }
    }

    /// Returns the refinement.
    pub const fn owner(&self) -> &I::Symbol<AnySymbolId> {
        &self.owner
    }

    /// Returns the refined application, in terms of the refinement's own parameters.
    pub const fn application(&self) -> &I::TraitApplication {
        &self.application
    }
}

/// What the body of one generic callable needs from its arguments.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, SemanticValue)]
pub struct GenericNeedsRecord<I: SemanticIds = SymbolIds> {
    pub(crate) owner: I::Symbol<CallableSymbolId>,
    pub(crate) needs: Arc<[GenericNeed<I>]>,
}

/// A `GenericNeedsRecord` with artifact-local identities.
pub type InterfaceGenericNeeds = GenericNeedsRecord<InterfaceIds>;

/// A `GenericNeedsRecord` loaded into a compilation.
pub type ImportedGenericNeeds = GenericNeedsRecord;

impl<I: SemanticIds> GenericNeedsRecord<I> {
    /// Creates the record.
    pub fn new(owner: I::Symbol<CallableSymbolId>, needs: impl IntoIterator<Item = GenericNeed<I>>) -> Self {
        Self { owner, needs: shared_slice(needs) }
    }

    /// Returns the callable.
    pub const fn owner(&self) -> &I::Symbol<CallableSymbolId> {
        &self.owner
    }

    /// Returns what the body needs, in source order.
    pub const fn needs(&self) -> &Arc<[GenericNeed<I>]> {
        &self.needs
    }
}

/// One checked template, addressed by its declaration, kind and ordinal.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, SemanticValue)]
#[semantic(family = Template)]
pub struct DeclarationTemplateRecord<I: SemanticIds = SymbolIds> {
    pub(crate) owner: I::Symbol<AnySymbolId>,
    pub(crate) ordinal: SymbolOrdinal,
    pub(crate) template: Arc<CheckedTemplate<I>>,
}

/// A `DeclarationTemplateRecord` with artifact-local identities.
pub type InterfaceDeclarationTemplate = DeclarationTemplateRecord<InterfaceIds>;

/// A `DeclarationTemplateRecord` loaded into a compilation.
pub type ImportedDeclarationTemplate = DeclarationTemplateRecord;

impl<I: SemanticIds> DeclarationTemplateRecord<I> {
    /// Returns the declaration that owns this template.
    pub const fn owner(&self) -> &I::Symbol<AnySymbolId> {
        &self.owner
    }

    /// Returns the stable ordinal within the owner and template category.
    pub const fn ordinal(&self) -> SymbolOrdinal {
        self.ordinal
    }

    /// Assigns a checked template to its declaration.
    pub fn new(owner: I::Symbol<AnySymbolId>, ordinal: SymbolOrdinal, template: CheckedTemplate<I>) -> Self {
        Self { owner, ordinal, template: Arc::new(template) }
    }

    /// Returns the declaration-owned template category.
    pub fn kind(&self) -> CheckedTemplateKind {
        self.template.kind()
    }

    /// Returns the checked template.
    pub fn template(&self) -> &CheckedTemplate<I> {
        &self.template
    }
}

/// One implementation header.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, SemanticValue)]
pub struct ImplementationRecord<I: SemanticIds = SymbolIds> {
    pub(crate) implementation: I::Symbol<ImplementationSymbolId>,
    pub(crate) subject: I::Ty,
    pub(crate) trait_application: Option<I::TraitApplication>,
}

/// A `ImplementationRecord` with artifact-local identities.
pub type InterfaceImplementationRecord = ImplementationRecord<InterfaceIds>;

impl<I: SemanticIds> ImplementationRecord<I> {
    /// Creates the record.
    pub const fn new(
        implementation: I::Symbol<ImplementationSymbolId>,
        subject: I::Ty,
        trait_application: Option<I::TraitApplication>,
    ) -> Self {
        Self { implementation, subject, trait_application }
    }
}

/// Trait implementations that overlap in one subject and trait application.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, SemanticValue)]
pub struct CoherenceRecord<I: SemanticIds = SymbolIds> {
    pub(crate) subject: I::Ty,
    pub(crate) trait_application: I::TraitApplication,
    pub(crate) implementations: Arc<[I::Symbol<ImplementationSymbolId>]>,
}

/// A `CoherenceRecord` with artifact-local identities.
pub type InterfaceCoherenceRecord = CoherenceRecord<InterfaceIds>;

impl<I: SemanticIds> CoherenceRecord<I> {
    /// Creates the record.
    pub fn new(
        subject: I::Ty,
        trait_application: I::TraitApplication,
        implementations: impl IntoIterator<Item = I::Symbol<ImplementationSymbolId>>,
    ) -> Self {
        Self {
            subject,
            trait_application,
            implementations: shared_slice(implementations),
        }
    }
}

/// One target fact that a declaration depends on.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, SemanticValue)]
#[semantic(family = Declaration)]
pub struct TargetPropertyRecord<I: SemanticIds = SymbolIds> {
    pub(crate) owner: I::Symbol<AnySymbolId>,
    pub(crate) dependency: TargetDependency<I>,
}

/// A `TargetPropertyRecord` with artifact-local identities.
pub type InterfaceTargetPropertyDependency = TargetPropertyRecord<InterfaceIds>;

/// A `TargetPropertyRecord` loaded into a compilation.
pub type ImportedTargetProperty = TargetPropertyRecord;

impl<I: SemanticIds> TargetPropertyRecord<I> {
    /// Creates the record.
    pub const fn new(owner: I::Symbol<AnySymbolId>, dependency: TargetDependency<I>) -> Self {
        Self { owner, dependency }
    }

    /// Returns the declaration that consumes this requirement.
    pub const fn owner(&self) -> &I::Symbol<AnySymbolId> {
        &self.owner
    }

    /// Returns the required target fact and value.
    pub const fn dependency(&self) -> &TargetDependency<I> {
        &self.dependency
    }
}

/// One callable ABI requirement exposed through the interface.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, SemanticValue)]
pub struct AbiDependencyRecord<I: SemanticIds = SymbolIds> {
    pub(crate) symbol: I::Symbol<CallableSymbolId>,
    pub(crate) abi: CallableAbi,
}

/// A `AbiDependencyRecord` with artifact-local identities.
pub type InterfaceAbiDependency = AbiDependencyRecord<InterfaceIds>;

/// A `AbiDependencyRecord` loaded into a compilation.
pub type ImportedAbiDependency = AbiDependencyRecord;

impl<I: SemanticIds> AbiDependencyRecord<I> {
    /// Creates the record.
    pub const fn new(symbol: I::Symbol<CallableSymbolId>, abi: CallableAbi) -> Self {
        Self { symbol, abi }
    }

    /// Returns the declaration exposing the ABI dependency.
    pub const fn symbol(&self) -> &I::Symbol<CallableSymbolId> {
        &self.symbol
    }

    /// Returns the required callable ABI.
    pub const fn abi(&self) -> CallableAbi {
        self.abi
    }
}
