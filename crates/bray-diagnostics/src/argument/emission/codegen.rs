/// Code generation quantity whose value exceeded the range the compiler can represent.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum DiagnosticCodegenResource {
    /// The ABI parameter count.
    AbiParameterCount,
    /// The ABI parameter index.
    AbiParameterIndex,
    /// The ABI result piece index.
    AbiResultPiece,
    /// The aggregate element index.
    AggregateElementIndex,
    /// The aggregate field index.
    AggregateFieldIndex,
    /// The array element index.
    ArrayElementIndex,
    /// The array length.
    ArrayLength,
    /// The inline assembly argument position.
    AssemblyArgumentOrdinal,
    /// The inline assembly parameter count.
    AssemblyParameterCount,
    /// The callback field index.
    CallbackFieldIndex,
    /// The constant array length.
    ConstantArrayLength,
    /// The construction field position.
    ConstructionFieldOrdinal,
    /// The construction input position.
    ConstructionInputOrdinal,
    /// The suspension state count.
    FrameStateCount,
    /// The final suspension state.
    FrameTerminalState,
    /// The suspension context field index.
    FrameContextFieldIndex,
    /// The suspension layout field index.
    FrameDescriptorFieldIndex,
    /// The suspension progress field index.
    FrameProgressFieldIndex,
    /// The host effect progress kind.
    HostEffectProgressKind,
    /// The field index.
    PlaceFieldIndex,
    /// The range start index.
    RangeStartIndex,
    /// The static array index.
    StaticArrayIndex,
    /// The static array length.
    StaticArrayLength,
    /// The static padding size.
    StaticPaddingSize,
    /// The text value field index.
    TextValueFieldIndex,
    /// The inline assembly jump target count.
    CallBrIndirectDestinationCount,
    /// The inline assembly argument count.
    CallBrArgumentCount,
    /// The suspension storage field index.
    FrameStorageFieldIndex,
    /// The field end offset.
    FieldEndOffset,
    /// The named type count.
    NamedTypeCount,
}

impl DiagnosticCodegenResource {
    /// Returns the stable machine key for this resource.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::AbiParameterCount => "abi_parameter_count",
            Self::AbiParameterIndex => "abi_parameter_index",
            Self::AbiResultPiece => "abi_result_piece",
            Self::AggregateElementIndex => "aggregate_element_index",
            Self::AggregateFieldIndex => "aggregate_field_index",
            Self::ArrayElementIndex => "array_element_index",
            Self::ArrayLength => "array_length",
            Self::AssemblyArgumentOrdinal => "assembly_argument_ordinal",
            Self::AssemblyParameterCount => "assembly_parameter_count",
            Self::CallbackFieldIndex => "callback_field_index",
            Self::ConstantArrayLength => "constant_array_length",
            Self::ConstructionFieldOrdinal => "construction_field_ordinal",
            Self::ConstructionInputOrdinal => "construction_input_ordinal",
            Self::FrameStateCount => "frame_state_count",
            Self::FrameTerminalState => "frame_terminal_state",
            Self::FrameContextFieldIndex => "frame_context_field_index",
            Self::FrameDescriptorFieldIndex => "frame_descriptor_field_index",
            Self::FrameProgressFieldIndex => "frame_progress_field_index",
            Self::HostEffectProgressKind => "host_effect_progress_kind",
            Self::PlaceFieldIndex => "place_field_index",
            Self::RangeStartIndex => "range_start_index",
            Self::StaticArrayIndex => "static_array_index",
            Self::StaticArrayLength => "static_array_length",
            Self::StaticPaddingSize => "static_padding_size",
            Self::TextValueFieldIndex => "text_value_field_index",
            Self::CallBrIndirectDestinationCount => "callbr_indirect_destination_count",
            Self::CallBrArgumentCount => "callbr_argument_count",
            Self::FrameStorageFieldIndex => "frame_storage_field_index",
            Self::FieldEndOffset => "field_end_offset",
            Self::NamedTypeCount => "named_type_count",
        }
    }
}

/// Target quantity whose required value exceeded what the target can represent.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum DiagnosticTargetConstraint {
    /// The address space.
    AddressSpace,
    /// The aggregate field count.
    AggregateFieldCount,
    /// The alignment carrier width.
    AlignmentCarrierLanes,
    /// The allocation alignment.
    AllocationAlignment,
    /// The array length.
    ArrayLength,
    /// The call panic report alignment.
    CallPanicReportAlignment,
    /// The memory buffer alignment.
    MemoryBufferAlignment,
    /// The memory copy alignment.
    MemoryCopyAlignment,
    /// The normal report alignment.
    NormalReportAlignment,
    /// The padding size.
    PaddingSize,
    /// The panic report alignment.
    PanicReportAlignment,
    /// The panic report move alignment.
    PanicReportMoveAlignment,
    /// The static finalization error alignment.
    StaticFinalizationErrorAlignment,
}

impl DiagnosticTargetConstraint {
    /// Returns the stable machine key for this constraint.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::AddressSpace => "address_space",
            Self::AggregateFieldCount => "aggregate_field_count",
            Self::AlignmentCarrierLanes => "alignment_carrier_lanes",
            Self::AllocationAlignment => "allocation_alignment",
            Self::ArrayLength => "array_length",
            Self::CallPanicReportAlignment => "call_panic_report_alignment",
            Self::MemoryBufferAlignment => "memory_buffer_alignment",
            Self::MemoryCopyAlignment => "memory_copy_alignment",
            Self::NormalReportAlignment => "normal_report_alignment",
            Self::PaddingSize => "padding_size",
            Self::PanicReportAlignment => "panic_report_alignment",
            Self::PanicReportMoveAlignment => "panic_report_move_alignment",
            Self::StaticFinalizationErrorAlignment => "static_finalization_error_alignment",
        }
    }
}

/// Way in which generated artifact content is unusable.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum DiagnosticArtifactContentProblem {
    /// The content is longer than an artifact length can record.
    LengthExceeded,
}

impl DiagnosticArtifactContentProblem {
    /// Returns the stable machine key for this problem.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::LengthExceeded => "length_exceeded",
        }
    }
}

/// Exact limit that stopped native code generation.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum DiagnosticCodegenLimit {
    /// A required value exceeds what the target can represent.
    TargetValue {
        /// Target quantity that bounds the value.
        constraint: DiagnosticTargetConstraint,
        /// Exact required value.
        actual: u128,
    },
    /// A value exceeds the range the compiler can represent.
    Resource {
        /// Code generation quantity that bounds the value.
        resource: DiagnosticCodegenResource,
        /// Exact required value.
        actual: u128,
    },
    /// Generated artifact content is unusable.
    ArtifactContent {
        /// Artifact category whose content failed.
        artifact: crate::DiagnosticArtifactKind,
        /// Way in which the content failed.
        problem: DiagnosticArtifactContentProblem,
    },
}
