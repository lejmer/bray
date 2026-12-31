use crate::category::define_diagnostic_categories;

define_diagnostic_categories! {
    /// Stable category for a diagnostic note.
    DiagnosticNoteKind;
    /// Location reported by a structured-document parser.
    DocumentFailureLocation,
    /// Recover an expired or cleaned retained product.
    RebuildRetainedProduct,
    /// The LLVM library belongs in the folder of the compiler.
    CopyLlvmLibraryToCompiler,
    /// Source file readability requirement.
    SourceFileMustBeReadable,
    /// Source UTF-8 requirement.
    SourceMustBeUtf8,
    /// Requirement enforced by a source-format check.
    SourceMustMatchFormatterOutput,
    /// Source ID compactness limit.
    SourceIdsAreCompact,
    /// Source text offset compactness limit.
    SourceTextOffsetsAreCompact,
    /// Required source input.
    SourceInputRequired,
    /// Stable source identity requirement.
    SourceInputNeedsStableIdentity,
    /// Positive worker budget requirement.
    WorkerBudgetMustBePositive,
    /// Accepted package identity spelling and authority.
    PackageIdentityMustBeValid,
    /// Accepted package semantic version declaration.
    PackageVersionMustBeValid,
    /// Character rejected by the lexer.
    CharacterNotAccepted,
    /// Byte order mark placement rule.
    BomOnlyAllowedAtStart,
    /// Accepted line break spellings.
    LineBreaksMustBeLfOrCrlf,
    /// Identifier character set rule.
    IdentifiersMustBeAscii,
    /// Identifier spelling rule.
    IdentifierSpellingMustBeValid,
    /// Numeric suffix rule.
    OnlyImaginaryNumericSuffix,
    /// Character literal scalar count rule.
    CharacterLiteralMustContainOneScalar,
    /// Character literal terminator rule.
    CharacterLiteralNeedsTerminator,
    /// String literal terminator rule.
    StringLiteralNeedsTerminator,
    /// Layout rule for string literals over several lines.
    FollowMultilineStringLayout,
    /// Shows how to write braces in a template literal.
    EscapeTemplateBraces,
    /// Escape sequence spelling rule.
    EscapeMustBeKnown,
    /// Unicode escape scalar value rule.
    UnicodeEscapeMustBeScalar,
    /// Block comment terminator rule.
    BlockCommentNeedsTerminator,
    /// Accepted callable ABI directive forms.
    CallableAbiDirectiveMustNameSupportedAbi,
    /// Accepted directive argument forms.
    DirectiveArgumentMustHaveCompleteForm,
    /// Supply one generic argument for each declared generic parameter.
    GenericArgumentCountMustMatch,
    /// Supply the panic expression's sole message.
    PanicRequiresOneMessage,
    /// Pass a panic message without an argument name.
    PanicMessageRequiresPositionalArgument,
    /// Recovery guidance for `old` without an input.
    NameInputAfterOld,
    /// Recovery guidance for a call of `old`.
    WritePathFromOld,
    /// Recovery guidance for `old` in an asserted postcondition.
    KeepEarlierValueInBody,
    /// Recovery guidance for `self` after a name other than `old`.
    SelfMemberBelongsToOld,
    /// Where a `yield` can give its value.
    YieldBelongsToRegion,
    /// Which loops a `break` or `continue` can reach.
    LoopControlBelongsToLoop,
    /// How far `trusted`, `try`, `await` and `catch` reach.
    KeywordCoversWholeExpression,
    /// Declare the cross-module path with using in the referencing module.
    ModuleDependencyRequiresUsing,
    /// Remove a dependency declaration that has no source references.
    RemoveUnusedUsing,
    /// Remove an unread variable or state that the program does not need it.
    DiscardUnreadVariable,
    /// Remove a store whose value nothing reads.
    RemoveUnreadStore,
    /// Supply type syntax to a generic type parameter.
    GenericArgumentRequiresType,
    /// Supply a constant to a generic constant parameter.
    GenericArgumentRequiresConstant,
    /// Attach generic arguments directly to a declaration name.
    GenericApplicationRequiresDeclaredName,
    /// `Self` names the enclosing type, trait or implementation.
    SelfRequiresEnclosingType,
    /// Type-inference recovery guidance.
    TypeInferenceNeedsConstraint,
    /// A block without a value of its own has the value `unit`.
    BlockEndGivesUnit,
    /// A value of a type that implements the trait of a view can become the view.
    ImplementTraitOfView,
    /// A loop borrows its source by itself, so the source is the value and not a borrow of it.
    IterateOverBorrowedValue,
    /// Store a value in a variable, because a loop consumes a value without a name and only its borrow is `Iterable`.
    StoreValueBeforeLoop,
    /// Write `move` before the source of a loop, because only the value itself is `Iterable`, not its borrow.
    MoveIterationSource,
    /// Implement the trait that a call needs, or call it with a type that has it.
    ImplementLackedTrait,
    /// A type of the program can get the trait from its parts.
    TakeTraitFromParts,
    /// A template literal joins texts and other values.
    JoinTextsWithTemplate,
    /// An operation needs the value that a nullable one can hold.
    UsePresentValue,
    /// Ask for a trait of a type parameter in the `with(...)` clause of the function with the call or around it.
    ConstrainTypeParameter,
    /// A `using` declaration makes a named implementation of another package count.
    ImportImplementation,
    /// A receiver that names the trait with its arguments determines every parameter of the implementation.
    NameTraitArguments,
    /// Write the name of the parameter or field in front of the argument.
    NameArgument,
    /// The place takes another number type, and a conversion of the number fits it.
    ConvertNumber,
    /// The place takes a borrow of the value.
    LendValue,
    /// The place takes the value behind the borrow.
    ReadBorrowedValue,
    /// A box of a trait view can store only a value that can end anywhere.
    BoxDisposableValueInView,
    /// A trait is not a type, but a view of it or a type parameter with it can stand where a type does.
    WriteViewOfTrait,
    /// A method that consumes the value of a trait view needs the box that owns the value.
    ConsumeOwnedView,
    /// Explicit acknowledgement of an intentionally unused expression result.
    ExplicitDiscardAcknowledgesResult,
    /// Compile-time expression recovery guidance.
    ConstantExpressionMustBeEvaluable,
    /// Name only constants in a constant expression.
    ConstantReadsOnlyConstants,
    /// Pass values to a lambda through its parameters.
    PassValueToLambda,
    /// Recovery guidance for a default that a `const` function's caller may evaluate at compile time.
    ConstantDefaultMustBeEvaluable,
    /// What the condition of a module can contain.
    UseTargetPropertiesInGate,
    /// A module has one condition, without a name.
    WriteOneConditionInGate,
    /// Constant-evaluation resource-limit recovery guidance.
    ConstantEvaluationMustFitLimits,
    /// Move the condition for a type's end from the implementation to the type.
    MoveConditionToType,
    /// Declare a module trusted that contains trusted declarations.
    AddTrustedToModule,
    /// Remove the promise of a module that contains no trusted declaration.
    RemoveTrustedFromModule,
    /// Accept the trusted code of a package in the build.
    AcceptTrustedCode,
    /// Stop accepting trusted code from a package that has none.
    RemoveTrustedFromPackageEntry,
    /// Recovery guidance for a type that contains ever larger versions of a type.
    ContainSameOrSmallerTypes,
    /// Recovery guidance for a type that contains a `total` function value that takes the same type.
    DropTotalOrTakeAnotherType,
    /// Recovery guidance for a type that owns itself through a shared owner.
    KeepSharedOwnerOutside,
    /// Accepted type-layout directive forms and constraints.
    TypeLayoutDirectiveForms,
    /// Accepted union-tag directive forms and consistency rules.
    UnionTagDirectiveForms,
    /// Requirements imposed by an explicit copy contract.
    CopyContractRequirements,
    /// Guidance for constructing arrays of non-copyable values.
    ConstructArrayElementsIndividually,
    /// Move predicate control flow into a const helper.
    PredicateControlFlowRequiresConstHelper,
    /// Recovery guidance for a type that cannot be stored inline.
    StoredTypeRequiresIndirection,
    /// `as` only converts numbers where every value fits, and the standard library has the other conversions.
    ConvertNumberByRule,
    /// Write the values of the fields in braces, because the struct has no constructor without a name.
    ConstructFromFields,
    /// Name a variant, because a union is constructed through one of its variants.
    ConstructVariant,
    /// Write `.*` before the arguments, because the callable lies behind a borrow or in a box.
    DereferenceCallable,
    /// A type gets a conversion through an implementation.
    ImplementConversion,
    /// A module, an imported declaration or the language already has a name, and a declaration can't hide it.
    NameBelongsOutsideFile,
    /// Several declarations with one name are available, and a full path says which one is meant.
    NameByFullPath,
    /// `?` leaves the function early for a nullable value, as `try` does for a result.
    PropagateNullableValue,
    /// `try` leaves the function early for a result, as `?` does for a nullable value.
    PropagateResult,
    /// Recovery guidance for propagation without a compatible result boundary.
    PropagationBoundaryMustMatch,
    /// Yield exactly once on every path through the body of an array generator.
    ArrayGeneratorMustYieldOncePerElement,
    /// Remove the `break` from an array generator.
    ArrayGeneratorMustNotBreak,
    /// Copy a part of a packed value and borrow the copy.
    CopyPackedValueBeforeBorrow,
    /// Take the earlier parameter of a default value by borrow, or let callers pass the argument.
    TakeDefaultSourceByBorrow,
    /// Name a static in the `borrows(...)` clause.
    NameStaticInBorrows,
    /// The `borrows(...)` clause has to name the borrow that a static holds.
    NameStaticContentsInBorrows,
    /// Return a borrow of a static instead of storing it in an input.
    ReturnStaticBorrow,
    /// Name `external` in the `borrows(...)` clause.
    NameExternalInBorrows,
    /// Return a borrow of storage outside the program instead of storing it in an input.
    ReturnExternalBorrow,
    /// Store a value without borrows outside the program.
    StoreValueWithoutBorrows,
    /// Iterate over a range in an array generator.
    ArrayGeneratorNeedsCountedSource,
    /// Establish that the range of an array generator has as many elements as the array.
    ArrayGeneratorSourceMustMatchLength,
    /// Select the named CPU, which provides what the selected one lacks.
    SelectNewerCpu,
    /// Source contract required for callback-state access.
    CallbackStateRequirements,
    /// Recovery guidance for a refutable pattern used in an irrefutable context.
    RefutablePatternRequiresConditionalContext,
    /// Recovery guidance for a binding inside a structural boolean test.
    PatternTestMustNotBind,
    /// A pattern for the payload of a variant names its fields and covers all of them.
    MatchPayloadFieldsByName,
    /// A pattern for a nullable value names a variant of the value that can be present.
    MatchPresentValue,
    /// Recovery guidance for an ambiguous semantic selection.
    SelectionMustBeDisambiguated,
    /// Package-selection context for an external interface diagnostic.
    InterfaceDependencyContext,
    /// Exact product, target, and driver context for a native link diagnostic.
    LinkPlanContext,
    /// Recovery guidance after an external native-link tool reports an unsuccessful exit.
    ExternalToolExitRequiresCorrection,
    /// Recovery guidance for an unusable selected runtime artifact.
    RuntimeArtifactMustBeUsable,
    /// Recovery guidance for an absent required standard-library dependency.
    StandardLibraryDependencyRequired,
    /// One storage or capability requirement that deferred execution cannot satisfy.
    /// Recovery guidance for a value whose dependency cannot leave its storage scope.
    EscapingStorageDependencyResolution,
    /// Which lent borrows a result can keep.
    ResultBorrowRequiresDeclaration,
    /// How to let storage keep a borrow after the call.
    StoredBorrowRequiresOwnedInput,
    /// Recovery guidance for operations that require an asynchronous callable body.
    AsynchronousCallableRequired,
    /// How to get a callable value that calls a method.
    WrapMethodInLambda,
    /// How to get a callable value from an overload.
    NameOverloadedFunction,
    /// Recovery guidance for executable product entrypoint selection.
    ExecutableEntrypointRequired,
    /// Product-kind requirement for the entrypoint directive.
    EntrypointDirectiveRequiresExecutableProduct,
    /// Recovery guidance for a callable selected as a product entry.
    ProductEntryRequirements,
    TestEntryRequirements,
    /// Accepted forms of the test directive.
    TestDirectiveRequirements,
    /// Uniqueness requirement for source-level test identities.
    UniqueTestIdentityRequired,
    /// Visibility requirement for dependencies exposed by public declarations.
    PublicDependencyRequired,
    /// Supply the declared result on each normal callable exit.
    ReturnRequiredResult,
    /// Add an else body, or establish the condition before the conditional.
    AddElseBody,
    /// Remove or assert an implementation member's requirement, or make it follow from the trait member's.
    FollowTraitRequirement,
    /// State in the trait member that a required condition doesn't hold afterwards, or keep the condition.
    StateEndInTrait,
    /// Separate a `*` operator from the `.*` before it.
    SeparateStarFromTargetSelection,
    /// Use `.*` only on an indirection, or remove it.
    TargetSelectionNeedsIndirection,
    /// Put a comparison in parentheses when `<` was read as the start of a generic argument list.
    ParenthesizeComparison,
    /// Compare the present value of a nullable operand, because a plain value whose type can't be copied doesn't adapt to
    /// the nullable type.
    ComparePresentValue,
    /// Compare a value that a trait view or callable gives access to, because these types have no equality or order.
    CompareWhatViewOrCallableGives,
    /// Give a type the promises that a trait refinement asks of its implementation of the refined trait.
    MeetTraitRefinement,
    /// Require a trait refinement that promises a present result of a trait member, or handle the absent one.
    RequirePresentTraitResult,
    /// Compare the operands of an integer operation with a bound first, or use an explicit arithmetic policy.
    GuardIntegerOperation,
    /// Remove a source implementation with the key of a built-in one and use the built-in implementation.
    UseBuiltInImplementation,
    /// Complete or transfer the finalization obligation before ownership ends.
    ResolveFinalization,
    /// A name that exists is similar to one that doesn't.
    SimilarName,
    /// Names a declaration of an available module by its full path.
    WriteFullPath,
    /// Call the method that lets the value end without an error.
    CallFinishingMethod,
    /// Generic code can ask for a type whose values can end anywhere.
    RequireDisposableType,
    /// Supply or expose a trusted condition at its callable boundary.
    TrustedObligationEvidenceRequired,
    /// Establish what a type requires again after a change of memory that a value of the type may lead to.
    ReachedValueRequirement,
    /// State that a required condition doesn't hold afterwards, or establish it again.
    StateEndOfRequirement,
    /// Establish an ordinary requirement before the call or require it in the enclosing declaration.
    RequirementEvidenceRequired,
    /// Establish a requirement without a runtime check, because the body is evaluated at compile time.
    CompileTimeRequirementEvidenceRequired,
    /// Prove the compound execution condition from entry authority or a value branch.
    ExecutionRequirementEvidenceRequired,
    /// Show with a borrow or a promise that two places name the same storage.
    StorageEvidenceRequired,
    /// Require of a type's own finalizer or destructor only what the type requires of every value.
    LifecycleRequirementFromType,
    /// A type must itself require what a trait that it implements requires.
    RequireConditionOfSubjectType,
    /// Supply constant values that establish the selected callable requirements.
    ConstantCallArgumentsMustSatisfyRequirements,
    /// Names the asserted condition that a constant call falsified.
    FalseAssertedCondition,
    /// Preserve the owner and dependencies when transferring a witness.
    TrustedWitnessTransferRequired,
    /// Pass a smaller argument on each call that leads back to the function.
    ShrinkRecursiveArgument,
    /// Compare a loop counter with a bound and move it toward the bound on each pass.
    BoundLoopCounter,
    /// Check before an operation, such as indexing or a call with an asserted requirement, that it can't panic.
    CheckBeforePanickingOperation,
    /// Compare an index or the end of a range with the length before the access.
    CompareIndexWithLength,
    /// Call only declarations that make the promise, which the note names.
    CallPromisingDeclaration,
    /// Make a path return normally, or cover only inputs on which it can't be reached.
    ReturnOnPromisedPaths,
    /// Change a local copy instead of storage that the promise rules out changing.
    ChangeLocalCopy,
    /// Establish a postcondition on every path that returns, or promise less.
    EstablishPostcondition,
    /// Promise at least what the trait member promises.
    PromiseWhatTraitPromises,
    /// Remove an assertion that a promise to complete normally rules out.
    RemoveAssertionUnderTotal,
    /// State a condition that no runtime check can establish without `assert(...)`.
    RemoveUncheckableAssertion,
    /// State a contract condition only with values that a package interface can describe.
    StatePortableCondition,
    /// Name the changed storage in the write set, or change a local copy.
    NameChangedStorage,
    /// Allow a change of every static and `external`, or limit the code that runs.
    AllowUnlimitedCode,
    /// State a condition without a predicate that leads back to it.
    StateConditionWithoutCycle,
    /// Declare the trusted capability, which the note names, in `uses(...)`.
    DeclareTrustedCapability,
    /// Write `trusted` in front of an operation.
    AddTrustBoundary,
    /// Remove `trusted` from an expression without a trusted operation.
    RemoveTrustBoundary,
    /// Borrow an input that a postcondition mentions, or state the condition about the result.
    BorrowMentionedInput,
    /// Remove a static or `external` from the write set of a `const` function, or remove `const`.
    RemoveOutsideWrite,
    /// Borrow with `&` an entry that the call is lent only shared.
    BorrowEntryShared,
    /// Name an owned input in a `borrows(...)` clause without `&`.
    NameOwnedEntryValue,
    KeepIsolatedStorageUnreached,
    /// Remove `trusted` from a storage predicate, or vouch for it in a trusted declaration.
    VouchInTrustedPostcondition,
    /// Pass storage that nothing the callable gets can point into, or require the same of the caller.
    PassIsolatedStorage,
    /// Require the isolation that a postcondition states, or store only what can't point into the storage.
    RequireStatedIsolation,
    /// A borrow must not be stored in storage that it reaches itself.
    StoreBorrowElsewhere,
    /// The last part of a value ends first, so a part can only borrow from the parts before it.
    PutBorrowedPartFirst,
    /// A value of an unknown type goes behind a borrow only when it holds no borrow.
    StateSelfContainedOrOwnStorage,
    /// A value with a borrow doesn't go behind a borrow that generic code can't see.
    StoreCopyOrOwnStorage,
    /// A function that generic code gets states that it stores no borrow, or code that knows the types calls it.
    LimitCallableWrites,
    /// A callable value states more than its place asks for, and `as` converts it.
    ConvertCallableContract,
    /// A callable value requires more or promises less than its place states, although both types otherwise agree.
    KeepCallableTypeClauses,
    /// A template literal becomes a string with a call of its method.
    MakeStringOfTemplate,
    /// State in a callable type that a required condition doesn't hold after a call.
    StateEndInCallableType,
    /// Two types differ only in an implementation that satisfies a trait constraint.
    UseSameImplementation,
    /// Storage gets a value back after one moved out through a raw pointer.
    WriteMovedValueBack,
    /// Keep a value with its own storage or cleanup in a static.
    KeepUniqueValueInStatic,
    /// Compute one constant in a cycle without reading the others.
    BreakConstantCycle,
    /// Suggests how a constant whose evaluation panics gets a value.
    ConstantMustNotPanic,
    /// Give a compile-time operator operands that its built-in form accepts.
    ConstantOperationNeedsAcceptedOperands,
    FinishBorrowBeforeAccess,
    /// Two elements or ranges of a value can be borrowed together when the program shows that they differ.
    ShowElementsDiffer,
    LetOneValueBorrowTheOther,
    MakeStorageMutable,
    /// Assign through a binding's borrow with `.*` to change the value that it borrows.
    WriteThroughBorrow,
    /// Assign to storage that has a name, because nothing keeps the changed value.
    AssignToNamedStorage,
    TakeOwnershipOrCopy,
    BorrowUnsizedStorage,
    /// `none` needs a type with `?`.
    NullableTypeRequired,
    CheckActiveVariant,
    CheckValuePresence,
    FinishBeforeSynchronousEnd,
    RestoreMovedPart,
    StoreCleanupValueElsewhere,
    LimitDestructorCallEffects,
    BreakStaticCycle,
    MarkStaticThreadLocal,
    /// Give a static a type whose values can end anywhere, because no code finishes a static.
    EndStaticAnywhere,
    /// Keep borrows out of what a `Guarded` in a static holds, because a static outlives every borrow.
    GuardSelfContainedContent,
    /// Give a product static a type that threads can share, because every thread can reach it.
    ShareProductStatic,
    /// Keep main-thread state in a value that the main thread owns, because a thread-local static has an instance on
    /// every thread.
    KeepMainThreadStateOwned,
    /// Make a cursor's `next` get closer to its end before it returns an element.
    ShrinkCursorBeforeElement,
    /// Make a cursor's `remaining` return the exact number of elements that are left, or `none`.
    KeepRemainingExact,
    /// Implement `FiniteIterator` for a cursor so that `all` and `any` can iterate it.
    ImplementFiniteIterator,
    /// Make an implementation's `with(...)` clause need its trait only for smaller types than its own.
    NeedTraitForSmallerTypes,
    /// Implement the trait that a refinement refines instead of the refinement.
    ImplementRefinedTrait,
    /// Refine the trait that the named refinement refines, and restate its contracts too.
    RefineTraitItself,
    /// A type gets a copy contract from a directive on its declaration.
    DeclareCopyableParts,
    /// Write an implementation of a trait that a type can't get from its parts.
    ImplementTraitNotFromParts,
    /// Name a trait only once in a `@parts(...)` directive.
    NamePartsTraitOnce,
    /// Implement a trait for the type of a part, so that the whole type can get it.
    ImplementTraitForPart,
    /// A type gets a trait from its parts or from an implementation, not from both.
    ChooseTraitSource,
    /// The directives that a struct or union takes.
    UseTypeDirective,
    FixStaticSelfReferenceArguments,
    MeetStaticConstraints,
    StateConditionForTypeParameters,
    /// Pass a value whose type satisfies the type condition that the called declaration states.
    CallNeedsTypeCondition,
    /// A call has to write the generic arguments that its arguments don't decide.
    WriteGenericArguments,
    ChangeFieldTypeOrStateCondition,
    ImplementForSatisfyingTypes,
    /// The constraint of a type that its arguments don't meet.
    NameUnmetTypeConstraint,
    MeetTypeConstraints,
    MeetTraitConstraints,
    ConstrainRefinedTrait,
    /// How to use a member of a constrained implementation.
    MeetMemberImplementation,
    SeparateOverlappingImplementations,
    AddBehaviorOutsideType,
    GroupImplementationOverloads,
    ListMatchingImplementations,
    ListInOneOverloadFamily,
    DistinguishOverloadArms,
    StoreRecursiveFieldIndirectly,
    EndValueBeforeAwait,
    MarkTrustedPredicate,
    DeclareOppositePredicate,
}

impl DiagnosticNoteKind {
    /// Returns the stable machine key for this note category.
    // rust-style: allow(function-too-large, reason = "diagnostic note keys form one exhaustive flat mapping")
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::DocumentFailureLocation => "document_failure_location",
            Self::RebuildRetainedProduct => "rebuild_retained_product",
            Self::CopyLlvmLibraryToCompiler => "copy_llvm_library_to_compiler",
            Self::SourceFileMustBeReadable => "source_file_must_be_readable",
            Self::SourceMustBeUtf8 => "source_must_be_utf8",
            Self::SourceMustMatchFormatterOutput => "source_must_match_formatter_output",
            Self::SourceIdsAreCompact => "source_ids_are_compact",
            Self::SourceTextOffsetsAreCompact => "source_text_offsets_are_compact",
            Self::SourceInputRequired => "source_input_required",
            Self::SourceInputNeedsStableIdentity => "source_input_needs_stable_identity",
            Self::WorkerBudgetMustBePositive => "worker_budget_must_be_positive",
            Self::PackageIdentityMustBeValid => "package_identity_must_be_valid",
            Self::PackageVersionMustBeValid => "package_version_must_be_valid",
            Self::CharacterNotAccepted => "character_not_accepted",
            Self::BomOnlyAllowedAtStart => "bom_only_allowed_at_start",
            Self::LineBreaksMustBeLfOrCrlf => "line_breaks_must_be_lf_or_crlf",
            Self::IdentifiersMustBeAscii => "identifiers_must_be_ascii",
            Self::IdentifierSpellingMustBeValid => "identifier_spelling_must_be_valid",
            Self::OnlyImaginaryNumericSuffix => "only_imaginary_numeric_suffix",
            Self::CharacterLiteralMustContainOneScalar => "character_literal_must_contain_one_scalar",
            Self::CharacterLiteralNeedsTerminator => "character_literal_needs_terminator",
            Self::StringLiteralNeedsTerminator => "string_literal_needs_terminator",
            Self::FollowMultilineStringLayout => "follow_multiline_string_layout",
            Self::EscapeTemplateBraces => "escape_template_braces",
            Self::EscapeMustBeKnown => "escape_must_be_known",
            Self::UnicodeEscapeMustBeScalar => "unicode_escape_must_be_scalar",
            Self::BlockCommentNeedsTerminator => "block_comment_needs_terminator",
            Self::CallableAbiDirectiveMustNameSupportedAbi => "callable_abi_directive_must_name_supported_abi",
            Self::DirectiveArgumentMustHaveCompleteForm => "directive_argument_must_have_complete_form",
            Self::GenericArgumentCountMustMatch => "generic_argument_count_must_match",
            Self::PanicRequiresOneMessage => "panic_requires_one_message",
            Self::PanicMessageRequiresPositionalArgument => "panic_message_requires_positional_argument",
            Self::NameInputAfterOld => "name_input_after_old",
            Self::WritePathFromOld => "write_path_from_old",
            Self::KeepEarlierValueInBody => "keep_earlier_value_in_body",
            Self::SelfMemberBelongsToOld => "self_member_belongs_to_old",
            Self::YieldBelongsToRegion => "yield_belongs_to_region",
            Self::LoopControlBelongsToLoop => "loop_control_belongs_to_loop",
            Self::KeywordCoversWholeExpression => "keyword_covers_whole_expression",
            Self::ModuleDependencyRequiresUsing => "module_dependency_requires_using",
            Self::RemoveUnusedUsing => "remove_unused_using",
            Self::DiscardUnreadVariable => "discard_unread_variable",
            Self::RemoveUnreadStore => "remove_unread_store",
            Self::GenericArgumentRequiresType => "generic_argument_requires_type",
            Self::GenericArgumentRequiresConstant => "generic_argument_requires_constant",
            Self::GenericApplicationRequiresDeclaredName => "generic_application_requires_declared_name",
            Self::SelfRequiresEnclosingType => "self_requires_enclosing_type",
            Self::TypeInferenceNeedsConstraint => "type_inference_needs_constraint",
            Self::BlockEndGivesUnit => "block_end_gives_unit",
            Self::ImplementTraitOfView => "implement_trait_of_view",
            Self::ImportImplementation => "import_implementation",
            Self::NameTraitArguments => "name_trait_arguments",
            Self::NameArgument => "name_argument",
            Self::ConvertNumber => "convert_number",
            Self::LendValue => "lend_value",
            Self::ReadBorrowedValue => "read_borrowed_value",
            Self::IterateOverBorrowedValue => "iterate_over_borrowed_value",
            Self::StoreValueBeforeLoop => "store_value_before_loop",
            Self::MoveIterationSource => "move_iteration_source",
            Self::ImplementLackedTrait => "implement_lacked_trait",
            Self::TakeTraitFromParts => "take_trait_from_parts",
            Self::JoinTextsWithTemplate => "join_texts_with_template",
            Self::UsePresentValue => "use_present_value",
            Self::ConstrainTypeParameter => "constrain_type_parameter",
            Self::BoxDisposableValueInView => "box_disposable_value_in_view",
            Self::WriteViewOfTrait => "write_view_of_trait",
            Self::ConsumeOwnedView => "consume_owned_view",
            Self::ExplicitDiscardAcknowledgesResult => "explicit_discard_acknowledges_result",
            Self::ConstantExpressionMustBeEvaluable => "constant_expression_must_be_evaluable",
            Self::ConstantReadsOnlyConstants => "constant_reads_only_constants",
            Self::PassValueToLambda => "pass_value_to_lambda",
            Self::ConstantDefaultMustBeEvaluable => "constant_default_must_be_evaluable",
            Self::UseTargetPropertiesInGate => "use_target_properties_in_gate",
            Self::WriteOneConditionInGate => "write_one_condition_in_gate",
            Self::ConstantEvaluationMustFitLimits => "constant_evaluation_must_fit_limits",
            Self::MoveConditionToType => "move_condition_to_type",
            Self::AddTrustedToModule => "add_trusted_to_module",
            Self::RemoveTrustedFromModule => "remove_trusted_from_module",
            Self::AcceptTrustedCode => "accept_trusted_code",
            Self::RemoveTrustedFromPackageEntry => "remove_trusted_from_package_entry",
            Self::ContainSameOrSmallerTypes => "contain_same_or_smaller_types",
            Self::DropTotalOrTakeAnotherType => "drop_total_or_take_another_type",
            Self::KeepSharedOwnerOutside => "keep_shared_owner_outside",
            Self::TypeLayoutDirectiveForms => "type_layout_directive_forms",
            Self::UnionTagDirectiveForms => "union_tag_directive_forms",
            Self::CopyContractRequirements => "copy_contract_requirements",
            Self::ConstructArrayElementsIndividually => "construct_array_elements_individually",
            Self::PredicateControlFlowRequiresConstHelper => "predicate_control_flow_requires_const_helper",
            Self::StoredTypeRequiresIndirection => "stored_type_requires_indirection",
            Self::ConvertNumberByRule => "convert_number_by_rule",
            Self::ConstructFromFields => "construct_from_fields",
            Self::ConstructVariant => "construct_variant",
            Self::DereferenceCallable => "dereference_callable",
            Self::ImplementConversion => "implement_conversion",
            Self::NameBelongsOutsideFile => "name_belongs_outside_file",
            Self::NameByFullPath => "name_by_full_path",
            Self::PropagateNullableValue => "propagate_nullable_value",
            Self::PropagateResult => "propagate_result",
            Self::PropagationBoundaryMustMatch => "propagation_boundary_must_match",
            Self::ArrayGeneratorMustYieldOncePerElement => "array_generator_must_yield_once_per_element",
            Self::ArrayGeneratorMustNotBreak => "array_generator_must_not_break",
            Self::CopyPackedValueBeforeBorrow => "copy_packed_value_before_borrow",
            Self::TakeDefaultSourceByBorrow => "take_default_source_by_borrow",
            Self::NameStaticInBorrows => "name_static_in_borrows",
            Self::ReturnStaticBorrow => "return_static_borrow",
            Self::NameExternalInBorrows => "name_external_in_borrows",
            Self::ReturnExternalBorrow => "return_external_borrow",
            Self::StoreValueWithoutBorrows => "store_value_without_borrows",
            Self::NameStaticContentsInBorrows => "name_static_contents_in_borrows",
            Self::ArrayGeneratorNeedsCountedSource => "array_generator_needs_counted_source",
            Self::ArrayGeneratorSourceMustMatchLength => "array_generator_source_must_match_length",
            Self::SelectNewerCpu => "select_newer_cpu",
            Self::CallbackStateRequirements => "callback_state_requirements",
            Self::RefutablePatternRequiresConditionalContext => "refutable_pattern_requires_conditional_context",
            Self::PatternTestMustNotBind => "pattern_test_must_not_bind",
            Self::MatchPayloadFieldsByName => "match_payload_fields_by_name",
            Self::MatchPresentValue => "match_present_value",
            Self::SelectionMustBeDisambiguated => "selection_must_be_disambiguated",
            Self::InterfaceDependencyContext => "interface_dependency_context",
            Self::LinkPlanContext => "link_plan_context",
            Self::ExternalToolExitRequiresCorrection => "external_tool_exit_requires_correction",
            Self::RuntimeArtifactMustBeUsable => "runtime_artifact_must_be_usable",
            Self::StandardLibraryDependencyRequired => "standard_library_dependency_required",
            Self::EscapingStorageDependencyResolution => "escaping_storage_dependency_resolution",
            Self::ResultBorrowRequiresDeclaration => "result_borrow_requires_declaration",
            Self::StoredBorrowRequiresOwnedInput => "stored_borrow_requires_owned_input",
            Self::AsynchronousCallableRequired => "asynchronous_callable_required",
            Self::WrapMethodInLambda => "wrap_method_in_lambda",
            Self::NameOverloadedFunction => "name_overloaded_function",
            Self::ExecutableEntrypointRequired => "executable_entrypoint_required",
            Self::EntrypointDirectiveRequiresExecutableProduct => "entrypoint_directive_requires_executable_product",
            Self::ProductEntryRequirements => "product_entry_requirements",
            Self::TestEntryRequirements => "test_entry_requirements",
            Self::TestDirectiveRequirements => "test_directive_requirements",
            Self::UniqueTestIdentityRequired => "unique_test_identity_required",
            Self::PublicDependencyRequired => "public_dependency_required",
            Self::ReturnRequiredResult => "return_required_result",
            Self::AddElseBody => "add_else_body",
            Self::StateEndInTrait => "state_end_in_trait",
            Self::FollowTraitRequirement => "follow_trait_requirement",
            Self::SeparateStarFromTargetSelection => "separate_star_from_target_selection",
            Self::TargetSelectionNeedsIndirection => "target_selection_needs_indirection",
            Self::ParenthesizeComparison => "parenthesize_comparison",
            Self::ComparePresentValue => "compare_present_value",
            Self::CompareWhatViewOrCallableGives => "compare_what_view_or_callable_gives",
            Self::MeetTraitRefinement => "meet_trait_refinement",
            Self::RequirePresentTraitResult => "require_present_trait_result",
            Self::GuardIntegerOperation => "guard_integer_operation",
            Self::UseBuiltInImplementation => "use_built_in_implementation",
            Self::ResolveFinalization => "resolve_finalization",
            Self::SimilarName => "similar_name",
            Self::WriteFullPath => "write_full_path",
            Self::CallFinishingMethod => "call_finishing_method",
            Self::RequireDisposableType => "require_disposable_type",
            Self::TrustedObligationEvidenceRequired => "trusted_obligation_evidence_required",
            Self::StateEndOfRequirement => "state_end_of_requirement",
            Self::ReachedValueRequirement => "reached_value_requirement",
            Self::RequirementEvidenceRequired => "requirement_evidence_required",
            Self::CompileTimeRequirementEvidenceRequired => "compile_time_requirement_evidence_required",
            Self::ExecutionRequirementEvidenceRequired => "execution_requirement_evidence_required",
            Self::StorageEvidenceRequired => "storage_evidence_required",
            Self::LifecycleRequirementFromType => "lifecycle_requirement_from_type",
            Self::RequireConditionOfSubjectType => "require_condition_of_subject_type",
            Self::ConstantCallArgumentsMustSatisfyRequirements => "constant_call_arguments_must_satisfy_requirements",
            Self::TrustedWitnessTransferRequired => "trusted_witness_transfer_required",
            Self::FalseAssertedCondition => "false_asserted_condition",
            Self::ShrinkRecursiveArgument => "shrink_recursive_argument",
            Self::BoundLoopCounter => "bound_loop_counter",
            Self::CheckBeforePanickingOperation => "check_before_panicking_operation",
            Self::CompareIndexWithLength => "compare_index_with_length",
            Self::CallPromisingDeclaration => "call_promising_declaration",
            Self::ReturnOnPromisedPaths => "return_on_promised_paths",
            Self::ChangeLocalCopy => "change_local_copy",
            Self::EstablishPostcondition => "establish_postcondition",
            Self::PromiseWhatTraitPromises => "promise_what_trait_promises",
            Self::RemoveAssertionUnderTotal => "remove_assertion_under_total",
            Self::RemoveUncheckableAssertion => "remove_uncheckable_assertion",
            Self::StatePortableCondition => "state_portable_condition",
            Self::NameChangedStorage => "name_changed_storage",
            Self::AllowUnlimitedCode => "allow_unlimited_code",
            Self::StateConditionWithoutCycle => "state_condition_without_cycle",
            Self::DeclareTrustedCapability => "declare_trusted_capability",
            Self::AddTrustBoundary => "add_trust_boundary",
            Self::RemoveTrustBoundary => "remove_trust_boundary",
            Self::BorrowMentionedInput => "borrow_mentioned_input",
            Self::RemoveOutsideWrite => "remove_outside_write",
            Self::BorrowEntryShared => "borrow_entry_shared",
            Self::NameOwnedEntryValue => "name_owned_entry_value",
            Self::KeepIsolatedStorageUnreached => "keep_isolated_storage_unreached",
            Self::VouchInTrustedPostcondition => "vouch_in_trusted_postcondition",
            Self::PassIsolatedStorage => "pass_isolated_storage",
            Self::RequireStatedIsolation => "require_stated_isolation",
            Self::StoreBorrowElsewhere => "store_borrow_elsewhere",
            Self::PutBorrowedPartFirst => "put_borrowed_part_first",
            Self::StateSelfContainedOrOwnStorage => "state_self_contained_or_own_storage",
            Self::StoreCopyOrOwnStorage => "store_copy_or_own_storage",
            Self::LimitCallableWrites => "limit_callable_writes",
            Self::StateEndInCallableType => "state_end_in_callable_type",
            Self::ConvertCallableContract => "convert_callable_contract",
            Self::KeepCallableTypeClauses => "keep_callable_type_clauses",
            Self::MakeStringOfTemplate => "make_string_of_template",
            Self::UseSameImplementation => "use_same_implementation",
            Self::WriteMovedValueBack => "write_moved_value_back",
            Self::KeepUniqueValueInStatic => "keep_unique_value_in_static",
            Self::BreakConstantCycle => "break_constant_cycle",
            Self::ConstantMustNotPanic => "constant_must_not_panic",
            Self::ConstantOperationNeedsAcceptedOperands => "constant_operation_needs_accepted_operands",
            Self::FinishBorrowBeforeAccess => "finish_borrow_before_access",
            Self::ShowElementsDiffer => "show_elements_differ",
            Self::LetOneValueBorrowTheOther => "let_one_value_borrow_the_other",
            Self::MakeStorageMutable => "make_storage_mutable",
            Self::WriteThroughBorrow => "write_through_borrow",
            Self::AssignToNamedStorage => "assign_to_named_storage",
            Self::TakeOwnershipOrCopy => "take_ownership_or_copy",
            Self::BorrowUnsizedStorage => "borrow_unsized_storage",
            Self::NullableTypeRequired => "nullable_type_required",
            Self::CheckActiveVariant => "check_active_variant",
            Self::CheckValuePresence => "check_value_presence",
            Self::FinishBeforeSynchronousEnd => "finish_before_synchronous_end",
            Self::RestoreMovedPart => "restore_moved_part",
            Self::StoreCleanupValueElsewhere => "store_cleanup_value_elsewhere",
            Self::LimitDestructorCallEffects => "limit_destructor_call_effects",
            Self::BreakStaticCycle => "break_static_cycle",
            Self::MarkStaticThreadLocal => "mark_static_thread_local",
            Self::EndStaticAnywhere => "end_static_anywhere",
            Self::GuardSelfContainedContent => "guard_self_contained_content",
            Self::ShareProductStatic => "share_product_static",
            Self::KeepMainThreadStateOwned => "keep_main_thread_state_owned",
            Self::ShrinkCursorBeforeElement => "shrink_cursor_before_element",
            Self::KeepRemainingExact => "keep_remaining_exact",
            Self::ImplementFiniteIterator => "implement_finite_iterator",
            Self::NeedTraitForSmallerTypes => "need_trait_for_smaller_types",
            Self::ImplementRefinedTrait => "implement_refined_trait",
            Self::RefineTraitItself => "refine_trait_itself",
            Self::DeclareCopyableParts => "declare_copyable_parts",
            Self::ImplementTraitNotFromParts => "implement_trait_not_from_parts",
            Self::NamePartsTraitOnce => "name_parts_trait_once",
            Self::ImplementTraitForPart => "implement_trait_for_part",
            Self::ChooseTraitSource => "choose_trait_source",
            Self::UseTypeDirective => "use_type_directive",
            Self::FixStaticSelfReferenceArguments => "fix_static_self_reference_arguments",
            Self::MeetStaticConstraints => "meet_static_constraints",
            Self::StateConditionForTypeParameters => "state_condition_for_type_parameters",
            Self::CallNeedsTypeCondition => "call_needs_type_condition",
            Self::WriteGenericArguments => "write_generic_arguments",
            Self::ChangeFieldTypeOrStateCondition => "change_field_type_or_state_condition",
            Self::ImplementForSatisfyingTypes => "implement_for_satisfying_types",
            Self::NameUnmetTypeConstraint => "name_unmet_type_constraint",
            Self::MeetTypeConstraints => "meet_type_constraints",
            Self::MeetTraitConstraints => "meet_trait_constraints",
            Self::ConstrainRefinedTrait => "constrain_refined_trait",
            Self::MeetMemberImplementation => "meet_member_implementation",
            Self::SeparateOverlappingImplementations => "separate_overlapping_implementations",
            Self::AddBehaviorOutsideType => "add_behavior_outside_type",
            Self::GroupImplementationOverloads => "group_implementation_overloads",
            Self::ListMatchingImplementations => "list_matching_implementations",
            Self::ListInOneOverloadFamily => "list_in_one_overload_family",
            Self::DistinguishOverloadArms => "distinguish_overload_arms",
            Self::StoreRecursiveFieldIndirectly => "store_recursive_field_indirectly",
            Self::EndValueBeforeAwait => "end_value_before_await",
            Self::MarkTrustedPredicate => "mark_trusted_predicate",
            Self::DeclareOppositePredicate => "declare_opposite_predicate",
        }
    }
}
