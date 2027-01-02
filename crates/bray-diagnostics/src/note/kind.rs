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
    /// A place needs the value that a future gives.
    AwaitFuture,
    /// A place needs the value that a `Result` can hold.
    HandleResult,
    /// A `try` applies to a whole operation although only the first operand can be an error.
    ParenthesizeTriedValue,
    /// A place needs a `Result`, but the program gives the value or the error alone.
    GiveResult,
    /// A place needs text for a number, a character or a truth value.
    FormatValue,
    /// A condition is a number.
    CompareNumber,
    /// A conversion would have to read a number from a text.
    ParseNumber,
    /// A loop goes through a text.
    IterateOverCharacters,
    /// A function without a result type returns a value.
    DeclareResultType,
    /// Ask for a trait of a type parameter in the `with(...)` clause of the function with the call or around it.
    ConstrainTypeParameter,
    /// A `using` declaration makes a named implementation of another package count.
    ImportImplementation,
    /// A receiver that names the trait with its arguments determines every parameter of the implementation.
    NameTraitArguments,
    /// Write the name of the parameter or field in front of the argument.
    NameArgument,
    /// Give a value to a parameter or a field.
    SupplyInput,
    /// Lists the names of the parameters or fields.
    UseInputName,
    /// The place takes another number type, and a conversion of the number fits it.
    ConvertNumber,
    /// A local is a number of another type only because nothing says which one it is.
    TypeNumber,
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
    ReduceConstantEvaluationWork,
    /// Suggests a loop in place of a constant function that calls itself too deeply.
    ReplaceConstantRecursion,
    /// Move the condition for a type's end from the implementation to the type.
    MoveConditionToType,
    /// Declare a module trusted that contains trusted declarations.
    AddTrustedToModule,
    /// Remove the promise of a module that has no reason to be trusted.
    RemoveTrustedFromModule,
    /// Use a public declaration, or declare the module trusted that uses an internal one.
    AddTrustedForInternalUse,
    /// Accept the trusted code of a package in the build.
    AcceptTrustedCode,
    /// Accept a standard library and a runtime that are not official.
    AcceptUnofficialToolchain,
    /// Restore the official standard library and runtime.
    ReinstallToolchain,
    /// An unofficial standard library or runtime can run any code in the program.
    UnofficialToolchainIsTrusted,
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
    /// Yield exactly once on every path through a round that gives the value for a part.
    YieldOncePerPart,
    /// Remove the `break` from the construction of a value from its parts.
    PartsConstructionMustNotBreak,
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
    /// Recovery guidance for a value whose dependency cannot leave its storage scope.
    EscapingStorageDependencyResolution,
    /// How a called function says that its result doesn't keep a borrow.
    LimitResultBorrows,
    /// How a called function says that it doesn't store a borrow.
    LimitWrittenStorage,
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
    /// Put the type of an array or a slice in parentheses after `box`, where brackets hold a storage policy.
    ParenthesizeBoxedArray,
    /// A block at the start of a statement ends at its closing brace, and only parentheses let the expression continue.
    ParenthesizeLeadingBlock,
    /// A `match` gives a value for the rejected case of a pattern, because a `let` has no `else`.
    MatchRefutableBinding,
    /// An expression in a block ends with `;`, and only `yield` or `return` gives its value.
    EndBlockExpression,
    /// Compare the present value of a nullable operand, because a plain value whose type can't be copied doesn't adapt to
    /// the nullable type.
    ComparePresentValue,
    /// Compare a value that a trait view or callable gives access to, because these types have no equality or order.
    CompareWhatViewOrCallableGives,
    /// Give a type the promises that a trait refinement asks of its implementation of the refined trait.
    MeetTraitRefinement,
    /// Give a call the type that a constraint of the called function needs to be equal to another one.
    GiveRequiredType,
    /// Call a function with types and values that meet a condition of its `with(...)` clause.
    MeetGenericCondition,
    /// Require a trait refinement that promises a present result of a trait member, or handle the absent one.
    RequirePresentTraitResult,
    /// Require that the result of an integer operation exists, calculate with a wider type or use an explicit arithmetic
    /// policy.
    RequireIntegerOperation,
    /// Compare the operands of an integer operation with a bound first, or use an explicit arithmetic policy.
    GuardIntegerOperation,
    /// Remove a source implementation with the key of a built-in one and use the built-in implementation.
    UseBuiltInImplementation,
    /// Complete or transfer the finalization obligation before ownership ends.
    ResolveFinalization,
    /// A name that exists is similar to one that doesn't.
    SimilarName,
    /// Names the union of a variant that stands alone where nothing expects that union.
    NameVariantByUnion,
    /// Shows how Bray writes something that other languages have under the written name.
    BraySpelling,
    /// Names the type of a value that has no member with the written name.
    TypeWithoutMember,
    /// Only what a `with(...)` clause says about a type parameter can be used.
    TypeParameterWithoutMember,
    /// Names a trait with the missing member, which a `with(...)` clause can ask for.
    AskForTraitWithMember,
    /// Take the value out of a nullable before using a member of it.
    TakePresentValue,
    /// A member is a value and not a function, so it needs no parentheses.
    ReadMemberWithoutCall,
    /// Names the members that find an element in a value without an index operation.
    FindElementByMember,
    /// Names the type of a value that a `with` expression can't enter.
    TypeWithoutEnter,
    /// Names a declaration of an available module by its full path.
    WriteFullPath,
    /// Call the method that lets the value end without an error.
    CallFinishingMethod,
    /// Yield the value from the body of a `with` expression, and leave after the expression.
    YieldFromScopedBody,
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
    /// A parameter of a callable has another name than in the callable type that its place needs.
    UseExpectedParameterName,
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
    /// A field changes only when its declaration has `mut`.
    MakeFieldMutable,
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
    /// Where a loop over the parts of a value can stand.
    UsePartsInMarkedImplementation,
    /// Use one loop after the other.
    SeparatePartsLoops,
    /// How and where a value can be constructed from its parts.
    ConstructFromParts,
    /// Write the implementation for a type parameter.
    ImplementForTypeParameter,
    /// Use each part only in the body of its loop.
    KeepPartInLoop,
    /// Implement a trait for the type of a part, so that the whole type can get it.
    ImplementTraitForPart,
    /// A type gets a trait from its parts or from an implementation, not from both.
    ChooseTraitSource,
    /// Remove a trait from `@parts(...)` that the type already has.
    LeaveOutPartTrait,
    /// A tuple has no type name, so it can't get a trait whose implementation constructs a value from its parts.
    UseStructForTuple,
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
