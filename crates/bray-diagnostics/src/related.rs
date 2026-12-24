use bray_source::SourceSpan;

use crate::DiagnosticArg;
use crate::category::define_diagnostic_categories;

/// Supporting source location involved in one diagnostic.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct DiagnosticRelatedLocation {
    kind: DiagnosticRelatedLocationKind,
    span: SourceSpan,
    args: Vec<DiagnosticArg>,
}

impl DiagnosticRelatedLocation {
    /// Creates a related location with no message arguments.
    pub fn new(kind: DiagnosticRelatedLocationKind, span: SourceSpan) -> Self {
        Self { kind, span, args: Vec::new() }
    }

    /// Adds one typed message argument.
    pub fn with_arg(mut self, arg: DiagnosticArg) -> Self {
        self.args.push(arg);

        self
    }

    /// Returns the stable relationship category.
    pub const fn kind(&self) -> DiagnosticRelatedLocationKind {
        self.kind
    }

    /// Returns the supporting source span.
    pub const fn span(&self) -> SourceSpan {
        self.span
    }

    /// Returns the typed message arguments.
    pub fn args(&self) -> &[DiagnosticArg] {
        &self.args
    }
}

define_diagnostic_categories! {
    /// Stable relationship between a diagnostic and another source location.
    DiagnosticRelatedLocationKind;
    /// The location that established a declaration or contract first.
    FirstDeclaration,
    /// Header of a module that contains a trusted declaration without being trusted.
    OrdinaryModule,
    /// The directive that selected a value before a duplicate directive.
    FirstDirective,
    /// Another declaration that conflicts with the primary source.
    ConflictingDeclaration,
    /// The source that introduced a dependency or requirement.
    RequirementOrigin,
    /// The first of several values that need one type.
    FirstValue,
    /// The expression that established a still-live conflicting borrow.
    BorrowOrigin,
    /// The expression that established storage retained by a dependent value.
    DependencyStorageOrigin,
    /// The input through which a call lends a borrow.
    LentInput,
    /// The `await` after which a task can continue on another thread.
    Suspension,
    /// The implementation of `FiniteIterator` that promises that a cursor ends.
    FiniteIteratorPromise,
    /// The function that says how many elements a cursor has left.
    RemainingCount,
    /// The constant expression of a generic declaration that has no value for the generic arguments of the reported use.
    ConstantWithoutValue,
    /// The place in a generic declaration that needs a value with a fixed size.
    FixedSizeNeeded,
    /// The expression that moved storage before the reported use.
    MoveOrigin,
    /// The place that needs a value that moved out through a raw pointer.
    MovedValueNeeded,
    /// The operation after which a trusted condition no longer counts as established.
    TrustedEvidenceEnd,
    /// The place where a changed value has to satisfy what its type requires again.
    TypeRequirementUse,
    /// The place where a panic or a cancellation would leave a changed value without what its type requires.
    TypeRequirementFailure,
    /// A place that can panic or be cancelled while callers still rely on a condition.
    RequirementFailure,
    /// The earlier dependency selection that conflicts with the primary selection.
    ConflictingDependency,
    /// A stored member that participates in the rejected representation layout.
    RepresentationMember,
    /// A stored member that prevents the containing type from being copied.
    NonCopyableMember,
    /// A declaration or member edge in an inline representation cycle.
    RepresentationCycleLocation,
    /// An earlier pattern that already covers the reported arm or alternative.
    CoveredByPattern,
    /// A source declaration that remains applicable to a failed semantic selection.
    SelectionCandidate,
}

impl DiagnosticRelatedLocationKind {
    /// Returns the stable machine key for this relationship.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::FirstDeclaration => "first_declaration",
            Self::OrdinaryModule => "ordinary_module",
            Self::FirstDirective => "first_directive",
            Self::ConflictingDeclaration => "conflicting_declaration",
            Self::RequirementOrigin => "requirement_origin",
            Self::FirstValue => "first_value",
            Self::BorrowOrigin => "borrow_origin",
            Self::DependencyStorageOrigin => "dependency_storage_origin",
            Self::LentInput => "lent_input",
            Self::Suspension => "suspension",
            Self::FiniteIteratorPromise => "finite_iterator_promise",
            Self::RemainingCount => "remaining_count",
            Self::ConstantWithoutValue => "constant_without_value",
            Self::FixedSizeNeeded => "fixed_size_needed",
            Self::MoveOrigin => "move_origin",
            Self::MovedValueNeeded => "moved_value_needed",
            Self::TrustedEvidenceEnd => "trusted_evidence_end",
            Self::TypeRequirementUse => "type_requirement_use",
            Self::RequirementFailure => "requirement_failure",
            Self::TypeRequirementFailure => "type_requirement_failure",
            Self::ConflictingDependency => "conflicting_dependency",
            Self::RepresentationMember => "representation_member",
            Self::NonCopyableMember => "non_copyable_member",
            Self::RepresentationCycleLocation => "representation_cycle_location",
            Self::CoveredByPattern => "covered_by_pattern",
            Self::SelectionCandidate => "selection_candidate",
        }
    }
}
