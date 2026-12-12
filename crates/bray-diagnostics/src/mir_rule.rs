macro_rules! define_mir_validation_rules {
    ($($(#[$documentation:meta])* $rule:ident => $key:literal;)+) => {
        /// Structural rule of a MIR unit that unit validation checks.
        ///
        /// Each rule has a stable key for structured output and developer messages.
        #[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
        pub enum DiagnosticMirValidationRule {
            $($(#[$documentation])* $rule,)+
        }

        impl DiagnosticMirValidationRule {
            /// Every rule in stable order.
            pub const ALL: &'static [Self] = &[$(Self::$rule,)+];

            /// Returns the stable key of this rule.
            pub const fn as_str(self) -> &'static str {
                match self {
                    $(Self::$rule => $key,)+
                }
            }
        }
    };
}

define_mir_validation_rules! {
    /// A referenced block does not exist in the unit.
    UnknownBlock => "unknown_block";
    /// A referenced value does not exist in the unit.
    UnknownValue => "unknown_value";
    /// A referenced storage does not exist in the unit.
    UnknownStorage => "unknown_storage";
    /// A referenced operation does not exist in the unit.
    UnknownOperation => "unknown_operation";
    /// A referenced frame state is not declared by the frame descriptor.
    UnknownFrameState => "unknown_frame_state";
    /// A referenced host entry is not declared by the executable host.
    UnknownHostEntry => "unknown_host_entry";
    /// The entry block is not an ordinary block.
    EntryBlockKind => "entry_block_kind";
    /// Blocks list the same operation more than once.
    OperationListedTwice => "operation_listed_twice";
    /// No block lists the operation.
    OperationUnlisted => "operation_unlisted";
    /// The block named as the value origin does not list the value as a parameter.
    ValueOriginBlockParameter => "value_origin_block_parameter";
    /// The operation named as the value origin produces another value.
    ValueOriginOperation => "value_origin_operation";
    /// An operand uses a value that its block does not define.
    ValueOutsideBlock => "value_outside_block";
    /// An operation uses a value that a later operation defines.
    ValueUsedBeforeDefinition => "value_used_before_definition";
    /// A storage has another kind than its use requires.
    StorageKindMismatch => "storage_kind_mismatch";
    /// A place projection does not apply to the type it projects from.
    ProjectionSourceType => "projection_source_type";
    /// The declared place type differs from the type its projections produce.
    PlaceType => "place_type";
    /// A runtime reference has another ABI version than the target.
    RuntimeVersionMismatch => "runtime_version_mismatch";
    /// A runtime reference has another role than its use requires.
    RuntimeRoleMismatch => "runtime_role_mismatch";
    /// A unit that is not synchronous has a cleanup continuation.
    CleanupContinuationUnitKind => "cleanup_continuation_unit_kind";
    /// The cleanup continuation receiver is not the borrowed first parameter storage.
    CleanupContinuationReceiver => "cleanup_continuation_receiver";
    /// The cleanup continuation selector is not in the second parameter storage.
    CleanupSelectorStorage => "cleanup_selector_storage";
    /// The cleanup continuation selector is not a tuple field behind a dereference of its parameter.
    CleanupSelectorProjection => "cleanup_selector_projection";
    /// The cleanup continuation has no entries.
    CleanupContinuationEmpty => "cleanup_continuation_empty";
    /// A cleanup handoff block does not return without a value.
    CleanupHandoffReturn => "cleanup_handoff_return";
    /// A cleanup continuation entry targets the unit entry block.
    CleanupTargetEntry => "cleanup_target_entry";
    /// Cleanup continuation entries target the same block more than once.
    CleanupTargetDuplicate => "cleanup_target_duplicate";
    /// A protected frame unit has no frame descriptor.
    ProtectedFrameWithoutLayout => "protected_frame_without_layout";
    /// A frame construct appears in a unit without a frame descriptor.
    FrameConstructWithoutLayout => "frame_construct_without_layout";
    /// A unit that is not a protected frame has a frame descriptor.
    FrameDescriptorUnexpected => "frame_descriptor_unexpected";
    /// The frame descriptor describes another frame than the unit.
    FrameDescriptorFrame => "frame_descriptor_frame";
    /// The frame descriptor has another runtime ABI version than the target.
    FrameDescriptorRuntimeVersion => "frame_descriptor_runtime_version";
    /// A unit without a frame descriptor has a frame completion storage.
    FrameCompletionWithoutDescriptor => "frame_completion_without_descriptor";
    /// The frame descriptor names a completion state, but the unit has no frame completion storage.
    CompletionStateWithoutStorage => "completion_state_without_storage";
    /// The unit has a frame completion storage, but the frame descriptor names no completion state.
    CompletionStorageWithoutState => "completion_storage_without_state";
    /// The unit has more than one frame completion storage.
    FrameCompletionDuplicate => "frame_completion_duplicate";
    /// The completion state does not retain completion cleanup.
    FrameCompletionCleanup => "frame_completion_cleanup";
    /// The frame completion storage type differs from the frame result type.
    FrameCompletionType => "frame_completion_type";
    /// The completion state does not retain the frame completion storage.
    /// A frame retention requests completion cleanup, but the frame has no completion state.
    RetentionCompletionCleanup => "retention_completion_cleanup";
    /// An operation names another frame than the unit's protected frame.
    ForeignFrame => "foreign_frame";
    /// A unit that is not a protected frame publishes a task terminal state.
    TerminalStateOutsideFrame => "terminal_state_outside_frame";
    /// An awaited completion result type differs from its completion storage type.
    AwaitedCompletionType => "awaited_completion_type";
    /// The operation is not allowed in a block of this kind.
    OperationBlockKind => "operation_block_kind";
    /// An operation that produces a value has no result.
    OperationResultMissing => "operation_result_missing";
    /// An operation that produces no value has a result.
    OperationResultUnexpected => "operation_result_unexpected";
    /// The operation result type differs from the type the operation produces.
    OperationResultType => "operation_result_type";
    /// An anonymous callable references a bound unit that is not an anonymous callable.
    AnonymousCallableKind => "anonymous_callable_kind";
    /// A stored value type differs from its destination type.
    StoreType => "store_type";
    /// A normal incoming report type differs from its destination type.
    IncomingReportType => "incoming_report_type";
    /// A suppressed report and its incident have different types.
    SuppressReportType => "suppress_report_type";
    /// A suppressed report and its incident are the same place.
    SuppressReportAliasing => "suppress_report_aliasing";
    /// A nullable query operand type differs from the declared operand type.
    NullableQueryOperandType => "nullable_query_operand_type";
    /// A conversion operand type differs from the conversion source type.
    ConvertOperandType => "convert_operand_type";
    /// An aggregate has another operand count than its kind requires.
    AggregateArity => "aggregate_arity";
    /// A text operation has another operand count than declared operand types.
    TextOperandCount => "text_operand_count";
    /// A text operation operand type differs from its declared type.
    TextOperandType => "text_operand_type";
    /// A construction supplies an input that its target does not accept.
    ConstructionInputAccepted => "construction_input_accepted";
    /// A construction supplies the same input more than once.
    ConstructionInputDuplicate => "construction_input_duplicate";
    /// Construction inputs repeat an ordinal.
    ConstructionOrdinalDuplicate => "construction_ordinal_duplicate";
    /// Construction input ordinals are not consecutive from zero.
    ConstructionOrdinalGap => "construction_ordinal_gap";
    /// A cleanup call has a target that is neither direct nor a lifecycle.
    CleanupCallTarget => "cleanup_call_target";
    /// A lifecycle call is not a cleanup call.
    LifecycleCallCleanup => "lifecycle_call_cleanup";
    /// A lifecycle call does not produce a lazy future.
    LifecycleCallResult => "lifecycle_call_result";
    /// A lifecycle call has a role that cleanup does not call.
    LifecycleCallRole => "lifecycle_call_role";
    /// A direct call contract belongs to another callable than its target.
    CallContractOwner => "call_contract_owner";
    /// A predicate call does not produce an immediate result.
    PredicateCallResult => "predicate_call_result";
    /// A default value call has a provider that its owner does not accept.
    DefaultValueProvider => "default_value_provider";
    /// A default value call does not produce an immediate result.
    DefaultValueCallResult => "default_value_call_result";
    /// A call with an immediate result has deferred execution behavior.
    ImmediateCallWithDeferredExecution => "immediate_call_with_deferred_execution";
    /// A call with a lazy future result has phase behaviors without deferred execution.
    LazyCallWithoutDeferredExecution => "lazy_call_without_deferred_execution";
    /// A call receiver follows another argument.
    CallReceiverAfterArgument => "call_receiver_after_argument";
    /// A call has more than one receiver.
    CallReceiverRepeated => "call_receiver_repeated";
    /// Call arguments name the same parameter more than once.
    CallParameterDuplicate => "call_parameter_duplicate";
    /// Explicit call arguments repeat an ordinal.
    CallOrdinalDuplicate => "call_ordinal_duplicate";
    /// A memory operation has an invalid atomic ordering.
    MemoryAtomicOrdering => "memory_atomic_ordering";
    /// A memory operation has another operand count than its kind requires.
    MemoryOperandCount => "memory_operand_count";
    /// A memory operation declares another operand type count than its kind requires.
    MemoryOperandTypeCount => "memory_operand_type_count";
    /// A memory operation operand type differs from its declared type.
    MemoryOperandType => "memory_operand_type";
    /// A memory operation whose kind produces no value declares a result type.
    MemoryResultTypeWithoutValue => "memory_result_type_without_value";
    /// A memory operation that is not inline assembly has assembly symbols.
    MemoryAssemblySymbols => "memory_assembly_symbols";
    /// An inline assembly memory operation declares label types.
    MemoryAssemblyLabels => "memory_assembly_labels";
    /// A memory operation operand type differs from the type its kind requires.
    MemoryKindOperandType => "memory_kind_operand_type";
    /// A memory operation result type differs from the type its kind requires.
    MemoryKindResultType => "memory_kind_result_type";
    /// A unit that is not an executable host has a host operation.
    HostOperationOutsideHost => "host_operation_outside_host";
    /// A runtime initialization names a role that does not initialize the runtime.
    HostInitializationRole => "host_initialization_role";
    /// The host selects a test entry, but its requirements do not include test selection.
    HostTestSelectionNotRequired => "host_test_selection_not_required";
    /// A root execution runs a bound unit that is not a callable body.
    HostRootKind => "host_root_kind";
    /// A root execution uses another execution mode than its host entry.
    HostRootExecutionMode => "host_root_execution_mode";
    /// A root terminal resolution has another error type than its host entry.
    HostEntryErrorType => "host_entry_error_type";
    /// The host requires execution shutdown, but its structured shutdown has none.
    HostExecutionShutdownMissing => "host_execution_shutdown_missing";
    /// The structured shutdown shuts down execution, but the host does not require it.
    HostExecutionShutdownNotRequired => "host_execution_shutdown_not_required";
    /// The executable host has another runtime ABI version than the target.
    HostRuntimeVersion => "host_runtime_version";
    /// The last host operation is not the structured shutdown.
    HostShutdownLast => "host_shutdown_last";
    /// A required runtime initialization is missing or out of order.
    HostRuntimeInitialization => "host_runtime_initialization";
    /// Product entry admission does not follow runtime initialization.
    HostProductEntry => "host_product_entry";
    /// The host has fewer operations than its entries and static cleanup require.
    HostEntryCount => "host_entry_count";
    /// A host entry does not start with its test entry selection.
    HostTestEntrySelection => "host_test_entry_selection";
    /// A host entry does not execute, observe, and resolve its root in order.
    HostEntrySequence => "host_entry_sequence";
    /// A host entry operation names another entry than its position.
    HostEntryOutOfOrder => "host_entry_out_of_order";
    /// Host entries are not followed by static cleanup and incident reporting.
    HostStaticCleanup => "host_static_cleanup";
    /// An edge has another argument count than its target block has parameters.
    EdgeArgumentCount => "edge_argument_count";
    /// An edge argument type differs from its target block parameter type.
    EdgeArgumentType => "edge_argument_type";
    /// An edge targets a block of a kind that its source and edge do not allow.
    EdgeBlockKind => "edge_block_kind";
    /// A switch has two cases with the same value.
    SwitchCaseDuplicate => "switch_case_duplicate";
    /// A task event suspension has no payload.
    SuspensionPayloadMissing => "suspension_payload_missing";
    /// An awaited or yield suspension has a payload.
    SuspensionPayloadUnexpected => "suspension_payload_unexpected";
    /// A suspension resumes at another block than the entry of its resume state.
    SuspensionResumeTarget => "suspension_resume_target";
    /// A call report is taken in a block that does not end with a call.
    CallReportWithoutCall => "call_report_without_call";
    /// A call outcome is checked in a block that does not end with an operation that can panic.
    CallOutcomeWithoutFallibleOperation => "call_outcome_without_fallible_operation";
    /// A call failure edge targets a block of another kind than its source.
    CallFailureTargetKind => "call_failure_target_kind";
    /// A call failure edge targets a block with parameters.
    CallFailureTargetParameters => "call_failure_target_parameters";
    /// A checked call outcome hands back another input than the one its operation leaves with the caller.
    CallFailureReturnedInput => "call_failure_returned_input";
    /// Cleanup continues from a block that is not a cleanup broadcast block.
    ContinueCleanupOutsideBroadcast => "continue_cleanup_outside_broadcast";
    /// Cleanup continues into another phase than lifecycle resolution.
    ContinueCleanupPhase => "continue_cleanup_phase";
    /// Cleanup starts in another phase than task cancellation.
    CleanupStartPhase => "cleanup_start_phase";
    /// A cleanup broadcast block ends with a terminator that broadcast does not allow.
    CleanupBroadcastTerminator => "cleanup_broadcast_terminator";
    /// A protected frame unit returns a report.
    ReturnReportInProtectedFrame => "return_report_in_protected_frame";
    /// A range iteration item block is not an ordinary block.
    RangeItemBlockKind => "range_item_block_kind";
    /// A range iteration item block does not have exactly one parameter.
    RangeItemParameterCount => "range_item_parameter_count";
    /// A range iteration item parameter type differs from the element type.
    RangeItemParameterType => "range_item_parameter_type";
    /// Inline assembly inputs have another type than declared.
    AssemblyInputsType => "assembly_inputs_type";
    /// Inline assembly has another alternate count than its contract has labels.
    AssemblyLabelCount => "assembly_label_count";
    /// Inline assembly has another symbol count than its contract has symbol operands.
    AssemblySymbolCount => "assembly_symbol_count";
    /// Inline assembly targets the same successor block more than once.
    AssemblyAlternateDuplicate => "assembly_alternate_duplicate";
    /// An inline assembly alternate is not an ordinary block.
    AssemblyAlternateKind => "assembly_alternate_kind";
    /// An inline assembly alternate block has parameters.
    AssemblyAlternateParameters => "assembly_alternate_parameters";
    /// The inline assembly normal successor is not an ordinary block.
    AssemblyNormalKind => "assembly_normal_kind";
    /// The inline assembly normal successor does not have exactly one parameter.
    AssemblyNormalParameterCount => "assembly_normal_parameter_count";
    /// The inline assembly normal successor parameter type differs from the output type.
    AssemblyNormalParameterType => "assembly_normal_parameter_type";
}

/// Part of an executable template body whose check found a broken rule.
///
/// Numbers are zero-based slots within the template.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum DiagnosticMirValidationSite {
    /// The template as a whole.
    Unit,
    /// Structure of one block other than its operations and its end.
    Block(u32),
    /// The end of one block.
    BlockEnd(u32),
    /// One operation.
    Operation(u32),
    /// The definition of one value.
    Value(u32),
    /// The declaration of one storage.
    Storage(u32),
    /// One frame state.
    FrameState(u32),
}

impl DiagnosticMirValidationSite {
    /// Returns the stable machine key for this site kind.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Unit => "unit",
            Self::Block(_) => "block",
            Self::BlockEnd(_) => "block_end",
            Self::Operation(_) => "operation",
            Self::Value(_) => "value",
            Self::Storage(_) => "storage",
            Self::FrameState(_) => "frame_state",
        }
    }

    /// Returns the slot of the site, unless it is the whole template.
    pub const fn slot(self) -> Option<u32> {
        match self {
            Self::Unit => None,
            Self::Block(slot)
            | Self::BlockEnd(slot)
            | Self::Operation(slot)
            | Self::Value(slot)
            | Self::Storage(slot)
            | Self::FrameState(slot) => Some(slot),
        }
    }
}

/// Entity that a broken executable template rule concerns, referenced from its site.
///
/// Numbers are zero-based slots or positions within the template.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum DiagnosticMirValidationSubject {
    /// Referenced block.
    Block(u32),
    /// Referenced value.
    Value(u32),
    /// Referenced storage.
    Storage(u32),
    /// Referenced operation.
    Operation(u32),
    /// Referenced frame state.
    FrameState(u32),
    /// Referenced host entry.
    HostEntry(u32),
    /// Position among the operands or arguments of the site.
    Operand(u32),
    /// Position among the cases of a switch.
    Case(u32),
}

impl DiagnosticMirValidationSubject {
    /// Returns the stable machine key for this subject kind.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Block(_) => "block",
            Self::Value(_) => "value",
            Self::Storage(_) => "storage",
            Self::Operation(_) => "operation",
            Self::FrameState(_) => "frame_state",
            Self::HostEntry(_) => "host_entry",
            Self::Operand(_) => "operand",
            Self::Case(_) => "case",
        }
    }

    /// Returns the slot or position of the subject.
    pub const fn slot(self) -> u32 {
        match self {
            Self::Block(slot)
            | Self::Value(slot)
            | Self::Storage(slot)
            | Self::Operation(slot)
            | Self::FrameState(slot)
            | Self::HostEntry(slot)
            | Self::Operand(slot)
            | Self::Case(slot) => slot,
        }
    }
}
