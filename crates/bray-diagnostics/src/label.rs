use bray_source::SourceSpan;

use crate::argument::DiagnosticArg;
use crate::category::define_diagnostic_categories;

/// Source label attached to a diagnostic.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct DiagnosticLabel {
    kind: DiagnosticLabelKind,
    style: DiagnosticLabelStyle,
    span: SourceSpan,
    args: Vec<DiagnosticArg>,
}

impl DiagnosticLabel {
    /// Creates a source label with no message arguments.
    pub fn new(kind: DiagnosticLabelKind, style: DiagnosticLabelStyle, span: SourceSpan) -> Self {
        Self { kind, style, span, args: Vec::new() }
    }

    /// Creates a primary source label.
    pub fn primary(kind: DiagnosticLabelKind, span: SourceSpan) -> Self {
        Self::new(kind, DiagnosticLabelStyle::Primary, span)
    }

    /// Creates a secondary source label.
    pub fn secondary(kind: DiagnosticLabelKind, span: SourceSpan) -> Self {
        Self::new(kind, DiagnosticLabelStyle::Secondary, span)
    }

    /// Adds one typed argument to the label.
    pub fn with_arg(mut self, arg: DiagnosticArg) -> Self {
        self.args.push(arg);

        self
    }

    /// Returns the stable label category.
    pub const fn kind(&self) -> DiagnosticLabelKind {
        self.kind
    }

    /// Returns whether this is a primary or secondary label.
    pub const fn style(&self) -> DiagnosticLabelStyle {
        self.style
    }

    /// Returns the labeled source span.
    pub const fn span(&self) -> SourceSpan {
        self.span
    }

    /// Returns the typed label arguments.
    pub fn args(&self) -> &[DiagnosticArg] {
        &self.args
    }
}

define_diagnostic_categories! {
    /// Stable category for a diagnostic source label.
    DiagnosticLabelKind;
    /// The checked condition cannot be encoded for an imported consumer.
    ContractConditionNotPortable,
    /// A declared contract which has not been certified.
    ContractNotVerified,
    /// The exact operation, dependency or resource limit blocking certification.
    ExecutionProofFailure,
    /// The specific contract condition that the proof could not establish.
    UnprovenContractCondition,
    /// Label for a character that the lexer cannot accept.
    InvalidCharacter,
    /// Label for a byte order mark after the start of the source.
    MisplacedBom,
    /// Label for a lone carriage return outside a block comment.
    LoneCarriageReturn,
    /// Label for non-ASCII identifier text.
    NonAsciiIdentifier,
    /// Label for invalid identifier text.
    InvalidIdentifier,
    /// Label for invalid operator or punctuation text.
    InvalidOperatorOrPunctuation,
    /// Label for a malformed literal spelling.
    MalformedLiteral,
    /// Label for a numeric suffix that is not accepted.
    InvalidNumericSuffix,
    /// Label for a `*` that directly follows a `.*` token.
    StarAfterTargetSelection,
    /// Label for the start of an unterminated character literal.
    UnterminatedCharacterLiteralStart,
    /// Label for the start of an unterminated string literal.
    UnterminatedStringLiteralStart,
    /// Label for an unknown escape sequence.
    UnknownEscape,
    /// Label for an invalid Unicode escape sequence.
    InvalidUnicodeEscape,
    /// Label for the start of a block comment that was not terminated.
    UnterminatedBlockCommentStart,
    /// Label for a missing token insertion point.
    ExpectedTokenInsertionPoint,
    /// Label for source text where an expression was expected.
    ExpectedExpression,
    /// Label for syntax that exceeds the supported nesting depth.
    NestingLimitExceeded,
    /// Label for source text that does not fit the syntax at its position.
    UnexpectedToken,
    /// Label for an end-of-file position reached before syntax was complete.
    UnexpectedEof,
    /// Label for a name reference rejected during binding.
    NameReference,
    /// Label for a name definition that conflicts with an existing definition.
    NameDefinition,
    /// Label for an alternative pattern with incoherent bindings.
    AlternativePattern,
    /// Label for a pattern occurrence rejected by semantic pattern checking.
    PatternFailure,
    /// Label for a match expression whose cases do not cover the subject domain.
    MatchCoverage,
    /// Label for a callable ABI directive rejected during binding.
    CallableAbiDirective,
    /// Label for a malformed directive argument.
    DirectiveArgument,
    /// Label for a generic application or argument rejected during binding.
    GenericApplication,
    /// Label for a panic expression's message arguments.
    PanicArguments,
    /// A name that stands for the values from before a call.
    EarlierValue,
    /// `self` as a member of a path.
    SelfMember,
    /// A `yield`, `break` or `continue` without a target.
    ControlTransferWithoutTarget,
    /// A binary operator inside the operand of a unary operator.
    CoveredOperator,
    /// A variable or parameter that nothing reads.
    UnreadVariable,
    /// A store whose value nothing reads.
    UnreadStore,
    /// Label for a module export rejected during binding.
    ModuleExport,
    /// Label for an expression whose actual type conflicts with its expected type.
    IncompatibleExpressionType,
    /// Label for a value whose type differs from the type of an earlier value.
    DifferentValueType,
    /// A borrow of a part of a packed value.
    MisalignedPackedBorrow,
    /// A place in a default value where an earlier by-value argument can change.
    ArgumentChange,
    /// A place where generic code gets a function.
    HiddenCallableStore,
    /// A result through which a static can change.
    ChangeableStaticResult,
    /// A result through which storage outside the program can change.
    ExternalStorageResult,
    /// Label for an expression whose semantic selection has no unique visible candidate.
    SelectionFailure,
    /// Label for a trait member fulfillment rejected by conformance checking.
    TraitFulfillment,
    /// Label for an expression without enough type constraints.
    UnconstrainedExpression,
    /// Label for a standalone expression whose result is ignored.
    IgnoredExpressionResult,
    /// Label for a half-open range whose bound type is not an integer type.
    InvalidRangeElementType,
    /// Label for a repeated array whose element type has no copy contract.
    RepeatedArrayElement,
    /// Label for an expression rejected during compile-time evaluation.
    InvalidConstantExpression,
    /// Label for a layout, tag, or copy declaration rejected during representation checking.
    InvalidTypeRepresentationContract,
    /// Label for a propagation operator without a compatible enclosing boundary.
    IncompatiblePropagationBoundary,
    /// Label for a fixed-array generator whose output length is not provable.
    UnprovenArrayGeneratorCardinality,
    /// Label for a requirement rejected by the selected compilation target.
    UnsupportedTargetRequirement,
    /// Label for the unit whose refinement analysis exceeds a configured capacity.
    /// This declaration or expression exceeds a compiler representation limit.
    CompilerCapacityExceeded,
    /// A condition that depends on itself.
    RecursiveCondition,
    /// The part of a type that contains a larger version of the type.
    GrowingType,
    /// The part of a type that leads to a `total` function value that takes the type.
    SelfTakingTotalFunction,
    /// The part of a type that leads to a shared owner of the type.
    SelfOwningType,
    /// Code that uses a value of a type whose parts never end.
    EndlessType,
    /// The implementation that declares a member does not apply.
    InapplicableMember,
    /// Label for the source expression whose memory operation fails.
    MemoryOperationFailure,
    /// Label for the source part of a target-control call that breaks the operation's contract.
    TargetControlContractBreak,
    /// The source construct whose required condition isn't established.
    UnestablishedCondition,
    /// An operation that ends a condition which the declaration requires.
    RequirementEnd,
    /// The change after which nothing proves a requirement of a value's type.
    UnprovenTypeRequirement,
    /// Name of the callable whose trusted requirement cannot be established.
    TrustedCallable,
    /// Name of the callable whose ordinary requirement isn't established.
    RequiringCallable,
    /// Label for the declaration that repeats an existing name.
    DuplicateDeclaration,
    /// Label for a declaration whose form violates its owning context.
    InvalidDeclaration,
    /// Label for a type condition that doesn't hold.
    UnsatisfiedTypeCondition,
    /// Label for a call that has to write its generic arguments.
    UndecidedGenericArgument,
    /// Label for a written type whose values can only exist on the main thread.
    MainThreadOnlyType,
    /// Label for a return that gives an element without the cursor getting closer to its end.
    ElementWithoutProgress,
    /// Label for a return of a cursor's `next` that breaks what `remaining` says.
    InexactRemainingCount,
    /// Label for an implementation of `FiniteIterator` whose type doesn't implement `Iterator`.
    FiniteIteratorWithoutIterator,
    /// Label for an implementation of `Iterable` whose cursor doesn't implement `Iterator`.
    IterableCursorNotIterator,
    /// Label for an implementation of `Iterable` whose cursor gives other elements.
    IterableElementMismatch,
    /// Label for the source of `all` or `any` whose elements aren't `bool`.
    FoldElementNotBool,
    /// Label for the source of `all` or `any` whose cursor doesn't implement `FiniteIterator`.
    FoldCursorNotFinite,
    /// Label for an implementation that needs itself again for a larger type.
    GrowingImplementationSearch,
    /// Label for a trait refinement that is named where only a trait can be.
    NamedRefinement,
    /// The trait of an implementation that only the language gives to types.
    CopyContractImplemented,
    /// Label for a written type whose `with(...)` clauses don't hold.
    UnsatisfiedTypeConstraint,
    UnsatisfiedTraitConstraint,
    RefinementSelfConstraint,
    /// Label for a value that holds a borrow of another value that holds a borrow of it.
    MutuallyBorrowingOwner,
    /// Label for a value that a task keeps while it waits.
    KeptAcrossAwait,
    /// The explicit policy arguments of a box type or construction.
    BoxStoragePolicy,
    /// The operation or dependency that prevents an execution guarantee.
    ExecutionGuaranteeFailure,
    /// A block-shaped expression forbidden in a predicate context.
    ForbiddenPredicateBlock,
    /// A contract assertion message that isn't a string literal or `none`.
    ContractAssertionMessage,
    /// A contract assertion whose condition a runtime check can't establish.
    UncheckableContractAssertion,
    /// A contract assertion where the body has to establish the condition anyway.
    NeedlessContractAssertion,
    /// Where a declaration promises to always complete normally.
    TotalPromise,
    /// A change of storage that the declaration doesn't let a call change.
    WriteOutsideWriteSet,
    /// The declaration that limits what a call can change.
    WriteSetLimit,
    /// An `external` entry that a `const` declaration can't have.
    ConstantOutsideWrite,
    /// A postcondition mention of an owned input that the body changes or moves.
    ChangedOwnedInput,
    /// A compound execution-context requirement lacks caller evidence.
    ExecutionRequirementFailure,
    /// A callable body that falls through without its result.
    CallableResultRequired,
    /// A conditional without an else body whose condition can fail.
    ConditionCanFail,
    /// Label for a callable that cannot serve as a product entry.
    InvalidProductEntry,
    /// Label for a program without an entry function.
    MissingEntrypoint,
    /// Label for a second entry function.
    DuplicateEntrypoint,
    /// Label for a callable or type that cannot cross a foreign boundary.
    InvalidForeignBoundary,
    /// Label for an implementation that overlaps another implementation.
    OverlappingImplementation,
    /// Label for an implementation that requires an overload family.
    UngroupedImplementationOverload,
    /// Label for an invalid overload arm or family membership.
    InvalidOverload,
    /// Label for a duplicate overload arm.
    DuplicateOverloadArm,
    /// Label for an overload arm or family that conflicts with another.
    ConflictingOverload,
    /// Label for an invalid product-level declaration or directive.
    InvalidProductConfiguration,
    /// Label for a repeated module contribution directive.
    DuplicateModuleContribution,
    /// Label for a use of storage after it was moved.
    MovedStorageUse,
    /// Storage remains partial when its whole-value lifecycle is required.
    IncompleteLifecycleStorage,
    /// An operation acts through terminal destructor ownership.
    DestructorOwnershipOperation,
    /// The ownership end requiring unresolved finalization.
    UnresolvedFinalization,
    /// Label for an operation that conflicts with a live borrow.
    ConflictingBorrowOperation,
    /// Label for an operation without mutation authority.
    MissingMutationAuthority,
    /// Label for an operation that requires storage ownership.
    MissingStorageOwnership,
    UnsizedValue,
    /// A `none` whose place has a type without `?`.
    AbsentValue,
    /// Label for an operation on a union payload whose variant may be inactive.
    InactiveUnionPayload,
    /// Label for an operation on the value in a nullable that may be absent.
    AbsentNullableValue,
    /// Label for a value whose dependency cannot leave its storage scope.
    EscapingStorageDependency,
    /// Label for a borrow that outlives the call that it was lent to.
    OutlivingLentBorrow,
    /// Label for a borrow that is stored where it must not be.
    StoredBorrow,
    /// Label for an operation that moves a value out through a raw pointer.
    RawMove,
    /// Label for the dependency declaration that selected an external artifact.
    DependencySelection,
    /// Label for an await whose required semantic state is unavailable.
    /// Label for a task start that cannot supply its computation's required state.
    /// Label for an operation that requires an asynchronous callable body.
    InvalidAsyncOperation,
    /// Label for a trusted capability requirement rejected by callable checking.
    InvalidTrustedCapabilityRequirement,
    /// Label for a trusted operation outside every trust boundary.
    UncoveredTrustedOperation,
    /// Label for a trust boundary that covers no trusted operation.
    RedundantTrustBoundary,
    /// Label for a split module declaration with a conflicting surface.
    ConflictingModuleDeclaration,
    /// Label for a trusted declaration of a module that is not declared trusted.
    TrustedDeclaration,
    /// Label for a trusted module that contains no trusted declaration.
    ModuleWithoutTrustedDeclaration,
}

impl DiagnosticLabelKind {
    /// Returns the stable machine key for this label category.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::ContractConditionNotPortable => "contract_condition_not_portable",
            Self::ContractNotVerified => "contract_not_verified",
            Self::ExecutionProofFailure => "execution_proof_failure",
            Self::UnprovenContractCondition => "unproven_contract_condition",
            Self::InvalidCharacter => "invalid_character",
            Self::MisplacedBom => "misplaced_bom",
            Self::LoneCarriageReturn => "lone_carriage_return",
            Self::NonAsciiIdentifier => "non_ascii_identifier",
            Self::InvalidIdentifier => "invalid_identifier",
            Self::InvalidOperatorOrPunctuation => "invalid_operator_or_punctuation",
            Self::MalformedLiteral => "malformed_literal",
            Self::InvalidNumericSuffix => "invalid_numeric_suffix",
            Self::StarAfterTargetSelection => "star_after_target_selection",
            Self::UnterminatedCharacterLiteralStart => "unterminated_character_literal_start",
            Self::UnterminatedStringLiteralStart => "unterminated_string_literal_start",
            Self::UnknownEscape => "unknown_escape",
            Self::InvalidUnicodeEscape => "invalid_unicode_escape",
            Self::UnterminatedBlockCommentStart => "unterminated_block_comment_start",
            Self::ExpectedTokenInsertionPoint => "expected_token_insertion_point",
            Self::ExpectedExpression => "expected_expression",
            Self::NestingLimitExceeded => "nesting_limit_exceeded",
            Self::UnexpectedToken => "unexpected_token",
            Self::UnexpectedEof => "unexpected_eof",
            Self::NameReference => "name_reference",
            Self::NameDefinition => "name_definition",
            Self::AlternativePattern => "alternative_pattern",
            Self::PatternFailure => "pattern_failure",
            Self::MatchCoverage => "match_coverage",
            Self::CallableAbiDirective => "callable_abi_directive",
            Self::DirectiveArgument => "directive_argument",
            Self::GenericApplication => "generic_application",
            Self::PanicArguments => "panic_arguments",
            Self::EarlierValue => "earlier_value",
            Self::SelfMember => "self_member",
            Self::ControlTransferWithoutTarget => "control_transfer_without_target",
            Self::CoveredOperator => "covered_operator",
            Self::UnreadVariable => "unread_variable",
            Self::UnreadStore => "unread_store",
            Self::ModuleExport => "module_export",
            Self::IncompatibleExpressionType => "incompatible_expression_type",
            Self::DifferentValueType => "different_value_type",
            Self::MisalignedPackedBorrow => "misaligned_packed_borrow",
            Self::ArgumentChange => "argument_change",
            Self::HiddenCallableStore => "hidden_callable_store",
            Self::ChangeableStaticResult => "changeable_static_result",
            Self::ExternalStorageResult => "external_storage_result",
            Self::SelectionFailure => "selection_failure",
            Self::TraitFulfillment => "trait_fulfillment",
            Self::UnconstrainedExpression => "unconstrained_expression",
            Self::IgnoredExpressionResult => "ignored_expression_result",
            Self::InvalidRangeElementType => "invalid_range_element_type",
            Self::RepeatedArrayElement => "repeated_array_element",
            Self::InvalidConstantExpression => "invalid_constant_expression",
            Self::InvalidTypeRepresentationContract => "invalid_type_representation_contract",
            Self::IncompatiblePropagationBoundary => "incompatible_propagation_boundary",
            Self::UnprovenArrayGeneratorCardinality => "unproven_array_generator_cardinality",
            Self::UnsupportedTargetRequirement => "unsupported_target_requirement",
            Self::CompilerCapacityExceeded => "compiler_capacity_exceeded",
            Self::RecursiveCondition => "recursive_condition",
            Self::GrowingType => "growing_type",
            Self::SelfTakingTotalFunction => "self_taking_total_function",
            Self::SelfOwningType => "self_owning_type",
            Self::EndlessType => "endless_type",
            Self::InapplicableMember => "inapplicable_member",
            Self::MemoryOperationFailure => "memory_operation_failure",
            Self::TargetControlContractBreak => "target_control_contract_break",
            Self::RequirementEnd => "requirement_end",
            Self::UnestablishedCondition => "unestablished_condition",
            Self::UnprovenTypeRequirement => "unproven_type_requirement",
            Self::TrustedCallable => "trusted_callable",
            Self::RequiringCallable => "requiring_callable",
            Self::DuplicateDeclaration => "duplicate_declaration",
            Self::InvalidDeclaration => "invalid_declaration",
            Self::UnsatisfiedTypeCondition => "unsatisfied_type_condition",
            Self::UndecidedGenericArgument => "undecided_generic_argument",
            Self::MainThreadOnlyType => "main_thread_only_type",
            Self::ElementWithoutProgress => "element_without_progress",
            Self::InexactRemainingCount => "inexact_remaining_count",
            Self::FiniteIteratorWithoutIterator => "finite_iterator_without_iterator",
            Self::IterableCursorNotIterator => "iterable_cursor_not_iterator",
            Self::IterableElementMismatch => "iterable_element_mismatch",
            Self::FoldElementNotBool => "fold_element_not_bool",
            Self::FoldCursorNotFinite => "fold_cursor_not_finite",
            Self::GrowingImplementationSearch => "growing_implementation_search",
            Self::NamedRefinement => "named_refinement",
            Self::CopyContractImplemented => "copy_contract_implemented",
            Self::UnsatisfiedTypeConstraint => "unsatisfied_type_constraint",
            Self::UnsatisfiedTraitConstraint => "unsatisfied_trait_constraint",
            Self::RefinementSelfConstraint => "refinement_self_constraint",
            Self::MutuallyBorrowingOwner => "mutually_borrowing_owner",
            Self::KeptAcrossAwait => "kept_across_await",
            Self::BoxStoragePolicy => "box_storage_policy",
            Self::ExecutionGuaranteeFailure => "execution_guarantee_failure",
            Self::ForbiddenPredicateBlock => "forbidden_predicate_block",
            Self::ContractAssertionMessage => "contract_assertion_message",
            Self::UncheckableContractAssertion => "uncheckable_contract_assertion",
            Self::NeedlessContractAssertion => "needless_contract_assertion",
            Self::TotalPromise => "total_promise",
            Self::WriteOutsideWriteSet => "write_outside_write_set",
            Self::WriteSetLimit => "write_set_limit",
            Self::ConstantOutsideWrite => "constant_outside_write",
            Self::ChangedOwnedInput => "changed_owned_input",
            Self::ExecutionRequirementFailure => "execution_requirement_failure",
            Self::CallableResultRequired => "callable_result_required",
            Self::ConditionCanFail => "condition_can_fail",
            Self::InvalidProductEntry => "invalid_product_entry",
            Self::MissingEntrypoint => "missing_entrypoint",
            Self::DuplicateEntrypoint => "duplicate_entrypoint",
            Self::InvalidForeignBoundary => "invalid_foreign_boundary",
            Self::OverlappingImplementation => "overlapping_implementation",
            Self::UngroupedImplementationOverload => "ungrouped_implementation_overload",
            Self::InvalidOverload => "invalid_overload",
            Self::DuplicateOverloadArm => "duplicate_overload_arm",
            Self::ConflictingOverload => "conflicting_overload",
            Self::InvalidProductConfiguration => "invalid_product_configuration",
            Self::DuplicateModuleContribution => "duplicate_module_contribution",
            Self::MovedStorageUse => "moved_storage_use",
            Self::IncompleteLifecycleStorage => "incomplete_lifecycle_storage",
            Self::DestructorOwnershipOperation => "destructor_ownership_operation",
            Self::UnresolvedFinalization => "unresolved_finalization",
            Self::ConflictingBorrowOperation => "conflicting_borrow_operation",
            Self::MissingMutationAuthority => "missing_mutation_authority",
            Self::MissingStorageOwnership => "missing_storage_ownership",
            Self::UnsizedValue => "unsized_value",
            Self::AbsentValue => "absent_value",
            Self::InactiveUnionPayload => "inactive_union_payload",
            Self::AbsentNullableValue => "absent_nullable_value",
            Self::EscapingStorageDependency => "escaping_storage_dependency",
            Self::OutlivingLentBorrow => "outliving_lent_borrow",
            Self::StoredBorrow => "stored_borrow",
            Self::RawMove => "raw_move",
            Self::DependencySelection => "dependency_selection",
            Self::InvalidAsyncOperation => "invalid_async_operation",
            Self::InvalidTrustedCapabilityRequirement => "invalid_trusted_capability_requirement",
            Self::UncoveredTrustedOperation => "uncovered_trusted_operation",
            Self::RedundantTrustBoundary => "redundant_trust_boundary",
            Self::ConflictingModuleDeclaration => "conflicting_module_declaration",
            Self::TrustedDeclaration => "trusted_declaration",
            Self::ModuleWithoutTrustedDeclaration => "module_without_trusted_declaration",
        }
    }
}

/// Relationship between a label and its diagnostic.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum DiagnosticLabelStyle {
    /// Main label for the source range directly responsible.
    Primary,
    /// Supporting label for another relevant source range.
    Secondary,
}

impl DiagnosticLabelStyle {
    /// Returns the stable machine key for this label style.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Primary => "primary",
            Self::Secondary => "secondary",
        }
    }
}

#[cfg(test)]
mod tests {
    use bray_source::{SourceId, SourceSpan, TextRange, TextSize};

    use super::{DiagnosticLabel, DiagnosticLabelKind, DiagnosticLabelStyle};
    use crate::{DiagnosticArg, DiagnosticArgName, DiagnosticArgValue};

    #[test]
    fn labels_carry_span_style_kind_and_typed_args() {
        let span = SourceSpan::from_text(SourceId::new(2), TextRange::new(TextSize::new(8), TextSize::new(9)));

        let label = DiagnosticLabel::primary(DiagnosticLabelKind::InvalidCharacter, span).with_arg(DiagnosticArg::new(
            DiagnosticArgName::Character,
            DiagnosticArgValue::Character('\u{7f}'),
        ));

        assert_eq!(label.kind(), DiagnosticLabelKind::InvalidCharacter);
        assert_eq!(label.kind().as_str(), "invalid_character");
        assert_eq!(label.style(), DiagnosticLabelStyle::Primary);
        assert_eq!(label.style().as_str(), "primary");
        assert_eq!(label.span(), span);

        assert_eq!(
            label.args(),
            &[DiagnosticArg::new(
                DiagnosticArgName::Character,
                DiagnosticArgValue::Character('\u{7f}')
            )]
        );
    }
}
