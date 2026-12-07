macro_rules! define_executable_template_fields {
    ($($variant:ident => $key:literal, $documentation:literal;)+) => {
        /// Field of an imported executable template associated with a structural validation failure.
        #[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
        pub enum DiagnosticExecutableTemplateField {
            $(#[doc = $documentation] $variant,)+
        }

        impl DiagnosticExecutableTemplateField {
            /// Every executable template field.
            pub const ALL: &'static [Self] = &[$(Self::$variant,)+];

            /// Returns the stable machine key for this field.
            pub const fn as_str(self) -> &'static str {
                match self {
                    $(Self::$variant => $key,)+
                }
            }
        }
    };
}

define_executable_template_fields! {
    FormatVersion => "format_version", "Executable template wire-format version.";
    TargetContract => "target_contract", "Target compatibility digest.";
    UnitKind => "unit_kind", "MIR unit category.";
    EntryBlock => "entry_block", "Entry block of the unit.";
    EntryBlockKind => "entry_block_kind", "Category of the entry block.";
    BlockKind => "block_kind", "Block category.";
    BlockCount => "block_count", "Number of blocks.";
    BlockParameter => "block_parameter", "Value listed as a block parameter.";
    BlockParameterOwner => "block_parameter_owner", "Block that defines a block-parameter value.";
    BlockOperation => "block_operation", "Operation listed by a block.";
    OperationOwner => "operation_owner", "Block that owns an operation.";
    OperationResult => "operation_result", "Value defined by an operation.";
    OperationCount => "operation_count", "Number of operations.";
    BlockSlot => "block_slot", "Block slot.";
    StorageSlot => "storage_slot", "Storage slot.";
    ValueSlot => "value_slot", "Value slot.";
    ValueOrigin => "value_origin", "Definition site of a value.";
    ValueCount => "value_count", "Number of values.";
    StorageKind => "storage_kind", "Storage category.";
    StorageCount => "storage_count", "Number of storages.";
    StorageParameter => "storage_parameter", "Parameter index of a parameter storage.";
    UnitStructure => "unit_structure", "Complete decoded MIR unit.";
    Type => "type", "Type table slot.";
    ConstantValue => "constant_value", "Constant-value table slot.";
    ConstantTerm => "constant_term", "Constant-term table slot.";
    Substitution => "substitution", "Generic-substitution table slot.";
    TraitApplication => "trait_application", "Trait-application table slot.";
    ImplementationInstance => "implementation_instance", "Implementation-instance table slot.";
    DependencyContract => "dependency_contract", "Dependency-contract table slot.";
    SemanticValue => "semantic_value", "Semantic value decoded through the shared value codec.";
    SemanticValueCount => "semantic_value_count", "Number of values in a semantic sequence.";
    TextValue => "text_value", "Text semantic value.";
    ByteValue => "byte_value", "Byte-string semantic value.";
    CallableInstanceValue => "callable_instance_value", "Callable-instance semantic value.";
    StaticReferenceValue => "static_reference_value", "Static-reference semantic value.";
    Operand => "operand", "Operand category.";
    OperandCount => "operand_count", "Number of operands.";
    OperandTypeCount => "operand_type_count", "Number of operand types.";
    OptionalOperand => "optional_operand", "Optional operand presence.";
    ProjectionKind => "projection_kind", "Place projection category.";
    ProjectionIndex => "projection_index", "Index or ordinal of a place projection.";
    ProjectionCount => "projection_count", "Number of place projections.";
    ImmediateValue => "immediate_value", "Immediate value category.";
    Operation => "operation", "Operation category.";
    StoreKind => "store_kind", "Store category.";
    BorrowKind => "borrow_kind", "Borrow category.";
    UnaryOperator => "unary_operator", "Unary operator.";
    BinaryOperator => "binary_operator", "Binary operator.";
    AggregateKind => "aggregate_kind", "Aggregate category.";
    NumericConversionKind => "numeric_conversion_kind", "Numeric conversion category.";
    ConstructionTarget => "construction_target", "Construction target category.";
    ConstructionInput => "construction_input", "Construction input category.";
    ConstructionInputOrdinal => "construction_input_ordinal", "Ordinal of a construction input.";
    ConstructionInputCount => "construction_input_count", "Number of construction inputs.";
    ConversionTarget => "conversion_target", "Conversion target category.";
    ConversionCount => "conversion_count", "Number of conversions.";
    PatternProjection => "pattern_projection", "Pattern projection category.";
    PatternOperation => "pattern_operation", "Pattern operation category.";
    PatternShape => "pattern_shape", "Tuple or array shape of a pattern.";
    TextResultType => "text_result_type", "Text operation result-type presence.";
    TextOperation => "text_operation", "Text operation category.";
    PanicCause => "panic_cause", "Panic cause category.";
    PanicSource => "panic_source", "Panic source presence.";
    PanicSourceNamespace => "panic_source_namespace", "Panic source namespace digest.";
    PanicSourceFile => "panic_source_file", "Panic source file identity.";
    PanicSourceRange => "panic_source_range", "Panic source text range.";
    PanicSourceVersion => "panic_source_version", "Panic source version.";
    NullableQueryKind => "nullable_query_kind", "Nullable query category.";
    NullableQueryTypes => "nullable_query_types", "Operand and result types of a nullable query.";
    TraitViewEntry => "trait_view_entry", "Trait view entry category.";
    TraitViewEntryPresence => "trait_view_entry_presence", "Trait view entry presence.";
    TraitViewEntryCount => "trait_view_entry_count", "Number of trait view entries.";
    TraitViewSlot => "trait_view_slot", "Trait view method slot.";
    AnonymousCallable => "anonymous_callable", "Executable template of a nested anonymous callable.";
    CleanupCollection => "cleanup_collection", "Cleanup collection presence.";
    CleanupRetention => "cleanup_retention", "Cleanup frame-retention presence.";
    CallTarget => "call_target", "Call target category.";
    CallCleanup => "call_cleanup", "Call cleanup flag.";
    CallTraitDispatch => "call_trait_dispatch", "Call trait-dispatch presence.";
    CallIntrinsic => "call_intrinsic", "Call intrinsic category.";
    CallableDispatch => "callable_dispatch", "Callable selection dispatch presence.";
    CallablePhaseBehaviors => "callable_phase_behaviors", "Callable phase-behavior presence.";
    CallResult => "call_result", "Call result category.";
    CallableReferenceCount => "callable_reference_count", "Number of callable references.";
    CallArgument => "call_argument", "Call argument category.";
    CallArgumentCount => "call_argument_count", "Number of call arguments.";
    CallArgumentParameter => "call_argument_parameter", "Call argument parameter presence.";
    CallArgumentOrdinal => "call_argument_ordinal", "Ordinal of a call argument.";
    GeneratedLifecycleRole => "generated_lifecycle_role", "Generated lifecycle role.";
    PredicateReference => "predicate_reference", "Predicate reference category.";
    PredicateClauseOrdinal => "predicate_clause_ordinal", "Ordinal of a predicate clause.";
    PredicateConditionTypeCount => "predicate_condition_type_count", "Number of predicate condition types.";
    DefaultValueOwner => "default_value_owner", "Default-value owner category.";
    OutgoingOwner => "outgoing_owner", "Outgoing owner category.";
    TraitDispatch => "trait_dispatch", "Trait constraint dispatch category.";
    TraitConstraintOrdinal => "trait_constraint_ordinal", "Ordinal of a trait constraint.";
    WitnessCount => "witness_count", "Number of implementation witnesses.";
    RuntimeRole => "runtime_role", "Runtime ABI role.";
    RuntimeVersion => "runtime_version", "Runtime ABI version.";
    ProtectedFrame => "protected_frame", "Protected asynchronous frame identity.";
    FrameDescriptor => "frame_descriptor", "Frame descriptor presence.";
    FrameDescriptorFrame => "frame_descriptor_frame", "Frame named by the frame descriptor.";
    FrameDescriptorRuntimeMajorVersion => "frame_descriptor_runtime_major_version", "Runtime ABI major version of the frame descriptor.";
    FrameDescriptorRuntimeMinorVersion => "frame_descriptor_runtime_minor_version", "Runtime ABI minor version of the frame descriptor.";
    FrameState => "frame_state", "Frame state identity.";
    FrameStateEntry => "frame_state_entry", "Entry block of a frame state.";
    FrameStateCount => "frame_state_count", "Number of frame states.";
    FrameCompletionState => "frame_completion_state", "Frame completion state.";
    FrameCaptureCleanup => "frame_capture_cleanup", "Frame capture-cleanup states.";
    FrameAffinity => "frame_affinity", "Protected frame affinity.";
    FrameCompletionCleanup => "frame_completion_cleanup", "Frame completion-cleanup flag.";
    FrameInitializer => "frame_initializer", "Frame initializer category.";
    FrameComposition => "frame_composition", "Frame composition category.";
    FrameReference => "frame_reference", "Frame reference category.";
    AsyncOperation => "async_operation", "Asynchronous operation category.";
    TaskTerminalState => "task_terminal_state", "Task terminal-state category.";
    ExecutionLane => "execution_lane", "Execution lane requirement.";
    ExecutionLaneCount => "execution_lane_count", "Number of execution lanes.";
    FrameRetentionStorageCount => "frame_retention_storage_count", "Number of storages retained by a frame.";
    RequestCancellation => "request_cancellation", "Cancellation request flag.";
    AwaitedCompletion => "awaited_completion", "Awaited completion storage presence.";
    Terminator => "terminator", "Terminator category.";
    SwitchCaseCount => "switch_case_count", "Number of switch cases.";
    BranchAlternateCount => "branch_alternate_count", "Number of alternate branch targets.";
    SuspensionKind => "suspension_kind", "Suspension category.";
    CompletedReport => "completed_report", "Completed-call report presence.";
    CleanupPhase => "cleanup_phase", "Cleanup phase.";
    CleanupContinuation => "cleanup_continuation", "Cleanup continuation presence.";
    CleanupInitialState => "cleanup_initial_state", "Initial state flag of a cleanup entry.";
    CleanupEntryCount => "cleanup_entry_count", "Number of cleanup entries.";
    PatternPredicate => "pattern_predicate", "Pattern predicate category.";
    MemoryOperation => "memory_operation", "Memory operation category.";
    MemoryResultType => "memory_result_type", "Memory operation result-type presence.";
    MemoryOffsetUnit => "memory_offset_unit", "Memory offset unit.";
    MemoryReadKind => "memory_read_kind", "Memory read category.";
    MemoryCopyKind => "memory_copy_kind", "Memory copy category.";
    MemoryLayoutQuery => "memory_layout_query", "Memory layout query category.";
    MemoryAddressKind => "memory_address_kind", "Memory address category.";
    VolatileAddressSpace => "volatile_address_space", "Volatile access address space.";
    PointerAddressComparison => "pointer_address_comparison", "Pointer address comparison.";
    MemoryOrder => "memory_order", "Atomic memory order.";
    FenceOrder => "fence_order", "Memory order of a fence.";
    FenceCompilerOnly => "fence_compiler_only", "Compiler-only fence flag.";
    AtomicOrdering => "atomic_ordering", "Memory orders of an atomic operation.";
    AtomicFetchKind => "atomic_fetch_kind", "Atomic fetch category.";
    AtomicCompareExchangeWeak => "atomic_compare_exchange_weak", "Weak compare-exchange flag.";
    AtomicCompareExchangeResult => "atomic_compare_exchange_result", "Result type of a compare-exchange.";
    AtomicNotifyAll => "atomic_notify_all", "Notify-all flag of an atomic notify.";
    ProtectedMemoryTypes => "protected_memory_types", "Operand and result types of a protected memory operation.";
    InlineAssemblyContract => "inline_assembly_contract", "Inline assembly contract.";
    InlineAssemblyOptions => "inline_assembly_options", "Inline assembly option bits.";
    InlineAssemblyUnwindOption => "inline_assembly_unwind_option", "Inline assembly unwind option.";
    InlineAssemblyInputs => "inline_assembly_inputs", "Inline assembly input types.";
    InlineAssemblyOutput => "inline_assembly_output", "Inline assembly output type.";
    InlineAssemblyLabels => "inline_assembly_labels", "Inline assembly label types.";
    InlineAssemblyOperandCount => "inline_assembly_operand_count", "Inline assembly operand count.";
    InlineAssemblyOperandKind => "inline_assembly_operand_kind", "Inline assembly operand category.";
    InlineAssemblyOperandPosition => "inline_assembly_operand_position", "Inline assembly operand position presence.";
    InlineAssemblyOperandConstant => "inline_assembly_operand_constant", "Inline assembly operand constant presence.";
    InlineAssemblyOperandSpan => "inline_assembly_operand_span", "Inline assembly operand template span.";
    InlineAssemblyOperandTypes => "inline_assembly_operand_types", "Inline assembly operand types.";
    InlineAssemblyTextConstant => "inline_assembly_text_constant", "Inline assembly text constant.";
    InlineAssemblyIntegerConstant => "inline_assembly_integer_constant", "Inline assembly integer constant.";
}
