/// Package-interface quantity whose supported capacity an export exceeded.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum DiagnosticInterfaceCapacity {
    /// Exported declarations.
    Declarations,
    /// Package dependencies.
    Dependencies,
    /// Nodes of one semantic template.
    SemanticTemplateNodes,
    /// Parameters of one predicate.
    PredicateParameters,
    /// Overload arms of one declaration.
    OverloadArms,
    /// Executable templates of one family.
    ExecutableTemplateFamily,
    /// Executable templates of the interface.
    ExecutableTemplates,
    /// Records of one semantic table.
    SemanticTable(DiagnosticInterfaceSemanticTable),
}

impl DiagnosticInterfaceCapacity {
    /// Returns the stable machine key for this capacity.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Declarations => "declarations",
            Self::Dependencies => "dependencies",
            Self::SemanticTemplateNodes => "semantic_template_node_count",
            Self::PredicateParameters => "predicate_parameter_ordinal",
            Self::OverloadArms => "overload_arm_ordinal",
            Self::ExecutableTemplateFamily => "executable_template_family_size",
            Self::ExecutableTemplates => "executable_template_identity",
            Self::SemanticTable(table) => table.as_str(),
        }
    }
}

/// Semantic table of a package interface.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum DiagnosticInterfaceSemanticTable {
    GenericSubstitution,
    TraitApplication,
    CallableInstance,
    ImplementationInstance,
    DependencyContract,
    Type,
    ConstantValue,
    ConstantTerm,
    Implementation,
    Coherence,
    TargetDependency,
    AbiDependency,
    RuntimeRequirement,
    Provenance,
}

impl DiagnosticInterfaceSemanticTable {
    /// Returns the stable machine key for this table.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::GenericSubstitution => "generic_substitution",
            Self::TraitApplication => "trait_application",
            Self::CallableInstance => "callable_instance",
            Self::ImplementationInstance => "implementation_instance",
            Self::DependencyContract => "dependency_contract",
            Self::Type => "type",
            Self::ConstantValue => "constant_value",
            Self::ConstantTerm => "constant_term",
            Self::Implementation => "implementation",
            Self::Coherence => "coherence",
            Self::TargetDependency => "target_dependency",
            Self::AbiDependency => "abi_dependency",
            Self::RuntimeRequirement => "runtime_requirement",
            Self::Provenance => "provenance",
        }
    }
}

/// Kind of semantic data whose capacity a semantic query exceeded.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum DiagnosticSemanticData {
    /// Resolved expressions.
    BoundExpression,
    /// Resolved declaration bodies.
    BoundUnit,
    /// Callable signatures.
    CallableSignature,
    /// Constant definitions.
    ConstantDefinition,
    /// Constant terms.
    ConstantTerm,
    /// Declaration records.
    DeclarationRecord,
    /// Execution evidence records.
    ExecutionEvidence,
    /// Generic constraints.
    GenericConstraint,
    /// Generic substitutions.
    GenericSubstitution,
    /// Implementations.
    Implementation,
    /// Implementation candidates.
    ImplementationCandidate,
    /// Implementation comparisons.
    ImplementationComparison,
    /// Implementation using clauses.
    ImplementationUsing,
    /// Imported templates.
    ImportedTemplate,
    /// Iteration protocols.
    IterationProtocol,
    /// Iteration sources.
    IterationSource,
    /// Literal values.
    LiteralValue,
    /// Member names.
    MemberName,
    /// Operation selections.
    OperationSelection,
    /// Overload comparisons.
    OverloadComparison,
    /// Runtime defaults.
    RuntimeDefault,
    /// Source anchors.
    SourceAnchor,
    /// Source snapshots.
    SourceSnapshot,
    /// Symbols.
    Symbol,
    /// Symbol keys.
    SymbolKey,
    /// Symbol lookups.
    SymbolQuery,
    /// Syntax nodes.
    Syntax,
    /// Containing modules.
    ContainingModule,
    /// Trait applications.
    TraitApplication,
    /// Types.
    Type,
    /// Lifecycle members.
    LifecycleMember,
    /// Type surfaces.
    TypeSurface,
    /// Diagnostics.
    Diagnostic,
}

impl DiagnosticSemanticData {
    /// Returns the stable machine key for this data kind.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::BoundExpression => "bound_expression",
            Self::BoundUnit => "bound_unit",
            Self::CallableSignature => "callable_signature",
            Self::ConstantDefinition => "constant_definition",
            Self::ConstantTerm => "constant_term",
            Self::DeclarationRecord => "declaration_record",
            Self::ExecutionEvidence => "execution_evidence",
            Self::GenericConstraint => "generic_constraint",
            Self::GenericSubstitution => "generic_substitution",
            Self::Implementation => "implementation",
            Self::ImplementationCandidate => "implementation_candidate",
            Self::ImplementationComparison => "implementation_comparison",
            Self::ImplementationUsing => "implementation_using",
            Self::ImportedTemplate => "imported_template",
            Self::IterationProtocol => "iteration_protocol",
            Self::IterationSource => "iteration_source",
            Self::LiteralValue => "literal_value",
            Self::MemberName => "member_name",
            Self::OperationSelection => "operation_selection",
            Self::OverloadComparison => "overload_comparison",
            Self::RuntimeDefault => "runtime_default",
            Self::SourceAnchor => "source_anchor",
            Self::SourceSnapshot => "source_snapshot",
            Self::Symbol => "symbol",
            Self::SymbolKey => "symbol_key",
            Self::SymbolQuery => "symbol_query",
            Self::Syntax => "syntax",
            Self::ContainingModule => "containing_module",
            Self::TraitApplication => "trait_application",
            Self::Type => "type",
            Self::LifecycleMember => "lifecycle_member",
            Self::TypeSurface => "type_surface",
            Self::Diagnostic => "diagnostic",
        }
    }
}
