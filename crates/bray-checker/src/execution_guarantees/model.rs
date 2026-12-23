use bray_source::SourceSpan;

use bray_symbols::ExecutionProperty;

/// Certification failure retaining the source identity and specific known cause.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct ExecutionVerificationFailure<Source> {
    /// Source of the failed operation or dependency.
    pub source: Source,
    /// Why the requested behavior could not be established.
    pub cause: bray_diagnostics::DiagnosticExecutionProofFailure,
    /// The unproven contract with its actual values, resolved only on failure.
    pub condition: Option<std::sync::Arc<bray_diagnostics::DiagnosticContractObligation>>,
}

/// A declaration creates an obligation without certifying its implementation.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct DeclaredExecutionProperty {
    /// The promised behavior.
    pub property: ExecutionProperty,
    /// The property name in the declaration.
    pub source: SourceSpan,
}

/// Execution obligations and their source clauses, before implementation checking.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct ExecutionDeclaration {
    pub(crate) domains: Vec<ExecutionDomain>,
    /// The domains within groups with static guards, which hold only for some types.
    pub(crate) static_domains: Vec<ExecutionDomain>,
    pub(crate) requirements: Vec<bray_declarations::SyntaxAnchor>,
    pub(crate) clauses: Vec<bray_declarations::SyntaxAnchor>,
    pub(crate) write_set: Option<bray_source::SourceSpan>,
}

impl ExecutionDeclaration {
    /// Returns all independent entry domains, including the unguarded domain.
    pub fn domains(&self) -> &[ExecutionDomain] {
        &self.domains
    }

    /// Returns the entry domains within groups with static guards. Each holds where those guards hold.
    pub fn static_domains(&self) -> &[ExecutionDomain] {
        &self.static_domains
    }

    /// Returns where the declaration limits what a call can change.
    pub const fn write_set(&self) -> Option<bray_source::SourceSpan> {
        self.write_set
    }

    /// Returns the common invocation requirements.
    pub fn requirements(&self) -> &[bray_declarations::SyntaxAnchor] {
        &self.requirements
    }

    /// Returns the independent properties declared on this callable.
    pub fn properties(&self) -> &[DeclaredExecutionProperty] {
        self.domains
            .iter()
            .find(|domain| domain.guards.is_empty())
            .map_or(&[], |domain| domain.properties.as_slice())
    }

    /// Returns the exact execution clauses covered by these obligations.
    pub fn clauses(&self) -> &[bray_declarations::SyntaxAnchor] {
        &self.clauses
    }
}

/// Guarantees that apply together under a conjunction of execution-entry guards.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct ExecutionDomain {
    /// Entry guards, including enclosing groups.
    pub guards: Vec<bray_declarations::SyntaxAnchor>,
    /// The groups with static guards that enclose the domain, outermost first.
    pub static_guards: Vec<bray_declarations::SyntaxAnchor>,
    /// Independent execution promises in this group.
    pub properties: Vec<DeclaredExecutionProperty>,
    /// Normal-completion predicates in this group.
    pub postconditions: Vec<bray_declarations::SyntaxAnchor>,
    /// The first `borrows(...)` or `writes(...)` clause or `isolated(...)` postcondition of the group. The declaration
    /// states its unconditional ones.
    pub access_clause: Option<SourceSpan>,
    /// The first `writes(...)` clause of the group.
    pub write_set: Option<SourceSpan>,
}

impl ExecutionDomain {
    /// Returns the innermost `when(...)` group of the domain, or nothing for what holds on every call.
    pub fn group(&self) -> Option<bray_declarations::SyntaxAnchor> {
        self.guards
            .last()
            .into_iter()
            .chain(self.static_guards.last())
            .copied()
            .max_by_key(|group| group.range().start())
    }

    /// Whether the domain promises something to a caller.
    pub fn states_something(&self) -> bool {
        !self.properties.is_empty() || !self.postconditions.is_empty() || self.access_clause.is_some()
    }
}

/// The exact declared promise required by a proof node.
pub type ExecutionObligation = bray_symbols::CallableExecutionObligation<super::ExecutionClauseId>;
