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
        /// States that arrays of a type have the operations of a vector register.
        VectorElementCondition => "VectorElementCondition",
        /// Tests whether two access paths name the same storage.
        SameStorageCondition => "SameStorageCondition",
        /// Observes whether cancellation is requested for the current run.
        CurrentRunCancellationObservation => "CurrentRunCancellationObservation",
        /// Observes whether cancellation can take effect now in the current logical run.
        CurrentRunCancellationDelivery => "CurrentRunCancellationDelivery",
        /// Propagates cancellation to the current run boundary.
        CurrentRunCancellationPropagation => "CurrentRunCancellationPropagation",
        /// Announces that the current thread starts or stops blocking.
        ThreadAnnouncement => "ThreadAnnouncement",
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
        /// Opens the event that the current task keeps for its waits.
        CurrentTaskEvent => "CurrentTaskEvent",
        /// Signals one runtime-owned task event.
        TaskEventSignal => "TaskEventSignal",
        /// Opens one task event again unless it had another signal, and counts its signals.
        TaskEventReset => "TaskEventReset",
        /// Releases one runtime-owned task event.
        TaskEventDestruction => "TaskEventDestruction",
        /// Signals one runtime-owned task event when a deadline passes.
        TaskEventDeadlineRegistration => "TaskEventDeadlineRegistration",
        /// Withdraws the pending deadline of a task event.
        TaskEventDeadlineWithdrawal => "TaskEventDeadlineWithdrawal",
        /// Signals two task events whenever a socket becomes ready.
        TaskReadinessRegistration => "TaskReadinessRegistration",
        /// Stops signaling the readiness of a socket.
        TaskReadinessRequest => "TaskReadinessRequest",

        TaskReadinessWithdrawal => "TaskReadinessWithdrawal",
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
        /// Borrows the UTF-8 bytes of text.
        StringUtf8 => "StringUtf8",
        /// Validates UTF-8 bytes and copies them into owned text.
        StringFromUtf8 => "StringFromUtf8",
        /// Returns a character's Unicode scalar value.
        CharacterScalarValue => "CharacterScalarValue",
        /// Constructs a character from a valid Unicode scalar value.
        CharacterFromScalarValue => "CharacterFromScalarValue",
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
        /// Converts a number to an integer type, giving the nearest limit where the value doesn't fit.
        NumericSaturate => "NumericSaturate",
        /// Checks the supported scalar type domain of numeric saturation.
        NumericSaturationSupported => "NumericSaturationSupported",
        /// Observes whether a scalar value belongs to its selected saturation domain.
        NumericSaturationDomain => "NumericSaturationDomain",
        /// Tells whether every value of a scalar type has an equal value in another one.
        NumericConversionLossless => "NumericConversionLossless",
        /// Checks the supported scalar type domain of numeric rounding.
        NumericRoundingSupported => "NumericRoundingSupported",
        /// Observes whether a scalar value belongs to its selected rounding domain.
        NumericRoundingDomain => "NumericRoundingDomain",
        /// Rounds to the nearer value of the target type, or to the even one of two equally near values.
        NumericRoundNearestEven => "NumericRoundNearestEven",
        /// Rounds to the neighboring value of the target type that is nearer to zero.
        NumericRoundTowardZero => "NumericRoundTowardZero",
        /// Rounds to the smaller neighboring value of the target type.
        NumericRoundTowardNegativeInfinity => "NumericRoundTowardNegativeInfinity",
        /// Rounds to the larger neighboring value of the target type.
        NumericRoundTowardPositiveInfinity => "NumericRoundTowardPositiveInfinity",
        /// Rounds to the neighboring value of the target type that is farther from zero.
        NumericRoundAwayFromZero => "NumericRoundAwayFromZero",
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
        /// Adds each pair of elements, wrapping integers to the element's bit width.
        ElementsAdd => "ElementsAdd",
        /// Subtracts each pair of elements, wrapping integers to the element's bit width.
        ElementsSubtract => "ElementsSubtract",
        /// Multiplies each pair of elements, wrapping integers to the element's bit width.
        ElementsMultiply => "ElementsMultiply",
        /// Divides each pair of real elements.
        ElementsDivide => "ElementsDivide",
        /// Negates each element, wrapping integers to the element's bit width.
        ElementsNegate => "ElementsNegate",
        /// Tests each pair of integer elements for a sum outside the element type.
        ElementsAddOverflows => "ElementsAddOverflows",
        /// Tests each pair of integer elements for a difference outside the element type.
        ElementsSubtractOverflows => "ElementsSubtractOverflows",
        /// Tests each pair of integer elements for a product outside the element type.
        ElementsMultiplyOverflows => "ElementsMultiplyOverflows",
        /// Applies bitwise conjunction to each pair of elements.
        ElementsBitAnd => "ElementsBitAnd",
        /// Applies bitwise disjunction to each pair of elements.
        ElementsBitOr => "ElementsBitOr",
        /// Applies bitwise exclusive disjunction to each pair of elements.
        ElementsBitXor => "ElementsBitXor",
        /// Complements the bits of each element.
        ElementsBitNot => "ElementsBitNot",
        /// Shifts each element left by a count modulo its bit width.
        ElementsShiftLeft => "ElementsShiftLeft",
        /// Shifts each element right by a count modulo its bit width.
        ElementsShiftRight => "ElementsShiftRight",
        /// Compares each pair of elements for equality.
        ElementsEqual => "ElementsEqual",
        /// Tests whether each left element is less than the right one.
        ElementsLessThan => "ElementsLessThan",
        /// Tests whether each left element is at most the right one.
        ElementsLessThanOrEqual => "ElementsLessThanOrEqual",
        /// Takes the smaller element of each pair of integers.
        ElementsMinimum => "ElementsMinimum",
        /// Takes the larger element of each pair of integers.
        ElementsMaximum => "ElementsMaximum",
        ElementsSaturatingAdd => "ElementsSaturatingAdd",
        ElementsSaturatingSubtract => "ElementsSaturatingSubtract",
        ElementsSaturatingMultiply => "ElementsSaturatingMultiply",
        /// Takes each element from one of two arrays.
        ElementsSelect => "ElementsSelect",
        /// Tests whether an element is true.
        ElementsAny => "ElementsAny",
        /// Tests whether every element is true.
        ElementsAll => "ElementsAll",
        /// Collects one bit for each element.
        ElementsBits => "ElementsBits",
        /// Takes each element from a position that another array gives, or zero outside the array.
        ElementsPermute => "ElementsPermute",
        /// Alternates the elements of the lower halves of two arrays.
        ElementsInterleaveLow => "ElementsInterleaveLow",
        /// Alternates the elements of the upper halves of two arrays.
        ElementsInterleaveHigh => "ElementsInterleaveHigh",
        /// Converts each element as a numeric truncation does.
        ElementsConvert => "ElementsConvert",
        /// Reads the bytes of an array as elements of another type.
        ElementsReinterpret => "ElementsReinterpret",
        /// Adds the elements in pairs, wrapping integers to the element's bit width.
        ElementsSum => "ElementsSum",
        /// Tests whether an addition of the pairwise sum is outside the element type.
        ElementsSumOverflows => "ElementsSumOverflows",
        /// Takes the smallest integer element.
        ElementsSmallest => "ElementsSmallest",
        /// Takes the largest integer element.
        ElementsLargest => "ElementsLargest",
        /// Copies the first elements of a slice.
        ElementsLoad => "ElementsLoad",
        /// Copies one value to every element.
        ElementsSplat => "ElementsSplat",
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
        /// Marks a built-in implementation for the types that get its trait from their parts. Its one parameter stands for
        /// the whole type, and its constraints and constants apply to each part.
        TypeParts => "TypeParts",
        /// Converts an integer to another integer type, giving an error when the value doesn't fit.
        IntegerCheckedConvert => "IntegerCheckedConvert",
        /// Passes elements of an iterator one by one. A function of the standard library runs in its place.
        IteratorAdvance => "IteratorAdvance",
        /// Copies a shared range into its iteration cursor.
        RangeSharedIterate => "RangeSharedIterate",
        /// Returns an iterator, which is its own cursor.
        IteratorIterate => "IteratorIterate",
        /// Advances a range cursor by one element.
        RangeNext => "RangeNext",
        /// Passes several elements of a range cursor in one step.
        RangeAdvance => "RangeAdvance",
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
        /// Passes several elements of an array or a slice in one step.
        SequenceAdvance => "SequenceAdvance",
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
