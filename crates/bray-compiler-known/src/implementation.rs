define_catalog_enum! {
    /// Identifies compiler-provided behavior without selecting a lowering strategy.
    ///
    /// Checker, constant-evaluation, lowering, and code-generation code interpret
    /// these hooks in their owning crates through exhaustive matches or validated
    /// registries.
    #[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
    pub enum ImplementationHook {
        /// Produces a raw pointer to borrowed storage.
        AddressOf => "AddressOf",
        /// Produces a raw pointer to mutably borrowed storage.
        AddressOfMut => "AddressOfMut",
        /// Produces the null raw pointer for an element type.
        RawPointerNull => "RawPointerNull",
        /// Tests whether a raw pointer is null.
        RawPointerIsNull => "RawPointerIsNull",
        /// Offsets a raw pointer by an element count.
        RawPointerOffset => "RawPointerOffset",
        /// Offsets a raw pointer by a byte count.
        RawPointerByteOffset => "RawPointerByteOffset",
        /// Observes the same data pointer with a byte element type.
        RawPointerByteAddress => "RawPointerByteAddress",
        /// Reinterprets a raw pointer's element type.
        RawPointerReinterpret => "RawPointerReinterpret",
        /// Changes the intended contract of a raw function pointer.
        FunctionPointerReinterpret => "FunctionPointerReinterpret",
        /// Converts a supported data address to a raw function pointer.
        FunctionPointerFromData => "FunctionPointerFromData",
        /// Converts a supported function entry address to a data pointer.
        FunctionPointerToData => "FunctionPointerToData",
        /// Creates an ABI-qualified callable from a checked function pointer.
        CallableFromPointer => "CallableFromPointer",
        /// Exposes an ABI-qualified callable's function entry address.
        PointerFromCallable => "PointerFromCallable",
        /// Reads a value from raw storage.
        RawPointerRead => "RawPointerRead",
        /// Writes a value to raw storage.
        RawPointerWrite => "RawPointerWrite",
        /// Copies a non-overlapping raw-memory range.
        MemoryCopy => "MemoryCopy",
        /// Copies a possibly overlapping raw-memory range.
        MemoryCopyOverlapping => "MemoryCopyOverlapping",
        /// Creates protected storage without creating a value of its represented type.
        UninitNew => "UninitNew",
        /// Moves an initialized value into protected storage.
        UninitFrom => "UninitFrom",
        /// Produces a shared raw pointer to protected storage.
        UninitPointer => "UninitPointer",
        /// Produces a mutable raw pointer to protected storage.
        UninitPointerMut => "UninitPointerMut",
        /// Safely initializes protected storage from an owned value.
        UninitWrite => "UninitWrite",
        /// Trusts that protected storage contains an initialized represented value.
        UninitAssumeInitialized => "UninitAssumeInitialized",
        /// Moves an initialized represented value out of protected storage.
        UninitMove => "UninitMove",
        /// Computes the size of a type.
        MemorySizeOf => "MemorySizeOf",
        /// Computes the alignment of a type.
        MemoryAlignOf => "MemoryAlignOf",
        /// Computes the stride of a type.
        MemoryStrideOf => "MemoryStrideOf",
        /// Computes a repeated-value memory layout.
        MemoryLayoutOf => "MemoryLayoutOf",
        /// Computes a flexible product's complete trailing allocation layout.
        MemoryTrailingLayoutOf => "MemoryTrailingLayoutOf",
        /// Allocates raw storage from separate byte count and alignment values.
        RawAllocate => "RawAllocate",
        /// Releases raw storage described by separate pointer and layout values.
        RawDeallocate => "RawDeallocate",
        /// Allocates an owned raw allocation.
        Allocate => "Allocate",
        /// Releases an owned raw allocation.
        Deallocate => "Deallocate",
        /// Creates an empty raw-buffer owner from a validated element layout.
        RawBufferAllocate => "RawBufferAllocate",
        RawBufferPush => "RawBufferPush",
        RawBufferPop => "RawBufferPop",
        /// Reads a raw buffer's capacity.
        RawBufferCapacity => "RawBufferCapacity",
        /// Reads a raw buffer's initialized element count.
        RawBufferInitializedCount => "RawBufferInitializedCount",
        /// Reads a raw buffer's storage pointer.
        RawBufferPointer => "RawBufferPointer",
        /// Borrows a raw buffer's initialized elements.
        RawBufferInitializedSlice => "RawBufferInitializedSlice",
        /// Mutably borrows a raw buffer's initialized elements.
        RawBufferInitializedSliceMut => "RawBufferInitializedSliceMut",
        /// Produces a pointer to a raw buffer's spare storage.
        RawBufferSparePointer => "RawBufferSparePointer",
        /// Updates a raw buffer's initialized element count.
        RawBufferSetInitializedCount => "RawBufferSetInitializedCount",
        /// Destroys initialized elements and releases a raw buffer in place.
        RawBufferRelease => "RawBufferRelease",
        /// Replaces one raw-buffer owner and clears the transferred source.
        RawBufferReplace => "RawBufferReplace",
        /// Relocates initialized values between distinct raw-buffer owners.
        RawBufferRelocate => "RawBufferRelocate",
        /// Gives a raw buffer memory for more elements and keeps the initialized ones, when memory is available.
        RawBufferGrow => "RawBufferGrow",
        /// Initializes a byte-buffer range to one repeated byte.
        ByteBufferFill => "ByteBufferFill",
        /// Reads one initialized byte from byte-buffer storage.
        ByteBufferRead => "ByteBufferRead",
        /// Reads the element count of a slice or fixed array.
        SequenceLength => "SequenceLength",
        /// Tests whether a slice or fixed array has no elements.
        SequenceIsEmpty => "SequenceIsEmpty",
        /// Tests whether a nullable value contains a value.
        NullableIsPresent => "NullableIsPresent",
        /// Tests whether a nullable value is absent.
        NullableIsAbsent => "NullableIsAbsent",
        /// Exchanges the less and greater results of a comparison.
        OrderingReverse => "OrderingReverse",
        /// Replaces an equal comparison result with the next one.
        OrderingThen => "OrderingThen",
        /// Reconstructs a state borrow at a checked foreign-callback entry.
        CallbackState => "CallbackState",
        /// Reconstructs a mutable borrow to an exclusively transferred value.
        TransferredValueBorrow => "TransferredValueBorrow",
        /// Reads initialized storage with volatile access semantics.
        VolatileLoad => "VolatileLoad",
        /// Writes storage with volatile access semantics.
        VolatileStore => "VolatileStore",
        /// Reads initialized device storage with volatile access semantics.
        DeviceVolatileLoad => "DeviceVolatileLoad",
        /// Writes device storage with volatile access semantics.
        DeviceVolatileStore => "DeviceVolatileStore",
        /// Exposes a raw pointer address as a provenance-free integer.
        PointerExposeAddress => "PointerExposeAddress",
        /// Reconstructs a raw pointer from a provenance-free integer address.
        PointerFromExposedAddress => "PointerFromExposedAddress",
        /// Compares two provenance-free pointer addresses for equality.
        PointerAddressEqual => "PointerAddressEqual",
        /// Orders two provenance-free pointer addresses.
        PointerAddressLess => "PointerAddressLess",
        /// Orders memory effects for observations on the current thread.
        SingleThreadFence => "SingleThreadFence",
        /// Emits a target hardware synchronization fence.
        HardwareFence => "HardwareFence",
        /// Terminates the product catastrophically without source cleanup.
        CatastrophicAbort => "CatastrophicAbort",
        /// Requests a debugger trap on the selected target.
        DebuggerTrap => "DebuggerTrap",
        /// Marks a reached path as impossible and terminates it.
        UnreachableTermination => "UnreachableTermination",
        /// Emits the selected target's spin-loop hint.
        SpinLoopHint => "SpinLoopHint",
        /// Tests a compiler-known target instruction feature.
        TargetFeatureEnabled => "TargetFeatureEnabled",
        /// Executes checked trusted target-gated inline assembly.
        InlineAssembly => "InlineAssembly",
        /// Executes checked trusted inline assembly that cannot continue.
        DivergingInlineAssembly => "DivergingInlineAssembly",
        /// Executes checked trusted inline assembly with alternate label continuations.
        BranchingInlineAssembly => "BranchingInlineAssembly",
        /// Stores a value in guarded storage.
        GuardedNew => "GuardedNew",
        /// Produces the address of the content of guarded storage.
        GuardedAddress => "GuardedAddress",
        /// Initializes protected atomic storage.
        AtomicInitialize => "AtomicInitialize",
        /// Atomically loads protected storage.
        AtomicLoad => "AtomicLoad",
        /// Atomically stores protected storage.
        AtomicStore => "AtomicStore",
        /// Atomically exchanges protected storage.
        AtomicExchange => "AtomicExchange",
        /// Performs strong atomic compare-exchange.
        AtomicCompareExchange => "AtomicCompareExchange",
        /// Performs weak atomic compare-exchange.
        AtomicCompareExchangeWeak => "AtomicCompareExchangeWeak",
        /// Atomically adds and returns the previous value.
        AtomicFetchAdd => "AtomicFetchAdd",
        /// Atomically subtracts and returns the previous value.
        AtomicFetchSub => "AtomicFetchSub",
        /// Atomically applies bitwise conjunction and returns the previous value.
        AtomicFetchAnd => "AtomicFetchAnd",
        /// Atomically applies bitwise disjunction and returns the previous value.
        AtomicFetchOr => "AtomicFetchOr",
        /// Atomically applies bitwise exclusive disjunction and returns the previous value.
        AtomicFetchXor => "AtomicFetchXor",
        /// Emits a target hardware memory fence.
        AtomicFence => "AtomicFence",
        /// Orders atomic memory effects for observations on the current thread.
        AtomicSingleThreadFence => "AtomicSingleThreadFence",
        /// Waits while protected atomic storage equals an expected value.
        AtomicWait => "AtomicWait",
        /// Notifies one waiter observing protected atomic storage.
        AtomicNotifyOne => "AtomicNotifyOne",
        /// Notifies every waiter observing protected atomic storage.
        AtomicNotifyAll => "AtomicNotifyAll",
        /// Starts an inactive asynchronous computation as a task.
        FutureStart => "FutureStart",
        /// Joins and observes an independently running task.
        TaskJoin => "TaskJoin",
        /// Requests task cancellation and observes its terminal result.
        TaskCancel => "TaskCancel",
        /// Tests whether execution is on the distinguished initial thread.
        MainThreadExecution => "MainThreadExecution",
        /// Tests whether the computation stays on one thread until it completes.
        SameThreadExecution => "SameThreadExecution",
        /// Tests whether a value of a type can move to another thread.
        TransferableCondition => "TransferableCondition",
        /// Tests whether a value of a type holds no borrow and hides nothing that could hold one.
        SelfContainedCondition => "SelfContainedCondition",
        /// Tests whether a value of a type can end anywhere.
        DisposableCondition => "DisposableCondition",
        /// Tests whether the target reads, writes and replaces a value of a type in one atomic step.
        AtomicCondition => "AtomicCondition",
        /// Tests whether a type is an integer type.
        IntegerCondition => "IntegerCondition",
        /// Tests whether two access paths name the same storage.
        SameStorageCondition => "SameStorageCondition",
        /// Observes whether cancellation is requested for the current run.
        CurrentRunCancellationObservation => "CurrentRunCancellationObservation",
        /// Observes whether cancellation can take effect now in the current logical run.
        CurrentRunCancellationDelivery => "CurrentRunCancellationDelivery",
        /// Propagates cancellation to the current run boundary.
        CurrentRunCancellationPropagation => "CurrentRunCancellationPropagation",
        /// Announces that the current thread starts or stops blocking.
        BlockingAnnouncement => "BlockingAnnouncement",
        /// Executes one Bray-owned native thread through its runtime boundary.
        NativeThreadControlRegistration => "NativeThreadControlRegistration",
        /// Enters an operating-system thread before it is attached to the runtime.
        NativeThreadEntry => "NativeThreadEntry",
        /// Runs a new thread's code while the thread is attached to the runtime.
        AttachedThreadEntry => "AttachedThreadEntry",
        /// Starts an operating-system thread and transfers its explicit state.
        NativeThreadStart => "NativeThreadStart",
        /// Reads the process-wide identity of the current native thread.
        CurrentNativeThreadIdentity => "CurrentNativeThreadIdentity",
        /// Reads the process-wide identity of the distinguished initial native thread.
        MainNativeThreadIdentity => "MainNativeThreadIdentity",
        /// Finds the process state that the current product instance started with.
        ProcessStartState => "ProcessStartState",
        /// Reports and resolves a native-thread panic suppressed by caller cancellation.
        NativeThreadPanicReporting => "NativeThreadPanicReporting",
        /// Creates one runtime-owned task event.
        TaskEventCreation => "TaskEventCreation",
        /// Signals one runtime-owned task event.
        TaskEventSignal => "TaskEventSignal",
        /// Releases one runtime-owned task event.
        TaskEventDestruction => "TaskEventDestruction",
        /// Signals one runtime-owned task event when a deadline passes.
        TaskEventDeadlineRegistration => "TaskEventDeadlineRegistration",
        /// Withdraws the pending deadline of a task event.
        TaskEventDeadlineWithdrawal => "TaskEventDeadlineWithdrawal",
        /// Suspends the current task until a runtime task event is signaled.
        TaskEventWait => "TaskEventWait",
        /// Cooperatively yields the current task.
        TaskYield => "TaskYield",
        /// Counts Unicode scalar values in valid UTF-8 text.
        StringScalarCount => "StringScalarCount",
        /// Tests whether UTF-8 text is empty.
        StringIsEmpty => "StringIsEmpty",
        /// Compares two UTF-8 text values for equality.
        StringEquals => "StringEquals",
        /// Orders two strings by their code points from the start.
        StringCompare => "StringCompare",
        /// Returns one Unicode scalar by scalar index.
        StringScalarAt => "StringScalarAt",
        /// Copies one half-open Unicode scalar range into owned text.
        StringScalarSlice => "StringScalarSlice",
        /// Borrows the UTF-8 bytes of text.
        StringUtf8 => "StringUtf8",
        /// Validates UTF-8 bytes and copies them into owned text.
        StringFromUtf8 => "StringFromUtf8",
        /// Returns a character's Unicode scalar value.
        CharacterScalarValue => "CharacterScalarValue",
        /// Constructs a character from a valid Unicode scalar value.
        CharacterFromScalarValue => "CharacterFromScalarValue",
        /// Returns a character's UTF-8 encoded length.
        CharacterUtf8Length => "CharacterUtf8Length",
        /// Returns one byte from a character's UTF-8 encoding.
        CharacterUtf8Byte => "CharacterUtf8Byte",
        /// Tests whether a character is alphabetic in the selected Unicode data.
        CharacterIsAlphabetic => "CharacterIsAlphabetic",
        /// Tests whether a character is numeric in the selected Unicode data.
        CharacterIsNumeric => "CharacterIsNumeric",
        /// Tests whether a character is whitespace in the selected Unicode data.
        CharacterIsWhitespace => "CharacterIsWhitespace",
        /// Truncates a numeric value to the selected target representation.
        NumericTruncate => "NumericTruncate",
        /// Checks the supported scalar type domain of numeric truncation.
        NumericTruncationSupported => "NumericTruncationSupported",
        /// Observes whether a scalar value belongs to its selected truncation domain.
        NumericTruncationDomain => "NumericTruncationDomain",
        /// Adds two integers, wrapping the result to the type's bit width.
        IntegerWrappingAdd => "IntegerWrappingAdd",
        /// Subtracts two integers, wrapping the result to the type's bit width.
        IntegerWrappingSubtract => "IntegerWrappingSubtract",
        /// Multiplies two integers, wrapping the result to the type's bit width.
        IntegerWrappingMultiply => "IntegerWrappingMultiply",
        /// Adds two integers, limiting the result to the type's range.
        IntegerSaturatingAdd => "IntegerSaturatingAdd",
        /// Subtracts two integers, limiting the result to the type's range.
        IntegerSaturatingSubtract => "IntegerSaturatingSubtract",
        /// Multiplies two integers, limiting the result to the type's range.
        IntegerSaturatingMultiply => "IntegerSaturatingMultiply",
        /// Adds two integers, giving no result when the operator's requirement fails.
        IntegerCheckedAdd => "IntegerCheckedAdd",
        /// Subtracts two integers, giving no result when the operator's requirement fails.
        IntegerCheckedSubtract => "IntegerCheckedSubtract",
        /// Multiplies two integers, giving no result when the operator's requirement fails.
        IntegerCheckedMultiply => "IntegerCheckedMultiply",
        /// Divides two integers, giving no result when the operator's requirement fails.
        IntegerCheckedDivide => "IntegerCheckedDivide",
        /// Takes the remainder of two integers, giving no result when the operator's requirement fails.
        IntegerCheckedRemainder => "IntegerCheckedRemainder",
        /// Shifts left two integers, giving no result when the operator's requirement fails.
        IntegerCheckedShiftLeft => "IntegerCheckedShiftLeft",
        /// Shifts right two integers, giving no result when the operator's requirement fails.
        IntegerCheckedShiftRight => "IntegerCheckedShiftRight",
        /// Counts the one bits of an integer.
        IntegerCountOnes => "IntegerCountOnes",
        /// Counts the zero bits above the highest one bit of an integer.
        IntegerCountLeadingZeros => "IntegerCountLeadingZeros",
        /// Counts the zero bits below the lowest one bit of an integer.
        IntegerCountTrailingZeros => "IntegerCountTrailingZeros",
        /// Rotates an integer to the left by a count modulo its bit width.
        IntegerRotateLeft => "IntegerRotateLeft",
        /// Rotates an integer to the right by a count modulo its bit width.
        IntegerRotateRight => "IntegerRotateRight",
        /// Reverses the bytes of an integer.
        IntegerReverseBytes => "IntegerReverseBytes",
        /// Adds two numbers, and panics where the operator's asserted requirement fails.
        ScalarAdd => "ScalarAdd",
        /// Subtracts two numbers, and panics where the operator's asserted requirement fails.
        ScalarSubtract => "ScalarSubtract",
        /// Multiplies two numbers, and panics where the operator's asserted requirement fails.
        ScalarMultiply => "ScalarMultiply",
        /// Divides two numbers, and panics where the operator's asserted requirement fails.
        ScalarDivide => "ScalarDivide",
        /// Takes the remainder of two integers, and panics where the operator's asserted requirement fails.
        ScalarRemainder => "ScalarRemainder",
        /// Raises a number to a power, and panics where the operator's asserted requirement fails.
        ScalarExponentiate => "ScalarExponentiate",
        /// Applies bitwise conjunction to two integers.
        ScalarBitAnd => "ScalarBitAnd",
        /// Applies bitwise disjunction to two integers.
        ScalarBitOr => "ScalarBitOr",
        /// Applies bitwise exclusive disjunction to two integers.
        ScalarBitXor => "ScalarBitXor",
        /// Shifts an integer left, and panics where the operator's asserted requirement fails.
        ScalarShiftLeft => "ScalarShiftLeft",
        /// Shifts an integer right, and panics where the operator's asserted requirement fails.
        ScalarShiftRight => "ScalarShiftRight",
        /// Complements the bits of an integer.
        ScalarBitNot => "ScalarBitNot",
        /// Negates a number, and panics where the operator's asserted requirement fails.
        ScalarNegate => "ScalarNegate",
        /// Compares two scalar values for equality, with IEEE meaning for reals.
        ScalarEquals => "ScalarEquals",
        /// Orders two scalar values, with no ordering when either real operand is NaN.
        ScalarCompare => "ScalarCompare",
        /// Compares two values of a type form for equality through the equality of their parts.
        TypeFormEquals => "TypeFormEquals",
        /// Orders two values of a type form through the order of their parts, from left to right.
        TypeFormCompare => "TypeFormCompare",
        /// Marks a built-in implementation for tuples of any length. Its one parameter stands for the tuple, and its
        /// constraints and constants apply to each element.
        TupleElements => "TupleElements",
        /// Converts an integer to another integer type, giving an error when the value doesn't fit.
        IntegerCheckedConvert => "IntegerCheckedConvert",
        /// Copies a shared range into its iteration cursor.
        RangeSharedIterate => "RangeSharedIterate",
        /// Moves a range into its iteration cursor.
        RangeMoveIterate => "RangeMoveIterate",
        /// Advances a range cursor by one element.
        RangeNext => "RangeNext",
        /// Counts the elements that a range cursor still gives, when the number fits.
        RangeRemaining => "RangeRemaining",
        /// Returns `none` for a cursor that doesn't say how many elements it still gives.
        UnknownRemaining => "UnknownRemaining",
        /// Borrows a generator's initialized values for shared iteration.
        GeneratorSharedIterate => "GeneratorSharedIterate",
        /// Copies the next value from a shared generator cursor.
        GeneratorSharedNext => "GeneratorSharedNext",
        /// Moves a generator into its consuming cursor in production order.
        GeneratorMoveIterate => "GeneratorMoveIterate",
        /// Transfers the next element from a consuming generator cursor.
        GeneratorMoveNext => "GeneratorMoveNext",
        /// Borrows the elements of an array or a slice for iteration.
        SequenceIterate => "SequenceIterate",
        /// Borrows the next element of an array or a slice.
        SequenceNext => "SequenceNext",
        /// Counts the elements that a cursor over borrowed elements still gives.
        SequenceRemaining => "SequenceRemaining",
        /// Moves an array into its consuming cursor.
        ArrayMoveIterate => "ArrayMoveIterate",
        /// Transfers the next element from a consuming array cursor.
        ArrayMoveNext => "ArrayMoveNext",
        /// Counts the elements that a consuming array cursor still gives.
        ArrayMoveRemaining => "ArrayMoveRemaining",
        /// Fails the current test root with one owned message.
        TestingFail => "TestingFail",
    }
}

impl ImplementationHook {
    /// Whether this hook implements a recognized numeric policy, whose body the compiler provides for each type.
    pub const fn is_numeric_policy(self) -> bool {
        matches!(
            self,
            Self::NumericTruncate
                | Self::NumericTruncationSupported
                | Self::NumericTruncationDomain
                | Self::IntegerCheckedConvert
        ) || self.is_integer_arithmetic()
            || self.is_integer_bit_operation()
    }

    /// Whether this operation branches on its inputs, so every call runs its compiler-provided body.
    pub const fn branches(self) -> bool {
        self.is_integer_arithmetic() || self.is_ordering_method() || matches!(self, Self::IntegerCheckedConvert)
    }

    /// Whether this hook is an integer operation that gives a result where the operator has an asserted requirement.
    pub const fn is_integer_arithmetic(self) -> bool {
        matches!(
            self,
            Self::IntegerWrappingAdd
                | Self::IntegerWrappingSubtract
                | Self::IntegerWrappingMultiply
                | Self::IntegerSaturatingAdd
                | Self::IntegerSaturatingSubtract
                | Self::IntegerSaturatingMultiply
                | Self::IntegerCheckedAdd
                | Self::IntegerCheckedSubtract
                | Self::IntegerCheckedMultiply
                | Self::IntegerCheckedDivide
                | Self::IntegerCheckedRemainder
                | Self::IntegerCheckedShiftLeft
                | Self::IntegerCheckedShiftRight
        )
    }

    /// Whether this hook is an integer operation that counts, rotates or reverses bits.
    pub const fn is_integer_bit_operation(self) -> bool {
        matches!(
            self,
            Self::IntegerCountOnes
                | Self::IntegerCountLeadingZeros
                | Self::IntegerCountTrailingZeros
                | Self::IntegerRotateLeft
                | Self::IntegerRotateRight
                | Self::IntegerReverseBytes
        )
    }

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
                | Self::RangeMoveIterate
                | Self::RangeNext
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
        Self::Allocate,
        Self::Deallocate,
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
            ImplementationHook::SameStorageCondition,
            ImplementationHook::CurrentRunCancellationObservation,
            ImplementationHook::CurrentRunCancellationDelivery,
            ImplementationHook::CurrentRunCancellationPropagation,
            ImplementationHook::BlockingAnnouncement,
            ImplementationHook::NativeThreadControlRegistration,
            ImplementationHook::NativeThreadEntry,
            ImplementationHook::AttachedThreadEntry,
            ImplementationHook::NativeThreadStart,
            ImplementationHook::CurrentNativeThreadIdentity,
            ImplementationHook::MainNativeThreadIdentity,
            ImplementationHook::ProcessStartState,
            ImplementationHook::NativeThreadPanicReporting,
            ImplementationHook::TaskEventCreation,
            ImplementationHook::TaskEventSignal,
            ImplementationHook::TaskEventDestruction,
            ImplementationHook::TaskEventDeadlineRegistration,
            ImplementationHook::TaskEventDeadlineWithdrawal,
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
            ImplementationHook::StringScalarSlice,
            ImplementationHook::StringUtf8,
            ImplementationHook::StringFromUtf8,
            ImplementationHook::CharacterScalarValue,
            ImplementationHook::CharacterFromScalarValue,
            ImplementationHook::CharacterUtf8Length,
            ImplementationHook::CharacterUtf8Byte,
            ImplementationHook::CharacterIsAlphabetic,
            ImplementationHook::CharacterIsNumeric,
            ImplementationHook::CharacterIsWhitespace,
            ImplementationHook::NumericTruncate,
            ImplementationHook::NumericTruncationSupported,
            ImplementationHook::NumericTruncationDomain,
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
            ImplementationHook::TupleElements,
            ImplementationHook::IntegerCheckedConvert,
            ImplementationHook::RangeSharedIterate,
            ImplementationHook::RangeMoveIterate,
            ImplementationHook::RangeNext,
            ImplementationHook::RangeRemaining,
            ImplementationHook::UnknownRemaining,
            ImplementationHook::GeneratorSharedIterate,
            ImplementationHook::GeneratorSharedNext,
            ImplementationHook::GeneratorMoveIterate,
            ImplementationHook::GeneratorMoveNext,
            ImplementationHook::SequenceIterate,
            ImplementationHook::SequenceNext,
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
