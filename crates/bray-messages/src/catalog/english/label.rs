use bray_diagnostics::{DiagnosticArgName, DiagnosticLabelKind};

use crate::catalog::{MessageTemplate, MessageTemplatePart};

const COMPILER_CAPACITY_EXCEEDED: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "this construct exceeds the supported compiler limit",
)];

const INVALID_CHARACTER: &[MessageTemplatePart] = &[
    MessageTemplatePart::Text("invalid character "),
    MessageTemplatePart::Arg(DiagnosticArgName::Character),
];

const MISPLACED_BOM: &[MessageTemplatePart] = &[MessageTemplatePart::Text("misplaced byte order mark")];

const LONE_CARRIAGE_RETURN: &[MessageTemplatePart] = &[MessageTemplatePart::Text("lone carriage return")];

const NON_ASCII_IDENTIFIER: &[MessageTemplatePart] = &[MessageTemplatePart::Text("non-ASCII identifier")];

const INVALID_IDENTIFIER: &[MessageTemplatePart] = &[MessageTemplatePart::Text("invalid identifier")];

const INVALID_OPERATOR_OR_PUNCTUATION: &[MessageTemplatePart] =
    &[MessageTemplatePart::Text("invalid operator or punctuation")];

const MALFORMED_LITERAL: &[MessageTemplatePart] = &[MessageTemplatePart::Text("malformed literal")];

const INVALID_NUMERIC_SUFFIX: &[MessageTemplatePart] = &[MessageTemplatePart::Text("suffix starts here")];

const STAR_AFTER_TARGET_SELECTION: &[MessageTemplatePart] = &[MessageTemplatePart::Text("this `*` follows `.*`")];

const UNTERMINATED_CHARACTER_LITERAL_START: &[MessageTemplatePart] =
    &[MessageTemplatePart::Text("character literal starts here")];

const UNTERMINATED_STRING_LITERAL_START: &[MessageTemplatePart] =
    &[MessageTemplatePart::Text("string literal starts here")];

const UNKNOWN_ESCAPE: &[MessageTemplatePart] = &[MessageTemplatePart::Text("unknown escape")];

const INVALID_UNICODE_ESCAPE: &[MessageTemplatePart] = &[MessageTemplatePart::Text("invalid Unicode escape")];

const UNTERMINATED_BLOCK_COMMENT_START: &[MessageTemplatePart] =
    &[MessageTemplatePart::Text("block comment starts here")];

const EXPECTED_TOKEN_INSERTION_POINT: &[MessageTemplatePart] = &[
    MessageTemplatePart::Text("insert "),
    MessageTemplatePart::Arg(DiagnosticArgName::ExpectedSyntaxKind),
    MessageTemplatePart::Text(" here"),
];

const EXPECTED_EXPRESSION: &[MessageTemplatePart] = &[
    MessageTemplatePart::Text("expected "),
    MessageTemplatePart::Arg(DiagnosticArgName::ExpectedSyntaxKind),
    MessageTemplatePart::Text(" here"),
];

const RECURSIVE_CONDITION: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "this condition is needed to check itself",
)];

const ENDLESS_TYPE: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "this code uses a value of the endless type",
)];

const NESTING_LIMIT_EXCEEDED: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "syntax nesting exceeds the limit here",
)];

const UNEXPECTED_TOKEN: &[MessageTemplatePart] = &[
    MessageTemplatePart::Text("unexpected "),
    MessageTemplatePart::Arg(DiagnosticArgName::ActualSyntaxKind),
];

const UNEXPECTED_EOF: &[MessageTemplatePart] = &[MessageTemplatePart::Text("source ends here")];

const NAME_REFERENCE: &[MessageTemplatePart] = &[MessageTemplatePart::Text("name reference")];

const NAME_DEFINITION: &[MessageTemplatePart] = &[MessageTemplatePart::Text("conflicting name definition")];

const ALTERNATIVE_PATTERN: &[MessageTemplatePart] = &[MessageTemplatePart::Text("incoherent alternative pattern")];
const PATTERN_FAILURE: &[MessageTemplatePart] = &[MessageTemplatePart::Text("pattern rejected here")];
const MATCH_COVERAGE: &[MessageTemplatePart] = &[MessageTemplatePart::Text("match coverage checked here")];

const CALLABLE_ABI_DIRECTIVE: &[MessageTemplatePart] = &[MessageTemplatePart::Text("callable ABI directive")];

const DIRECTIVE_ARGUMENT: &[MessageTemplatePart] = &[MessageTemplatePart::Text("malformed directive argument")];

const MODULE_EXPORT: &[MessageTemplatePart] = &[MessageTemplatePart::Text("module export")];

const INVALID_RANGE_ELEMENT_TYPE: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "this range uses a non-integer element type",
)];

const INCOMPATIBLE_EXPRESSION_TYPE: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "this expression has the incompatible type",
)];
const DIFFERENT_VALUE_TYPE: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "this value has a different type than the first one",
)];
const SELECTION_FAILURE: &[MessageTemplatePart] = &[MessageTemplatePart::Text("selection fails here")];
const TRAIT_FULFILLMENT: &[MessageTemplatePart] = &[MessageTemplatePart::Text("trait fulfillment checked here")];

const UNCONSTRAINED_EXPRESSION: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "this expression has no determined type",
)];

const INVALID_CONSTANT_EXPRESSION: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "compile-time evaluation fails here",
)];

const INVALID_TYPE_REPRESENTATION_CONTRACT: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "representation contract fails here",
)];

const INCOMPATIBLE_PROPAGATION_BOUNDARY: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "propagation has no compatible boundary",
)];

const UNPROVEN_ARRAY_GENERATOR_CARDINALITY: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "fixed-array length is not provable here",
)];

const UNSUPPORTED_TARGET_REQUIREMENT: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "this operation requires an unavailable target capability",
)];

const MEMORY_OPERATION_FAILURE: &[MessageTemplatePart] = &[MessageTemplatePart::Text("memory operation fails here")];

const TARGET_CONTROL_CONTRACT_BREAK: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "the call breaks its contract here",
)];

const DUPLICATE_DECLARATION: &[MessageTemplatePart] = &[MessageTemplatePart::Text("duplicate declaration")];

const INVALID_DECLARATION: &[MessageTemplatePart] = &[MessageTemplatePart::Text("invalid declaration form")];

const INVALID_PRODUCT_ENTRY: &[MessageTemplatePart] = &[MessageTemplatePart::Text("remove or change this")];

const MISSING_ENTRYPOINT: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "no function here starts the program",
)];

const DUPLICATE_ENTRYPOINT: &[MessageTemplatePart] = &[MessageTemplatePart::Text("this is one more entry function")];

const INACTIVE_UNION_PAYLOAD: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "match this variant before using its fields",
)];

const ABSENT_NULLABLE_VALUE: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "the nullable may hold nothing here",
)];

const ABSENT_VALUE: &[MessageTemplatePart] = &[MessageTemplatePart::Text("a value is needed here")];

const INVALID_FOREIGN_BOUNDARY: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "this declaration does not satisfy the foreign boundary contract",
)];

const OVERLAPPING_IMPLEMENTATION: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "this implementation overlaps another applicable implementation",
)];

const UNGROUPED_IMPLEMENTATION_OVERLOAD: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "this implementation requires an explicit overload family",
)];

const INVALID_OVERLOAD: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "this overload declaration is invalid",
)];

const DUPLICATE_OVERLOAD_ARM: &[MessageTemplatePart] = &[MessageTemplatePart::Text("this overload arm is repeated")];

const CONFLICTING_OVERLOAD: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "this overload declaration conflicts with another declaration",
)];

const INVALID_PRODUCT_CONFIGURATION: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "this declaration is invalid for the selected product",
)];

const DUPLICATE_MODULE_CONTRIBUTION: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "this module contribution directive is repeated",
)];

const MOVED_STORAGE_USE: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "storage is used after being moved",
)];
const CONFLICTING_BORROW_OPERATION: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "this operation conflicts with a live borrow",
)];
const MISSING_MUTATION_AUTHORITY: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "this operation requires mutation authority",
)];
const UNSIZED_VALUE: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "this needs a value with a fixed size",
)];

const MISSING_STORAGE_OWNERSHIP: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "this operation requires storage ownership",
)];
const ESCAPING_STORAGE_DEPENDENCY: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "this value carries a dependency beyond the referenced storage's scope",
)];
const UNPROVEN_TYPE_REQUIREMENT: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "nothing proves the requirement of the type after this",
)];

const OUTLIVING_LENT_BORROW: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "the borrow outlives the call here",
)];
const STORED_BORROW: &[MessageTemplatePart] = &[MessageTemplatePart::Text("the borrow is stored here")];
const RAW_MOVE: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "the value leaves its storage here",
)];
const DEPENDENCY_SELECTION: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "this dependency selected the failing artifact",
)];
const INVALID_ASYNC_OPERATION: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "this operation requires an asynchronous callable",
)];
const UNCOVERED_TRUSTED_OPERATION: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "this operation has to be marked with `trusted`",
)];

const REQUIREMENT_END: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "the condition may not hold after this",
)];

const UNESTABLISHED_CONDITION: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "the required condition is not established here",
)];

const TRUSTED_DECLARATION: &[MessageTemplatePart] = &[MessageTemplatePart::Text("this needs a trusted module")];

const MODULE_WITHOUT_TRUSTED: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "this module is declared `trusted`",
)];

const REDUNDANT_TRUST_BOUNDARY: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "nothing in this expression needs `trusted`",
)];

const INVALID_TRUSTED_CAPABILITY_REQUIREMENT: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "this trusted capability requirement is rejected",
)];

const CONFLICTING_MODULE_DECLARATION: &[MessageTemplatePart] =
    &[MessageTemplatePart::Text("conflicting module declaration")];

const CHANGEABLE_STATIC_RESULT: &[MessageTemplatePart] =
    &[MessageTemplatePart::Text("this result leads to the static")];

const EXTERNAL_STORAGE_RESULT: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "this result leads outside the program",
)];

const REFINEMENT_SELF_CONSTRAINT: &[MessageTemplatePart] =
    &[MessageTemplatePart::Text("this clause constrains `Self`")];

const UNSATISFIED_TRAIT_CONSTRAINT: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "the implementing type doesn't meet a constraint of the trait",
)];

const UNSATISFIED_TYPE_CONSTRAINT: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "this type doesn't meet the with clause of its declaration",
)];

const SELF_MEMBER: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "only `old` in `ensures(...)` has this member",
)];

const UNREAD_VARIABLE: &[MessageTemplatePart] = &[MessageTemplatePart::Text("nothing reads this")];

const EARLIER_VALUE: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "this stands for the inputs before the call",
)];

const UNREAD_STORE: &[MessageTemplatePart] = &[MessageTemplatePart::Text("nothing reads this value")];

const COVERED_OPERATOR: &[MessageTemplatePart] = &[MessageTemplatePart::Text("this operation comes first")];

const CONTROL_TRANSFER_WITHOUT_TARGET: &[MessageTemplatePart] =
    &[MessageTemplatePart::Text("nothing around this can take it")];

const UNDECIDED_GENERIC_ARGUMENT: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "this call needs its generic arguments",
)];

const UNSATISFIED_TYPE_CONDITION: &[MessageTemplatePart] = &[MessageTemplatePart::Text(
    "this type condition doesn't hold",
)];

pub(crate) const fn template(kind: DiagnosticLabelKind) -> MessageTemplate {
    match kind {
        DiagnosticLabelKind::ContractConditionNotPortable => MessageTemplate::new(&[MessageTemplatePart::Text(
            "this condition has no portable contract representation",
        )]),
        DiagnosticLabelKind::ContractNotVerified => {
            MessageTemplate::new(&[MessageTemplatePart::Text("this contract is not verified")])
        }
        DiagnosticLabelKind::ExecutionProofFailure => MessageTemplate::new(&[MessageTemplatePart::Arg(
            DiagnosticArgName::ExecutionProofFailure,
        )]),
        DiagnosticLabelKind::UnprovenContractCondition => MessageTemplate::new(&[
            MessageTemplatePart::Arg(DiagnosticArgName::ExecutionProofFailure),
            MessageTemplatePart::Text(": "),
            MessageTemplatePart::Arg(DiagnosticArgName::ContractObligation),
        ]),
        DiagnosticLabelKind::InvalidCharacter => MessageTemplate::new(INVALID_CHARACTER),
        DiagnosticLabelKind::MisplacedBom => MessageTemplate::new(MISPLACED_BOM),
        DiagnosticLabelKind::LoneCarriageReturn => MessageTemplate::new(LONE_CARRIAGE_RETURN),
        DiagnosticLabelKind::NonAsciiIdentifier => MessageTemplate::new(NON_ASCII_IDENTIFIER),
        DiagnosticLabelKind::InvalidIdentifier => MessageTemplate::new(INVALID_IDENTIFIER),
        DiagnosticLabelKind::InvalidOperatorOrPunctuation => MessageTemplate::new(INVALID_OPERATOR_OR_PUNCTUATION),
        DiagnosticLabelKind::MalformedLiteral => MessageTemplate::new(MALFORMED_LITERAL),
        DiagnosticLabelKind::InvalidNumericSuffix => MessageTemplate::new(INVALID_NUMERIC_SUFFIX),
        DiagnosticLabelKind::StarAfterTargetSelection => MessageTemplate::new(STAR_AFTER_TARGET_SELECTION),
        DiagnosticLabelKind::UnterminatedCharacterLiteralStart => {
            MessageTemplate::new(UNTERMINATED_CHARACTER_LITERAL_START)
        }
        DiagnosticLabelKind::UnterminatedStringLiteralStart => MessageTemplate::new(UNTERMINATED_STRING_LITERAL_START),
        DiagnosticLabelKind::UnknownEscape => MessageTemplate::new(UNKNOWN_ESCAPE),
        DiagnosticLabelKind::InvalidUnicodeEscape => MessageTemplate::new(INVALID_UNICODE_ESCAPE),
        DiagnosticLabelKind::UnterminatedBlockCommentStart => MessageTemplate::new(UNTERMINATED_BLOCK_COMMENT_START),
        DiagnosticLabelKind::ExpectedTokenInsertionPoint => MessageTemplate::new(EXPECTED_TOKEN_INSERTION_POINT),
        DiagnosticLabelKind::ExpectedExpression => MessageTemplate::new(EXPECTED_EXPRESSION),
        DiagnosticLabelKind::NestingLimitExceeded => MessageTemplate::new(NESTING_LIMIT_EXCEEDED),
        DiagnosticLabelKind::UnexpectedToken => MessageTemplate::new(UNEXPECTED_TOKEN),
        DiagnosticLabelKind::UnexpectedEof => MessageTemplate::new(UNEXPECTED_EOF),
        DiagnosticLabelKind::NameReference => MessageTemplate::new(NAME_REFERENCE),
        DiagnosticLabelKind::NameDefinition => MessageTemplate::new(NAME_DEFINITION),
        DiagnosticLabelKind::AlternativePattern => MessageTemplate::new(ALTERNATIVE_PATTERN),
        DiagnosticLabelKind::PatternFailure => MessageTemplate::new(PATTERN_FAILURE),
        DiagnosticLabelKind::MatchCoverage => MessageTemplate::new(MATCH_COVERAGE),
        DiagnosticLabelKind::CallableAbiDirective => MessageTemplate::new(CALLABLE_ABI_DIRECTIVE),
        DiagnosticLabelKind::GenericApplication => {
            MessageTemplate::new(&[MessageTemplatePart::Text("generic application")])
        }
        DiagnosticLabelKind::EarlierValue => MessageTemplate::new(EARLIER_VALUE),
        DiagnosticLabelKind::SelfMember => MessageTemplate::new(SELF_MEMBER),
        DiagnosticLabelKind::CoveredOperator => MessageTemplate::new(COVERED_OPERATOR),
        DiagnosticLabelKind::UnreadVariable => MessageTemplate::new(UNREAD_VARIABLE),
        DiagnosticLabelKind::UnreadStore => MessageTemplate::new(UNREAD_STORE),
        DiagnosticLabelKind::ControlTransferWithoutTarget => MessageTemplate::new(CONTROL_TRANSFER_WITHOUT_TARGET),
        DiagnosticLabelKind::PanicArguments => MessageTemplate::new(&[MessageTemplatePart::Text("panic arguments")]),
        DiagnosticLabelKind::DirectiveArgument => MessageTemplate::new(DIRECTIVE_ARGUMENT),
        DiagnosticLabelKind::ModuleExport => MessageTemplate::new(MODULE_EXPORT),
        DiagnosticLabelKind::MisalignedPackedBorrow => MessageTemplate::new(&[MessageTemplatePart::Text(
            "this borrows a part of a packed value",
        )]),
        DiagnosticLabelKind::ArgumentChange => {
            MessageTemplate::new(&[MessageTemplatePart::Text("the argument can change here")])
        }
        DiagnosticLabelKind::HiddenCallableStore => MessageTemplate::new(&[MessageTemplatePart::Text(
            "generic code gets the function here",
        )]),
        DiagnosticLabelKind::ChangeableStaticResult => MessageTemplate::new(CHANGEABLE_STATIC_RESULT),
        DiagnosticLabelKind::ExternalStorageResult => MessageTemplate::new(EXTERNAL_STORAGE_RESULT),
        DiagnosticLabelKind::IncompatibleExpressionType => MessageTemplate::new(INCOMPATIBLE_EXPRESSION_TYPE),
        DiagnosticLabelKind::DifferentValueType => MessageTemplate::new(DIFFERENT_VALUE_TYPE),
        DiagnosticLabelKind::SelectionFailure => MessageTemplate::new(SELECTION_FAILURE),
        DiagnosticLabelKind::TraitFulfillment => MessageTemplate::new(TRAIT_FULFILLMENT),
        DiagnosticLabelKind::IgnoredExpressionResult => MessageTemplate::new(&[MessageTemplatePart::Text(
            "this expression produces an unused value",
        )]),
        DiagnosticLabelKind::UnconstrainedExpression => MessageTemplate::new(UNCONSTRAINED_EXPRESSION),
        DiagnosticLabelKind::RepeatedArrayElement => MessageTemplate::new(&[MessageTemplatePart::Text(
            "this repeated array requires a copy contract even for zero or one element",
        )]),
        DiagnosticLabelKind::InvalidRangeElementType => MessageTemplate::new(INVALID_RANGE_ELEMENT_TYPE),
        DiagnosticLabelKind::InvalidConstantExpression => MessageTemplate::new(INVALID_CONSTANT_EXPRESSION),
        DiagnosticLabelKind::InvalidTypeRepresentationContract => {
            MessageTemplate::new(INVALID_TYPE_REPRESENTATION_CONTRACT)
        }
        DiagnosticLabelKind::IncompatiblePropagationBoundary => MessageTemplate::new(INCOMPATIBLE_PROPAGATION_BOUNDARY),
        DiagnosticLabelKind::UnprovenArrayGeneratorCardinality => {
            MessageTemplate::new(UNPROVEN_ARRAY_GENERATOR_CARDINALITY)
        }
        DiagnosticLabelKind::UnsupportedTargetRequirement => MessageTemplate::new(UNSUPPORTED_TARGET_REQUIREMENT),
        DiagnosticLabelKind::RecursiveCondition => MessageTemplate::new(RECURSIVE_CONDITION),
        DiagnosticLabelKind::GrowingType => MessageTemplate::new(&[MessageTemplatePart::Text(
            "this part contains a larger version of the type",
        )]),
        DiagnosticLabelKind::SelfOwningType => MessageTemplate::new(&[MessageTemplatePart::Text(
            "a value could end up inside itself through this, and nothing would end it",
        )]),
        DiagnosticLabelKind::SelfTakingTotalFunction => MessageTemplate::new(&[MessageTemplatePart::Text(
            "this leads to a `total` function that takes the type itself",
        )]),
        DiagnosticLabelKind::EndlessType => MessageTemplate::new(ENDLESS_TYPE),
        DiagnosticLabelKind::CompilerCapacityExceeded => MessageTemplate::new(COMPILER_CAPACITY_EXCEEDED),
        DiagnosticLabelKind::MemoryOperationFailure => MessageTemplate::new(MEMORY_OPERATION_FAILURE),
        DiagnosticLabelKind::TargetControlContractBreak => MessageTemplate::new(TARGET_CONTROL_CONTRACT_BREAK),
        DiagnosticLabelKind::RequirementEnd => MessageTemplate::new(REQUIREMENT_END),
        DiagnosticLabelKind::UnestablishedCondition => MessageTemplate::new(UNESTABLISHED_CONDITION),
        DiagnosticLabelKind::UnprovenTypeRequirement => MessageTemplate::new(UNPROVEN_TYPE_REQUIREMENT),
        DiagnosticLabelKind::TrustedCallable => MessageTemplate::new(&[
            MessageTemplatePart::Text("trusted requirement of "),
            MessageTemplatePart::Arg(DiagnosticArgName::DeclarationName),
        ]),
        DiagnosticLabelKind::RequiringCallable => MessageTemplate::new(&[
            MessageTemplatePart::Text("requirement of "),
            MessageTemplatePart::Arg(DiagnosticArgName::DeclarationName),
        ]),
        DiagnosticLabelKind::DuplicateDeclaration => MessageTemplate::new(DUPLICATE_DECLARATION),
        DiagnosticLabelKind::BoxStoragePolicy => MessageTemplate::new(&[MessageTemplatePart::Text(
            "this box storage policy must contain exactly one type",
        )]),
        DiagnosticLabelKind::CallableResultRequired => MessageTemplate::new(&[MessageTemplatePart::Text(
            "a reachable path ends without returning a result",
        )]),
        DiagnosticLabelKind::ConditionCanFail => MessageTemplate::new(&[MessageTemplatePart::Text(
            "no else body gives the value when this condition fails or this loop ends without a `break`",
        )]),
        DiagnosticLabelKind::ExecutionRequirementFailure => MessageTemplate::new(&[MessageTemplatePart::Text(
            "the caller must establish this execution-context condition",
        )]),
        DiagnosticLabelKind::ChangedOwnedInput => MessageTemplate::new(&[MessageTemplatePart::Text(
            "this parameter no longer holds its entry value when the body completes",
        )]),
        DiagnosticLabelKind::ContractAssertionMessage => MessageTemplate::new(&[MessageTemplatePart::Text(
            "write a string literal or none here",
        )]),
        DiagnosticLabelKind::UncheckableContractAssertion => MessageTemplate::new(&[
            MessageTemplatePart::Text("this is "),
            MessageTemplatePart::Arg(DiagnosticArgName::UncheckableCondition),
        ]),
        DiagnosticLabelKind::NeedlessContractAssertion => MessageTemplate::new(&[MessageTemplatePart::Text(
            "state the condition without assert, because the body has to establish it",
        )]),
        DiagnosticLabelKind::TotalPromise => MessageTemplate::new(&[MessageTemplatePart::Text(
            "this promises that the declaration never panics",
        )]),
        DiagnosticLabelKind::WriteOutsideWriteSet => MessageTemplate::new(&[MessageTemplatePart::Text(
            "this can change storage that the declaration doesn't name",
        )]),
        DiagnosticLabelKind::WriteSetLimit => MessageTemplate::new(&[MessageTemplatePart::Text(
            "this limits what a call can change",
        )]),
        DiagnosticLabelKind::ConstantOutsideWrite => MessageTemplate::new(&[MessageTemplatePart::Text(
            "name only parameters and `self` here",
        )]),
        DiagnosticLabelKind::ForbiddenPredicateBlock => MessageTemplate::new(&[MessageTemplatePart::Text(
            "this expression introduces a block in a predicate context",
        )]),
        DiagnosticLabelKind::ExecutionGuaranteeFailure => MessageTemplate::new(&[MessageTemplatePart::Text(
            "this operation or its cleanup cannot establish the required execution guarantee",
        )]),
        DiagnosticLabelKind::InvalidDeclaration => MessageTemplate::new(INVALID_DECLARATION),
        DiagnosticLabelKind::UnsatisfiedTypeCondition => MessageTemplate::new(UNSATISFIED_TYPE_CONDITION),
        DiagnosticLabelKind::UndecidedGenericArgument => MessageTemplate::new(UNDECIDED_GENERIC_ARGUMENT),
        DiagnosticLabelKind::MainThreadOnlyType => MessageTemplate::new(&[MessageTemplatePart::Text(
            "this type can only exist on the main thread",
        )]),
        DiagnosticLabelKind::ElementWithoutProgress => MessageTemplate::new(&[MessageTemplatePart::Text(
            "this returns an element without getting closer to the end",
        )]),
        DiagnosticLabelKind::InexactRemainingCount => MessageTemplate::new(&[MessageTemplatePart::Text(
            "this return doesn't fit the number that `remaining` returned before",
        )]),
        DiagnosticLabelKind::FiniteIteratorWithoutIterator => MessageTemplate::new(&[MessageTemplatePart::Text(
            "this type has no `Iterator` implementation here",
        )]),
        DiagnosticLabelKind::IterableCursorNotIterator => MessageTemplate::new(&[MessageTemplatePart::Text(
            "this needs a cursor type that implements `Iterator`",
        )]),
        DiagnosticLabelKind::IterableElementMismatch => MessageTemplate::new(&[MessageTemplatePart::Text(
            "`Element` must be the `Element` of the cursor's `Iterator` implementation",
        )]),
        DiagnosticLabelKind::FoldElementNotBool => MessageTemplate::new(&[MessageTemplatePart::Text(
            "these elements aren't `bool` values",
        )]),
        DiagnosticLabelKind::FoldCursorNotFinite => MessageTemplate::new(&[MessageTemplatePart::Text(
            "this source may give elements forever",
        )]),
        DiagnosticLabelKind::NamedRefinement => {
            MessageTemplate::new(&[MessageTemplatePart::Text("this names a trait refinement")])
        }
        DiagnosticLabelKind::CopyContractImplemented => MessageTemplate::new(&[MessageTemplatePart::Text(
            "the parts of a type decide whether it can be copied",
        )]),
        DiagnosticLabelKind::GrowingImplementationSearch => MessageTemplate::new(&[MessageTemplatePart::Text(
            "the `with(...)` clause of this implementation needs it again for a larger type",
        )]),
        DiagnosticLabelKind::MutuallyBorrowingOwner => MessageTemplate::new(&[MessageTemplatePart::Text(
            "this value ends here, and its end runs cleanup code",
        )]),
        DiagnosticLabelKind::KeptAcrossAwait => MessageTemplate::new(&[MessageTemplatePart::Text(
            "this value is kept while the task waits",
        )]),
        DiagnosticLabelKind::InapplicableMember => MessageTemplate::new(&[MessageTemplatePart::Text(
            "the implementation that declares this member doesn't apply to the type",
        )]),
        DiagnosticLabelKind::RefinementSelfConstraint => MessageTemplate::new(REFINEMENT_SELF_CONSTRAINT),
        DiagnosticLabelKind::UnsatisfiedTraitConstraint => MessageTemplate::new(UNSATISFIED_TRAIT_CONSTRAINT),
        DiagnosticLabelKind::UnsatisfiedTypeConstraint => MessageTemplate::new(UNSATISFIED_TYPE_CONSTRAINT),
        DiagnosticLabelKind::InvalidProductEntry => MessageTemplate::new(INVALID_PRODUCT_ENTRY),
        DiagnosticLabelKind::MissingEntrypoint => MessageTemplate::new(MISSING_ENTRYPOINT),
        DiagnosticLabelKind::DuplicateEntrypoint => MessageTemplate::new(DUPLICATE_ENTRYPOINT),
        DiagnosticLabelKind::AbsentValue => MessageTemplate::new(ABSENT_VALUE),
        DiagnosticLabelKind::InvalidForeignBoundary => MessageTemplate::new(INVALID_FOREIGN_BOUNDARY),
        DiagnosticLabelKind::OverlappingImplementation => MessageTemplate::new(OVERLAPPING_IMPLEMENTATION),
        DiagnosticLabelKind::UngroupedImplementationOverload => MessageTemplate::new(UNGROUPED_IMPLEMENTATION_OVERLOAD),
        DiagnosticLabelKind::InvalidOverload => MessageTemplate::new(INVALID_OVERLOAD),
        DiagnosticLabelKind::DuplicateOverloadArm => MessageTemplate::new(DUPLICATE_OVERLOAD_ARM),
        DiagnosticLabelKind::ConflictingOverload => MessageTemplate::new(CONFLICTING_OVERLOAD),
        DiagnosticLabelKind::InvalidProductConfiguration => MessageTemplate::new(INVALID_PRODUCT_CONFIGURATION),
        DiagnosticLabelKind::DuplicateModuleContribution => MessageTemplate::new(DUPLICATE_MODULE_CONTRIBUTION),
        DiagnosticLabelKind::MovedStorageUse => MessageTemplate::new(MOVED_STORAGE_USE),
        DiagnosticLabelKind::UnresolvedFinalization => {
            MessageTemplate::new(&[MessageTemplatePart::Text("ownership ends here")])
        }
        DiagnosticLabelKind::DestructorOwnershipOperation => MessageTemplate::new(&[MessageTemplatePart::Text(
            "this operation must preserve or consume the dying owner's graceful obligations",
        )]),
        DiagnosticLabelKind::IncompleteLifecycleStorage => MessageTemplate::new(&[MessageTemplatePart::Text(
            "this storage is partial but its lifecycle requires a complete value",
        )]),
        DiagnosticLabelKind::ConflictingBorrowOperation => MessageTemplate::new(CONFLICTING_BORROW_OPERATION),
        DiagnosticLabelKind::MissingMutationAuthority => MessageTemplate::new(MISSING_MUTATION_AUTHORITY),
        DiagnosticLabelKind::MissingStorageOwnership => MessageTemplate::new(MISSING_STORAGE_OWNERSHIP),
        DiagnosticLabelKind::UnsizedValue => MessageTemplate::new(UNSIZED_VALUE),
        DiagnosticLabelKind::InactiveUnionPayload => MessageTemplate::new(INACTIVE_UNION_PAYLOAD),
        DiagnosticLabelKind::AbsentNullableValue => MessageTemplate::new(ABSENT_NULLABLE_VALUE),
        DiagnosticLabelKind::EscapingStorageDependency => MessageTemplate::new(ESCAPING_STORAGE_DEPENDENCY),
        DiagnosticLabelKind::OutlivingLentBorrow => MessageTemplate::new(OUTLIVING_LENT_BORROW),
        DiagnosticLabelKind::StoredBorrow => MessageTemplate::new(STORED_BORROW),
        DiagnosticLabelKind::RawMove => MessageTemplate::new(RAW_MOVE),
        DiagnosticLabelKind::DependencySelection => MessageTemplate::new(DEPENDENCY_SELECTION),
        DiagnosticLabelKind::InvalidAsyncOperation => MessageTemplate::new(INVALID_ASYNC_OPERATION),
        DiagnosticLabelKind::InvalidTrustedCapabilityRequirement => {
            MessageTemplate::new(INVALID_TRUSTED_CAPABILITY_REQUIREMENT)
        }
        DiagnosticLabelKind::UncoveredTrustedOperation => MessageTemplate::new(UNCOVERED_TRUSTED_OPERATION),
        DiagnosticLabelKind::RedundantTrustBoundary => MessageTemplate::new(REDUNDANT_TRUST_BOUNDARY),
        DiagnosticLabelKind::ConflictingModuleDeclaration => MessageTemplate::new(CONFLICTING_MODULE_DECLARATION),
        DiagnosticLabelKind::TrustedDeclaration => MessageTemplate::new(TRUSTED_DECLARATION),
        DiagnosticLabelKind::ModuleWithoutTrustedDeclaration => MessageTemplate::new(MODULE_WITHOUT_TRUSTED),
    }
}
