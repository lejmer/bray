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

impl<Source> ExecutionVerificationFailure<Source> {
    /// Changes the source representation without discarding the proof's diagnostic context.
    pub fn map_source<T>(self, map: impl FnOnce(Source) -> T) -> ExecutionVerificationFailure<T> {
        ExecutionVerificationFailure {
            source: map(self.source),
            cause: self.cause,
            condition: self.condition,
        }
    }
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

    /// Whether invocations need an entry-precondition proof beyond this unconditional certificate.
    pub const fn has_requirements(&self) -> bool {
        !self.requirements.is_empty()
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
}

/// The exact declared promise required by a proof node.
pub type ExecutionObligation = bray_symbols::CallableExecutionObligation<super::ExecutionClauseId>;
