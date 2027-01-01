use super::ImplementationHook;

impl ImplementationHook {
    /// Whether this hook is a built-in implementation of an operator trait for a scalar type. Its body checks the
    /// operator's asserted requirements, which a call through the trait doesn't, and then applies the operator.
    pub const fn is_scalar_operator(self) -> bool {
        matches!(
            self,
            Self::ScalarAdd
                | Self::ScalarSubtract
                | Self::ScalarMultiply
                | Self::ScalarDivide
                | Self::ScalarRemainder
                | Self::ScalarExponentiate
                | Self::ScalarBitAnd
                | Self::ScalarBitOr
                | Self::ScalarBitXor
                | Self::ScalarShiftLeft
                | Self::ScalarShiftRight
                | Self::ScalarBitNot
                | Self::ScalarNegate
                | Self::ScalarEquals
                | Self::ScalarCompare
        )
    }

    /// Whether this hook is a built-in implementation of `Equatable` or `Comparable` for a type form, which compares
    /// through the implementations of its parts. It promises an execution property only where those do.
    pub const fn is_type_form_comparison(self) -> bool {
        matches!(self, Self::TypeFormEquals | Self::TypeFormCompare)
    }

    /// Whether this hook is a built-in implementation of `Equatable` or `Comparable` for `string`.
    pub const fn is_string_comparison(self) -> bool {
        matches!(self, Self::StringEquals | Self::StringCompare)
    }

    /// Whether this hook is a built-in method of `Ordering`.
    pub const fn is_ordering_method(self) -> bool {
        matches!(self, Self::OrderingReverse | Self::OrderingThen)
    }

    /// Fixed operations that observe supplied values deterministically and always complete.
    /// This excludes ambient identity, memory access requiring authority, allocation and mutation.
    pub const fn is_value_observation(self) -> bool {
        matches!(
            self,
            Self::NullableIsPresent
                | Self::NullableIsAbsent
                | Self::OrderingReverse
                | Self::OrderingThen
                | Self::SequenceLength
                | Self::SequenceIsEmpty
                | Self::RawPointerByteAddress
                | Self::RawPointerIsNull
                | Self::StringScalarCount
                | Self::StringIsEmpty
                | Self::StringEquals
                | Self::StringCompare
                | Self::StringScalarAt
                | Self::MemorySizeOf
                | Self::MemoryAlignOf
                | Self::MemoryStrideOf
                | Self::MemoryLayoutOf
                | Self::MemoryTrailingLayoutOf
                | Self::UninitNew
                | Self::UninitFrom
                | Self::GuardedNew
                | Self::AtomicInitialize
        )
    }

    /// Whether this operation makes or advances the cursor over a range, a generator, an array or a slice, or counts
    /// the elements that are left in one.
    pub const fn is_cursor_operation(self) -> bool {
        matches!(
            self,
            Self::RangeSharedIterate
                | Self::IteratorIterate
                | Self::IteratorAdvance
                | Self::RangeNext
                | Self::RangeAdvance
                | Self::RangeRemaining
                | Self::UnknownRemaining
                | Self::GeneratorSharedIterate
                | Self::GeneratorMoveIterate
                | Self::GeneratorSharedNext
                | Self::GeneratorMoveNext
        ) || self.is_sequence_cursor_operation()
    }

    /// Whether this operation makes or advances the cursor over an array or a slice, or counts the elements that are left
    /// in one.
    pub const fn is_sequence_cursor_operation(self) -> bool {
        matches!(
            self,
            Self::SequenceIterate
                | Self::SequenceNext
                | Self::SequenceAdvance
                | Self::SequenceRemaining
                | Self::ArrayMoveIterate
                | Self::ArrayMoveNext
                | Self::ArrayMoveRemaining
        )
    }

    /// Whether this predicate describes where the current computation runs.
    pub const fn is_execution_requirement(self) -> bool {
        matches!(self, Self::MainThreadExecution | Self::SameThreadExecution)
    }

    /// Compiler-provided raw-memory and layout operations.
    pub const MEMORY_OPERATIONS: &'static [Self] = &[
        Self::AddressOf,
        Self::AddressOfMut,
        Self::RawPointerNull,
        Self::RawPointerIsNull,
        Self::RawPointerOffset,
        Self::RawPointerByteOffset,
        Self::RawPointerByteAddress,
        Self::RawPointerReinterpret,
        Self::FunctionPointerReinterpret,
        Self::FunctionPointerFromData,
        Self::FunctionPointerToData,
        Self::CallableFromPointer,
        Self::PointerFromCallable,
        Self::RawPointerRead,
        Self::RawPointerWrite,
        Self::MemoryCopy,
        Self::MemoryCopyOverlapping,
        Self::UninitNew,
        Self::UninitFrom,
        Self::UninitPointer,
        Self::UninitPointerMut,
        Self::UninitWrite,
        Self::UninitAssumeInitialized,
        Self::UninitMove,
        Self::MemorySizeOf,
        Self::MemoryAlignOf,
        Self::MemoryStrideOf,
        Self::MemoryLayoutOf,
        Self::MemoryTrailingLayoutOf,
        Self::RawAllocate,
        Self::RawDeallocate,
        Self::RawBufferAllocate,
        Self::RawBufferPush,
        Self::RawBufferPop,
        Self::RawBufferCapacity,
        Self::RawBufferInitializedCount,
        Self::RawBufferPointer,
        Self::RawBufferInitializedSlice,
        Self::RawBufferInitializedSliceMut,
        Self::RawBufferSparePointer,
        Self::RawBufferSetInitializedCount,
        Self::RawBufferRelease,
        Self::RawBufferReplace,
        Self::RawBufferRelocate,
        Self::RawBufferGrow,
        Self::ByteBufferFill,
        Self::ByteBufferRead,
        Self::CallbackState,
        Self::TransferredValueBorrow,
        Self::VolatileLoad,
        Self::VolatileStore,
        Self::DeviceVolatileLoad,
        Self::DeviceVolatileStore,
        Self::PointerExposeAddress,
        Self::PointerFromExposedAddress,
        Self::PointerAddressEqual,
        Self::PointerAddressLess,
        Self::SingleThreadFence,
        Self::HardwareFence,
        Self::CatastrophicAbort,
        Self::DebuggerTrap,
        Self::UnreachableTermination,
        Self::SpinLoopHint,
        Self::TargetFeatureEnabled,
        Self::InlineAssembly,
        Self::DivergingInlineAssembly,
        Self::BranchingInlineAssembly,
        Self::AtomicInitialize,
        Self::AtomicLoad,
        Self::AtomicStore,
        Self::AtomicExchange,
        Self::AtomicCompareExchange,
        Self::AtomicCompareExchangeWeak,
        Self::AtomicFetchAdd,
        Self::AtomicFetchSub,
        Self::AtomicFetchAnd,
        Self::AtomicFetchOr,
        Self::AtomicFetchXor,
        Self::AtomicFence,
        Self::AtomicSingleThreadFence,
        Self::AtomicWait,
        Self::AtomicNotifyOne,
        Self::AtomicNotifyAll,
    ];
}

#[cfg(test)]
mod tests {
    use super::ImplementationHook;

    #[test]
    fn hooks_are_data_without_executable_payloads() {
        fn assert_copy<T: Copy>() {}

        assert_copy::<ImplementationHook>();

        assert_ne!(ImplementationHook::RawPointerRead, ImplementationHook::RawPointerWrite);
    }

    #[test]
    fn memory_operation_inventory_partitions_the_closed_hook_set() {
        let non_memory = [
            ImplementationHook::GuardedNew,
            ImplementationHook::GuardedAddress,
            ImplementationHook::FutureStart,
            ImplementationHook::TaskJoin,
            ImplementationHook::TaskCancel,
            ImplementationHook::MainThreadExecution,
            ImplementationHook::SameThreadExecution,
            ImplementationHook::TransferableCondition,
            ImplementationHook::SelfContainedCondition,
            ImplementationHook::DisposableCondition,
            ImplementationHook::AtomicCondition,
            ImplementationHook::IntegerCondition,
            ImplementationHook::VectorElementCondition,
            ImplementationHook::SameStorageCondition,
            ImplementationHook::CurrentRunCancellationObservation,
            ImplementationHook::CurrentRunCancellationDelivery,
            ImplementationHook::CurrentRunCancellationPropagation,
            ImplementationHook::ThreadAnnouncement,
            ImplementationHook::NativeThreadControlRegistration,
            ImplementationHook::NativeThreadEntry,
            ImplementationHook::AttachedThreadEntry,
            ImplementationHook::NativeThreadStart,
            ImplementationHook::CurrentNativeThreadIdentity,
            ImplementationHook::MainNativeThreadIdentity,
            ImplementationHook::ProcessStartState,
            ImplementationHook::NativeThreadPanicReporting,
            ImplementationHook::TaskEventCreation,
            ImplementationHook::CurrentTaskEvent,
            ImplementationHook::TaskEventSignal,
            ImplementationHook::TaskEventReset,
            ImplementationHook::TaskEventDestruction,
            ImplementationHook::TaskEventDeadlineRegistration,
            ImplementationHook::TaskEventDeadlineWithdrawal,
            ImplementationHook::TaskReadinessRegistration,
            ImplementationHook::TaskReadinessRequest,
            ImplementationHook::TaskReadinessWithdrawal,
            ImplementationHook::TaskEventWait,
            ImplementationHook::TaskYield,
            ImplementationHook::SequenceLength,
            ImplementationHook::SequenceIsEmpty,
            ImplementationHook::NullableIsPresent,
            ImplementationHook::NullableIsAbsent,
            ImplementationHook::OrderingReverse,
            ImplementationHook::OrderingThen,
            ImplementationHook::StringScalarCount,
            ImplementationHook::StringIsEmpty,
            ImplementationHook::StringEquals,
            ImplementationHook::StringCompare,
            ImplementationHook::StringScalarAt,
            ImplementationHook::StringUtf8,
            ImplementationHook::StringFromUtf8,
            ImplementationHook::CharacterScalarValue,
            ImplementationHook::CharacterFromScalarValue,
            ImplementationHook::CharacterIsAlphabetic,
            ImplementationHook::CharacterIsNumeric,
            ImplementationHook::CharacterIsWhitespace,
            ImplementationHook::NumericTruncate,
            ImplementationHook::NumericTruncationSupported,
            ImplementationHook::NumericTruncationDomain,
            ImplementationHook::NumericSaturate,
            ImplementationHook::NumericSaturationSupported,
            ImplementationHook::NumericSaturationDomain,
            ImplementationHook::NumericConversionLossless,
            ImplementationHook::NumericRoundingSupported,
            ImplementationHook::NumericRoundingDomain,
            ImplementationHook::NumericRoundNearestEven,
            ImplementationHook::NumericRoundTowardZero,
            ImplementationHook::NumericRoundTowardNegativeInfinity,
            ImplementationHook::NumericRoundTowardPositiveInfinity,
            ImplementationHook::NumericRoundAwayFromZero,
            ImplementationHook::IntegerWrappingAdd,
            ImplementationHook::IntegerWrappingSubtract,
            ImplementationHook::IntegerWrappingMultiply,
            ImplementationHook::IntegerSaturatingAdd,
            ImplementationHook::IntegerSaturatingSubtract,
            ImplementationHook::IntegerSaturatingMultiply,
            ImplementationHook::IntegerCheckedAdd,
            ImplementationHook::IntegerCheckedSubtract,
            ImplementationHook::IntegerCheckedMultiply,
            ImplementationHook::IntegerCheckedDivide,
            ImplementationHook::IntegerCheckedRemainder,
            ImplementationHook::IntegerCheckedShiftLeft,
            ImplementationHook::IntegerCheckedShiftRight,
            ImplementationHook::IntegerCountOnes,
            ImplementationHook::IntegerCountLeadingZeros,
            ImplementationHook::IntegerCountTrailingZeros,
            ImplementationHook::IntegerRotateLeft,
            ImplementationHook::IntegerRotateRight,
            ImplementationHook::IntegerReverseBytes,
            ImplementationHook::ElementsAdd,
            ImplementationHook::ElementsSubtract,
            ImplementationHook::ElementsMultiply,
            ImplementationHook::ElementsDivide,
            ImplementationHook::ElementsNegate,
            ImplementationHook::ElementsAddOverflows,
            ImplementationHook::ElementsSubtractOverflows,
            ImplementationHook::ElementsMultiplyOverflows,
            ImplementationHook::ElementsBitAnd,
            ImplementationHook::ElementsBitOr,
            ImplementationHook::ElementsBitXor,
            ImplementationHook::ElementsBitNot,
            ImplementationHook::ElementsShiftLeft,
            ImplementationHook::ElementsShiftRight,
            ImplementationHook::ElementsEqual,
            ImplementationHook::ElementsLessThan,
            ImplementationHook::ElementsLessThanOrEqual,
            ImplementationHook::ElementsMinimum,
            ImplementationHook::ElementsMaximum,
            ImplementationHook::ElementsSaturatingAdd,
            ImplementationHook::ElementsSaturatingSubtract,
            ImplementationHook::ElementsSaturatingMultiply,
            ImplementationHook::ElementsSelect,
            ImplementationHook::ElementsAny,
            ImplementationHook::ElementsAll,
            ImplementationHook::ElementsBits,
            ImplementationHook::ElementsPermute,
            ImplementationHook::ElementsInterleaveLow,
            ImplementationHook::ElementsInterleaveHigh,
            ImplementationHook::ElementsConvert,
            ImplementationHook::ElementsReinterpret,
            ImplementationHook::ElementsSum,
            ImplementationHook::ElementsSumOverflows,
            ImplementationHook::ElementsSmallest,
            ImplementationHook::ElementsLargest,
            ImplementationHook::ElementsLoad,
            ImplementationHook::ElementsSplat,
            ImplementationHook::ScalarAdd,
            ImplementationHook::ScalarSubtract,
            ImplementationHook::ScalarMultiply,
            ImplementationHook::ScalarDivide,
            ImplementationHook::ScalarRemainder,
            ImplementationHook::ScalarExponentiate,
            ImplementationHook::ScalarBitAnd,
            ImplementationHook::ScalarBitOr,
            ImplementationHook::ScalarBitXor,
            ImplementationHook::ScalarShiftLeft,
            ImplementationHook::ScalarShiftRight,
            ImplementationHook::ScalarBitNot,
            ImplementationHook::ScalarNegate,
            ImplementationHook::ScalarEquals,
            ImplementationHook::ScalarCompare,
            ImplementationHook::TypeFormEquals,
            ImplementationHook::TypeFormCompare,
            ImplementationHook::TypeParts,
            ImplementationHook::IntegerCheckedConvert,
            ImplementationHook::RangeSharedIterate,
            ImplementationHook::IteratorIterate,
            ImplementationHook::IteratorAdvance,
            ImplementationHook::RangeNext,
            ImplementationHook::RangeAdvance,
            ImplementationHook::RangeRemaining,
            ImplementationHook::UnknownRemaining,
            ImplementationHook::GeneratorSharedIterate,
            ImplementationHook::GeneratorSharedNext,
            ImplementationHook::GeneratorMoveIterate,
            ImplementationHook::GeneratorMoveNext,
            ImplementationHook::SequenceIterate,
            ImplementationHook::SequenceNext,
            ImplementationHook::SequenceAdvance,
            ImplementationHook::SequenceRemaining,
            ImplementationHook::ArrayMoveIterate,
            ImplementationHook::ArrayMoveNext,
            ImplementationHook::ArrayMoveRemaining,
            ImplementationHook::TestingFail,
        ];

        let mut categorized = ImplementationHook::MEMORY_OPERATIONS.to_vec();

        categorized.extend(non_memory);
        categorized.sort_unstable();
        categorized.dedup();

        assert_eq!(categorized, ImplementationHook::ALL);
    }
}
