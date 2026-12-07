macro_rules! define_executable_template_fields {
    ($($variant:ident => $key:literal;)+) => {
        /// Field of an imported executable template associated with a structural validation failure.
        /// `bray_package_interface::ExecutableTemplateField` documents each field.
        #[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
        pub enum DiagnosticExecutableTemplateField {
            $(#[doc = concat!("Mirrors `ExecutableTemplateField::", stringify!($variant), "`.")] $variant,)+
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
    FormatVersion => "format_version";
    TargetContract => "target_contract";
    UnitKind => "unit_kind";
    EntryBlock => "entry_block";
    CleanupEntryBlock => "cleanup_entry_block";
    LifecycleEntryBlock => "lifecycle_entry_block";
    BlockKind => "block_kind";
    BlockCount => "block_count";
    BlockParameter => "block_parameter";
    BlockParameterOwner => "block_parameter_owner";
    BlockOperation => "block_operation";
    OperationOwner => "operation_owner";
    OperationResult => "operation_result";
    OperationCount => "operation_count";
    BlockSlot => "block_slot";
    StorageSlot => "storage_slot";
    ValueSlot => "value_slot";
    ValueOrigin => "value_origin";
    ValueCount => "value_count";
    StorageKind => "storage_kind";
    StorageCount => "storage_count";
    StorageParameter => "storage_parameter";
    UnitStructure => "unit_structure";
    Type => "type";
    ConstantValue => "constant_value";
    ConstantTerm => "constant_term";
    Substitution => "substitution";
    TraitApplication => "trait_application";
    ImplementationInstance => "implementation_instance";
    DependencyContract => "dependency_contract";
    SemanticValue => "semantic_value";
    SemanticValueCount => "semantic_value_count";
    TextValue => "text_value";
    ByteValue => "byte_value";
    CallableInstanceValue => "callable_instance_value";
    StaticReferenceValue => "static_reference_value";
    Operand => "operand";
    OperandCount => "operand_count";
    OperandTypeCount => "operand_type_count";
    OptionalOperand => "optional_operand";
    ProjectionKind => "projection_kind";
    ProjectionIndex => "projection_index";
    ProjectionCount => "projection_count";
    ImmediateValue => "immediate_value";
    Operation => "operation";
    StoreKind => "store_kind";
    BorrowKind => "borrow_kind";
    UnaryOperator => "unary_operator";
    BinaryOperator => "binary_operator";
    AggregateKind => "aggregate_kind";
    NumericConversionKind => "numeric_conversion_kind";
    ConstructionTarget => "construction_target";
    ConstructionInput => "construction_input";
    ConstructionInputOrdinal => "construction_input_ordinal";
    ConstructionInputCount => "construction_input_count";
    ConversionTarget => "conversion_target";
    ConversionCount => "conversion_count";
    PatternProjection => "pattern_projection";
    PatternOperation => "pattern_operation";
    PatternShape => "pattern_shape";
    TextResultType => "text_result_type";
    TextOperation => "text_operation";
    PanicCause => "panic_cause";
    PanicSource => "panic_source";
    PanicSourceNamespace => "panic_source_namespace";
    PanicSourceFile => "panic_source_file";
    PanicSourceRange => "panic_source_range";
    PanicSourceVersion => "panic_source_version";
    NullableQueryKind => "nullable_query_kind";
    NullableQueryTypes => "nullable_query_types";
    TraitViewEntry => "trait_view_entry";
    TraitViewEntryPresence => "trait_view_entry_presence";
    TraitViewEntryCount => "trait_view_entry_count";
    TraitViewSlot => "trait_view_slot";
    AnonymousCallable => "anonymous_callable";
    CleanupCollection => "cleanup_collection";
    CleanupRetention => "cleanup_retention";
    CallTarget => "call_target";
    CallCleanup => "call_cleanup";
    CallTraitDispatch => "call_trait_dispatch";
    CallIntrinsic => "call_intrinsic";
    CallableDispatch => "callable_dispatch";
    CallablePhaseBehaviors => "callable_phase_behaviors";
    CallResult => "call_result";
    CallableReferenceCount => "callable_reference_count";
    CallArgument => "call_argument";
    CallArgumentCount => "call_argument_count";
    CallArgumentParameter => "call_argument_parameter";
    CallArgumentOrdinal => "call_argument_ordinal";
    GeneratedLifecycleRole => "generated_lifecycle_role";
    PredicateReference => "predicate_reference";
    PredicateClauseOrdinal => "predicate_clause_ordinal";
    PredicateConditionTypeCount => "predicate_condition_type_count";
    DefaultValueOwner => "default_value_owner";
    OutgoingOwner => "outgoing_owner";
    TraitDispatch => "trait_dispatch";
    TraitConstraintOrdinal => "trait_constraint_ordinal";
    WitnessCount => "witness_count";
    RuntimeRole => "runtime_role";
    RuntimeVersion => "runtime_version";
    ProtectedFrame => "protected_frame";
    FrameDescriptor => "frame_descriptor";
    FrameDescriptorFrame => "frame_descriptor_frame";
    FrameDescriptorRuntimeMajorVersion => "frame_descriptor_runtime_major_version";
    FrameDescriptorRuntimeMinorVersion => "frame_descriptor_runtime_minor_version";
    FrameState => "frame_state";
    FrameStateEntry => "frame_state_entry";
    FrameStateCount => "frame_state_count";
    FrameCompletionState => "frame_completion_state";
    FrameCaptureCleanup => "frame_capture_cleanup";
    FrameAffinity => "frame_affinity";
    FrameCompletionCleanup => "frame_completion_cleanup";
    FrameInitializer => "frame_initializer";
    FrameComposition => "frame_composition";
    FrameReference => "frame_reference";
    AsyncOperation => "async_operation";
    TaskTerminalState => "task_terminal_state";
    ExecutionLane => "execution_lane";
    ExecutionLaneCount => "execution_lane_count";
    FrameRetentionStorageCount => "frame_retention_storage_count";
    RequestCancellation => "request_cancellation";
    AwaitedCompletion => "awaited_completion";
    Terminator => "terminator";
    SwitchCaseCount => "switch_case_count";
    BranchAlternateCount => "branch_alternate_count";
    SuspensionKind => "suspension_kind";
    CompletedReport => "completed_report";
    CleanupPhase => "cleanup_phase";
    CleanupContinuation => "cleanup_continuation";
    CleanupInitialState => "cleanup_initial_state";
    CleanupEntryCount => "cleanup_entry_count";
    PatternPredicate => "pattern_predicate";
    MemoryOperation => "memory_operation";
    MemoryResultType => "memory_result_type";
    MemoryOffsetUnit => "memory_offset_unit";
    MemoryReadKind => "memory_read_kind";
    MemoryCopyKind => "memory_copy_kind";
    MemoryLayoutQuery => "memory_layout_query";
    MemoryAddressKind => "memory_address_kind";
    VolatileAddressSpace => "volatile_address_space";
    PointerAddressComparison => "pointer_address_comparison";
    MemoryOrder => "memory_order";
    FenceOrder => "fence_order";
    FenceCompilerOnly => "fence_compiler_only";
    AtomicOrdering => "atomic_ordering";
    AtomicFetchKind => "atomic_fetch_kind";
    AtomicCompareExchangeWeak => "atomic_compare_exchange_weak";
    AtomicCompareExchangeResult => "atomic_compare_exchange_result";
    AtomicNotifyAll => "atomic_notify_all";
    ProtectedMemoryTypes => "protected_memory_types";
    InlineAssemblyContract => "inline_assembly_contract";
    InlineAssemblyOptions => "inline_assembly_options";
    InlineAssemblyUnwindOption => "inline_assembly_unwind_option";
    InlineAssemblyInputs => "inline_assembly_inputs";
    InlineAssemblyOutput => "inline_assembly_output";
    InlineAssemblyLabels => "inline_assembly_labels";
    InlineAssemblyOperandCount => "inline_assembly_operand_count";
    InlineAssemblyOperandKind => "inline_assembly_operand_kind";
    InlineAssemblyOperandPosition => "inline_assembly_operand_position";
    InlineAssemblyOperandConstant => "inline_assembly_operand_constant";
    InlineAssemblyOperandSpan => "inline_assembly_operand_span";
    InlineAssemblyOperandTypes => "inline_assembly_operand_types";
    InlineAssemblyTextConstant => "inline_assembly_text_constant";
    InlineAssemblyIntegerConstant => "inline_assembly_integer_constant";
}
