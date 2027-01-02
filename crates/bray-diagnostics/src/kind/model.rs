//! Stable diagnostic category inventory and machine identities.

// rust-style: allow(module-too-large, reason = "diagnostic kinds and their exhaustive stable mappings form one cohesive protocol inventory")

use crate::category::define_diagnostic_categories;
use crate::code::DiagnosticCode;

const REQUEST_PRODUCT_EMISSION_KEY: &str = "request_unsupported_product_emission";
const DECLARATION_VISIBILITY_KEY: &str = "declaration_conflicting_module_visibility";
const INTERFACE_CONSTANT_BODY_KEY: &str = "interface_constant_callable_body_unavailable";
const INTERFACE_EXECUTABLE_TEMPLATE_KEY: &str = "interface_executable_template_unavailable";
const CHECKING_PROPAGATION_BOUNDARY_KEY: &str = "checking_no_compatible_propagation_boundary";

define_diagnostic_categories! {
    /// Locale-neutral category for a compiler diagnostic.
    ///
    /// Variants are grouped by owning phase.
    DiagnosticKind;
    /// A requested source file could not be read.
    SourceFileReadFailed,
    /// Source input contains bytes that are not valid UTF-8.
    SourceInvalidUtf8,
    /// Source input count cannot fit in compact source IDs.
    SourceTooManyInputs,
    /// Source text is too large for compact byte offsets.
    SourceTextTooLarge,
    /// The compilation request does not contain any source inputs.
    RequestMissingSourceInput,
    /// A compilation request source input is not valid.
    RequestInvalidSourceInput,
    /// An ordinary compilation request claims a reserved standard library package identity.
    RequestReservedPackageIdentity,
    /// Standard library source authority is applied to a package outside the reserved namespace.
    RequestStandardLibraryPackageIdentityRequired,
    /// A selected package artifact could not be read.
    PackageArtifactReadFailed,
    /// A compiled package artifact could not be written.
    PackageArtifactWriteFailed,
    /// A configured standard library manifest is invalid.
    StandardLibraryManifestInvalid,
    /// A configured standard library artifact has an unexpected byte length.
    StandardLibraryArtifactLengthMismatch,
    /// A configured standard library artifact has an unexpected digest.
    StandardLibraryArtifactDigestMismatch,
    /// A configured standard library bundle does not support the selected target.
    StandardLibraryTargetUnavailable,
    /// A configured standard library target requires another runtime ABI.
    StandardLibraryRuntimeAbiMismatch,
    /// A signature of the selected standard library or runtime could not be read.
    ToolchainSignatureReadFailed,
    /// The selected standard library or runtime has no official signature.
    ToolchainSignatureMissing,
    /// The signature of the selected standard library or runtime is wrong.
    ToolchainSignatureWrong,
    /// A package takes a reserved standard library name in a compiler that accepts only the official library.
    UnofficialStandardLibraryNotAccepted,
    /// The command accepts an unofficial standard library and runtime.
    UnofficialToolchainAccepted,
    /// A compilation request selects one logical source more than once.
    RequestDuplicateSourceInput,
    /// The requested worker budget is not valid.
    RequestInvalidWorkerBudget,
    /// The selected target lacks one required host toolchain component for product emission.
    RequestUnsupportedProductEmission,
    /// An inspection report could not be written to its requested file.
    InspectionReportWriteFailed,
    /// A compiler profile report could not be written to its requested file.
    CompilerProfileWriteFailed,
    /// Selected runtime artifact metadata could not be read.
    RuntimeArtifactMetadataReadFailed,
    /// Selected runtime artifact metadata is malformed or unsupported.
    RuntimeArtifactMetadataInvalid,
    /// Selected runtime artifact metadata targets another compilation target.
    RuntimeArtifactTargetMismatch,
    /// Selected runtime artifact metadata implements another runtime ABI.
    RuntimeArtifactAbiMismatch,
    /// A required Bray project manifest could not be read.
    ProjectManifestReadFailed,
    /// A declared source generator could not produce its exact source inventory.
    ProjectGeneratorFailed,
    /// A Bray project manifest does not match the serialized schema.
    ProjectManifestParseFailed,
    /// A Bray project manifest selects an unsupported format revision.
    ProjectManifestUnsupportedFormat,
    /// A Bray project manifest contains a non-portable path.
    ProjectManifestInvalidPath,
    /// A Bray project manifest contains an invalid package, product, feature, root, or target name.
    ProjectManifestInvalidName,
    /// A Bray project manifest omits a required selection.
    ProjectManifestMissingSelection,
    /// A Bray workspace manifest omits its root package.
    ProjectManifestMissingRootPackage,
    /// A Bray project selects a feature not declared by its package.
    ProjectManifestUndeclaredFeature,
    /// A workspace accepts trusted code from a package that has no trusted module.
    ProjectManifestUnneededTrust,
    /// A Bray product selects a source root not declared by its package.
    ProjectManifestUnknownSourceRoot,
    /// A Bray product selects a target not declared by its workspace.
    ProjectManifestUnknownTarget,
    /// A Bray workspace target selects a CPU that the target does not offer.
    ProjectManifestUnknownCpu,
    /// A Bray target predicate names a property outside the language-defined target profile.
    ProjectManifestUnknownTargetPredicateProperty,
    /// A Bray target predicate supplies a literal category its property does not accept.
    ProjectManifestTargetPredicateValueKindMismatch,
    /// A non-test Bray product declares a sibling library under test.
    ProjectManifestUnexpectedTestedLibrary,
    /// A Bray package manifest declares an invalid semantic version.
    ProjectPackageVersionInvalid,
    /// A Bray package inherits a version that its workspace does not declare.
    ProjectPackageVersionMissingWorkspace,
    /// An ordinary project package claims the reserved standard library namespace.
    ProjectPackageIdentityReserved,
    /// A standard library project package is outside the reserved namespace.
    ProjectStandardLibraryPackageIdentityRequired,
    /// A standard library workspace does not select exact package `std` as its root.
    ProjectStandardLibraryRootPackageRequired,
    /// A Bray project manifest repeats one canonical selection.
    ProjectManifestDuplicateSelection,
    /// A declared Bray source root cannot be read as a project-owned source tree.
    ProjectSourceRootInvalid,
    /// The host failed to read a declared Bray source root.
    ProjectSourceRootReadFailed,
    /// The host failed to read a workspace package path.
    ProjectWorkspacePackagePathReadFailed,
    /// A declared Bray source tree contains a symbolic link.
    ProjectSourceRootContainsSymlink,
    /// A declared Bray source tree contains a non-UTF-8 path.
    ProjectSourceRootContainsNonUtf8Path,
    /// A package depends on a package absent from the explicit workspace inventory.
    ProjectDependencyPackageUnknown,
    /// A package dependency selects a product absent from its package.
    ProjectDependencyProductUnknown,
    /// A package dependency selects a product that is not a library.
    ProjectDependencyProductNotLibrary,
    /// A dependency product is unavailable for an active edge target.
    ProjectDependencyProductTargetUnavailable,
    /// Declared package or product dependencies form a cycle.
    ProjectDependencyCycle,
    /// A Bray Tack command selection is absent from the explicit project graph.
    ProjectCommandSelectionInvalid,
    /// A Bray Tack project operation failed.
    ProjectCommandFailed,
    /// A Bray Tack initialization package identity is invalid.
    ProjectInitializationIdentityInvalid,
    /// A Bray Tack initialization output path already exists.
    ProjectInitializationPathConflict,
    /// A Bray Tack initialization output could not be written.
    ProjectInitializationWriteFailed,
    /// Selected Bray source does not match deterministic formatter output.
    FormatterSourceNotFormatted,
    /// Selected formatter source contains bytes that are not valid UTF-8.
    FormatterSourceInvalidUtf8,
    /// Selected formatter source is too large for compact syntax offsets.
    FormatterSourceTooLarge,
    /// Formatted Bray source could not be written to its selected file.
    FormatterSourceWriteFailed,
    /// Selected Bray source was left unformatted because it has syntax errors.
    FormatterSourceHasSyntaxErrors,
    /// An explicitly selected formatter configuration could not be read.
    FormatterConfigurationReadFailed,
    /// An explicitly selected formatter configuration is malformed.
    FormatterConfigurationMalformed,
    /// A formatter configuration names a rule outside the stable registry.
    FormatterConfigurationUnknownRule,
    /// A formatter configuration selects an invalid maximum line width.
    FormatterConfigurationInvalidMaximumWidth,
    /// Source input contains a character that the lexer cannot accept.
    LexicalInvalidCharacter,
    /// Source input contains a byte order mark after the start of the source.
    LexicalMisplacedBom,
    /// Source input contains a lone carriage return outside a block comment.
    LexicalLoneCarriageReturn,
    /// Source input contains non-ASCII identifier text.
    LexicalNonAsciiIdentifier,
    /// Source input contains an identifier spelling that is not valid.
    LexicalInvalidIdentifier,
    /// Source input contains a malformed numeric literal spelling.
    LexicalMalformedNumericLiteral,
    /// Source input contains a numeric suffix other than imaginary `i`.
    LexicalInvalidNumericSuffix,
    /// Source input contains a malformed character literal spelling.
    LexicalMalformedCharacterLiteral,
    /// A character literal reaches the end of input or a line break before its terminator.
    LexicalUnterminatedCharacterLiteral,
    /// A string literal reaches the end of input or a line break before its terminator.
    LexicalUnterminatedStringLiteral,
    /// Something other than a line break follows the opening quotes of a string literal over several lines.
    LexicalTextAfterOpeningQuotes,
    /// Something other than spaces and tabs stands before the closing quotes of a string literal over several lines.
    LexicalTextBeforeClosingQuotes,
    /// A line in a string literal over several lines lacks the indentation of the closing quotes.
    LexicalMissingStringIndentation,
    /// A brace stands in the text of a template literal without an escape.
    LexicalUnescapedTemplateBrace,
    /// Source input contains an escape sequence that is not accepted.
    LexicalUnknownEscape,
    /// Source input contains a Unicode escape that is not valid.
    LexicalInvalidUnicodeEscape,
    /// A block comment reaches the end of input before its terminator.
    LexicalUnterminatedBlockComment,
    /// A `*` directly follows a `.*` token.
    LexicalStarAfterTargetSelection,
    /// The parser expected a token that is missing at this source position.
    SyntaxExpectedToken,
    /// The parser expected an expression at this source position.
    SyntaxExpectedExpression,
    /// Source text does not fit the syntax at this position.
    SyntaxUnexpectedToken,
    /// The parser reached the end of input before the current syntax construct was complete.
    SyntaxUnexpectedEof,
    /// Source syntax nesting exceeds the parser's deterministic depth limit.
    SyntaxNestingLimitExceeded,
    /// A language-defined directive appears before a syntax form that does not accept it.
    SyntaxInvalidDirectiveTarget,
    /// A directive has a name that the language doesn't define.
    SyntaxUnknownDirective,
    /// Source text has a form of another language that Bray writes in a different way.
    SyntaxForeignForm,
    /// A declaration name is repeated in the same declaration domain.
    DeclarationDuplicateName,
    /// Split declarations of one module disagree on effective visibility.
    DeclarationConflictingModuleVisibility,
    /// Split declarations of one module disagree on trusted-module state.
    DeclarationConflictingModuleTrust,
    /// A module that is not declared trusted contains a trusted declaration.
    DeclarationTrustedOutsideTrustedModule,
    /// A trusted module has no reason to be trusted.
    DeclarationTrustedModuleWithoutTrusted,
    /// A trusted module belongs to a package whose trusted code the build doesn't accept.
    DeclarationTrustedModuleNotAccepted,
    /// A module that isn't trusted uses an internal declaration of a trusted module of another package.
    DeclarationInternalUseOutsideTrustedModule,
    /// A declaration repeats one modifier.
    DeclarationDuplicateModifier,
    /// A declaration combines modifiers that cannot apply together.
    DeclarationIncompatibleModifiers,
    /// A modifier is not valid for the declaration's form or context.
    DeclarationInvalidModifier,
    /// A declaration does not provide its required body.
    DeclarationBodyRequired,
    /// A declaration provides a body despite requiring an opaque or external surface.
    DeclarationBodyNotAllowed,
    /// A declaration repeats one non-repeatable directive.
    DeclarationDuplicateDirective,
    /// A declaration combines directives that cannot apply together.
    DeclarationIncompatibleDirectives,
    /// A directive is attached to a declaration form that does not accept it.
    DeclarationInvalidDirectiveTarget,
    /// A positional parameter appears after a named-only parameter.
    DeclarationInvalidParameterOrder,
    /// A declaration appears in a container that does not permit its form.
    DeclarationInvalidMemberPlacement,
    /// One declaration container repeats a lifecycle slot.
    DeclarationDuplicateLifecycleSlot,
    /// An implementation with a `with` clause declares how values of the type end.
    DeclarationConditionalEnd,
    /// A package interface does not start with the required magic bytes.
    InterfaceInvalidMagic,
    /// A package interface uses a wire-format revision this compiler does not implement.
    InterfaceUnsupportedFormatRevision,
    /// A package interface requires a different language semantic revision.
    InterfaceUnsupportedLanguageRevision,
    /// A package interface declares an invalid byte order or unsupported required flags.
    InterfaceUnsupportedEncoding,
    /// A package interface violates an exact structural validation contract.
    InterfaceValidationFailed,
    /// A package interface does not match its declared artifact or content hash.
    InterfaceHashMismatch,
    /// One package-interface section does not match its declared checksum.
    InterfaceSectionChecksumMismatch,
    /// Untrusted package-interface input exceeds a configured resource ceiling.
    InterfaceResourceLimitExceeded,
    /// A package interface does not describe the package selected by package resolution.
    InterfacePackageIdentityMismatch,
    /// A package interface does not describe the product selected by package resolution.
    InterfaceProductIdentityMismatch,
    /// Two selected package interfaces claim the same package identity.
    InterfaceDuplicatePackage,
    /// A package interface requires a dependency that package resolution did not select.
    InterfaceMissingDependency,
    /// A selected dependency product differs from the exact product required by its consumer.
    InterfaceDependencyProductMismatch,
    /// A selected dependency interface differs from the exact content required by its consumer.
    InterfaceDependencyContentMismatch,
    /// A package interface contains an invalid local symbol reference.
    InterfaceSymbolReferenceInvalid,
    /// A package interface contains an invalid dependency reference.
    InterfaceDependencyReferenceInvalid,
    /// A package interface references an exported dependency symbol that is unavailable.
    InterfaceDependencySymbolMissing,
    /// A package interface attempts to export a compiler-provided declaration.
    InterfaceCompilerDeclarationExported,
    /// Package-interface symbol identities and relationships are internally inconsistent.
    InterfaceSymbolGraphInvalid,
    /// The compiler cannot allocate another imported symbol or interface identity.
    InterfaceSymbolCapacityExceeded,
    /// Package-interface semantic content references an unavailable declaration.
    InterfaceSemanticSymbolUnresolved,
    /// Package-interface semantic content uses a declaration with an incompatible category.
    InterfaceSemanticSymbolKindInvalid,
    /// Package-interface semantic values cannot be resolved into one coherent graph.
    InterfaceSemanticValueGraphInvalid,
    /// Package-interface semantic values violate the canonical compiled-content contract.
    InterfaceSemanticValueInvalid,
    /// A selected imported const callable has no compatible implementation body.
    InterfaceConstantCallableBodyUnavailable,
    /// A selected imported generic callable has no compatible executable template.
    InterfaceExecutableTemplateUnavailable,
    /// Name binding could not find a declaration or local with the requested spelling.
    BindingUnresolvedName,
    /// A constant expression names a parameter or a local, whose value exists only while the program runs.
    BindingRuntimeValueInConstant,
    /// A lambda names a parameter or a local of the function around it.
    BindingEnclosingValueInLambda,
    /// A named cross-module path lacks its required using declaration.
    BindingUndeclaredDependency,
    /// A validated using declaration has no references in its logical module.
    BindingUnusedUsing,
    /// Nothing reads the value of a variable or parameter.
    BindingUnreadVariable,
    /// Name binding found more than one candidate for one ordinary name.
    BindingAmbiguousName,
    /// Name binding found candidates that are not visible in the current context.
    BindingInaccessibleName,
    /// Name binding found an ordinary name in a different semantic category.
    BindingWrongNameKind,
    /// Name binding found a candidate whose declaration surface is malformed.
    /// A local declaration attempts to shadow an existing ordinary name.
    BindingNameAlreadyDefined,
    /// Alternatives do not introduce one coherent set of pattern bindings.
    BindingIncoherentAlternativePattern,
    /// A callable ABI directive does not name a supported ABI.
    BindingInvalidCallableAbi,
    /// A callable surface contains more than one ABI directive.
    BindingDuplicateCallableAbi,
    /// An export declaration depends on itself through one or more module surfaces.
    BindingCyclicModuleExport,
    /// A type-valued declaration depends on its own value through one or more type references.
    BindingCyclicTypeDefinition,
    /// An imported declaration was checked against a target dependency that differs on this target.
    BindingInterfaceTargetMismatch,
    /// A re-exported name conflicts with another declaration in the exporting module.
    BindingConflictingModuleExport,
    /// An export path resolves to an entity that cannot enter a module export surface.
    BindingInvalidModuleExportTarget,
    /// A directive argument cannot be bound because its syntax is malformed.
    BindingMalformedDirectiveArgument,
    /// A source application supplies a different number of arguments than declared parameters.
    BindingGenericArgumentCountMismatch,
    /// A generic type parameter receives source syntax that is not a type.
    BindingGenericArgumentMustBeType,
    /// A generic constant parameter receives source syntax that can only be a type.
    BindingGenericArgumentMustBeConstant,
    /// Explicit generic arguments are attached to a type form instead of a declaration name.
    BindingGenericApplicationRequiresName,
    /// An explicit box storage policy does not contain exactly one type.
    BindingInvalidBoxStoragePolicy,
    /// A panic expression does not supply exactly one message argument.
    BindingPanicArgumentCountMismatch,
    /// A panic expression supplies its message as a named argument.
    BindingNamedPanicArgument,
    /// `Self` appears where no enclosing type, trait or implementation supplies it.
    BindingSelfOutsideType,
    /// `old` appears in a postcondition without the input that it should name.
    BindingOldWithoutInput,
    /// `old` is called like a function.
    BindingOldCalled,
    /// `parts self` stands where no implementation with `@parts` can go over the parts of its value.
    BindingMisplacedParts,
    /// A loop over the parts of a value is inside another one.
    BindingNestedParts,
    /// A construction of a value from its parts stands where none is possible.
    BindingConstructionWithoutParts,
    /// An asserted postcondition uses `old`.
    BindingOldInAssertedPostcondition,
    /// A path has `self` after a name other than `old`.
    BindingSelfMemberOutsideOld,
    /// No region around a `yield` takes its value.
    BindingYieldWithoutRegion,
    /// A `break` or `continue` without a loop around it.
    BindingLoopControlOutsideLoop,
    /// A unary operator before `trusted`, `try`, `await` or `catch` also applies to a binary operation after it.
    BindingUnaryOperatorCoversOperation,
    /// An expression's established type is incompatible with its expected type.
    CheckingIncompatibleExpressionType,
    /// Values that need one type have different types.
    CheckingDifferentValueTypes,
    /// A value becomes a trait view although its type does not implement the trait.
    CheckingMissingViewImplementation,
    /// An iteration goes through a source whose type doesn't implement `Iterable` for the way the iteration takes it.
    CheckingUniterableSource,
    /// A call selects no candidate, because a type of the call doesn't implement a trait that a candidate needs.
    CheckingTypeLacksTrait,
    /// A value becomes a view of a trait refinement that its type does not meet.
    CheckingUnmetViewRefinement,
    CheckingTraitConstraintUnsatisfied,
    CheckingRefinementConstrainsSelf,
    /// A type would implement a trait if a `using` declaration named an implementation of another package.
    CheckingImplementationNotImported,
    /// A use of a member leaves a parameter of the implementation that provides it without an argument.
    CheckingUndeterminedImplementationParameter,
    /// An implementation without a trait adds members to a type that the package does not own.
    CheckingForeignInherentImplementation,
    /// A call leaves out a generic argument that none of its arguments decides.
    CheckingUndecidedGenericArgument,
    /// A path to a method or an overload is used as a value, although only a call can use it.
    CheckingCallRequired,
    /// An internal checker contract failed for one exact source construct.
    CheckingCapacityExceeded,
    /// Available constraints cannot establish an expression's canonical type.
    CheckingCannotInferExpressionType,
    /// Source constructs a type whose values aren't made from fields.
    CheckingTypeNotConstructible,
    /// A type doesn't satisfy a type condition that a declaration requires of it.
    CheckingTypeConditionNotSatisfied,
    /// A field keeps a type condition that a struct or union states about itself from holding.
    CheckingTypeConditionFieldNotSatisfied,
    /// A written application of a generic type doesn't meet the `with(...)` clauses of the type.
    CheckingGenericTypeConstraintUnsatisfied,
    /// Two values end at one point while they hold borrows of each other, and the end of one of them runs cleanup code.
    CheckingMutuallyBorrowingOwners,
    /// An async body keeps a value that isn't transferable across an `await` without requiring one thread.
    CheckingValueKeptAcrossAwait,
    CheckingThreadBorrowKeptAcrossAwait,
    /// A cursor's `next` can return an element without getting closer to its end, although its type implements
    /// `FiniteIterator`.
    CheckingUnendingFiniteIterator,
    /// A cursor's `next` can break what its own `remaining` says about how many elements are left.
    CheckingInexactRemainingCount,
    /// A type implements `FiniteIterator` without implementing `Iterator` under the same conditions.
    CheckingFiniteIteratorWithoutIterator,
    /// The cursor type of an `Iterable` implementation doesn't implement `Iterator`.
    CheckingIterableCursorNotIterator,
    /// The cursor of an `Iterable` implementation gives elements of another type than the implementation declares.
    CheckingIterableElementMismatch,
    /// `all` or `any` iterates a source whose elements aren't `bool`.
    CheckingFoldElementNotBool,
    /// `all` or `any` iterates a source whose cursor doesn't implement `FiniteIterator`.
    CheckingFoldCursorNotFinite,
    /// Showing that a type implements a trait needs the same implementation again for ever larger types.
    CheckingGrowingImplementationSearch,
    /// An implementation names a trait refinement, which nothing implements.
    CheckingRefinementImplemented,
    /// A trait refinement refines another refinement instead of a trait.
    CheckingRefinementOfRefinement,
    /// An implementation names the contract of the types that can be copied. The language decides which types meet it.
    CheckingCopyContractImplemented,
    /// A `@parts(...)` directive names a trait that doesn't say how a type gets it from its parts.
    CheckingTraitNotFromParts,
    /// A `@parts(...)` directive names one trait twice.
    CheckingRepeatedPartsTrait,
    /// An implementation with `@parts` is for a type that isn't its own parameter.
    CheckingPartsImplementationSubject,
    /// A part of a value is still used after its loop.
    CheckingPartLeavesLoop,
    /// A part of a type lacks the trait that the type asks for from its parts.
    CheckingPartLacksTrait,
    /// A type whose parts can't be borrowed asks for a trait from them.
    CheckingHiddenParts,
    /// A borrow of a packed field or payload component that isn't aligned for its type.
    CheckingMisalignedPackedBorrow,
    /// A default value changes an earlier by-value argument, or borrows it in a way that lets it change.
    CheckingDefaultChangesArgument,
    /// A `borrows(...)` entry borrows mutably what the call is lent only shared.
    CheckingBorrowsEntryMutableThroughShared,
    /// A `borrows(...)` entry borrows an input that the call owns.
    CheckingBorrowsEntryOwnedInput,
    CheckingBrokenIsolation,
    /// `trusted isolated(...)` outside the `ensures` clauses of a trusted declaration.
    CheckingMisplacedTrustedIsolation,
    /// A call may let a callable reach storage that the callable requires to be isolated.
    CheckingIsolationNotProven,
    /// An `isolated(...)` postcondition says more than the body of its declaration shows.
    CheckingIsolationPromiseNotProven,
    CheckingCircularBorrow,
    CheckingBorrowedPartEndsFirst,
    /// A body stores a borrow behind a borrow that generic callers can't see.
    CheckingHiddenBorrowStore,
    /// A function that generic code gets may store a borrow behind a borrow that the code can't see.
    CheckingHiddenCallableStore,
    /// A value moves out through a raw pointer, and its storage is needed again without one.
    CheckingUnrestoredRawMove,
    /// An operation that needs a trust boundary is outside every trust boundary.
    CheckingMissingTrustBoundary,
    /// A trust boundary covers no operation that needs one.
    CheckingRedundantTrustBoundary,
    /// A standalone expression produces a value that is not explicitly discarded.
    CheckingIgnoredExpressionResult,
    /// A stored value is replaced or dropped before anything reads it.
    CheckingUnreadStore,
    /// A half-open range uses an element type outside the integer representations.
    CheckingRangeElementTypeMustBeInteger,
    /// No enclosing boundary accepts the propagated value.
    CheckingNoCompatiblePropagationBoundary,
    /// No conversion with `as` leads from the type of a value to the written type.
    CheckingNoConversion,
    /// The operand of `try` is neither a `Result` nor a `RunResult`.
    CheckingTriedValueNotResult,
    /// The operand of `?` isn't nullable.
    CheckingPropagatedValueNotNullable,
    /// An expression is not permitted in compile-time constant context.
    CheckingInvalidConstantExpression,
    /// A constant definition contains a value with runtime identity or lifecycle obligations.
    CheckingNonMaterializableConstant,
    /// A compile-time operator is not defined for the evaluated operands.
    CheckingInvalidConstantOperation,
    /// A literal value cannot be represented by its selected type.
    CheckingConstantLiteralNotRepresentable,
    /// Constant evaluation exhausted its deterministic operation budget.
    CheckingConstantEvaluationStepLimitExceeded,
    /// The calls of a constant evaluation nest deeper than the compiler's stack allows.
    CheckingConstantCallDepthLimitExceeded,
    /// Constant evaluation exceeded its deterministic exact-integer size limit.
    CheckingConstantIntegerSizeLimitExceeded,
    /// Constant definitions form a direct or transitive dependency cycle.
    CheckingCyclicConstantDefinition,
    /// The evaluation of a constant panics.
    CheckingConstantEvaluationPanics,
    /// A constant operation divides or takes a remainder by zero.
    CheckingConstantDivisionByZero,
    /// A constant operation result cannot be represented by its selected type.
    CheckingConstantValueNotRepresentable,
    /// No available candidate can perform the requested semantic operation.
    CheckingNoApplicableCandidate,
    /// Mutable indexing was requested but only the shared indexing contract is implemented.
    CheckingMutableIndexContractRequired,
    /// A contextually selected union does not declare the requested variant.
    CheckingUnknownUnionVariant,
    /// More than one candidate can perform the requested semantic operation.
    CheckingAmbiguousCandidate,
    /// Candidate parameter or operand types do not accept the supplied expressions.
    CheckingIncompatibleCandidate,
    /// An argument without a name is given for a parameter or field that takes its value only by name.
    CheckingUnnamedArgument,
    /// A call or a construction gives no value for a parameter or a field that needs one.
    CheckingMissingInput,
    /// A call or a construction names a parameter or a field that doesn't exist.
    CheckingUnknownInput,
    /// A call names a type that has no constructor without a name.
    CheckingNoUnnamedConstructor,
    /// A call calls a value whose type isn't callable.
    CheckingUncallableValue,
    /// The selected target does not provide the required scalar representation.
    CheckingTargetRepresentationUnavailable,
    /// The selected target does not provide the required callable ABI.
    CheckingTargetCallableAbiUnavailable,
    /// The selected callable ABI does not accept one by-value representation.
    CheckingTargetAbiRepresentationUnsupported,
    /// The selected target does not provide a compiler-provided memory operation.
    CheckingTargetMemoryOperationUnavailable,
    /// The selected target does not provide native-thread static storage.
    CheckingThreadLocalStaticUnavailable,
    /// Product-static storage retains a dependency owned by one exact thread attachment.
    CheckingStaticDependencyOutlivesOwner,
    /// Static initialization or cleanup dependencies contain a cycle.
    CheckingStaticLifecycleCycle,
    /// A generic static recursively demands a distinct open specialization.
    CheckingStaticSpecializationDivergence,
    /// A closed generic static reference does not satisfy every declaration constraint.
    CheckingStaticConstraintUnsatisfied,
    /// An extern static declaration does not form a provider-owned native storage contract.
    CheckingExternStaticSurfaceUnsupported,
    /// An exported static declaration does not form one concrete native data symbol.
    CheckingExportedStaticSurfaceUnsupported,
    /// A native static uses a stored type without a supported native data representation.
    CheckingNativeStaticTypeUnsupported,
    /// A thread-local static holds a value whose type requires the main thread.
    CheckingThreadLocalStaticMainThreadType,
    /// A target-control operation breaks one exact target-independent contract rule.
    CheckingInvalidTargetControlContract,
    /// A target-control operation requires a facility that the selected target does not provide.
    CheckingTargetControlUnsupported,
    /// A compiler-provided atomic operation received an invalid compile-time memory order.
    CheckingInvalidAtomicMemoryOrder,
    /// A selected call has no live evidence for its trusted caller obligation.
    CheckingTrustedObligationNotProven,
    /// A body ends a trusted condition that its declaration requires, and the declaration doesn't say so.
    CheckingEndedRequirementNotStated,
    /// Available conditions don't establish an ordinary requirement of a selected call.
    CheckingRequirementNotProven,
    /// A compound execution-context requirement does not follow from caller evidence.
    CheckingExecutionRequirementNotProven,
    /// Constant arguments do not establish a selected callable requirement.
    CheckingConstantCallRequirementNotProven,
    /// A copy or partial move lacks a contract preserving live trusted guarantees.
    CheckingTrustedWitnessTransferNotProven,
    /// Callback state reconstruction is outside its matching trusted foreign entry.
    CheckingInvalidCallbackStateContext,
    /// The selected target cannot represent the required alignment.
    CheckingTargetAlignmentUnsupported,
    /// A pattern form cannot match values of its established input type.
    CheckingIncompatiblePattern,
    /// A context requiring an irrefutable pattern received a refutable pattern.
    CheckingRefutablePattern,
    /// A non-binding structural test introduces a local binding.
    CheckingBindingInPatternTest,
    /// A match expression does not cover every value of its subject type.
    CheckingNonExhaustiveMatch,
    /// A match arm cannot be selected because earlier arms already cover it.
    CheckingUnreachableMatchArm,
    /// A pattern alternative cannot match values not covered by earlier alternatives.
    CheckingUnreachablePatternAlternative,
    /// A module declaration repeats one contribution-controlling directive.
    CheckingDuplicateModuleContributionDirective,
    /// A fixed-size array generator's required element count cannot be proven.
    CheckingArrayGeneratorCardinalityNotProvable,
    /// A construction of a value from its parts might get no value or several values for a part.
    CheckingPartValueNotProvable,
    /// A stored field or payload does not have a valid finite outer representation.
    CheckingInvalidStoredType,
    /// A declared type contains an inline representation cycle.
    CheckingRecursiveTypeRepresentation,
    /// A predicate or contract condition depends on itself.
    CheckingRecursiveCondition,
    /// A type contains ever larger versions of itself.
    CheckingGrowingType,
    /// A type contains a `total` function value that takes the same type.
    CheckingSelfTakingTotalFunction,
    /// A type owns itself through a shared owner whose content can change.
    CheckingSelfOwningType,
    /// Code uses a value of a type whose parts never end.
    CheckingEndlessType,
    /// A type is used with a member of an implementation that does not apply to it.
    CheckingInapplicableMember,
    /// A layout directive does not describe a valid source-level layout contract.
    CheckingInvalidLayoutDirective,
    /// A declared implicit-copy contract is not satisfied by the represented type.
    CheckingInvalidCopyContract,
    /// A repeated-array element has no implicit-copy contract.
    CheckingRepeatedArrayElementNotCopyable,
    /// A union tag contract is incomplete, duplicated, or otherwise invalid.
    CheckingInvalidUnionTag,
    /// Flow-sensitive semantic analysis exceeded its deterministic capacity.
    /// Storage or substorage is used after ownership was moved from it.
    CheckingUseOfMovedStorage,
    /// A partially moved value still requires its whole-value lifecycle at an ownership exit.
    CheckingIncompleteLifecycleStorage,
    /// An operation may introduce graceful ownership through a destructor receiver.
    CheckingDestructorOwnershipIntroduction,
    /// A constructor declares a result type that is not `Self`, `Self?` or `Result<Self, E>`.
    CheckingInvalidConstructorResult,
    /// A destructor operation has no proof of preservation on every outcome.
    CheckingUnprovedDestructorEffects,
    /// An operation conflicts with an active overlapping borrow.
    CheckingConflictingBorrow,
    /// An operation requires mutation authority that is not available.
    CheckingMissingMutationAuthority,
    /// An operation requires ownership of storage reached only through a borrow.
    CheckingMissingStorageOwnership,
    /// An operation takes a slice or a trait view, which has no fixed size, as a value.
    CheckingUnsizedValue,
    /// A `none` goes to a place whose type has no `?`.
    CheckingAbsentValueWithoutNullableType,
    /// An operation reaches a union payload whose variant is not proven to be active.
    CheckingInactiveUnionPayload,
    /// An operation reaches the value in a nullable that is not proven to be present.
    CheckingAbsentNullableValue,
    /// A value leaving a scope retains a dependency on storage owned by that scope.
    CheckingEscapingStorageDependency,
    /// The result holds a borrow that the declaration only borrows for the call.
    CheckingUndeclaredResultBorrow,
    /// Code can change a static through a result whose declaration doesn't name the static.
    CheckingUnnamedStaticInResult,
    /// A borrow through which code can change a static is stored in an input.
    CheckingStoredStaticBorrow,
    /// Code can change storage outside the program through a result whose declaration doesn't name `external`.
    CheckingUnnamedExternalInResult,
    /// A borrow through which code can change storage outside the program is stored in an input.
    CheckingStoredExternalBorrow,
    /// A borrow from an input is stored outside the program.
    CheckingInputBorrowStoredOutside,
    /// A borrow that is only lent to a call is stored where it outlives the call.
    CheckingStoredLentBorrow,
    /// A trait implementation omits a required member fulfillment.
    CheckingMissingTraitFulfillment,
    /// A trait implementation declares a member that does not fulfill its trait.
    CheckingExtraTraitFulfillment,
    /// A trait implementation member is incompatible with its requirement.
    CheckingIncompatibleTraitFulfillment,
    /// A trait implementation declares one fulfillment slot more than once.
    CheckingDuplicateTraitFulfillment,
    /// Two participating implementation declarations can produce the same coherence key.
    CheckingOverlappingImplementation,
    /// Several trait applications share a subject and trait without one overload family.
    CheckingUngroupedImplementationOverloads,
    /// An implementation overload header does not name a supported subject and trait.
    CheckingInvalidImplementationOverloadHeader,
    /// An implementation overload arm does not name an implementation in its family.
    CheckingInvalidImplementationOverloadArm,
    /// A named implementation occurs more than once in one implementation overload family.
    CheckingDuplicateImplementationOverloadArm,
    /// A callable overload arm does not name an accessible callable valid for its family.
    CheckingInvalidCallableOverloadArm,
    /// A callable declaration occurs more than once in one overload family.
    CheckingDuplicateCallableOverloadArm,
    /// A callable declaration belongs to more than one overload family.
    CheckingConflictingCallableOverloadFamily,
    /// Two callable overload arms have indistinguishable selection signatures.
    CheckingConflictingCallableOverloadSignature,
    /// A foreign callable omits one directive required by its boundary contract.
    CheckingMissingForeignCallableDirective,
    /// A foreign callable declaration does not establish a trusted boundary.
    CheckingForeignCallableRequiresTrusted,
    /// A foreign callable declaration omits a required trusted capability.
    CheckingForeignCallableRequiresCapability,
    /// A callable execution mode cannot cross the selected foreign ABI.
    CheckingForeignCallableExecutionUnsupported,
    /// A variadic callable does not satisfy the language's foreign boundary shape.
    CheckingVariadicCallableContractUnsupported,
    /// An execution property name is outside the language vocabulary.
    CheckingUnknownExecutionProperty,
    /// A `borrows(...)` or `writes(...)` clause is declared before the checker can verify it.
    CheckingAccessPathClauseUnsupported,
    /// A body or selected dependency cannot establish an execution promise.
    CheckingExecutionGuaranteeNotProven,
    /// A normal-completion promise could not be certified.
    CheckingPostconditionNotProven,
    /// A checked condition has no package-interface representation.
    CheckingContractConditionNotPortable,
    /// A predicate expression contains a forbidden block-shaped source expression.
    CheckingPredicateBlockNotAllowed,
    /// A postcondition mentions an owned input that the body changes or moves.
    CheckingPostconditionChangedOwnedInput,
    /// A contract assertion has a message other than a string literal or `none`.
    CheckingContractAssertionMessageNotLiteral,
    /// A contract assertion asserts a condition that a runtime check can't establish.
    CheckingContractAssertionNotCheckable,
    /// A declaration asserts a postcondition where it promises to always complete normally.
    CheckingContractAssertionUnderTotal,
    /// A body can change storage that its declaration doesn't let a call change.
    CheckingWriteSetExceeded,
    /// A `const` declaration names storage outside the program in its write set.
    CheckingConstantWritesOutside,
    /// Normal ownership end retains a possibly fallible finalization obligation.
    CheckingUnresolvedFinalization,
    /// A successful exit from the body of a `with` expression loses the error that its `exit` can return.
    CheckingScopedExitErrorLost,
    /// Remaining implicit finalization requires asynchronous execution.
    CheckingAsyncFinalizationOutsideAsyncCallable,
    /// A callable reaches its end without supplying its required result.
    CheckingCallableResultRequired,
    /// A conditional that yields a value has no else body, and its condition can fail.
    CheckingElseBodyRequired,
    /// A `.*` selects the target of a value that isn't a borrow, a box or a raw data pointer.
    CheckingTargetSelectionNeedsIndirection,
    /// A contract clause calls a trusted predicate without `trusted` in front of the call.
    CheckingTrustedPredicateNotMarked,
    /// A type or a trait requires of its values that a trusted predicate is false.
    CheckingTypeRequiresFalsePredicate,
    /// A callable address operation names a type without a foreign callable ABI.
    CheckingCallableAddressTypeUnsupported,
    /// A fixed-layout helper names a type without a complete fixed-size representation.
    CheckingFixedLayoutQueryTypeUnsupported,
    /// A trailing-layout helper names a type without flexible C storage.
    CheckingTrailingLayoutQueryTypeUnsupported,
    /// A selected type layout exceeds the target addressable size.
    CheckingTypeLayoutOverflow,
    /// A typed memory operation names a pointee without complete fixed-size storage.
    CheckingMemoryPointeeTypeUnsupported,
    /// A tagless union pattern lacks one exact active-variant fact.
    CheckingTaglessUnionPatternRequiresVariant,
    /// A declared value type cannot cross the selected foreign ABI.
    CheckingForeignAbiTypeUnsupported,
    /// A platform-service declaration does not match its role's closed ABI shape.
    CheckingPlatformServiceSignatureMismatch,
    /// A native link directive does not provide a valid dependency requirement.
    CheckingInvalidNativeLinkDirective,
    /// A native symbol directive does not provide a valid external symbol name.
    CheckingInvalidNativeSymbolDirective,
    /// More than one source callable declares the same native symbol.
    CheckingDuplicateNativeSymbol,
    /// A native link requirement has no input supplied for the selected target.
    CheckingUnavailableNativeLinkInput,
    /// A callable body uses a trusted capability omitted from its declaration.
    CheckingUndeclaredTrustedCapability,
    /// A callable declaration names a trusted capability its body does not use.
    CheckingUnusedTrustedCapability,
    /// Trusted implementation capability use occurs outside a trusted callable.
    CheckingTrustedCapabilityRequiresTrustedCallable,
    /// A direct await occurs outside an asynchronous callable body.
    CheckingAwaitOutsideAsyncCallable,
    /// A future is started outside an active asynchronous callable body.
    CheckingTaskStartOutsideAsyncCallable,
    /// A direct await cannot preserve one dependency required by its computation.
    /// Starting a task requires storage or an active capability that the call cannot supply.
    /// The selected product category does not permit an explicit executable entrypoint.
    CheckingEntrypointNotAllowed,
    /// An executable product has no valid entrypoint.
    CheckingMissingEntrypoint,
    /// An executable product has more than one possible entrypoint.
    CheckingDuplicateEntrypoint,
    /// A product entry declares generic parameters.
    CheckingEntryCannotBeGeneric,
    /// A product entry requires caller-supplied parameters.
    CheckingEntryCannotTakeParameters,
    /// An executable entrypoint has an unsupported result type.
    CheckingInvalidEntrypointResult,
    /// A test entry has an unsupported result type.
    CheckingInvalidTestResult,
    /// A function test directive has unsupported arguments.
    CheckingInvalidTestEntryDirective,
    /// A module test directive supplies arguments.
    CheckingInvalidTestModuleDirective,
    /// More than one test entry claims the same fully qualified declaration path.
    CheckingDuplicateTestIdentity,
    /// A product entry is eligible for constant evaluation.
    CheckingEntryCannotBeConstant,
    /// A product entry exposes trusted caller obligations.
    CheckingEntryCannotRequireTrust,
    /// A public signature exposes a declaration that is not publicly reachable.
    CheckingExportDependsOnInternalDeclaration,
    /// A required planned artifact contribution was not supplied.
    EmissionMissingContribution,
    /// An artifact contribution does not satisfy the immutable emission plan.
    EmissionInvalidContribution,
    /// Completed artifact content could not be read for validation or publication.
    EmissionArtifactReadFailed,
    /// A planned external artifact destination could not be opened.
    EmissionArtifactOpenFailed,
    /// Complete artifact bytes could not be written to their destination.
    EmissionArtifactWriteFailed,
    /// A completed artifact destination could not be flushed.
    EmissionArtifactFlushFailed,
    /// Completed artifact bytes do not match the producer-supplied digest.
    EmissionArtifactDigestMismatch,
    /// Completed artifact bytes do not match the producer-supplied length.
    EmissionArtifactLengthMismatch,
    /// A complete indirect artifact write could not be committed.
    EmissionArtifactCommitFailed,
    /// The selected filesystem cannot support atomic managed product publication.
    EmissionManagedPublicationUnsupported,
    /// A content-addressed generation path contains different content.
    EmissionGenerationCollision,
    /// A product generation manifest could not be encoded or validated.
    EmissionGenerationManifestInvalid,
    /// Managed build-storage build_storage_io_failed.
    BuildStorageIoFailed,
    /// Managed build-storage build_storage_unsafe_path.
    BuildStorageUnsafePath,
    /// Managed build-storage retained_build_state_unavailable.
    RetainedBuildStateUnavailable,
    /// Managed build-storage build_storage_cancelled.
    BuildStorageCancelled,
    /// A managed build-storage document cannot be decoded.
    BuildStorageMetadataInvalid,
    /// A managed build-storage document has an incompatible schema revision.
    BuildStorageRevisionMismatch,
    /// A retained product failed its publication or artifact contract.
    RetainedGenerationInvalid,
    /// A retained artifact has a different length than its recorded manifest.
    RetainedArtifactLengthMismatch,
    /// A retained artifact has different bytes than its recorded digest.
    RetainedArtifactDigestMismatch,

    /// A completed link result cannot be related to a linked emission plan.
    /// Product emission reached an unsuccessful terminal phase.
    EmissionFailed,
    /// Emission request and compilation select different targets.
    EmissionTargetMismatch,
    /// Emission request selects a product outside the loaded compilation.
    EmissionProductMismatch,
    /// An I/O operation failed while staging one exact emission artifact.
    /// The selected code generation backend does not list the target.
    CodegenUnsupportedTarget,
    /// The selected code generation backend was built without the target.
    CodegenUnbuiltTarget,
    /// The selected code generation backend could not create a machine description for the target.
    CodegenTargetMachineUnavailable,
    /// The selected code generation backend cannot produce a required artifact.
    CodegenUnsupportedArtifact,
    /// The selected code generation backend configuration is inconsistent with the request.
    CodegenInvalidConfiguration,
    /// A required value exceeds an exact code generation or target limit.
    CodegenLimitExceeded,
    /// The selected backend library failed while processing a valid request.
    CodegenBackendLibraryFailed,
    /// A support program used by the selected backend exited unsuccessfully.
    CodegenBackendToolExited,
    /// A requested backend artifact could not be constructed.
    CodegenArtifactConstructionFailed,
    /// Native product planning could not complete for an exact structured reason.
    NativeProductPreparationFailed,
    /// The selected linker does not support the exact target.
    LinkerUnsupportedTarget,
    /// The selected linker does not support the product category.
    LinkerUnsupportedProduct,
    /// The selected linker does not support an input category.
    LinkerUnsupportedInput,
    /// The selected linker does not support an input treatment mode.
    LinkerUnsupportedInputMode,
    /// The selected linker does not support an output category.
    LinkerUnsupportedOutput,
    /// The selected linker does not support a search-path category.
    LinkerUnsupportedSearchPath,
    /// The selected linker does not support the linkage model.
    LinkerUnsupportedLinkModel,
    /// The selected linker does not support the dead-code removal policy.
    LinkerUnsupportedDeadStrip,
    /// The selected linker does not support the section garbage-collection policy.
    LinkerUnsupportedSectionGarbageCollection,
    /// The selected linker does not support the debug-information policy.
    LinkerUnsupportedDebug,
    /// The selected linker does not support the target subsystem.
    LinkerUnsupportedSubsystem,
    /// The selected linker does not support a symbol-control requirement.
    LinkerUnsupportedSymbol,
    /// The selected linker does not support the startup ownership mode.
    LinkerUnsupportedStartup,
    /// The selected linker does not support the runtime ownership mode.
    LinkerUnsupportedRuntime,
    /// The selected linker does not support the cross-artifact optimization policy.
    LinkerUnsupportedOptimization,
    /// No configured native linker can execute the selected link plan.
    LinkerDriverUnavailable,
    /// The selected native linker is incompatible with the validated link plan.
    LinkerDriverIncompatible,
    /// A planned native link input is unavailable.
    LinkerInputMissing,
    /// The host failed to inspect a planned native link input.
    LinkerInputReadFailed,
    /// The native linker response file could not be prepared.
    LinkerResponseFileFailed,
    /// The native linker process could not complete successfully.
    LinkerInvocationFailed,
    /// A native linker host operation failed with a stable I/O category.
    LinkerExternalToolIoFailed,
    /// A native linker host operation violated its process contract.
    LinkerExternalToolContractFailed,
    /// An external native linker or archiver completed with an unsuccessful status.
    LinkerExternalToolExitedUnsuccessfully,
    /// A required native linker output was not produced.
    LinkerOutputMissing,
    /// A produced native linker output violates its staging contract.
    LinkerOutputInvalid,
    /// The host failed to inspect a produced native linker output.
    LinkerOutputReadFailed,
    /// The host failed to remove a stale archive output before archiving.
    LinkerStaleOutputRemovalFailed,
    /// The native linker could not acquire its required process resources.
    LinkerResourceExhausted,
    /// A native link argument is not valid Unicode, which the selected compiler driver requires.
    LinkerArgumentNotUnicode,
    /// The pinned linker optimization report violated its typed contract.
    LinkerOptimizationReportInvalid,
}

impl DiagnosticKind {
    /// Returns the numeric code for this diagnostic category.
    // rust-style: allow(function-too-large, reason = "diagnostic kind codes form one exhaustive flat mapping")
    pub const fn code(self) -> DiagnosticCode {
        let raw = match self {
            Self::SourceFileReadFailed => 1001,
            Self::SourceInvalidUtf8 => 1002,
            Self::SourceTooManyInputs => 1003,
            Self::SourceTextTooLarge => 1004,
            Self::RequestMissingSourceInput => 1101,
            Self::RequestInvalidSourceInput => 1102,
            Self::RequestInvalidWorkerBudget => 1103,
            Self::RequestDuplicateSourceInput => 1104,
            Self::InspectionReportWriteFailed => 1105,
            Self::CompilerProfileWriteFailed => 1115,
            Self::RuntimeArtifactMetadataReadFailed => 1116,
            Self::RuntimeArtifactMetadataInvalid => 1117,
            Self::RuntimeArtifactTargetMismatch => 1118,
            Self::RuntimeArtifactAbiMismatch => 1119,
            Self::RequestUnsupportedProductEmission => 1106,
            Self::RequestReservedPackageIdentity => 1107,
            Self::RequestStandardLibraryPackageIdentityRequired => 1108,
            Self::PackageArtifactReadFailed => 1109,
            Self::PackageArtifactWriteFailed => 1120,
            Self::StandardLibraryManifestInvalid => 1110,
            Self::StandardLibraryArtifactLengthMismatch => 1111,
            Self::StandardLibraryArtifactDigestMismatch => 1112,
            Self::StandardLibraryTargetUnavailable => 1113,
            Self::StandardLibraryRuntimeAbiMismatch => 1114,
            Self::ToolchainSignatureReadFailed => 1121,
            Self::ToolchainSignatureMissing => 1122,
            Self::ToolchainSignatureWrong => 1123,
            Self::UnofficialStandardLibraryNotAccepted => 1124,
            Self::UnofficialToolchainAccepted => 1125,
            Self::ProjectManifestReadFailed => 1201,
            Self::ProjectGeneratorFailed => 1238,
            Self::ProjectManifestParseFailed => 1202,
            Self::ProjectManifestUnsupportedFormat => 1220,
            Self::ProjectManifestInvalidPath => 1221,
            Self::ProjectManifestInvalidName => 1222,
            Self::ProjectManifestMissingSelection => 1223,
            Self::ProjectManifestMissingRootPackage => 1224,
            Self::ProjectManifestUndeclaredFeature => 1225,
            Self::ProjectManifestUnneededTrust => 1242,
            Self::ProjectManifestUnknownSourceRoot => 1226,
            Self::ProjectManifestUnknownTarget => 1227,
            Self::ProjectManifestUnknownCpu => 1241,
            Self::ProjectManifestUnknownTargetPredicateProperty => 1228,
            Self::ProjectManifestTargetPredicateValueKindMismatch => 1237,
            Self::ProjectManifestUnexpectedTestedLibrary => 1229,
            Self::ProjectManifestDuplicateSelection => 1204,
            Self::ProjectSourceRootInvalid => 1205,
            Self::ProjectSourceRootReadFailed => 1239,
            Self::ProjectWorkspacePackagePathReadFailed => 1240,
            Self::ProjectDependencyPackageUnknown => 1206,
            Self::ProjectDependencyProductUnknown => 1207,
            Self::ProjectDependencyCycle => 1208,
            Self::ProjectCommandSelectionInvalid => 1209,
            Self::ProjectCommandFailed => 1211,
            Self::ProjectPackageIdentityReserved => 1212,
            Self::ProjectStandardLibraryPackageIdentityRequired => 1213,
            Self::ProjectStandardLibraryRootPackageRequired => 1214,
            Self::ProjectInitializationIdentityInvalid => 1215,
            Self::ProjectInitializationPathConflict => 1216,
            Self::ProjectInitializationWriteFailed => 1217,
            Self::ProjectPackageVersionInvalid => 1219,
            Self::ProjectPackageVersionMissingWorkspace => 1230,
            Self::ProjectSourceRootContainsSymlink => 1231,
            Self::ProjectSourceRootContainsNonUtf8Path => 1232,
            Self::ProjectDependencyProductNotLibrary => 1234,
            Self::ProjectDependencyProductTargetUnavailable => 1235,
            Self::FormatterSourceNotFormatted => 1301,
            Self::FormatterSourceInvalidUtf8 => 1302,
            Self::FormatterSourceTooLarge => 1303,
            Self::FormatterSourceWriteFailed => 1304,
            Self::FormatterConfigurationReadFailed => 1305,
            Self::FormatterConfigurationMalformed => 1306,
            Self::FormatterConfigurationUnknownRule => 1307,
            Self::FormatterConfigurationInvalidMaximumWidth => 1308,
            Self::FormatterSourceHasSyntaxErrors => 1309,
            Self::LexicalInvalidCharacter => 2001,
            Self::LexicalMisplacedBom => 2002,
            Self::LexicalLoneCarriageReturn => 2003,
            Self::LexicalNonAsciiIdentifier => 2004,
            Self::LexicalInvalidIdentifier => 2005,
            Self::LexicalMalformedNumericLiteral => 2007,
            Self::LexicalInvalidNumericSuffix => 2008,
            Self::LexicalMalformedCharacterLiteral => 2009,
            Self::LexicalUnterminatedCharacterLiteral => 2010,
            Self::LexicalUnterminatedStringLiteral => 2011,
            Self::LexicalUnknownEscape => 2012,
            Self::LexicalInvalidUnicodeEscape => 2013,
            Self::LexicalUnterminatedBlockComment => 2014,
            Self::LexicalStarAfterTargetSelection => 2015,
            Self::LexicalTextAfterOpeningQuotes => 2016,
            Self::LexicalTextBeforeClosingQuotes => 2017,
            Self::LexicalMissingStringIndentation => 2018,
            Self::LexicalUnescapedTemplateBrace => 2019,
            Self::SyntaxExpectedToken => 3001,
            Self::SyntaxExpectedExpression => 3005,
            Self::SyntaxUnexpectedToken => 3002,
            Self::SyntaxUnexpectedEof => 3003,
            Self::SyntaxNestingLimitExceeded => 3006,
            Self::SyntaxInvalidDirectiveTarget => 3007,
            Self::SyntaxUnknownDirective => 3008,
            Self::SyntaxForeignForm => 3009,
            Self::DeclarationDuplicateName => 4001,
            Self::DeclarationConflictingModuleVisibility => 4002,
            Self::DeclarationConflictingModuleTrust => 4003,
            Self::DeclarationTrustedOutsideTrustedModule => 7201,
            Self::DeclarationTrustedModuleWithoutTrusted => 7202,
            Self::DeclarationTrustedModuleNotAccepted => 7204,
            Self::DeclarationInternalUseOutsideTrustedModule => 7205,
            Self::DeclarationDuplicateModifier => 4004,
            Self::DeclarationIncompatibleModifiers => 4005,
            Self::DeclarationBodyRequired => 4006,
            Self::DeclarationBodyNotAllowed => 4007,
            Self::DeclarationDuplicateDirective => 4008,
            Self::DeclarationInvalidMemberPlacement => 4009,
            Self::DeclarationDuplicateLifecycleSlot => 4010,
            Self::DeclarationInvalidModifier => 4011,
            Self::DeclarationInvalidDirectiveTarget => 4012,
            Self::DeclarationInvalidParameterOrder => 4013,
            Self::DeclarationIncompatibleDirectives => 4014,
            Self::DeclarationConditionalEnd => 4015,
            Self::InterfaceInvalidMagic => 5001,
            Self::InterfaceUnsupportedFormatRevision => 5002,
            Self::InterfaceUnsupportedLanguageRevision => 5003,
            Self::InterfaceUnsupportedEncoding => 5004,
            Self::InterfaceValidationFailed => 5005,
            Self::InterfaceHashMismatch => 5007,
            Self::InterfaceSectionChecksumMismatch => 5008,
            Self::InterfaceResourceLimitExceeded => 5009,
            Self::InterfacePackageIdentityMismatch => 5010,
            Self::InterfaceProductIdentityMismatch => 5011,
            Self::InterfaceDuplicatePackage => 5016,
            Self::InterfaceMissingDependency => 5017,
            Self::InterfaceDependencyProductMismatch => 5018,
            Self::InterfaceDependencyContentMismatch => 5019,
            Self::InterfaceSymbolReferenceInvalid => 5020,
            Self::InterfaceDependencyReferenceInvalid => 5021,
            Self::InterfaceDependencySymbolMissing => 5022,
            Self::InterfaceCompilerDeclarationExported => 5023,
            Self::InterfaceSymbolGraphInvalid => 5024,
            Self::InterfaceSymbolCapacityExceeded => 5025,
            Self::InterfaceSemanticSymbolUnresolved => 5026,
            Self::InterfaceSemanticSymbolKindInvalid => 5027,
            Self::InterfaceSemanticValueGraphInvalid => 5028,
            Self::InterfaceSemanticValueInvalid => 5029,
            Self::InterfaceConstantCallableBodyUnavailable => 5014,
            Self::InterfaceExecutableTemplateUnavailable => 5015,
            Self::BindingUnresolvedName => 6001,
            Self::BindingUndeclaredDependency => 6010,
            Self::BindingUnusedUsing => 6022,
            Self::BindingAmbiguousName => 6002,
            Self::BindingInaccessibleName => 6003,
            Self::BindingWrongNameKind => 6004,
            Self::BindingNameAlreadyDefined => 6006,
            Self::BindingIncoherentAlternativePattern => 6007,
            Self::BindingInvalidCallableAbi => 6008,
            Self::BindingDuplicateCallableAbi => 6009,
            Self::BindingCyclicModuleExport => 6012,
            Self::BindingCyclicTypeDefinition => 6023,
            Self::BindingInterfaceTargetMismatch => 6024,
            Self::BindingConflictingModuleExport => 6013,
            Self::BindingInvalidModuleExportTarget => 6014,
            Self::BindingMalformedDirectiveArgument => 6015,
            Self::BindingGenericArgumentCountMismatch => 6017,
            Self::BindingGenericArgumentMustBeType => 6018,
            Self::BindingGenericArgumentMustBeConstant => 6031,
            Self::BindingGenericApplicationRequiresName => 6019,
            Self::BindingInvalidBoxStoragePolicy => 6016,
            Self::BindingPanicArgumentCountMismatch => 6020,
            Self::BindingNamedPanicArgument => 6021,
            Self::BindingSelfOutsideType => 6025,
            Self::BindingRuntimeValueInConstant => 6026,
            Self::BindingOldWithoutInput => 6027,
            Self::BindingOldCalled => 6028,
            Self::BindingMisplacedParts => 6037,
            Self::BindingNestedParts => 6038,
            Self::BindingConstructionWithoutParts => 6039,
            Self::BindingOldInAssertedPostcondition => 6029,
            Self::BindingSelfMemberOutsideOld => 6030,
            Self::BindingYieldWithoutRegion => 6032,
            Self::BindingLoopControlOutsideLoop => 6033,
            Self::BindingUnaryOperatorCoversOperation => 6034,
            Self::BindingUnreadVariable => 6035,
            Self::BindingEnclosingValueInLambda => 6036,
            Self::CheckingIncompatibleExpressionType => 7001,
            Self::CheckingDifferentValueTypes => 7184,
            Self::CheckingMissingViewImplementation => 7195,
            Self::CheckingUniterableSource => 7316,
            Self::CheckingTypeLacksTrait => 7319,
            Self::CheckingUnmetViewRefinement => 7221,
            Self::CheckingTraitConstraintUnsatisfied => 7223,
            Self::CheckingRefinementConstrainsSelf => 7224,
            Self::CheckingImplementationNotImported => 7200,
            Self::CheckingUndeterminedImplementationParameter => 7222,
            Self::CheckingForeignInherentImplementation => 7311,
            Self::CheckingUndecidedGenericArgument => 7084,
            Self::CheckingCallRequired => 7280,
            Self::CheckingCapacityExceeded => 7114,
            Self::CheckingCannotInferExpressionType => 7002,
            Self::CheckingTypeNotConstructible => 7155,
            Self::CheckingTypeConditionNotSatisfied => 7156,
            Self::CheckingTypeConditionFieldNotSatisfied => 7157,
            Self::CheckingGenericTypeConstraintUnsatisfied => 7158,
            Self::CheckingMutuallyBorrowingOwners => 7159,
            Self::CheckingValueKeptAcrossAwait => 7160,
            Self::CheckingThreadBorrowKeptAcrossAwait => 7203,
            Self::CheckingUnendingFiniteIterator => 7167,
            Self::CheckingInexactRemainingCount => 7230,
            Self::CheckingFiniteIteratorWithoutIterator => 7168,
            Self::CheckingFoldElementNotBool => 7169,
            Self::CheckingFoldCursorNotFinite => 7170,
            Self::CheckingGrowingImplementationSearch => 7171,
            Self::CheckingRefinementImplemented => 7172,
            Self::CheckingRefinementOfRefinement => 7220,
            Self::CheckingCopyContractImplemented => 7193,
            Self::CheckingTraitNotFromParts => 7321,
            Self::CheckingRepeatedPartsTrait => 7322,
            Self::CheckingPartsImplementationSubject => 7326,
            Self::CheckingPartLeavesLoop => 7327,
            Self::CheckingPartLacksTrait => 7323,
            Self::CheckingHiddenParts => 7324,
            Self::CheckingMisalignedPackedBorrow => 7173,
            Self::CheckingDefaultChangesArgument => 7192,
            Self::CheckingUnnamedStaticInResult => 7300,
            Self::CheckingStoredStaticBorrow => 7301,
            Self::CheckingUnnamedExternalInResult => 7302,
            Self::CheckingStoredExternalBorrow => 7303,
            Self::CheckingInputBorrowStoredOutside => 7304,
            Self::CheckingBorrowsEntryMutableThroughShared => 7174,
            Self::CheckingBorrowsEntryOwnedInput => 7175,
            Self::CheckingBrokenIsolation => 7176,
            Self::CheckingMisplacedTrustedIsolation => 7310,
            Self::CheckingIsolationNotProven => 7191,
            Self::CheckingIsolationPromiseNotProven => 7210,
            Self::CheckingCircularBorrow => 7179,
            Self::CheckingBorrowedPartEndsFirst => 7197,
            Self::CheckingHiddenBorrowStore => 7194,
            Self::CheckingHiddenCallableStore => 7196,
            Self::CheckingUnrestoredRawMove => 7185,
            Self::CheckingMissingTrustBoundary => 7180,
            Self::CheckingRedundantTrustBoundary => 7181,
            Self::CheckingInapplicableMember => 7177,
            Self::CheckingIgnoredExpressionResult => 7131,
            Self::CheckingUnreadStore => 7011,
            Self::CheckingRangeElementTypeMustBeInteger => 7098,
            Self::CheckingNoCompatiblePropagationBoundary => 7082,
            Self::CheckingNoConversion => 7314,
            Self::CheckingTriedValueNotResult => 7161,
            Self::CheckingPropagatedValueNotNullable => 7162,
            Self::CheckingInvalidConstantExpression => 7003,
            Self::CheckingNonMaterializableConstant => 7122,
            Self::CheckingInvalidConstantOperation => 7013,
            Self::CheckingConstantLiteralNotRepresentable => 7004,
            Self::CheckingConstantEvaluationStepLimitExceeded => 7005,
            Self::CheckingConstantCallDepthLimitExceeded => 7006,
            Self::CheckingConstantIntegerSizeLimitExceeded => 7020,
            Self::CheckingCyclicConstantDefinition => 7008,
            Self::CheckingConstantEvaluationPanics => 7189,
            Self::CheckingConstantDivisionByZero => 7018,
            Self::CheckingConstantValueNotRepresentable => 7019,
            Self::CheckingNoApplicableCandidate => 7009,
            Self::CheckingMutableIndexContractRequired => 7094,
            Self::CheckingUnknownUnionVariant => 7088,
            Self::CheckingAmbiguousCandidate => 7010,
            Self::CheckingIncompatibleCandidate => 7012,
            Self::CheckingUnnamedArgument => 7313,
            Self::CheckingMissingInput => 7329,
            Self::CheckingUnknownInput => 7330,
            Self::CheckingNoUnnamedConstructor => 7317,
            Self::CheckingUncallableValue => 7318,
            Self::CheckingTargetRepresentationUnavailable => 7014,
            Self::CheckingTargetCallableAbiUnavailable => 7015,
            Self::CheckingTargetAlignmentUnsupported => 7016,
            Self::CheckingTargetAbiRepresentationUnsupported => 7017,
            Self::CheckingTargetMemoryOperationUnavailable => 7083,
            Self::CheckingThreadLocalStaticUnavailable => 7099,
            Self::CheckingStaticDependencyOutlivesOwner => 7100,
            Self::CheckingStaticLifecycleCycle => 7101,
            Self::CheckingStaticSpecializationDivergence => 7102,
            Self::CheckingStaticConstraintUnsatisfied => 7103,
            Self::CheckingExternStaticSurfaceUnsupported => 7108,
            Self::CheckingExportedStaticSurfaceUnsupported => 7109,
            Self::CheckingNativeStaticTypeUnsupported => 7110,
            Self::CheckingThreadLocalStaticMainThreadType => 7166,
            Self::CheckingInvalidTargetControlContract => 7096,
            Self::CheckingTargetControlUnsupported => 7148,
            Self::CheckingInvalidAtomicMemoryOrder => 7097,
            Self::CheckingTrustedObligationNotProven => 7123,
            Self::CheckingEndedRequirementNotStated => 7199,
            Self::CheckingRequirementNotProven => 7149,
            Self::CheckingExecutionRequirementNotProven => 7129,
            Self::CheckingConstantCallRequirementNotProven => 7130,
            Self::CheckingTrustedWitnessTransferNotProven => 7124,
            Self::CheckingInvalidCallbackStateContext => 7093,
            Self::CheckingIncompatiblePattern => 7021,
            Self::CheckingRefutablePattern => 7022,
            Self::CheckingBindingInPatternTest => 7115,
            Self::CheckingNonExhaustiveMatch => 7023,
            Self::CheckingUnreachableMatchArm => 7024,
            Self::CheckingUnreachablePatternAlternative => 7027,
            Self::CheckingDuplicateModuleContributionDirective => 7025,
            Self::CheckingArrayGeneratorCardinalityNotProvable => 7026,
            Self::CheckingPartValueNotProvable => 7328,
            Self::CheckingInvalidStoredType => 7028,
            Self::CheckingRecursiveTypeRepresentation => 7029,
            Self::CheckingRecursiveCondition => 7143,
            Self::CheckingGrowingType => 7178,
            Self::CheckingSelfTakingTotalFunction => 7182,
            Self::CheckingSelfOwningType => 7183,
            Self::CheckingIterableCursorNotIterator => 7186,
            Self::CheckingIterableElementMismatch => 7187,
            Self::CheckingEndlessType => 7132,
            Self::CheckingInvalidLayoutDirective => 7030,
            Self::CheckingInvalidCopyContract => 7031,
            Self::CheckingRepeatedArrayElementNotCopyable => 7134,
            Self::CheckingInvalidUnionTag => 7032,
            Self::CheckingUseOfMovedStorage => 7035,
            Self::CheckingIncompleteLifecycleStorage => 7116,
            Self::CheckingDestructorOwnershipIntroduction => 7127,
            Self::CheckingInvalidConstructorResult => 7312,
            Self::CheckingUnprovedDestructorEffects => 7128,
            Self::CheckingConflictingBorrow => 7036,
            Self::CheckingMissingMutationAuthority => 7037,
            Self::CheckingMissingStorageOwnership => 7039,
            Self::CheckingUnsizedValue => 7190,
            Self::CheckingAbsentValueWithoutNullableType => 7240,
            Self::CheckingInactiveUnionPayload => 7141,
            Self::CheckingAbsentNullableValue => 7198,
            Self::CheckingEscapingStorageDependency => 7113,
            Self::CheckingUndeclaredResultBorrow => 7151,
            Self::CheckingStoredLentBorrow => 7152,
            Self::CheckingMissingTraitFulfillment => 7040,
            Self::CheckingExtraTraitFulfillment => 7041,
            Self::CheckingIncompatibleTraitFulfillment => 7042,
            Self::CheckingDuplicateTraitFulfillment => 7043,
            Self::CheckingOverlappingImplementation => 7045,
            Self::CheckingUngroupedImplementationOverloads => 7046,
            Self::CheckingInvalidImplementationOverloadHeader => 7047,
            Self::CheckingInvalidImplementationOverloadArm => 7048,
            Self::CheckingDuplicateImplementationOverloadArm => 7095,
            Self::CheckingInvalidCallableOverloadArm => 7049,
            Self::CheckingDuplicateCallableOverloadArm => 7050,
            Self::CheckingConflictingCallableOverloadFamily => 7051,
            Self::CheckingConflictingCallableOverloadSignature => 7052,
            Self::CheckingMissingForeignCallableDirective => 7053,
            Self::CheckingForeignCallableRequiresTrusted => 7054,
            Self::CheckingForeignCallableRequiresCapability => 7055,
            Self::CheckingForeignCallableExecutionUnsupported => 7056,
            Self::CheckingVariadicCallableContractUnsupported => 7104,
            Self::CheckingUnknownExecutionProperty => 7118,
            Self::CheckingAccessPathClauseUnsupported => 7150,
            Self::CheckingExecutionGuaranteeNotProven => 7119,
            Self::CheckingPostconditionNotProven => 7135,
            Self::CheckingContractConditionNotPortable => 7138,
            Self::CheckingPredicateBlockNotAllowed => 7139,
            Self::CheckingPostconditionChangedOwnedInput => 7144,
            Self::CheckingContractAssertionMessageNotLiteral => 7145,
            Self::CheckingContractAssertionNotCheckable => 7146,
            Self::CheckingContractAssertionUnderTotal => 7147,
            Self::CheckingWriteSetExceeded => 7153,
            Self::CheckingConstantWritesOutside => 7154,
            Self::CheckingUnresolvedFinalization => 7125,
            Self::CheckingScopedExitErrorLost => 7325,
            Self::CheckingAsyncFinalizationOutsideAsyncCallable => 7126,
            Self::CheckingCallableResultRequired => 7121,
            Self::CheckingElseBodyRequired => 7163,
            Self::CheckingTargetSelectionNeedsIndirection => 7164,
            Self::CheckingTrustedPredicateNotMarked => 7165,
            Self::CheckingTypeRequiresFalsePredicate => 7320,
            Self::CheckingCallableAddressTypeUnsupported => 7105,
            Self::CheckingFixedLayoutQueryTypeUnsupported => 7106,
            Self::CheckingTrailingLayoutQueryTypeUnsupported => 7107,
            Self::CheckingTypeLayoutOverflow => 7133,
            Self::CheckingMemoryPointeeTypeUnsupported => 7111,
            Self::CheckingTaglessUnionPatternRequiresVariant => 7112,
            Self::CheckingForeignAbiTypeUnsupported => 7057,
            Self::CheckingPlatformServiceSignatureMismatch => 7089,
            Self::CheckingInvalidNativeLinkDirective => 7058,
            Self::CheckingInvalidNativeSymbolDirective => 7059,
            Self::CheckingDuplicateNativeSymbol => 7060,
            Self::CheckingUnavailableNativeLinkInput => 7061,
            Self::CheckingUndeclaredTrustedCapability => 7062,
            Self::CheckingUnusedTrustedCapability => 7063,
            Self::CheckingTrustedCapabilityRequiresTrustedCallable => 7064,
            Self::CheckingAwaitOutsideAsyncCallable => 7065,
            Self::CheckingTaskStartOutsideAsyncCallable => 7066,
            Self::CheckingEntrypointNotAllowed => 7067,
            Self::CheckingMissingEntrypoint => 7068,
            Self::CheckingDuplicateEntrypoint => 7069,
            Self::CheckingEntryCannotBeGeneric => 7070,
            Self::CheckingEntryCannotTakeParameters => 7071,
            Self::CheckingInvalidEntrypointResult => 7072,
            Self::CheckingInvalidTestResult => 7073,
            Self::CheckingInvalidTestEntryDirective => 7090,
            Self::CheckingInvalidTestModuleDirective => 7091,
            Self::CheckingDuplicateTestIdentity => 7092,
            Self::CheckingEntryCannotBeConstant => 7074,
            Self::CheckingEntryCannotRequireTrust => 7075,
            Self::CheckingExportDependsOnInternalDeclaration => 7076,
            Self::EmissionMissingContribution => 9001,
            Self::EmissionInvalidContribution => 9002,
            Self::EmissionArtifactReadFailed => 9003,
            Self::EmissionArtifactOpenFailed => 9004,
            Self::EmissionArtifactWriteFailed => 9005,
            Self::EmissionArtifactFlushFailed => 9006,
            Self::EmissionArtifactDigestMismatch => 9007,
            Self::EmissionArtifactLengthMismatch => 9008,
            Self::EmissionArtifactCommitFailed => 9009,
            Self::EmissionManagedPublicationUnsupported => 9010,
            Self::EmissionGenerationCollision => 9011,
            Self::EmissionGenerationManifestInvalid => 9012,
            Self::BuildStorageIoFailed => 9020,
            Self::BuildStorageUnsafePath => 9021,
            Self::RetainedBuildStateUnavailable => 9022,
            Self::BuildStorageCancelled => 9023,
            Self::BuildStorageMetadataInvalid => 9024,
            Self::BuildStorageRevisionMismatch => 9025,
            Self::RetainedGenerationInvalid => 9026,
            Self::RetainedArtifactLengthMismatch => 9027,
            Self::RetainedArtifactDigestMismatch => 9028,
            Self::EmissionFailed => 9014,
            Self::EmissionTargetMismatch => 9016,
            Self::EmissionProductMismatch => 9017,
            Self::CodegenUnsupportedTarget => 9051,
            Self::CodegenUnbuiltTarget => 9064,
            Self::CodegenTargetMachineUnavailable => 9063,
            Self::CodegenUnsupportedArtifact => 9052,
            Self::CodegenInvalidConfiguration => 9053,
            Self::CodegenLimitExceeded => 9062,
            Self::CodegenBackendLibraryFailed => 9055,
            Self::CodegenBackendToolExited => 9060,
            Self::CodegenArtifactConstructionFailed => 9057,
            Self::NativeProductPreparationFailed => 9058,
            Self::LinkerUnsupportedTarget => 9101,
            Self::LinkerUnsupportedProduct => 9102,
            Self::LinkerUnsupportedInput => 9103,
            Self::LinkerUnsupportedInputMode => 9104,
            Self::LinkerUnsupportedOutput => 9105,
            Self::LinkerUnsupportedSearchPath => 9106,
            Self::LinkerUnsupportedLinkModel => 9107,
            Self::LinkerUnsupportedDeadStrip => 9108,
            Self::LinkerUnsupportedSectionGarbageCollection => 9109,
            Self::LinkerUnsupportedDebug => 9110,
            Self::LinkerUnsupportedSubsystem => 9111,
            Self::LinkerUnsupportedSymbol => 9112,
            Self::LinkerUnsupportedStartup => 9113,
            Self::LinkerUnsupportedRuntime => 9114,
            Self::LinkerDriverUnavailable => 9115,
            Self::LinkerDriverIncompatible => 9116,
            Self::LinkerInputMissing => 9117,
            Self::LinkerInputReadFailed => 9128,
            Self::LinkerOutputReadFailed => 9129,
            Self::LinkerStaleOutputRemovalFailed => 9130,
            Self::LinkerResponseFileFailed => 9118,
            Self::LinkerInvocationFailed => 9119,
            Self::LinkerOutputMissing => 9120,
            Self::LinkerOutputInvalid => 9121,
            Self::LinkerResourceExhausted => 9122,
            Self::LinkerExternalToolIoFailed => 9123,
            Self::LinkerExternalToolContractFailed => 9124,
            Self::LinkerExternalToolExitedUnsuccessfully => 9125,
            Self::LinkerUnsupportedOptimization => 9126,
            Self::LinkerOptimizationReportInvalid => 9127,
            Self::LinkerArgumentNotUnicode => 9131,
        };

        DiagnosticCode::new(raw)
    }

    /// Whether the error says that nothing takes the operands or arguments of an operation.
    pub const fn rejects_every_candidate(self) -> bool {
        matches!(
            self,
            Self::CheckingNoApplicableCandidate
                | Self::CheckingIncompatibleCandidate
                | Self::CheckingUnnamedArgument
                | Self::CheckingMissingInput
                | Self::CheckingUnknownInput
        )
    }

    /// Returns the machine key for this diagnostic category.
    // rust-style: allow(function-too-large, reason = "diagnostic kind keys form one exhaustive flat mapping")
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::SourceFileReadFailed => "source_file_read_failed",
            Self::SourceInvalidUtf8 => "source_invalid_utf8",
            Self::SourceTooManyInputs => "source_too_many_inputs",
            Self::SourceTextTooLarge => "source_text_too_large",
            Self::RequestMissingSourceInput => "request_missing_source_input",
            Self::RequestInvalidSourceInput => "request_invalid_source_input",
            Self::RequestReservedPackageIdentity => "request_reserved_package_identity",
            Self::RequestStandardLibraryPackageIdentityRequired => "request_standard_library_package_identity_required",
            Self::PackageArtifactReadFailed => "package_artifact_read_failed",
            Self::PackageArtifactWriteFailed => "package_artifact_write_failed",
            Self::StandardLibraryManifestInvalid => "standard_library_manifest_invalid",
            Self::StandardLibraryArtifactLengthMismatch => "standard_library_artifact_length_mismatch",
            Self::StandardLibraryArtifactDigestMismatch => "standard_library_artifact_digest_mismatch",
            Self::StandardLibraryTargetUnavailable => "standard_library_target_unavailable",
            Self::StandardLibraryRuntimeAbiMismatch => "standard_library_runtime_abi_mismatch",
            Self::ToolchainSignatureReadFailed => "toolchain_signature_read_failed",
            Self::ToolchainSignatureMissing => "toolchain_signature_missing",
            Self::ToolchainSignatureWrong => "toolchain_signature_wrong",
            Self::UnofficialStandardLibraryNotAccepted => "unofficial_standard_library_not_accepted",
            Self::UnofficialToolchainAccepted => "unofficial_toolchain_accepted",
            Self::RequestInvalidWorkerBudget => "request_invalid_worker_budget",
            Self::RequestUnsupportedProductEmission => REQUEST_PRODUCT_EMISSION_KEY,
            Self::RequestDuplicateSourceInput => "request_duplicate_source_input",
            Self::InspectionReportWriteFailed => "inspection_report_write_failed",
            Self::CompilerProfileWriteFailed => "compiler_profile_write_failed",
            Self::RuntimeArtifactMetadataReadFailed => "runtime_artifact_metadata_read_failed",
            Self::RuntimeArtifactMetadataInvalid => "runtime_artifact_metadata_invalid",
            Self::RuntimeArtifactTargetMismatch => "runtime_artifact_target_mismatch",
            Self::RuntimeArtifactAbiMismatch => "runtime_artifact_abi_mismatch",
            Self::ProjectManifestReadFailed => "project_manifest_read_failed",
            Self::ProjectGeneratorFailed => "project_generator_failed",
            Self::ProjectManifestParseFailed => "project_manifest_parse_failed",
            Self::ProjectManifestUnsupportedFormat => "project_manifest_unsupported_format",
            Self::ProjectManifestInvalidPath => "project_manifest_invalid_path",
            Self::ProjectManifestInvalidName => "project_manifest_invalid_name",
            Self::ProjectManifestMissingSelection => "project_manifest_missing_selection",
            Self::ProjectManifestMissingRootPackage => "project_manifest_missing_root_package",
            Self::ProjectManifestUndeclaredFeature => "project_manifest_undeclared_feature",
            Self::ProjectManifestUnneededTrust => "project_manifest_unneeded_trust",
            Self::ProjectManifestUnknownSourceRoot => "project_manifest_unknown_source_root",
            Self::ProjectManifestUnknownTarget => "project_manifest_unknown_target",
            Self::ProjectManifestUnknownCpu => "project_manifest_unknown_cpu",
            Self::ProjectManifestUnknownTargetPredicateProperty => "project_manifest_unknown_target_predicate_property",
            Self::ProjectManifestTargetPredicateValueKindMismatch => {
                "project_manifest_target_predicate_value_kind_mismatch"
            }
            Self::ProjectManifestUnexpectedTestedLibrary => "project_manifest_unexpected_tested_library",
            Self::ProjectPackageVersionInvalid => "project_package_version_invalid",
            Self::ProjectPackageVersionMissingWorkspace => "project_package_version_missing_workspace",
            Self::ProjectPackageIdentityReserved => "project_package_identity_reserved",
            Self::ProjectStandardLibraryPackageIdentityRequired => "project_standard_library_package_identity_required",
            Self::ProjectStandardLibraryRootPackageRequired => "project_standard_library_root_package_required",
            Self::ProjectManifestDuplicateSelection => "project_manifest_duplicate_selection",
            Self::ProjectSourceRootInvalid => "project_source_root_invalid",
            Self::ProjectSourceRootReadFailed => "project_source_root_read_failed",
            Self::ProjectWorkspacePackagePathReadFailed => "project_workspace_package_path_read_failed",
            Self::ProjectSourceRootContainsSymlink => "project_source_root_contains_symlink",
            Self::ProjectSourceRootContainsNonUtf8Path => "project_source_root_contains_non_utf8_path",
            Self::ProjectDependencyPackageUnknown => "project_dependency_package_unknown",
            Self::ProjectDependencyProductUnknown => "project_dependency_product_unknown",
            Self::ProjectDependencyProductNotLibrary => "project_dependency_product_not_library",
            Self::ProjectDependencyProductTargetUnavailable => "project_dependency_product_target_unavailable",
            Self::ProjectDependencyCycle => "project_dependency_cycle",
            Self::ProjectCommandSelectionInvalid => "project_command_selection_invalid",
            Self::ProjectCommandFailed => "project_command_failed",
            Self::ProjectInitializationIdentityInvalid => "project_initialization_identity_invalid",
            Self::ProjectInitializationPathConflict => "project_initialization_path_conflict",
            Self::ProjectInitializationWriteFailed => "project_initialization_write_failed",
            Self::FormatterSourceNotFormatted => "formatter_source_not_formatted",
            Self::FormatterSourceInvalidUtf8 => "formatter_source_invalid_utf8",
            Self::FormatterSourceTooLarge => "formatter_source_too_large",
            Self::FormatterSourceWriteFailed => "formatter_source_write_failed",
            Self::FormatterSourceHasSyntaxErrors => "formatter_source_has_syntax_errors",
            Self::FormatterConfigurationReadFailed => "formatter_configuration_read_failed",
            Self::FormatterConfigurationMalformed => "formatter_configuration_malformed",
            Self::FormatterConfigurationUnknownRule => "formatter_configuration_unknown_rule",
            Self::FormatterConfigurationInvalidMaximumWidth => "formatter_configuration_invalid_maximum_width",
            Self::LexicalInvalidCharacter => "lexical_invalid_character",
            Self::LexicalMisplacedBom => "lexical_misplaced_bom",
            Self::LexicalLoneCarriageReturn => "lexical_lone_carriage_return",
            Self::LexicalNonAsciiIdentifier => "lexical_non_ascii_identifier",
            Self::LexicalInvalidIdentifier => "lexical_invalid_identifier",
            Self::LexicalMalformedNumericLiteral => "lexical_malformed_numeric_literal",
            Self::LexicalInvalidNumericSuffix => "lexical_invalid_numeric_suffix",
            Self::LexicalMalformedCharacterLiteral => "lexical_malformed_character_literal",
            Self::LexicalUnterminatedCharacterLiteral => "lexical_unterminated_character_literal",
            Self::LexicalUnterminatedStringLiteral => "lexical_unterminated_string_literal",
            Self::LexicalTextAfterOpeningQuotes => "lexical_text_after_opening_quotes",
            Self::LexicalTextBeforeClosingQuotes => "lexical_text_before_closing_quotes",
            Self::LexicalMissingStringIndentation => "lexical_missing_string_indentation",
            Self::LexicalUnescapedTemplateBrace => "lexical_unescaped_template_brace",
            Self::LexicalUnknownEscape => "lexical_unknown_escape",
            Self::LexicalInvalidUnicodeEscape => "lexical_invalid_unicode_escape",
            Self::LexicalUnterminatedBlockComment => "lexical_unterminated_block_comment",
            Self::LexicalStarAfterTargetSelection => "lexical_star_after_target_selection",
            Self::SyntaxExpectedToken => "syntax_expected_token",
            Self::SyntaxExpectedExpression => "syntax_expected_expression",
            Self::SyntaxUnexpectedToken => "syntax_unexpected_token",
            Self::SyntaxUnexpectedEof => "syntax_unexpected_eof",
            Self::SyntaxNestingLimitExceeded => "syntax_nesting_limit_exceeded",
            Self::SyntaxInvalidDirectiveTarget => "syntax_invalid_directive_target",
            Self::SyntaxUnknownDirective => "syntax_unknown_directive",
            Self::SyntaxForeignForm => "syntax_foreign_form",
            Self::DeclarationDuplicateName => "declaration_duplicate_name",
            Self::DeclarationConflictingModuleVisibility => DECLARATION_VISIBILITY_KEY,
            Self::DeclarationConflictingModuleTrust => "declaration_conflicting_module_trust",
            Self::DeclarationTrustedOutsideTrustedModule => "declaration_trusted_outside_trusted_module",
            Self::DeclarationTrustedModuleWithoutTrusted => "declaration_trusted_module_without_trusted",
            Self::DeclarationTrustedModuleNotAccepted => "declaration_trusted_module_not_accepted",
            Self::DeclarationInternalUseOutsideTrustedModule => "declaration_internal_use_outside_trusted_module",
            Self::DeclarationDuplicateModifier => "declaration_duplicate_modifier",
            Self::DeclarationIncompatibleModifiers => "declaration_incompatible_modifiers",
            Self::DeclarationBodyRequired => "declaration_body_required",
            Self::DeclarationBodyNotAllowed => "declaration_body_not_allowed",
            Self::DeclarationDuplicateDirective => "declaration_duplicate_directive",
            Self::DeclarationInvalidMemberPlacement => "declaration_invalid_member_placement",
            Self::DeclarationDuplicateLifecycleSlot => "declaration_duplicate_lifecycle_slot",
            Self::DeclarationConditionalEnd => "declaration_conditional_end",
            Self::DeclarationInvalidModifier => "declaration_invalid_modifier",
            Self::DeclarationInvalidDirectiveTarget => "declaration_invalid_directive_target",
            Self::DeclarationInvalidParameterOrder => "declaration_invalid_parameter_order",
            Self::DeclarationIncompatibleDirectives => "declaration_incompatible_directives",
            Self::InterfaceInvalidMagic => "interface_invalid_magic",
            Self::InterfaceUnsupportedFormatRevision => "interface_unsupported_format_revision",
            Self::InterfaceUnsupportedLanguageRevision => "interface_unsupported_language_revision",
            Self::InterfaceUnsupportedEncoding => "interface_unsupported_encoding",
            Self::InterfaceValidationFailed => "interface_validation_failed",
            Self::InterfaceHashMismatch => "interface_hash_mismatch",
            Self::InterfaceSectionChecksumMismatch => "interface_section_checksum_mismatch",
            Self::InterfaceResourceLimitExceeded => "interface_resource_limit_exceeded",
            Self::InterfacePackageIdentityMismatch => "interface_package_identity_mismatch",
            Self::InterfaceProductIdentityMismatch => "interface_product_identity_mismatch",
            Self::InterfaceDuplicatePackage => "interface_duplicate_package",
            Self::InterfaceMissingDependency => "interface_missing_dependency",
            Self::InterfaceDependencyProductMismatch => "interface_dependency_product_mismatch",
            Self::InterfaceDependencyContentMismatch => "interface_dependency_content_mismatch",
            Self::InterfaceSymbolReferenceInvalid => "interface_symbol_reference_invalid",
            Self::InterfaceDependencyReferenceInvalid => "interface_dependency_reference_invalid",
            Self::InterfaceDependencySymbolMissing => "interface_dependency_symbol_missing",
            Self::InterfaceCompilerDeclarationExported => "interface_compiler_declaration_exported",
            Self::InterfaceSymbolGraphInvalid => "interface_symbol_graph_invalid",
            Self::InterfaceSymbolCapacityExceeded => "interface_symbol_capacity_exceeded",
            Self::InterfaceSemanticSymbolUnresolved => "interface_semantic_symbol_unresolved",
            Self::InterfaceSemanticSymbolKindInvalid => "interface_semantic_symbol_kind_invalid",
            Self::InterfaceSemanticValueGraphInvalid => "interface_semantic_value_graph_invalid",
            Self::InterfaceSemanticValueInvalid => "interface_semantic_value_invalid",
            Self::InterfaceConstantCallableBodyUnavailable => INTERFACE_CONSTANT_BODY_KEY,
            Self::InterfaceExecutableTemplateUnavailable => INTERFACE_EXECUTABLE_TEMPLATE_KEY,
            Self::BindingUnresolvedName => "binding_unresolved_name",
            Self::BindingRuntimeValueInConstant => "binding_runtime_value_in_constant",
            Self::BindingEnclosingValueInLambda => "binding_enclosing_value_in_lambda",
            Self::BindingUndeclaredDependency => "binding_undeclared_dependency",
            Self::BindingUnusedUsing => "binding_unused_using",
            Self::BindingUnreadVariable => "binding_unread_variable",
            Self::BindingAmbiguousName => "binding_ambiguous_name",
            Self::BindingInaccessibleName => "binding_inaccessible_name",
            Self::BindingWrongNameKind => "binding_wrong_name_kind",
            Self::BindingNameAlreadyDefined => "binding_name_already_defined",
            Self::BindingIncoherentAlternativePattern => "binding_incoherent_alternative_pattern",
            Self::BindingInvalidCallableAbi => "binding_invalid_callable_abi",
            Self::BindingDuplicateCallableAbi => "binding_duplicate_callable_abi",
            Self::BindingCyclicModuleExport => "binding_cyclic_module_export",
            Self::BindingCyclicTypeDefinition => "binding_cyclic_type_definition",
            Self::BindingInterfaceTargetMismatch => "binding_interface_target_mismatch",
            Self::BindingConflictingModuleExport => "binding_conflicting_module_export",
            Self::BindingInvalidModuleExportTarget => "binding_invalid_module_export_target",
            Self::BindingMalformedDirectiveArgument => "binding_malformed_directive_argument",
            Self::BindingGenericArgumentCountMismatch => "binding_generic_argument_count_mismatch",
            Self::BindingGenericArgumentMustBeType => "binding_generic_argument_must_be_type",
            Self::BindingGenericArgumentMustBeConstant => "binding_generic_argument_must_be_constant",
            Self::BindingGenericApplicationRequiresName => "binding_generic_application_requires_name",
            Self::BindingInvalidBoxStoragePolicy => "binding_invalid_box_storage_policy",
            Self::BindingPanicArgumentCountMismatch => "binding_panic_argument_count_mismatch",
            Self::BindingNamedPanicArgument => "binding_named_panic_argument",
            Self::BindingSelfOutsideType => "binding_self_outside_type",
            Self::BindingOldWithoutInput => "binding_old_without_input",
            Self::BindingOldCalled => "binding_old_called",
            Self::BindingMisplacedParts => "binding_misplaced_parts",
            Self::BindingNestedParts => "binding_nested_parts",
            Self::BindingConstructionWithoutParts => "binding_construction_without_parts",
            Self::BindingOldInAssertedPostcondition => "binding_old_in_asserted_postcondition",
            Self::BindingSelfMemberOutsideOld => "binding_self_member_outside_old",
            Self::BindingYieldWithoutRegion => "binding_yield_without_region",
            Self::BindingLoopControlOutsideLoop => "binding_loop_control_outside_loop",
            Self::BindingUnaryOperatorCoversOperation => "binding_unary_operator_covers_operation",
            Self::CheckingIncompatibleExpressionType => "checking_incompatible_expression_type",
            Self::CheckingDifferentValueTypes => "checking_different_value_types",
            Self::CheckingMissingViewImplementation => "checking_missing_view_implementation",
            Self::CheckingUniterableSource => "checking_uniterable_source",
            Self::CheckingTypeLacksTrait => "checking_type_lacks_trait",
            Self::CheckingUnmetViewRefinement => "checking_unmet_view_refinement",
            Self::CheckingTraitConstraintUnsatisfied => "checking_trait_constraint_unsatisfied",
            Self::CheckingRefinementConstrainsSelf => "checking_refinement_constrains_self",
            Self::CheckingImplementationNotImported => "checking_implementation_not_imported",
            Self::CheckingUndeterminedImplementationParameter => "checking_undetermined_implementation_parameter",
            Self::CheckingForeignInherentImplementation => "checking_foreign_inherent_implementation",
            Self::CheckingUndecidedGenericArgument => "checking_undecided_generic_argument",
            Self::CheckingCallRequired => "checking_call_required",
            Self::CheckingCapacityExceeded => "checking_capacity_exceeded",
            Self::CheckingCannotInferExpressionType => "checking_cannot_infer_expression_type",
            Self::CheckingTypeNotConstructible => "checking_type_not_constructible",
            Self::CheckingTypeConditionNotSatisfied => "checking_type_condition_not_satisfied",
            Self::CheckingTypeConditionFieldNotSatisfied => "checking_type_condition_field_not_satisfied",
            Self::CheckingGenericTypeConstraintUnsatisfied => "checking_generic_type_constraint_unsatisfied",
            Self::CheckingMutuallyBorrowingOwners => "checking_mutually_borrowing_owners",
            Self::CheckingValueKeptAcrossAwait => "checking_value_kept_across_await",
            Self::CheckingThreadBorrowKeptAcrossAwait => "checking_thread_borrow_kept_across_await",
            Self::CheckingUnendingFiniteIterator => "checking_unending_finite_iterator",
            Self::CheckingInexactRemainingCount => "checking_inexact_remaining_count",
            Self::CheckingFiniteIteratorWithoutIterator => "checking_finite_iterator_without_iterator",
            Self::CheckingIterableCursorNotIterator => "checking_iterable_cursor_not_iterator",
            Self::CheckingIterableElementMismatch => "checking_iterable_element_mismatch",
            Self::CheckingFoldElementNotBool => "checking_fold_element_not_bool",
            Self::CheckingFoldCursorNotFinite => "checking_fold_cursor_not_finite",
            Self::CheckingGrowingImplementationSearch => "checking_growing_implementation_search",
            Self::CheckingRefinementImplemented => "checking_refinement_implemented",
            Self::CheckingRefinementOfRefinement => "checking_refinement_of_refinement",
            Self::CheckingCopyContractImplemented => "checking_copy_contract_implemented",
            Self::CheckingTraitNotFromParts => "checking_trait_not_from_parts",
            Self::CheckingRepeatedPartsTrait => "checking_repeated_parts_trait",
            Self::CheckingPartsImplementationSubject => "checking_parts_implementation_subject",
            Self::CheckingPartLeavesLoop => "checking_part_leaves_loop",
            Self::CheckingPartLacksTrait => "checking_part_lacks_trait",
            Self::CheckingHiddenParts => "checking_hidden_parts",
            Self::CheckingMisalignedPackedBorrow => "checking_misaligned_packed_borrow",
            Self::CheckingDefaultChangesArgument => "checking_default_changes_argument",
            Self::CheckingBorrowsEntryMutableThroughShared => "checking_borrows_entry_mutable_through_shared",
            Self::CheckingBorrowsEntryOwnedInput => "checking_borrows_entry_owned_input",
            Self::CheckingBrokenIsolation => "checking_broken_isolation",
            Self::CheckingMisplacedTrustedIsolation => "checking_misplaced_trusted_isolation",
            Self::CheckingIsolationNotProven => "checking_isolation_not_proven",
            Self::CheckingIsolationPromiseNotProven => "checking_isolation_promise_not_proven",
            Self::CheckingCircularBorrow => "checking_circular_borrow",
            Self::CheckingBorrowedPartEndsFirst => "checking_borrowed_part_ends_first",
            Self::CheckingHiddenBorrowStore => "checking_hidden_borrow_store",
            Self::CheckingHiddenCallableStore => "checking_hidden_callable_store",
            Self::CheckingUnrestoredRawMove => "checking_unrestored_raw_move",
            Self::CheckingMissingTrustBoundary => "checking_missing_trust_boundary",
            Self::CheckingRedundantTrustBoundary => "checking_redundant_trust_boundary",
            Self::CheckingIgnoredExpressionResult => "checking_ignored_expression_result",
            Self::CheckingUnreadStore => "checking_unread_store",
            Self::CheckingRangeElementTypeMustBeInteger => "checking_range_element_type_must_be_integer",
            Self::CheckingNoCompatiblePropagationBoundary => CHECKING_PROPAGATION_BOUNDARY_KEY,
            Self::CheckingNoConversion => "checking_no_conversion",
            Self::CheckingTriedValueNotResult => "checking_tried_value_not_result",
            Self::CheckingPropagatedValueNotNullable => "checking_propagated_value_not_nullable",
            Self::CheckingInvalidConstantExpression => "checking_invalid_constant_expression",
            Self::CheckingNonMaterializableConstant => "checking_non_materializable_constant",
            Self::CheckingInvalidConstantOperation => "checking_invalid_constant_operation",
            Self::CheckingConstantLiteralNotRepresentable => "checking_constant_literal_not_representable",
            Self::CheckingConstantEvaluationStepLimitExceeded => "checking_constant_evaluation_step_limit_exceeded",
            Self::CheckingConstantCallDepthLimitExceeded => "checking_constant_call_depth_limit_exceeded",
            Self::CheckingConstantIntegerSizeLimitExceeded => "checking_constant_integer_size_limit_exceeded",
            Self::CheckingCyclicConstantDefinition => "checking_cyclic_constant_definition",
            Self::CheckingConstantEvaluationPanics => "checking_constant_evaluation_panics",
            Self::CheckingConstantDivisionByZero => "checking_constant_division_by_zero",
            Self::CheckingConstantValueNotRepresentable => "checking_constant_value_not_representable",
            Self::CheckingNoApplicableCandidate => "checking_no_applicable_candidate",
            Self::CheckingMutableIndexContractRequired => "checking_mutable_index_contract_required",
            Self::CheckingUnknownUnionVariant => "checking_unknown_union_variant",
            Self::CheckingAmbiguousCandidate => "checking_ambiguous_candidate",
            Self::CheckingIncompatibleCandidate => "checking_incompatible_candidate",
            Self::CheckingUnnamedArgument => "checking_unnamed_argument",
            Self::CheckingMissingInput => "checking_missing_input",
            Self::CheckingUnknownInput => "checking_unknown_input",
            Self::CheckingNoUnnamedConstructor => "checking_no_unnamed_constructor",
            Self::CheckingUncallableValue => "checking_uncallable_value",
            Self::CheckingTargetRepresentationUnavailable => "checking_target_representation_unavailable",
            Self::CheckingTargetCallableAbiUnavailable => "checking_target_callable_abi_unavailable",
            Self::CheckingTargetAlignmentUnsupported => "checking_target_alignment_unsupported",
            Self::CheckingTargetAbiRepresentationUnsupported => "checking_target_abi_representation_unsupported",
            Self::CheckingTargetMemoryOperationUnavailable => "checking_target_memory_operation_unavailable",
            Self::CheckingThreadLocalStaticUnavailable => "checking_thread_local_static_unavailable",
            Self::CheckingStaticDependencyOutlivesOwner => "checking_static_dependency_outlives_owner",
            Self::CheckingStaticLifecycleCycle => "checking_static_lifecycle_cycle",
            Self::CheckingStaticSpecializationDivergence => "checking_static_specialization_divergence",
            Self::CheckingStaticConstraintUnsatisfied => "checking_static_constraint_unsatisfied",
            Self::CheckingExternStaticSurfaceUnsupported => "checking_extern_static_surface_unsupported",
            Self::CheckingExportedStaticSurfaceUnsupported => "checking_exported_static_surface_unsupported",
            Self::CheckingNativeStaticTypeUnsupported => "checking_native_static_type_unsupported",
            Self::CheckingThreadLocalStaticMainThreadType => "checking_thread_local_static_main_thread_type",
            Self::CheckingInvalidTargetControlContract => "checking_invalid_target_control_contract",
            Self::CheckingTargetControlUnsupported => "checking_target_control_unsupported",
            Self::CheckingInvalidAtomicMemoryOrder => "checking_invalid_atomic_memory_order",
            Self::CheckingTrustedObligationNotProven => "checking_trusted_obligation_not_proven",
            Self::CheckingEndedRequirementNotStated => "checking_ended_requirement_not_stated",
            Self::CheckingRequirementNotProven => "checking_requirement_not_proven",
            Self::CheckingExecutionRequirementNotProven => "checking_execution_requirement_not_proven",
            Self::CheckingConstantCallRequirementNotProven => "checking_constant_call_requirement_not_proven",
            Self::CheckingTrustedWitnessTransferNotProven => "checking_trusted_witness_transfer_not_proven",
            Self::CheckingInvalidCallbackStateContext => "checking_invalid_callback_state_context",
            Self::CheckingIncompatiblePattern => "checking_incompatible_pattern",
            Self::CheckingRefutablePattern => "checking_refutable_pattern",
            Self::CheckingBindingInPatternTest => "checking_binding_in_pattern_test",
            Self::CheckingNonExhaustiveMatch => "checking_non_exhaustive_match",
            Self::CheckingUnreachableMatchArm => "checking_unreachable_match_arm",
            Self::CheckingUnreachablePatternAlternative => "checking_unreachable_pattern_alternative",
            Self::CheckingDuplicateModuleContributionDirective => "checking_duplicate_module_contribution_directive",
            Self::CheckingArrayGeneratorCardinalityNotProvable => "checking_array_generator_cardinality_not_provable",
            Self::CheckingPartValueNotProvable => "checking_part_value_not_provable",
            Self::CheckingInvalidStoredType => "checking_invalid_stored_type",
            Self::CheckingRecursiveTypeRepresentation => "checking_recursive_type_representation",
            Self::CheckingRecursiveCondition => "checking_recursive_condition",
            Self::CheckingGrowingType => "checking_growing_type",
            Self::CheckingSelfTakingTotalFunction => "checking_self_taking_total_function",
            Self::CheckingSelfOwningType => "checking_self_owning_type",
            Self::CheckingEndlessType => "checking_endless_type",
            Self::CheckingInapplicableMember => "checking_inapplicable_member",
            Self::CheckingInvalidLayoutDirective => "checking_invalid_layout_directive",
            Self::CheckingInvalidCopyContract => "checking_invalid_copy_contract",
            Self::CheckingRepeatedArrayElementNotCopyable => "checking_repeated_array_element_not_copyable",
            Self::CheckingInvalidUnionTag => "checking_invalid_union_tag",
            Self::CheckingUseOfMovedStorage => "checking_use_of_moved_storage",
            Self::CheckingIncompleteLifecycleStorage => "checking_incomplete_lifecycle_storage",
            Self::CheckingDestructorOwnershipIntroduction => "checking_destructor_ownership_introduction",
            Self::CheckingInvalidConstructorResult => "checking_invalid_constructor_result",
            Self::CheckingUnprovedDestructorEffects => "checking_unproved_destructor_effects",
            Self::CheckingConflictingBorrow => "checking_conflicting_borrow",
            Self::CheckingMissingMutationAuthority => "checking_missing_mutation_authority",
            Self::CheckingMissingStorageOwnership => "checking_missing_storage_ownership",
            Self::CheckingUnsizedValue => "checking_unsized_value",
            Self::CheckingAbsentValueWithoutNullableType => "checking_absent_value_without_nullable_type",
            Self::CheckingInactiveUnionPayload => "checking_inactive_union_payload",
            Self::CheckingAbsentNullableValue => "checking_absent_nullable_value",
            Self::CheckingEscapingStorageDependency => "checking_escaping_storage_dependency",
            Self::CheckingUndeclaredResultBorrow => "checking_undeclared_result_borrow",
            Self::CheckingUnnamedStaticInResult => "checking_unnamed_static_in_result",
            Self::CheckingStoredStaticBorrow => "checking_stored_static_borrow",
            Self::CheckingUnnamedExternalInResult => "checking_unnamed_external_in_result",
            Self::CheckingStoredExternalBorrow => "checking_stored_external_borrow",
            Self::CheckingInputBorrowStoredOutside => "checking_input_borrow_stored_outside",
            Self::CheckingStoredLentBorrow => "checking_stored_lent_borrow",
            Self::CheckingMissingTraitFulfillment => "checking_missing_trait_fulfillment",
            Self::CheckingExtraTraitFulfillment => "checking_extra_trait_fulfillment",
            Self::CheckingIncompatibleTraitFulfillment => "checking_incompatible_trait_fulfillment",
            Self::CheckingDuplicateTraitFulfillment => "checking_duplicate_trait_fulfillment",
            Self::CheckingOverlappingImplementation => "checking_overlapping_implementation",
            Self::CheckingUngroupedImplementationOverloads => "checking_ungrouped_implementation_overloads",
            Self::CheckingInvalidImplementationOverloadHeader => "checking_invalid_implementation_overload_header",
            Self::CheckingInvalidImplementationOverloadArm => "checking_invalid_implementation_overload_arm",
            Self::CheckingDuplicateImplementationOverloadArm => "checking_duplicate_implementation_overload_arm",
            Self::CheckingInvalidCallableOverloadArm => "checking_invalid_callable_overload_arm",
            Self::CheckingDuplicateCallableOverloadArm => "checking_duplicate_callable_overload_arm",
            Self::CheckingConflictingCallableOverloadFamily => "checking_conflicting_callable_overload_family",
            Self::CheckingConflictingCallableOverloadSignature => "checking_conflicting_callable_overload_signature",
            Self::CheckingMissingForeignCallableDirective => "checking_missing_foreign_callable_directive",
            Self::CheckingForeignCallableRequiresTrusted => "checking_foreign_callable_requires_trusted",
            Self::CheckingForeignCallableRequiresCapability => "checking_foreign_callable_requires_capability",
            Self::CheckingForeignCallableExecutionUnsupported => "checking_foreign_callable_execution_unsupported",
            Self::CheckingVariadicCallableContractUnsupported => "checking_variadic_callable_contract_unsupported",
            Self::CheckingUnknownExecutionProperty => "checking_unknown_execution_property",
            Self::CheckingAccessPathClauseUnsupported => "checking_access_path_clause_unsupported",
            Self::CheckingExecutionGuaranteeNotProven => "checking_execution_guarantee_not_proven",
            Self::CheckingPostconditionNotProven => "checking_postcondition_not_proven",
            Self::CheckingContractConditionNotPortable => "checking_contract_condition_not_portable",
            Self::CheckingPredicateBlockNotAllowed => "checking_predicate_block_not_allowed",
            Self::CheckingPostconditionChangedOwnedInput => "checking_postcondition_changed_owned_input",
            Self::CheckingContractAssertionMessageNotLiteral => "checking_contract_assertion_message_not_literal",
            Self::CheckingContractAssertionNotCheckable => "checking_contract_assertion_not_checkable",
            Self::CheckingContractAssertionUnderTotal => "checking_contract_assertion_under_total",
            Self::CheckingWriteSetExceeded => "checking_write_set_exceeded",
            Self::CheckingConstantWritesOutside => "checking_constant_writes_outside",
            Self::CheckingUnresolvedFinalization => "checking_unresolved_finalization",
            Self::CheckingScopedExitErrorLost => "checking_scoped_exit_error_lost",
            Self::CheckingAsyncFinalizationOutsideAsyncCallable => "checking_async_finalization_outside_async_callable",
            Self::CheckingCallableResultRequired => "checking_callable_result_required",
            Self::CheckingElseBodyRequired => "checking_else_body_required",
            Self::CheckingTargetSelectionNeedsIndirection => "checking_target_selection_needs_indirection",
            Self::CheckingTrustedPredicateNotMarked => "checking_trusted_predicate_not_marked",
            Self::CheckingTypeRequiresFalsePredicate => "checking_type_requires_false_predicate",
            Self::CheckingCallableAddressTypeUnsupported => "checking_callable_address_type_unsupported",
            Self::CheckingFixedLayoutQueryTypeUnsupported => "checking_fixed_layout_query_type_unsupported",
            Self::CheckingTrailingLayoutQueryTypeUnsupported => "checking_trailing_layout_query_type_unsupported",
            Self::CheckingTypeLayoutOverflow => "checking_type_layout_overflow",
            Self::CheckingMemoryPointeeTypeUnsupported => "checking_memory_pointee_type_unsupported",
            Self::CheckingTaglessUnionPatternRequiresVariant => "checking_tagless_union_pattern_requires_variant",
            Self::CheckingForeignAbiTypeUnsupported => "checking_foreign_abi_type_unsupported",
            Self::CheckingPlatformServiceSignatureMismatch => "checking_platform_service_signature_mismatch",
            Self::CheckingInvalidNativeLinkDirective => "checking_invalid_native_link_directive",
            Self::CheckingInvalidNativeSymbolDirective => "checking_invalid_native_symbol_directive",
            Self::CheckingDuplicateNativeSymbol => "checking_duplicate_native_symbol",
            Self::CheckingUnavailableNativeLinkInput => "checking_unavailable_native_link_input",
            Self::CheckingUndeclaredTrustedCapability => "checking_undeclared_trusted_capability",
            Self::CheckingUnusedTrustedCapability => "checking_unused_trusted_capability",
            Self::CheckingTrustedCapabilityRequiresTrustedCallable => {
                "checking_trusted_capability_requires_trusted_callable"
            }
            Self::CheckingAwaitOutsideAsyncCallable => "checking_await_outside_async_callable",
            Self::CheckingTaskStartOutsideAsyncCallable => "checking_task_start_outside_async_callable",
            Self::CheckingEntrypointNotAllowed => "checking_entrypoint_not_allowed",
            Self::CheckingMissingEntrypoint => "checking_missing_entrypoint",
            Self::CheckingDuplicateEntrypoint => "checking_duplicate_entrypoint",
            Self::CheckingEntryCannotBeGeneric => "checking_entry_cannot_be_generic",
            Self::CheckingEntryCannotTakeParameters => "checking_entry_cannot_take_parameters",
            Self::CheckingInvalidEntrypointResult => "checking_invalid_entrypoint_result",
            Self::CheckingInvalidTestResult => "checking_invalid_test_result",
            Self::CheckingInvalidTestEntryDirective => "checking_invalid_test_entry_directive",
            Self::CheckingInvalidTestModuleDirective => "checking_invalid_test_module_directive",
            Self::CheckingDuplicateTestIdentity => "checking_duplicate_test_identity",
            Self::CheckingEntryCannotBeConstant => "checking_entry_cannot_be_constant",
            Self::CheckingEntryCannotRequireTrust => "checking_entry_cannot_require_trust",
            Self::CheckingExportDependsOnInternalDeclaration => "checking_export_depends_on_internal_declaration",
            Self::EmissionMissingContribution => "emission_missing_contribution",
            Self::EmissionInvalidContribution => "emission_invalid_contribution",
            Self::EmissionArtifactReadFailed => "emission_artifact_read_failed",
            Self::EmissionArtifactOpenFailed => "emission_artifact_open_failed",
            Self::EmissionArtifactWriteFailed => "emission_artifact_write_failed",
            Self::EmissionArtifactFlushFailed => "emission_artifact_flush_failed",
            Self::EmissionArtifactDigestMismatch => "emission_artifact_digest_mismatch",
            Self::EmissionArtifactLengthMismatch => "emission_artifact_length_mismatch",
            Self::EmissionArtifactCommitFailed => "emission_artifact_commit_failed",
            Self::EmissionManagedPublicationUnsupported => "emission_managed_publication_unsupported",
            Self::EmissionGenerationCollision => "emission_generation_collision",
            Self::EmissionGenerationManifestInvalid => "emission_generation_manifest_invalid",
            Self::BuildStorageIoFailed => "build_storage_io_failed",
            Self::BuildStorageUnsafePath => "build_storage_unsafe_path",
            Self::RetainedBuildStateUnavailable => "retained_build_state_unavailable",
            Self::BuildStorageCancelled => "build_storage_cancelled",
            Self::BuildStorageMetadataInvalid => "build_storage_metadata_invalid",
            Self::BuildStorageRevisionMismatch => "build_storage_revision_mismatch",
            Self::RetainedGenerationInvalid => "retained_generation_invalid",
            Self::RetainedArtifactLengthMismatch => "retained_artifact_length_mismatch",
            Self::RetainedArtifactDigestMismatch => "retained_artifact_digest_mismatch",
            Self::EmissionFailed => "emission_failed",
            Self::EmissionTargetMismatch => "emission_target_mismatch",
            Self::EmissionProductMismatch => "emission_product_mismatch",
            Self::CodegenUnsupportedTarget => "codegen_unsupported_target",
            Self::CodegenUnbuiltTarget => "codegen_unbuilt_target",
            Self::CodegenTargetMachineUnavailable => "codegen_target_machine_unavailable",
            Self::CodegenUnsupportedArtifact => "codegen_unsupported_artifact",
            Self::CodegenInvalidConfiguration => "codegen_invalid_configuration",
            Self::CodegenLimitExceeded => "codegen_limit_exceeded",
            Self::CodegenBackendLibraryFailed => "codegen_backend_library_failed",
            Self::CodegenBackendToolExited => "codegen_backend_tool_exited",
            Self::CodegenArtifactConstructionFailed => "codegen_artifact_construction_failed",
            Self::NativeProductPreparationFailed => "native_product_preparation_failed",
            Self::LinkerUnsupportedTarget => "linker_unsupported_target",
            Self::LinkerUnsupportedProduct => "linker_unsupported_product",
            Self::LinkerUnsupportedInput => "linker_unsupported_input",
            Self::LinkerUnsupportedInputMode => "linker_unsupported_input_mode",
            Self::LinkerUnsupportedOutput => "linker_unsupported_output",
            Self::LinkerUnsupportedSearchPath => "linker_unsupported_search_path",
            Self::LinkerUnsupportedLinkModel => "linker_unsupported_link_model",
            Self::LinkerUnsupportedDeadStrip => "linker_unsupported_dead_strip",
            Self::LinkerUnsupportedSectionGarbageCollection => "linker_unsupported_section_garbage_collection",
            Self::LinkerUnsupportedDebug => "linker_unsupported_debug",
            Self::LinkerUnsupportedSubsystem => "linker_unsupported_subsystem",
            Self::LinkerUnsupportedSymbol => "linker_unsupported_symbol",
            Self::LinkerUnsupportedStartup => "linker_unsupported_startup",
            Self::LinkerUnsupportedRuntime => "linker_unsupported_runtime",
            Self::LinkerUnsupportedOptimization => "linker_unsupported_optimization",
            Self::LinkerDriverUnavailable => "linker_driver_unavailable",
            Self::LinkerDriverIncompatible => "linker_driver_incompatible",
            Self::LinkerInputMissing => "linker_input_missing",
            Self::LinkerInputReadFailed => "linker_input_read_failed",
            Self::LinkerOutputReadFailed => "linker_output_read_failed",
            Self::LinkerStaleOutputRemovalFailed => "linker_stale_output_removal_failed",
            Self::LinkerResponseFileFailed => "linker_response_file_failed",
            Self::LinkerInvocationFailed => "linker_invocation_failed",
            Self::LinkerOutputMissing => "linker_output_missing",
            Self::LinkerOutputInvalid => "linker_output_invalid",
            Self::LinkerResourceExhausted => "linker_resource_exhausted",
            Self::LinkerArgumentNotUnicode => "linker_argument_not_unicode",
            Self::LinkerExternalToolIoFailed => "linker_external_tool_io_failed",
            Self::LinkerExternalToolContractFailed => "linker_external_tool_contract_failed",
            Self::LinkerExternalToolExitedUnsuccessfully => "linker_external_tool_exited_unsuccessfully",
            Self::LinkerOptimizationReportInvalid => "linker_optimization_report_invalid",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::DiagnosticKind;

    #[test]
    fn diagnostic_kinds_expose_stable_machine_keys() {
        assert_eq!(
            DiagnosticKind::LexicalUnterminatedBlockComment.as_str(),
            "lexical_unterminated_block_comment"
        );

        assert_eq!(DiagnosticKind::SyntaxExpectedToken.as_str(), "syntax_expected_token");

        assert_eq!(
            DiagnosticKind::DeclarationConflictingModuleVisibility.as_str(),
            "declaration_conflicting_module_visibility"
        );
    }

    #[test]
    fn diagnostic_kinds_expose_stable_numeric_codes() {
        assert_eq!(DiagnosticKind::SourceInvalidUtf8.code().raw(), 1002);

        assert_eq!(DiagnosticKind::FormatterSourceNotFormatted.code().raw(), 1301);

        assert_eq!(DiagnosticKind::LexicalUnterminatedBlockComment.code().raw(), 2014);

        assert_eq!(DiagnosticKind::SyntaxExpectedExpression.code().raw(), 3005);
        assert_eq!(DiagnosticKind::DeclarationDuplicateName.code().raw(), 4001);
        assert_eq!(DiagnosticKind::BindingUnresolvedName.code().raw(), 6001);
    }

    #[test]
    fn diagnostic_kind_codes_are_unique() {
        let mut codes = Vec::new();

        for &kind in DiagnosticKind::ALL {
            assert!(!codes.contains(&kind.code()), "duplicate diagnostic code for {kind:?}");

            codes.push(kind.code());
        }
    }
}
