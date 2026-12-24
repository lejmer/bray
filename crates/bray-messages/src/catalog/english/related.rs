use bray_diagnostics::DiagnosticRelatedLocationKind;

use crate::catalog::{MessageTemplate, MessageTemplatePart};

const FIRST_DECLARATION: &[MessageTemplatePart] = &[MessageTemplatePart::Text("first declared here")];
const FIRST_DIRECTIVE: &[MessageTemplatePart] = &[MessageTemplatePart::Text("first selected here")];
const CONFLICTING_DECLARATION: &[MessageTemplatePart] = &[MessageTemplatePart::Text("conflicting declaration")];
const REQUIREMENT_ORIGIN: &[MessageTemplatePart] = &[MessageTemplatePart::Text("requirement introduced here")];
const FIRST_VALUE: &[MessageTemplatePart] = &[MessageTemplatePart::Text("the first value is here")];
const BORROW_ORIGIN: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "conflicting borrow established here",
)];
const DEPENDENCY_STORAGE_ORIGIN: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "referenced storage borrowed here",
)];
const LENT_INPUT: &[MessageTemplatePart] = &[MessageTemplatePart::Text("the borrow is lent here")];
const SUSPENSION: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "the task can continue on another thread after this `await`",
)];
const FINITE_ITERATOR_PROMISE: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "this implementation promises that the cursor ends",
)];
const REMAINING_COUNT: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "this says how many elements are left",
)];
const CONSTANT_WITHOUT_VALUE: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "the generic declaration computes a constant here that has no value for these arguments",
)];
const FIXED_SIZE_NEEDED: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "the generic declaration needs a value with a fixed size here",
)];
const MOVE_ORIGIN: &[MessageTemplatePart] = &[MessageTemplatePart::Text("storage moved here")];
const MOVED_VALUE_NEEDED: &[MessageTemplatePart] = &[MessageTemplatePart::Text("the value is needed here")];
const TRUSTED_EVIDENCE_END: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "this can make the condition false",
)];
const TYPE_REQUIREMENT_USE: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "the value has to satisfy the requirement here",
)];
const TYPE_REQUIREMENT_FAILURE: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "the value also has to satisfy the requirement if this panics or is cancelled",
)];
const REQUIREMENT_FAILURE: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "the condition also has to hold if this panics or is cancelled",
)];
const CONFLICTING_DEPENDENCY: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "conflicting dependency selected here",
)];
const REPRESENTATION_MEMBER: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "member participating in this representation",
)];
const NON_COPYABLE_MEMBER: &[MessageTemplatePart] = &[MessageTemplatePart::Text("member without a copy contract")];
const REPRESENTATION_CYCLE_LOCATION: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "inline representation cycle continues here",
)];
const COVERED_BY_PATTERN: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "earlier pattern covers this case",
)];
const SELECTION_CANDIDATE: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "applicable candidate declared here",
)];

pub(crate) const fn template(kind: DiagnosticRelatedLocationKind) -> MessageTemplate {
    let parts = match kind {
        DiagnosticRelatedLocationKind::FirstDeclaration => FIRST_DECLARATION,
        DiagnosticRelatedLocationKind::OrdinaryModule => &[MessageTemplatePart::Text(
            "this module isn't declared `trusted`",
        )],
        DiagnosticRelatedLocationKind::FirstDirective => FIRST_DIRECTIVE,
        DiagnosticRelatedLocationKind::ConflictingDeclaration => CONFLICTING_DECLARATION,
        DiagnosticRelatedLocationKind::RequirementOrigin => REQUIREMENT_ORIGIN,
        DiagnosticRelatedLocationKind::FirstValue => FIRST_VALUE,
        DiagnosticRelatedLocationKind::BorrowOrigin => BORROW_ORIGIN,
        DiagnosticRelatedLocationKind::DependencyStorageOrigin => DEPENDENCY_STORAGE_ORIGIN,
        DiagnosticRelatedLocationKind::LentInput => LENT_INPUT,
        DiagnosticRelatedLocationKind::Suspension => SUSPENSION,
        DiagnosticRelatedLocationKind::FiniteIteratorPromise => FINITE_ITERATOR_PROMISE,
        DiagnosticRelatedLocationKind::RemainingCount => REMAINING_COUNT,
        DiagnosticRelatedLocationKind::ConstantWithoutValue => CONSTANT_WITHOUT_VALUE,
        DiagnosticRelatedLocationKind::FixedSizeNeeded => FIXED_SIZE_NEEDED,
        DiagnosticRelatedLocationKind::MoveOrigin => MOVE_ORIGIN,
        DiagnosticRelatedLocationKind::MovedValueNeeded => MOVED_VALUE_NEEDED,
        DiagnosticRelatedLocationKind::TrustedEvidenceEnd => TRUSTED_EVIDENCE_END,
        DiagnosticRelatedLocationKind::TypeRequirementUse => TYPE_REQUIREMENT_USE,
        DiagnosticRelatedLocationKind::RequirementFailure => REQUIREMENT_FAILURE,
        DiagnosticRelatedLocationKind::TypeRequirementFailure => TYPE_REQUIREMENT_FAILURE,
        DiagnosticRelatedLocationKind::ConflictingDependency => CONFLICTING_DEPENDENCY,
        DiagnosticRelatedLocationKind::RepresentationMember => REPRESENTATION_MEMBER,
        DiagnosticRelatedLocationKind::NonCopyableMember => NON_COPYABLE_MEMBER,
        DiagnosticRelatedLocationKind::RepresentationCycleLocation => REPRESENTATION_CYCLE_LOCATION,
        DiagnosticRelatedLocationKind::CoveredByPattern => COVERED_BY_PATTERN,
        DiagnosticRelatedLocationKind::SelectionCandidate => SELECTION_CANDIDATE,
    };

    MessageTemplate::new(parts)
}
