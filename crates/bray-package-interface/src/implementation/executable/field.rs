use bray_diagnostics::DiagnosticExecutableTemplateField;

macro_rules! define_executable_template_fields {
    ($($variant:ident => $documentation:literal;)+) => {
        /// Field of an executable template payload that failed structural validation.
        #[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
        pub enum ExecutableTemplateField {
            $(#[doc = $documentation] $variant,)+
        }

        impl ExecutableTemplateField {
            /// Projects this field into its locale-neutral diagnostic payload.
            pub(crate) const fn diagnostic(self) -> DiagnosticExecutableTemplateField {
                match self {
                    $(Self::$variant => DiagnosticExecutableTemplateField::$variant,)+
                }
            }
        }
    };
}

define_executable_template_fields! {
    FormatVersion => "Executable template wire-format version.";
    TargetContract => "Target compatibility digest.";
    UnitKind => "MIR unit category.";
    EntryBlock => "Entry block of the unit.";
    CleanupEntryBlock => "Entry block that broadcasts cleanup, which no unit may enter through.";
    LifecycleEntryBlock => "Entry block that resolves a lifecycle, which no unit may enter through.";
    BlockKind => "Block category.";
    BlockCount => "Number of blocks.";
    BlockParameter => "Value listed as a block parameter.";
    BlockParameterOwner => "Block that defines a block-parameter value.";
    BlockOperation => "Operation listed by a block.";
    OperationOwner => "Block that owns an operation.";
    OperationResult => "Value defined by an operation.";
    OperationCount => "Number of operations.";
    BlockSlot => "Block slot.";
    StorageSlot => "Storage slot.";
    ValueSlot => "Value slot.";
    ValueOrigin => "Definition site of a value.";
    ValueCount => "Number of values.";
    StorageKind => "Storage category.";
    StorageCount => "Number of storages.";
    StorageParameter => "Parameter index of a parameter storage.";
    UnitStructure => "Complete decoded MIR unit.";
    Type => "Type table slot.";
    ConstantValue => "Constant-value table slot.";
    ConstantTerm => "Constant-term table slot.";
    Substitution => "Generic-substitution table slot.";
    TraitApplication => "Trait-application table slot.";
    ImplementationInstance => "Implementation-instance table slot.";
    DependencyContract => "Dependency-contract table slot.";
    SemanticValue => "Semantic value decoded through the shared value codec.";
    SemanticValueCount => "Number of values in a semantic sequence.";
    TextValue => "Text semantic value.";
    ByteValue => "Byte-string semantic value.";
    CallableInstanceValue => "Callable-instance semantic value.";
    StaticReferenceValue => "Static-reference semantic value.";
    Operand => "Operand category.";
    OperandCount => "Number of operands.";
    OperandTypeCount => "Number of operand types.";
    OptionalOperand => "Optional operand presence.";
    ProjectionKind => "Place projection category.";
    ProjectionIndex => "Index or ordinal of a place projection.";
    ProjectionCount => "Number of place projections.";
    ImmediateValue => "Immediate value category.";
    Operation => "Operation category.";
    StoreKind => "Store category.";
    BorrowKind => "Borrow category.";
    UnaryOperator => "Unary operator.";
    BinaryOperator => "Binary operator.";
    AggregateKind => "Aggregate category.";
    NumericConversionKind => "Numeric conversion category.";
    ConstructionTarget => "Construction target category.";
    ConstructionInput => "Construction input category.";
    ConstructionInputOrdinal => "Ordinal of a construction input.";
    ConstructionInputCount => "Number of construction inputs.";
    ConversionTarget => "Conversion target category.";
    ConversionCount => "Number of conversions.";
    PatternProjection => "Pattern projection category.";
    PatternOperation => "Pattern operation category.";
    PatternShape => "Tuple or array shape of a pattern.";
    TextResultType => "Text operation result-type presence.";
    TextOperation => "Text operation category.";
    PanicCause => "Panic cause category.";
    PanicSource => "Panic source presence.";
    PanicSourceNamespace => "Panic source namespace digest.";
    PanicSourceFile => "Panic source file identity.";
    PanicSourceRange => "Panic source text range.";
    PanicSourceVersion => "Panic source version.";
    NullableQueryKind => "Nullable query category.";
    NullableQueryTypes => "Operand and result types of a nullable query.";
    TraitViewEntry => "Trait view entry category.";
    TraitViewEntryPresence => "Trait view entry presence.";
    TraitViewEntryCount => "Number of trait view entries.";
    TraitViewSlot => "Trait view method slot.";
    AnonymousCallable => "Executable template of a nested anonymous callable.";
    CleanupCollection => "Cleanup collection presence.";
    CleanupRetention => "Cleanup frame-retention presence.";
    CallTarget => "Call target category.";
    CallCleanup => "Call cleanup flag.";
    CallTraitDispatch => "Call trait-dispatch presence.";
    CallIntrinsic => "Call intrinsic category.";
    CallableDispatch => "Callable selection dispatch presence.";
    CallablePhaseBehaviors => "Callable phase-behavior presence.";
    CallResult => "Call result category.";
    CallableReferenceCount => "Number of callable references.";
    CallArgument => "Call argument category.";
    CallArgumentCount => "Number of call arguments.";
    CallArgumentParameter => "Call argument parameter presence.";
    CallArgumentOrdinal => "Ordinal of a call argument.";
    GeneratedLifecycleRole => "Generated lifecycle role.";
    PredicateReference => "Predicate reference category.";
    PredicateClauseOrdinal => "Ordinal of a predicate clause.";
    PredicateConditionTypeCount => "Number of predicate condition types.";
    DefaultValueOwner => "Default-value owner category.";
    OutgoingOwner => "Outgoing owner category.";
    TraitDispatch => "Trait constraint dispatch category.";
    TraitConstraintOrdinal => "Ordinal of a trait constraint.";
    WitnessCount => "Number of implementation witnesses.";
    RuntimeRole => "Runtime ABI role.";
    RuntimeVersion => "Runtime ABI version.";
    ProtectedFrame => "Protected asynchronous frame identity.";
    FrameDescriptor => "Frame descriptor presence.";
    FrameDescriptorFrame => "Frame named by the frame descriptor.";
    FrameDescriptorRuntimeMajorVersion => "Runtime ABI major version of the frame descriptor.";
    FrameDescriptorRuntimeMinorVersion => "Runtime ABI minor version of the frame descriptor.";
    FrameState => "Frame state identity.";
    FrameStateEntry => "Entry block of a frame state.";
    FrameStateCount => "Number of frame states.";
    FrameCompletionState => "Frame completion state.";
    FrameCaptureCleanup => "Frame capture-cleanup states.";
    FrameAffinity => "Protected frame affinity.";
    FrameCompletionCleanup => "Frame completion-cleanup flag.";
    FrameInitializer => "Frame initializer category.";
    FrameComposition => "Frame composition category.";
    FrameReference => "Frame reference category.";
    AsyncOperation => "Asynchronous operation category.";
    TaskTerminalState => "Task terminal-state category.";
    ExecutionLane => "Execution lane requirement.";
    ExecutionLaneCount => "Number of execution lanes.";
    FrameRetentionStorageCount => "Number of storages retained by a frame.";
    RequestCancellation => "Cancellation request flag.";
    AwaitedCompletion => "Awaited completion storage presence.";
    Terminator => "Terminator category.";
    SwitchCaseCount => "Number of switch cases.";
    BranchAlternateCount => "Number of alternate branch targets.";
    SuspensionKind => "Suspension category.";
    CompletedReport => "Completed-call report presence.";
    CleanupPhase => "Cleanup phase.";
    CleanupContinuation => "Cleanup continuation presence.";
    CleanupInitialState => "Initial state flag of a cleanup entry.";
    CleanupEntryCount => "Number of cleanup entries.";
    PatternPredicate => "Pattern predicate category.";
    MemoryOperation => "Memory operation category.";
    MemoryResultType => "Memory operation result-type presence.";
    MemoryOffsetUnit => "Memory offset unit.";
    MemoryReadKind => "Memory read category.";
    MemoryCopyKind => "Memory copy category.";
    MemoryLayoutQuery => "Memory layout query category.";
    MemoryAddressKind => "Memory address category.";
    VolatileAddressSpace => "Volatile access address space.";
    PointerAddressComparison => "Pointer address comparison.";
    MemoryOrder => "Atomic memory order.";
    FenceOrder => "Memory order of a fence.";
    FenceCompilerOnly => "Compiler-only fence flag.";
    AtomicOrdering => "Memory orders of an atomic operation.";
    AtomicFetchKind => "Atomic fetch category.";
    AtomicCompareExchangeWeak => "Weak compare-exchange flag.";
    AtomicCompareExchangeResult => "Result type of a compare-exchange.";
    AtomicNotifyAll => "Notify-all flag of an atomic notify.";
    ProtectedMemoryTypes => "Operand and result types of a protected memory operation.";
    InlineAssemblyContract => "Inline assembly contract.";
    InlineAssemblyOptions => "Inline assembly option bits.";
    InlineAssemblyUnwindOption => "Inline assembly unwind option.";
    InlineAssemblyInputs => "Inline assembly input types.";
    InlineAssemblyOutput => "Inline assembly output type.";
    InlineAssemblyLabels => "Inline assembly label types.";
    InlineAssemblyOperandCount => "Inline assembly operand count.";
    InlineAssemblyOperandKind => "Inline assembly operand category.";
    InlineAssemblyOperandPosition => "Inline assembly operand position presence.";
    InlineAssemblyOperandConstant => "Inline assembly operand constant presence.";
    InlineAssemblyOperandSpan => "Inline assembly operand template span.";
    InlineAssemblyOperandTypes => "Inline assembly operand types.";
    InlineAssemblyTextConstant => "Inline assembly text constant.";
    InlineAssemblyIntegerConstant => "Inline assembly integer constant.";
}

impl From<ExecutableTemplateField> for crate::InterfaceValidationField {
    fn from(field: ExecutableTemplateField) -> Self {
        Self::ExecutableTemplate(field)
    }
}
