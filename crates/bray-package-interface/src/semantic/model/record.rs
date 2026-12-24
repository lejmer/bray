use std::sync::Arc;

use bray_base::{NonEmptySharedStr, sorted_unique_shared_slice};
use bray_runtime_interface::{ProtectedAsyncFrameId, RuntimeRequirements};

use crate::InterfaceSymbolReference;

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

/// Optional non-semantic source correlation for one interface symbol.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct InterfaceSourceProvenance {
    pub(crate) symbol: InterfaceSymbolReference,
    pub(crate) document: NonEmptySharedStr,
    pub(crate) line: u32,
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
    /// What callers know about a visible body.
    CallFacts,
    /// What is true of every value of a type.
    TypeRequirements,
    /// The trait application that a refinement refines.
    TraitRefinement,
    /// What the body of a generic callable needs from its arguments.
    GenericNeeds,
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
            Self::CallFacts => "call_facts",
            Self::TypeRequirements => "type_requirements",
            Self::TraitRefinement => "trait_refinement",
            Self::GenericNeeds => "generic_needs",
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
    /// Creates source correlation for a named document and a one-based line, or names the rule it breaks.
    pub fn try_new(
        symbol: InterfaceSymbolReference,
        document: impl Into<Arc<str>>,
        line: u32,
    ) -> Result<Self, bray_diagnostics::DiagnosticInterfaceDeclarationRule> {
        use bray_diagnostics::DiagnosticInterfaceDeclarationRule as Rule;

        let document = NonEmptySharedStr::try_new(document).ok_or(Rule::ProvenanceDocumentEmpty)?;

        if line == 0 {
            return Err(Rule::ProvenanceLine);
        }

        Ok(Self { symbol, document, line })
    }

    /// Returns the described symbol.
    pub const fn symbol(&self) -> &InterfaceSymbolReference {
        &self.symbol
    }

    /// Returns the path of the source document in its package.
    pub fn document(&self) -> &str {
        self.document.as_str()
    }

    /// Returns the one-based line of the declaration.
    pub const fn line(&self) -> u32 {
        self.line
    }
}

#[cfg(test)]
mod tests {
    use bray_diagnostics::DiagnosticInterfaceDeclarationRule as Rule;
    use bray_symbols::InterfaceSymbolId;

    use super::InterfaceSourceProvenance;
    use crate::InterfaceSymbolReference;

    #[test]
    fn provenance_names_the_rule_it_breaks() {
        let provenance = |document: &str, line| {
            InterfaceSourceProvenance::try_new(
                InterfaceSymbolReference::Local(InterfaceSymbolId::new(1)),
                document,
                line,
            )
            .map(|_| ())
        };

        assert_eq!(provenance("src/example.bray", 3), Ok(()));
        assert_eq!(provenance("", 1), Err(Rule::ProvenanceDocumentEmpty));
        assert_eq!(provenance("src/example.bray", 0), Err(Rule::ProvenanceLine));
    }
}
