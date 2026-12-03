use std::sync::Arc;

use bray_base::{NonEmptySharedStr, sorted_unique_shared_slice};
use bray_runtime_interface::{ProtectedAsyncFrameId, RuntimeRequirements};
use bray_symbols::{CallableAbi, CallableContractSet, CheckedConstraint};

use super::{InterfaceConstantValueId, InterfaceIds, InterfaceTraitApplicationId, InterfaceTypeId};
use crate::InterfaceSymbolReference;

/// One generic constraint attached to an exported declaration.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct InterfaceConstraint {
    pub(crate) owner: InterfaceSymbolReference,
    pub(crate) constraint: CheckedConstraint<InterfaceIds>,
}

impl InterfaceConstraint {
    /// Attaches one checked constraint to its declaration.
    pub const fn new(owner: InterfaceSymbolReference, constraint: CheckedConstraint<InterfaceIds>) -> Self {
        Self { owner, constraint }
    }

    /// Returns the checked constraint.
    pub const fn constraint(&self) -> CheckedConstraint<InterfaceIds> {
        self.constraint
    }
}

/// Checked phase-separated contracts for one callable.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct InterfaceCallableContract {
    pub(crate) owner: InterfaceSymbolReference,
    pub(crate) contract: CallableContractSet<InterfaceIds>,
}

impl InterfaceCallableContract {
    /// Attaches a checked contract surface to its callable.
    pub const fn new(owner: InterfaceSymbolReference, contract: CallableContractSet<InterfaceIds>) -> Self {
        Self { owner, contract }
    }

    /// Whether execution validation must check this contract against its signature and proof graph.
    pub(crate) fn has_execution_semantics(&self) -> bool {
        let execution = self.contract.execution_contract();

        !execution.domains.is_empty()
            || !execution.evidence.is_empty()
            || self.contract.phase_behaviors().promises_execution()
    }

    /// Returns the callable that owns this contract.
    pub const fn owner(&self) -> &InterfaceSymbolReference {
        &self.owner
    }

    /// Returns the checked contract surface.
    pub const fn contract(&self) -> &CallableContractSet<InterfaceIds> {
        &self.contract
    }
}

/// Public implementation surface required by downstream selection.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct InterfaceImplementationRecord {
    pub(crate) implementation: InterfaceSymbolReference,
    pub(crate) subject: InterfaceTypeId,
    pub(crate) trait_application: Option<InterfaceTraitApplicationId>,
}

impl InterfaceImplementationRecord {
    /// Creates one public implementation record.
    pub const fn new(
        implementation: InterfaceSymbolReference,
        subject: InterfaceTypeId,
        trait_application: Option<InterfaceTraitApplicationId>,
    ) -> Self {
        Self {
            implementation,
            subject,
            trait_application,
        }
    }
}

/// Canonical implementation candidates for one coherence key.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct InterfaceCoherenceRecord {
    pub(crate) subject: InterfaceTypeId,
    pub(crate) trait_application: InterfaceTraitApplicationId,
    pub(crate) implementations: Arc<[InterfaceSymbolReference]>,
}

impl InterfaceCoherenceRecord {
    /// Creates one canonical coherence candidate set.
    pub fn new(
        subject: InterfaceTypeId,
        trait_application: InterfaceTraitApplicationId,
        implementations: impl IntoIterator<Item = InterfaceSymbolReference>,
    ) -> Self {
        Self {
            subject,
            trait_application,
            implementations: implementations.into_iter().collect(),
        }
    }
}

/// One target property and exact value required by an exported semantic record.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct InterfaceTargetPropertyDependency {
    pub(crate) owner: InterfaceSymbolReference,
    pub(crate) property: InterfaceSymbolReference,
    pub(crate) value: InterfaceConstantValueId,
}

impl InterfaceTargetPropertyDependency {
    /// Creates one exact target-property requirement.
    pub const fn new(
        owner: InterfaceSymbolReference,
        property: InterfaceSymbolReference,
        value: InterfaceConstantValueId,
    ) -> Self {
        Self {
            owner,
            property,
            value,
        }
    }

    /// Returns the semantic record that consumes this requirement.
    pub const fn owner(&self) -> &InterfaceSymbolReference {
        &self.owner
    }

    /// Returns the required target-property declaration.
    pub const fn property(&self) -> &InterfaceSymbolReference {
        &self.property
    }

    /// Returns the required canonical value.
    pub const fn value(&self) -> InterfaceConstantValueId {
        self.value
    }
}

/// One callable ABI requirement exposed through the interface.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct InterfaceAbiDependency {
    pub(crate) symbol: InterfaceSymbolReference,
    pub(crate) abi: CallableAbi,
}

/// Portable runtime requirements published by one exported callable or support entity.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct InterfaceRuntimeRequirement {
    pub(crate) owner: InterfaceSymbolReference,
    pub(crate) frames: Arc<[ProtectedAsyncFrameId]>,
    pub(crate) requirements: RuntimeRequirements,
}

impl InterfaceRuntimeRequirement {
    /// Creates one owner-correlated portable runtime requirement.
    ///
    /// Interface validation rejects exact runtime identities and private ABI roles.
    pub fn new(
        owner: InterfaceSymbolReference,
        frames: impl IntoIterator<Item = ProtectedAsyncFrameId>,
        requirements: RuntimeRequirements,
    ) -> Self {
        Self {
            owner,
            frames: sorted_unique_shared_slice(frames),
            requirements,
        }
    }

    /// Returns the exported semantic owner.
    pub const fn owner(&self) -> &InterfaceSymbolReference {
        &self.owner
    }

    /// Returns the hidden protected-frame identities in canonical order.
    pub fn frames(&self) -> &[ProtectedAsyncFrameId] {
        &self.frames
    }

    /// Returns target-specific portable runtime compatibility requirements.
    pub const fn requirements(&self) -> &RuntimeRequirements {
        &self.requirements
    }
}

impl InterfaceAbiDependency {
    /// Creates one ABI dependency.
    pub const fn new(symbol: InterfaceSymbolReference, abi: CallableAbi) -> Self {
        Self { symbol, abi }
    }
}

/// Optional non-semantic source correlation for one interface symbol.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct InterfaceSourceProvenance {
    pub(crate) symbol: InterfaceSymbolReference,
    pub(crate) document: NonEmptySharedStr,
    pub(crate) start: u32,
    pub(crate) end: u32,
}

/// Symbol-owned semantic record category addressable through the record directory.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum InterfaceSemanticRecordKind {
    /// Complete source-independent callable signature template.
    CallableSignature,
    /// Ordered generic declaration template.
    GenericDeclaration,
    /// Callable parameter default-template presence.
    CallableParameterDefault,
    /// Validated predicate definition form.
    PredicateDefinition,
    /// Checked type owned by a declaration.
    DeclaredType,
    /// Complete declared type representation contract.
    TypeRepresentation,
    /// Checked generic constraint.
    GenericConstraint,
    /// Complete callable contract set.
    CallableContracts,
    /// Source-independent checked declaration-owned template.
    DeclarationTemplate,
    /// Public implementation subject and applied trait.
    Implementation,
    /// Required target property value.
    TargetProperty,
    /// Required callable ABI.
    Abi,
    /// Required portable runtime ABI and protected-frame compatibility.
    Runtime,
}

impl InterfaceSemanticRecordKind {
    /// Returns the stable machine key for this semantic record category.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::CallableSignature => "callable_signature",
            Self::GenericDeclaration => "generic_declaration",
            Self::CallableParameterDefault => "callable_parameter_default",
            Self::PredicateDefinition => "predicate_definition",
            Self::DeclaredType => "declared_type",
            Self::TypeRepresentation => "type_representation",
            Self::GenericConstraint => "generic_constraint",
            Self::CallableContracts => "callable_contracts",
            Self::DeclarationTemplate => "declaration_template",
            Self::Implementation => "implementation",
            Self::TargetProperty => "target_property",
            Self::Abi => "abi",
            Self::Runtime => "runtime",
        }
    }
}

/// One stable record-directory entry.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct InterfaceSemanticRecord {
    pub(crate) owner: InterfaceSymbolReference,
    pub(crate) kind: InterfaceSemanticRecordKind,
    pub(crate) section: crate::InterfaceSectionTag,
    pub(crate) record: u32,
}

impl InterfaceSemanticRecord {
    /// Returns the exact symbol that owns this record.
    pub const fn owner(&self) -> &InterfaceSymbolReference {
        &self.owner
    }

    /// Returns the stable semantic record category.
    pub const fn kind(&self) -> InterfaceSemanticRecordKind {
        self.kind
    }

    /// Returns the section containing the record payload.
    pub const fn section(&self) -> crate::InterfaceSectionTag {
        self.section
    }

    /// Returns the record index within the category table.
    pub const fn record(&self) -> u32 {
        self.record
    }
}

impl InterfaceSourceProvenance {
    /// Creates optional source correlation when the range is ordered.
    pub fn try_new(
        symbol: InterfaceSymbolReference,
        document: impl Into<Arc<str>>,
        start: u32,
        end: u32,
    ) -> Option<Self> {
        let document = NonEmptySharedStr::try_new(document)?;

        if start > end {
            return None;
        }

        Some(Self {
            symbol,
            document,
            start,
            end,
        })
    }
}
