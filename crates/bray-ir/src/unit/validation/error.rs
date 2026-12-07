use std::fmt;

use bray_runtime_interface::RuntimeAbiRole;

use crate::{MirBlockId, MirFrameStateId, MirOperationId, MirStorageId, MirValueId};

/// Exact structural rule that a MIR unit broke, with the place it broke it.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct MirValidationError {
    rule: MirValidationRule,
    site: MirValidationSite,
    subject: Option<MirValidationSubject>,
}

const _: () = assert!(size_of::<MirValidationError>() <= 32);

impl MirValidationError {
    /// Returns the broken rule.
    pub const fn rule(self) -> MirValidationRule {
        self.rule
    }

    /// Returns the unit part whose check found the violation.
    pub const fn site(self) -> MirValidationSite {
        self.site
    }

    /// Returns the referenced entity that the violation concerns, when it differs from the site.
    pub const fn subject(self) -> Option<MirValidationSubject> {
        self.subject
    }

    pub(super) fn about(self, subject: impl Into<MirValidationSubject>) -> Self {
        Self { subject: Some(subject.into()), ..self }
    }

    pub(super) fn about_operand(self, position: usize) -> Self {
        let position = u32::try_from(position).expect("operand positions fit their compact representation");

        self.about(MirValidationSubject::Operand(position))
    }
}

impl fmt::Display for MirValidationError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{} at {}", self.rule.as_str(), self.site)?;

        if let Some(subject) = self.subject {
            write!(formatter, ", concerning {subject}")?;
        }

        write!(formatter, ": {}", self.rule.description())
    }
}

/// Unit part whose check found a validation failure.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum MirValidationSite {
    /// Unit-wide structure, such as its kind, entry, or frame descriptor.
    Unit,
    /// Block structure other than its operations and terminator.
    Block(MirBlockId),
    /// Terminator of a block.
    Terminator(MirBlockId),
    /// One operation.
    Operation(MirOperationId),
    /// Definition of a value.
    Value(MirValueId),
    /// Declaration of a storage.
    Storage(MirStorageId),
    /// One frame state of the frame descriptor.
    FrameState(MirFrameStateId),
}

impl MirValidationSite {
    pub(super) const fn error(self, rule: MirValidationRule) -> MirValidationError {
        MirValidationError { rule, site: self, subject: None }
    }
}

impl fmt::Display for MirValidationSite {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unit => formatter.write_str("the unit"),
            Self::Block(block) => write!(formatter, "block {}", block.slot()),
            Self::Terminator(block) => write!(formatter, "the terminator of block {}", block.slot()),
            Self::Operation(operation) => write!(formatter, "operation {}", operation.slot()),
            Self::Value(value) => write!(formatter, "value {}", value.slot()),
            Self::Storage(storage) => write!(formatter, "storage {}", storage.slot()),
            Self::FrameState(state) => write!(formatter, "frame state {}", state.raw()),
        }
    }
}

/// Entity that a validation failure concerns, referenced from its site.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum MirValidationSubject {
    /// Referenced block.
    Block(MirBlockId),
    /// Referenced value.
    Value(MirValueId),
    /// Referenced storage.
    Storage(MirStorageId),
    /// Referenced operation.
    Operation(MirOperationId),
    /// Referenced frame state.
    FrameState(MirFrameStateId),
    /// Executable host entry slot.
    HostEntry(u32),
    /// Zero-based position among the operands or edge arguments of the site.
    Operand(u32),
    /// Role of the runtime reference that the site uses.
    Role(RuntimeAbiRole),
}

impl fmt::Display for MirValidationSubject {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Block(block) => write!(formatter, "block {}", block.slot()),
            Self::Value(value) => write!(formatter, "value {}", value.slot()),
            Self::Storage(storage) => write!(formatter, "storage {}", storage.slot()),
            Self::Operation(operation) => write!(formatter, "operation {}", operation.slot()),
            Self::FrameState(state) => write!(formatter, "frame state {}", state.raw()),
            Self::HostEntry(entry) => write!(formatter, "host entry {entry}"),
            Self::Operand(position) => write!(formatter, "operand {position}"),
            Self::Role(role) => write!(formatter, "runtime role {}", role.as_str()),
        }
    }
}

impl From<MirBlockId> for MirValidationSubject {
    fn from(block: MirBlockId) -> Self {
        Self::Block(block)
    }
}

impl From<MirValueId> for MirValidationSubject {
    fn from(value: MirValueId) -> Self {
        Self::Value(value)
    }
}

impl From<MirStorageId> for MirValidationSubject {
    fn from(storage: MirStorageId) -> Self {
        Self::Storage(storage)
    }
}

impl From<MirOperationId> for MirValidationSubject {
    fn from(operation: MirOperationId) -> Self {
        Self::Operation(operation)
    }
}

impl From<MirFrameStateId> for MirValidationSubject {
    fn from(state: MirFrameStateId) -> Self {
        Self::FrameState(state)
    }
}

impl From<RuntimeAbiRole> for MirValidationSubject {
    fn from(role: RuntimeAbiRole) -> Self {
        Self::Role(role)
    }
}

macro_rules! define_validation_rules {
    ($($rule:ident => $key:literal, $description:literal;)+) => {
        /// Structural rule of a MIR unit.
        ///
        /// Each rule has a stable key that diagnostics and tests use verbatim.
        #[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
        pub enum MirValidationRule {
            $(#[doc = $description] $rule,)+
        }

        impl MirValidationRule {
            /// Returns the stable key of this rule.
            pub const fn as_str(self) -> &'static str {
                match self {
                    $(Self::$rule => $key,)+
                }
            }

            /// Returns the developer description of a violation of this rule.
            pub const fn description(self) -> &'static str {
                match self {
                    $(Self::$rule => $description,)+
                }
            }
        }
    };
}

define_validation_rules! {
    UnknownBlock => "unknown_block", "A referenced block does not exist in the unit.";
    UnknownValue => "unknown_value", "A referenced value does not exist in the unit.";
    UnknownStorage => "unknown_storage", "A referenced storage does not exist in the unit.";
    UnknownOperation => "unknown_operation", "A referenced operation does not exist in the unit.";
    UnknownFrameState => "unknown_frame_state", "A referenced frame state is not declared by the frame descriptor.";
    UnknownHostEntry => "unknown_host_entry", "A referenced host entry is not declared by the executable host.";
    EntryBlockKind => "entry_block_kind", "The entry block is not an ordinary block.";
    OperationListedTwice => "operation_listed_twice", "Blocks list the same operation more than once.";
    OperationUnlisted => "operation_unlisted", "No block lists the operation.";
    ValueOriginBlockParameter => "value_origin_block_parameter", "The block named as the value origin does not list the value as a parameter.";
    ValueOriginOperation => "value_origin_operation", "The operation named as the value origin produces another value.";
    ValueOutsideBlock => "value_outside_block", "An operand uses a value that its block does not define.";
    ValueUsedBeforeDefinition => "value_used_before_definition", "An operation uses a value that a later operation defines.";
    StorageKind => "storage_kind", "A storage has another kind than its use requires.";
    ProjectionSourceType => "projection_source_type", "A place projection does not apply to the type it projects from.";
    PlaceType => "place_type", "The declared place type differs from the type its projections produce.";
    RuntimeVersion => "runtime_version", "A runtime reference has another ABI version than the target.";
    RuntimeRole => "runtime_role", "A runtime reference has another role than its use requires.";
    CleanupContinuationUnitKind => "cleanup_continuation_unit_kind", "A unit that is not synchronous has a cleanup continuation.";
    CleanupContinuationContext => "cleanup_continuation_context", "The cleanup continuation context is not the second parameter storage.";
    CleanupContinuationSelector => "cleanup_continuation_selector", "The cleanup continuation selector is not a tuple field behind its context.";
    CleanupContinuationEmpty => "cleanup_continuation_empty", "The cleanup continuation has no entries.";
    CleanupHandoffReturn => "cleanup_handoff_return", "A cleanup handoff block does not return without a value.";
    CleanupTargetEntry => "cleanup_target_entry", "A cleanup continuation entry targets the unit entry block.";
    CleanupTargetDuplicate => "cleanup_target_duplicate", "Cleanup continuation entries target the same block more than once.";
    FrameDescriptorMissing => "frame_descriptor_missing", "A protected frame unit or frame construct has no frame descriptor.";
    FrameDescriptorUnexpected => "frame_descriptor_unexpected", "A unit that is not a protected frame has a frame descriptor.";
    FrameDescriptorFrame => "frame_descriptor_frame", "The frame descriptor describes another frame than the unit.";
    FrameDescriptorRuntimeVersion => "frame_descriptor_runtime_version", "The frame descriptor has another runtime ABI version than the target.";
    FrameCompletionWithoutDescriptor => "frame_completion_without_descriptor", "A unit without a frame descriptor has a frame completion storage.";
    FrameCompletionStorage => "frame_completion_storage", "Only one of the completion state and the frame completion storage is present.";
    FrameCompletionDuplicate => "frame_completion_duplicate", "The unit has more than one frame completion storage.";
    FrameCompletionCleanup => "frame_completion_cleanup", "The completion state does not retain completion cleanup.";
    FrameCompletionType => "frame_completion_type", "The frame completion storage type differs from the frame result type.";
    FrameCompletionRetention => "frame_completion_retention", "The completion state does not retain the frame completion storage.";
    RetentionCompletionCleanup => "retention_completion_cleanup", "A frame retention requests completion cleanup, but the frame has no completion state.";
    CurrentFrame => "current_frame", "An operation names another frame than the unit's protected frame.";
    TerminalStateOutsideFrame => "terminal_state_outside_frame", "A unit that is not a protected frame publishes a task terminal state.";
    AwaitedCompletionType => "awaited_completion_type", "An awaited completion result type differs from its completion storage type.";
    OperationBlockKind => "operation_block_kind", "The operation is not allowed in a block of this kind.";
    OperationResultMissing => "operation_result_missing", "An operation that produces a value has no result.";
    OperationResultUnexpected => "operation_result_unexpected", "An operation that produces no value has a result.";
    OperationResultType => "operation_result_type", "The operation result type differs from the type the operation produces.";
    AnonymousCallableKind => "anonymous_callable_kind", "An anonymous callable references a bound unit that is not an anonymous callable.";
    StoreType => "store_type", "A stored value type differs from its destination type.";
    IncomingReportType => "incoming_report_type", "A normal incoming report type differs from its destination type.";
    SuppressReportType => "suppress_report_type", "A suppressed report and its incident have different types.";
    SuppressReportAliasing => "suppress_report_aliasing", "A suppressed report and its incident are the same place.";
    NullableQueryOperandType => "nullable_query_operand_type", "A nullable query operand type differs from the declared operand type.";
    ConvertOperandType => "convert_operand_type", "A conversion operand type differs from the conversion source type.";
    AggregateArity => "aggregate_arity", "An aggregate has another operand count than its kind requires.";
    TextOperandCount => "text_operand_count", "A text operation has another operand count than declared operand types.";
    TextOperandType => "text_operand_type", "A text operation operand type differs from its declared type.";
    ConstructionInputAccepted => "construction_input_accepted", "A construction supplies an input that its target does not accept.";
    ConstructionInputDuplicate => "construction_input_duplicate", "A construction supplies the same input more than once.";
    ConstructionOrdinalDuplicate => "construction_ordinal_duplicate", "Construction inputs repeat an ordinal.";
    ConstructionOrdinalGap => "construction_ordinal_gap", "Construction input ordinals are not consecutive from zero.";
    CleanupCallTarget => "cleanup_call_target", "A cleanup call has a target that is neither direct nor a lifecycle.";
    LifecycleCallCleanup => "lifecycle_call_cleanup", "A lifecycle call is not a cleanup call.";
    LifecycleCallResult => "lifecycle_call_result", "A lifecycle call does not produce a lazy future.";
    LifecycleCallRole => "lifecycle_call_role", "A lifecycle call has a role that cleanup does not call.";
    CallContractOwner => "call_contract_owner", "A direct call contract belongs to another callable than its target.";
    PredicateCallResult => "predicate_call_result", "A predicate call does not produce an immediate result.";
    DefaultValueProvider => "default_value_provider", "A default value call has a provider that its owner does not accept.";
    DefaultValueCallResult => "default_value_call_result", "A default value call does not produce an immediate result.";
    CallDeferredExecution => "call_deferred_execution", "Deferred execution is present on an immediate call or absent on a lazy call.";
    CallReceiverPosition => "call_receiver_position", "A call receiver is not the first and only receiver argument.";
    CallParameterDuplicate => "call_parameter_duplicate", "Call arguments name the same parameter more than once.";
    CallOrdinalDuplicate => "call_ordinal_duplicate", "Explicit call arguments repeat an ordinal.";
    MemoryAtomicOrdering => "memory_atomic_ordering", "A memory operation has an invalid atomic ordering.";
    MemoryOperandCount => "memory_operand_count", "A memory operation has another operand or operand type count than its kind requires.";
    MemoryOperandType => "memory_operand_type", "A memory operation operand type differs from its declared type.";
    MemoryResultTypePresence => "memory_result_type_presence", "A memory operation declares a result type exactly when its kind produces no value.";
    MemoryAssemblySymbols => "memory_assembly_symbols", "A memory operation that is not inline assembly has assembly symbols.";
    MemoryKindTypes => "memory_kind_types", "Memory operation operand or result types do not match its kind.";
    HostOperationOutsideHost => "host_operation_outside_host", "A unit that is not an executable host has a host operation.";
    HostInitializationRole => "host_initialization_role", "A runtime initialization names a role that does not initialize the runtime.";
    HostTestSelectionNotRequired => "host_test_selection_not_required", "The host selects a test entry, but its requirements do not include test selection.";
    HostRootExecution => "host_root_execution", "A root execution has another root kind or execution than its host entry.";
    HostEntryErrorType => "host_entry_error_type", "A root terminal resolution has another error type than its host entry.";
    HostExecutionShutdown => "host_execution_shutdown", "Execution shutdown presence differs from the host requirements.";
    HostRuntimeVersion => "host_runtime_version", "The executable host has another runtime ABI version than the target.";
    HostShutdownLast => "host_shutdown_last", "The last host operation is not the structured shutdown.";
    HostRuntimeInitialization => "host_runtime_initialization", "A required runtime initialization is missing or out of order.";
    HostProductEntry => "host_product_entry", "Product entry admission does not follow runtime initialization.";
    HostEntryCount => "host_entry_count", "The host has fewer operations than its entries and static cleanup require.";
    HostTestEntrySelection => "host_test_entry_selection", "A host entry does not start with its test entry selection.";
    HostEntrySequence => "host_entry_sequence", "A host entry does not execute, observe, and resolve its root in order.";
    HostEntrySlot => "host_entry_slot", "A host entry operation names another entry than its position.";
    HostStaticCleanup => "host_static_cleanup", "Host entries are not followed by static cleanup and incident reporting.";
    EdgeArgumentCount => "edge_argument_count", "An edge has another argument count than its target block has parameters.";
    EdgeArgumentType => "edge_argument_type", "An edge argument type differs from its target block parameter type.";
    EdgeBlockKind => "edge_block_kind", "An edge targets a block of a kind that its source and edge do not allow.";
    SwitchCaseDuplicate => "switch_case_duplicate", "A switch has two cases with the same value.";
    SuspensionPayload => "suspension_payload", "A suspension has a payload exactly when its kind does not carry one.";
    SuspensionResumeTarget => "suspension_resume_target", "A suspension resumes at another block than the entry of its resume state.";
    CallReportWithoutCall => "call_report_without_call", "A call report is taken in a block that does not end with a call.";
    CallOutcomeWithoutFallibleOperation => "call_outcome_without_fallible_operation", "A call outcome is checked in a block that does not end with an operation that can panic.";
    CallFailureTarget => "call_failure_target", "A call failure edge targets a block of another kind or with parameters.";
    ContinueCleanupPlacement => "continue_cleanup_placement", "Cleanup continues outside a cleanup broadcast block or into another phase than lifecycle resolution.";
    CleanupStartPhase => "cleanup_start_phase", "Cleanup starts in another phase than task cancellation.";
    CleanupBroadcastTerminator => "cleanup_broadcast_terminator", "A cleanup broadcast block ends with a terminator that broadcast does not allow.";
    ReturnReportInProtectedFrame => "return_report_in_protected_frame", "A protected frame unit returns a report.";
    RangeItemTarget => "range_item_target", "A range iteration item block is not an ordinary block with one parameter of the element type.";
    AssemblyInputsType => "assembly_inputs_type", "Inline assembly inputs have another type than declared.";
    AssemblyLabelCount => "assembly_label_count", "Inline assembly has another alternate count than its contract has labels.";
    AssemblySymbolCount => "assembly_symbol_count", "Inline assembly has another symbol count than its contract has symbol operands.";
    AssemblyAlternateDuplicate => "assembly_alternate_duplicate", "Inline assembly targets the same successor block more than once.";
    AssemblyAlternateTarget => "assembly_alternate_target", "An inline assembly alternate is not an ordinary block without parameters.";
    AssemblyNormalTarget => "assembly_normal_target", "The inline assembly normal successor is not an ordinary block with one parameter of the output type.";
}

#[cfg(test)]
mod tests {
    use super::{MirValidationRule, MirValidationSite};
    use crate::{MirBlockId, MirUnitId};

    #[test]
    fn display_names_the_rule_site_subject_and_description() {
        let unit = MirUnitId::new(4);

        let error = MirValidationSite::Terminator(MirBlockId::from_slot(unit, 3))
            .error(MirValidationRule::EdgeArgumentType)
            .about(MirBlockId::from_slot(unit, 7));

        assert_eq!(
            error.to_string(),
            "edge_argument_type at the terminator of block 3, concerning block 7: \
             An edge argument type differs from its target block parameter type."
        );

        let error = MirValidationSite::Unit.error(MirValidationRule::CleanupContinuationEmpty);

        assert_eq!(
            error.to_string(),
            "cleanup_continuation_empty at the unit: The cleanup continuation has no entries."
        );
    }
}
