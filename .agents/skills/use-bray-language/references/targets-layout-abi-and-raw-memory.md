# Targets, Layout, ABI, and Raw Memory

**Specification:** [Targets, layout, ABI, and raw memory](https://github.com/lejmer/bray/blob/develop/docs/language/targets-layout-abi-and-raw-memory.md)

## Contents

- [Selected targets and gated source](#selected-targets-and-gated-source)
- [Physical layout and layout queries](#physical-layout-and-layout-queries)
- [Callable ABI, linking, and foreign entry](#callable-abi-linking-and-foreign-entry)
- [Raw pointers and trusted memory access](#raw-pointers-and-trusted-memory-access)
- [Protected storage, allocation, and anchored borrows](#protected-storage-allocation-and-anchored-borrows)
- [Device memory and operating-system surfaces](#device-memory-and-operating-system-surfaces)
- [Target control](#target-control)
- [Inline assembly](#inline-assembly)
- [Choose the boundary by intent](#choose-the-boundary-by-intent)

## Selected targets and gated source

**Core model:** One immutable target profile supplies every compile-time target property for a product before source selection, layout, ABI checking, memory checking, const evaluation, and code generation. `target.*` properties are ambient built-in constants, while `@target(...)` includes or excludes a complete module contribution.

```bray
module target_example;

const TARGET_NAME: string = target.identity.NAME;

const POINTER_BYTES: usize = target.pointer.BYTES;

const LITTLE_ENDIAN: bool = target.endian.LITTLE;

const C_ABI_AVAILABLE: bool = target.abi.C;

const NATIVE_THREADS_AVAILABLE: bool = target.platform.native_threads;

@target(target.atomic.U64 && target.atomic.U64_ALWAYS_LOCK_FREE)
module counter_backend
{
    using std.atomic;

    func add(pos counter: &std.atomic.Atomic<u64>, amount: u64) -> u64
    {
        return counter.fetch_add(amount, order = std.atomic.ReadModifyWriteOrder.AcquireRelease);
    }
}

@target(!(target.atomic.U64 && target.atomic.U64_ALWAYS_LOCK_FREE))
module counter_backend
{
    struct Counter
    {
        mut value: u64;
    }

    func add(pos counter: &mut Counter, amount: u64) -> u64
    {
        let previous = counter.value;

        counter.value += amount;

        return previous;
    }
}

@target(target.platform.native_threads)
module thread_state
{
    @thread_local
    static CURRENT: ThreadState = ThreadState.empty();
}
```

The two `counter_backend` blocks contribute to the same module identity for disjoint target conditions. A disabled contribution is absent for that product, which lets its body mention declarations unavailable on the selected target. Gating does not alter visibility, trust, module identity, or runtime control flow.

Target properties cover identity, pointer width, scalar support, endianness, alignment, callable ABI, exact C scalar mappings, atomics, address spaces, allocation, platform services, and linkage. Public signatures, constants, layouts, implementations, and availability that depend on them retain the relevant target dependencies in compiled interfaces.

Every `target.c` property is independent. Gate each `std.ffi.c` wrapper against its own exact scalar spelling, omit only a wrapper whose property is `"unavailable"`, and never infer one C mapping from a neighboring mapping or from the compiler host. The selected scalar must be available, accepted by the C callable ABI, and valid through a transparent wrapper. Use `*_exact`, `*_checked`, or `*_wrapping` according to the conversion policy. C string text conversion must also name UTF-8, UTF-16, or UTF-32 explicitly. See [target profiles and properties](https://github.com/lejmer/bray/blob/develop/docs/language/targets-layout-abi-and-raw-memory/target-profiles-and-properties.md) and [foreign and platform interoperability](https://github.com/lejmer/bray/blob/develop/docs/language/targets-layout-abi-and-raw-memory/foreign-standard-library.md#c-values-and-strings).

See [target profiles and properties](https://github.com/lejmer/bray/blob/develop/docs/language/targets-layout-abi-and-raw-memory/target-profiles-and-properties.md), [target constraints and gates](https://github.com/lejmer/bray/blob/develop/docs/language/targets-layout-abi-and-raw-memory/target-constraints-and-gates.md), and [static storage declarations](https://github.com/lejmer/bray/blob/develop/docs/language/declarations/static-storage-declarations.md).

## Physical layout and layout queries

Default product and union layout preserves Bray semantics but makes no public physical-layout promise. `@layout(stable)` fixes Bray-defined target layout, `@layout(c)` selects the target C data layout, and `@layout(transparent)` gives a one-storage-field product its field's layout and ABI.

```bray
using std.ffi.c;
using std.memory;

@copy
@layout(stable, align = 16)
struct Vector
{
    x: r32;
    y: r32;
    z: r32;
    w: r32;
}

@copy
@layout(stable, pack = 1)
struct WireHeader
{
    kind: u8;
    length: u32;
}

@copy
@layout(c)
struct NativePoint
{
    x: r64;
    y: r64;
}

struct FILE;

@layout(stable, size = 40, align = 8)
struct NativeMutex;

@layout(c)
struct NativePacket
{
    length: usize;
    payload: [u8; ..];
}

@copy
@layout(transparent)
struct FileDescriptor
{
    internal value: i32;
}

@copy
@layout(stable, tag = u8)
union Packet
{
    @tag(1)
    Empty;

    @tag(2)
    Bytes(pos value: bytes<16>);
}

@copy
@layout(c, tag = u32)
union NativeStatus
{
    @tag(0)
    Ok;

    @tag(1)
    Error(pos code: u32);
}

@layout(c, tag = none)
union NativeValue
{
    Integer(value: std.ffi.c.Int);
    Floating(value: r32);
    Pointer(value: DataPointer<u8>);
}

const VECTOR_BYTES: usize = std.memory.size_of<Vector>();

const VECTOR_ALIGNMENT: usize = std.memory.align_of<Vector>();

const VECTOR_STRIDE: usize = std.memory.stride_of<Vector>();

func allocation_layout(count: usize) -> Result<std.memory.MemoryLayout, std.memory.MemoryLayoutError>
{
    return std.memory.layout_of<Vector>(count = count);
}
```

`align` raises aggregate alignment. `pack` caps alignment only for stable plain storage, and packed components cannot be borrowed unless the access is naturally aligned. A bodyless struct is incomplete by default, while explicit `size` and `align` provide opaque storage. A final `[T; ..]` field supplies flexible trailing storage for a C-layout product when `T` has complete plain C storage, with `std.memory.trailing_layout_of<T>(count)` computing its complete allocation layout. A laid-out union may select an integer tag or `tag = none`. The latter keeps one semantic active variant while relying on trusted facts instead of a represented discriminant. Explicit variant tags are unique and complete. Padding has no semantic value or implicit initialization.

The layout helpers describe size, alignment, array stride, and checked allocation layout for the selected target. They do not read, initialize, allocate, or grant access to memory. An explicit layout stabilizes representation only according to that contract. It does not change ownership, lifecycle, field semantics, or callable ABI.

See [layout contracts](https://github.com/lejmer/bray/blob/develop/docs/language/targets-layout-abi-and-raw-memory/layout-contracts.md), [product layout](https://github.com/lejmer/bray/blob/develop/docs/language/targets-layout-abi-and-raw-memory/product-layout.md), [union layout](https://github.com/lejmer/bray/blob/develop/docs/language/targets-layout-abi-and-raw-memory/union-layout.md), and [layout helpers](https://github.com/lejmer/bray/blob/develop/docs/language/targets-layout-abi-and-raw-memory/layout-helpers.md).

## Callable ABI, linking, and foreign entry

`@abi(c)` and `@abi(system)` select callable contracts, not data layout. A foreign callable boundary uses ABI-representable values, an exact external symbol, a declared link dependency, and explicit `foreign_call` trust. An exported Bray function has a body and is not `extern`.

```bray
@link(name = "native_math", kind = static)
trusted module native_math
{
    using std.ffi.c;

    @copy
    @layout(c)
    struct Point
    {
        x: r64;
        y: r64;
    }

    callable Transform =
        @abi(c)
        func(pos context: DataPointer<u8>, pos point: Point) -> Point;

    @symbol(name = "native_transform")
    @abi(c)
    extern trusted func transform(pos callback: Transform, pos context: DataPointer<u8>, pos point: Point) -> Point
        uses(foreign_call);

    @symbol(name = "bray_translate")
    @abi(c)
    func translate(pos context: DataPointer<u8>, pos point: Point) -> Point
    {
        return Point(x = point.x + 1.0, y = point.y + 1.0);
    }

    @symbol(name = "native_platform_tick")
    @abi(system)
    extern trusted func platform_tick() -> unit
        uses(foreign_call);

    @symbol(name = "native_counter")
    extern trusted static mut COUNTER: std.ffi.c.UnsignedInt;

    @symbol(name = "native_printf")
    @abi(c)
    extern trusted func printf(pos format: DataPointer<std.ffi.c.Char>, ...) -> std.ffi.c.Int
        uses(foreign_call);
}
```

`extern` selects a runtime definition or storage supplied outside the Bray declaration. An extern function supplies a linked callable surface, while an extern static reference produces a provider-rooted `DataPointer<T>`. `mut` records the native storage's mutation contract, with write authority established through ordinary trusted memory rules. `@link` selects an artifact already supplied by the build graph, while `@symbol` identifies the imported or exported native symbol and can select a name or ordinal plus version, binding, and presence policy. An ordinary static with `@symbol` exports Bray-owned storage. A foreign callback is an ABI-qualified capture-free callable. Pass state as an ABI-laid-out context product, or own stable-address state with `std.ffi.CallbackContext<State>`, pass its opaque context pointer, and borrow the state inside the matching exported entry through trusted `std.ffi.callback_state<State>(context)`.

Variadic syntax follows one or more fixed parameters on an extern trusted function or ABI-qualified callable type. Trailing arguments are positional and receive the selected ABI's default promotions.

By-value foreign parameters and results are restricted to representations accepted by the selected ABI. Typical accepted forms are scalars, unit results, raw pointers, same-ABI callables, `@layout(c)` aggregates, and compatible transparent wrappers. Borrows, slices, trait views, boxes, tasks, async computations, default-layout aggregates, and default-ABI callables need an explicit boundary representation.

Panic and cancellation do not unwind through foreign frames. Pointer validity, ownership, thread affinity, callback lifetime, reentrancy, and resource state required by the foreign API belong in the declaration's types and contract.

See [callable ABI](https://github.com/lejmer/bray/blob/develop/docs/language/targets-layout-abi-and-raw-memory/callable-abi.md), [extern declarations and FFI](https://github.com/lejmer/bray/blob/develop/docs/language/targets-layout-abi-and-raw-memory/extern-declarations-and-ffi.md), and [foreign data and symbols](https://github.com/lejmer/bray/blob/develop/docs/language/targets-layout-abi-and-raw-memory/foreign-data-and-symbols.md).

## Raw pointers and trusted memory access

The [repeated raw-read contrast](https://github.com/lejmer/bray/blob/develop/docs/language/targets-layout-abi-and-raw-memory/raw-memory-access-and-copying.md#repeated-raw-read-example)
compares copying a byte with moving a non-copyable value. The
[incomplete-value contrast](https://github.com/lejmer/bray/blob/develop/docs/language/targets-layout-abi-and-raw-memory/product-layout.md#incomplete-value-example)
separates passing a raw address from passing an incomplete pointee by value.

`DataPointer<T>` is a copyable address value without ownership, lifetime, validity, alignment, initialization, aliasing, or provenance guarantees. `T` may be complete data, an incomplete bodyless struct, a flexible-layout product, or an ABI-qualified callable. Raw access succeeds only when the declaration contract proves the relevant predicates and the implementation acknowledges the required capabilities.

`DataPointer<T>` addresses storage, including storage of a callable value. `FunctionPointer<F>` represents a raw function entry and grants no callable authority. Both can contain native null or unusable addresses. Ordinary absence uses `T?`/`none`, with absent and present-null raw pointers distinct.

For an ABI-qualified capture-free callable `F`, `core.memory.function_address<F>` returns `FunctionPointer<F>` and `core.memory.callable_from_pointer<F>` reconstructs a callable only after proving `callable_address_valid<F>`. Both preserve provider dependencies. The three target-supported conversions under `core.memory.function` and `std.memory.function` are `from_data<F>`, `to_data<F>` and `reinterpret<Target, Source>`. They require `layout_reinterpret` and grant no access or callable validity. `byte_address<T>` accepts any `DataPointer<T>`, including stored callable data, preserves its exact address and dependencies, and rejects function pointers by ordinary typing.

```bray
trusted module raw_example;

using core.memory;

trusted func duplicate_words(
    pos source: DataPointer<u32>,
    pos destination: DataPointer<u32>,
    count: usize,
) -> (u32, DataPointer<u8>)
    requires(
        count > 0,
        trusted core.memory.valid_read<u32>(pointer = source, count = count),
        trusted core.memory.valid_read<u32>(pointer = destination, count = count),
        trusted core.memory.valid_write<u32>(pointer = destination, count = count),
        trusted core.memory.aligned_for<u32>(pointer = source),
        trusted core.memory.aligned_for<u32>(pointer = destination),
        trusted core.memory.initialized_range_as<u32>(pointer = source, count = count),
        trusted core.memory.non_overlapping<u32>(
            left = source,
            left_count = count,
            right = destination,
            right_count = count,
        ),
    )
    uses(layout_reinterpret, raw_memory, unchecked_init)
{
    trusted core.memory.copy<u32>(source = source, destination = destination, count = count);

    let first: u32 = trusted core.memory.read<u32>(destination);
    let next: DataPointer<u32> = core.memory.offset<u32>(destination, elements = 1);
    let bytes: DataPointer<u8> = trusted core.memory.reinterpret<u8, u32>(next);
    let following: DataPointer<u8> = core.memory.byte_offset<u8>(bytes, bytes = 4);

    return (first, following);
}

trusted func initialize_byte(pos pointer: DataPointer<u8>, value: u8)
    requires(
        trusted core.memory.valid_write<u8>(pointer = pointer, count = 1),
        trusted core.memory.aligned_for<u8>(pointer = pointer),
    )
    ensures(trusted core.memory.initialized_as<u8>(pointer = pointer))
    uses(raw_memory, unchecked_init)
{
    trusted core.memory.write<u8>(pointer, value);
}

trusted func shift_words(pos source: DataPointer<u32>, pos destination: DataPointer<u32>, count: usize)
    requires(
        trusted core.memory.valid_read<u32>(pointer = source, count = count),
        trusted core.memory.valid_write<u32>(pointer = destination, count = count),
        trusted core.memory.initialized_range_as<u32>(pointer = source, count = count),
    )
    ensures(trusted core.memory.initialized_range_as<u32>(pointer = destination, count = count))
    uses(raw_memory, unchecked_init)
{
    trusted core.memory.copy_overlapping<u32>(source = source, destination = destination, count = count);
}

trusted func bump_first(pos values: DataPointer<u32>)
    requires(
        trusted core.memory.valid_write<u32>(pointer = values, count = 1),
        trusted core.memory.aligned_for<u32>(pointer = values),
        trusted core.memory.initialized_as<u32>(pointer = values),
    )
    uses(raw_memory)
{
    let first: u32 = trusted values[0];

    trusted values.* = first + 1;
}

func observe_references(pos value: &u32, pos mutable: &mut u32) -> (DataPointer<u32>, DataPointer<u32>, bool)
{
    let pointer: DataPointer<u32> = core.memory.address_of<u32>(value);
    let mutable_pointer: DataPointer<u32> = core.memory.address_of_mut<u32>(mutable);
    let null: DataPointer<u32> = core.memory.null<u32>();

    return (pointer, mutable_pointer, core.memory.is_null<u32>(null));
}
```

`read` moves a non-copyable value out and invalidates its initialization state, while reading a copyable value preserves it. `write` establishes initialization only after completion. `copy` requires non-overlap, `copy_overlapping` permits overlap, and both copy representations without running constructors, destructors, finalizers, or copy behavior.

Pointer `offset` and `byte_offset` are explicit operations. Reinterpretation changes the typed pointer view but establishes no validity or initialization. For `p: DataPointer<T>`, the [raw places](https://github.com/lejmer/bray/blob/develop/docs/language/expressions/path-expressions.md#raw-places) `p.*`, `p[i]` and `p[a..b]` are trusted accesses that need `raw_memory`. Reading one needs the requirements of `read`, assigning to one needs `valid_write`, `aligned_for` and `initialized_as`, and a field such as `p.*.f` needs the same as the whole target. A shared borrow needs `valid_read`, `aligned_for`, `initialized_as` and the borrow state predicates `shared_alias_valid`, `epoch_current`, `synchronized_access`, `movement_stable` and `finalization_pending`, each with count 1. A mutable borrow needs `valid_write` and `exclusive_alias_valid` in their place, and borrowing also needs `unchecked_alias`. `&p[a..b]` needs `a <= b` and the same conditions with count `b - a` and `initialized_range_as`. A borrow of a raw place depends on the root of `p`, and a trusted declaration that returns one gives it the dependency its result contract states. `bump_first` reads and assigns through raw places. Naming a raw place in a `borrows(...)` or `writes(...)` entry or a predicate argument accesses nothing and needs no trust. A raw pointer has no implicit field access and no arithmetic syntax, and integer conversion uses the explicit target-address operations described below.

See the [raw pointer type](https://github.com/lejmer/bray/blob/develop/docs/language/targets-layout-abi-and-raw-memory/raw-pointer-type.md), [core memory declarations](https://github.com/lejmer/bray/blob/develop/docs/language/targets-layout-abi-and-raw-memory/core-memory-declarations.md), [raw memory access and copying](https://github.com/lejmer/bray/blob/develop/docs/language/targets-layout-abi-and-raw-memory/raw-memory-access-and-copying.md), and [raw memory predicates and capabilities](https://github.com/lejmer/bray/blob/develop/docs/language/targets-layout-abi-and-raw-memory/raw-memory-predicates-and-capabilities.md).

## Protected storage, allocation, and anchored borrows

`Uninit<T>` owns protected storage with `T`'s size and alignment without creating a `T`. `std.memory.Output<T>` and `InPlace<T>` provide safe one-step initialization, while trusted extraction and raw-to-borrow conversion require exact state and authority proofs.

```bray
using core.memory;
using std.memory;

func construct_output<T>(pos value: T) -> T
{
    let mut output: std.memory.Output<T> = std.memory.Output<T>();

    return output.write(value);
}

trusted func construct_in_place<T>(pos value: T) -> T
    uses(unchecked_init)
{
    let mut storage: Uninit<T> = std.memory.uninit<T>();

    {
        let mut placement: std.memory.InPlace<T> = std.memory.in_place<T>(&mut storage);
        _ = placement.write(value);
    };

    return trusted std.memory.assume_initialized<T>(storage);
}

trusted func anchored_read<T, Owner>(
    pos owner: &Owner,
    pos pointer: DataPointer<T>,
) -> std.memory.AnchoredView<T, Owner>
    requires(
        trusted core.memory.valid_read<T>(pointer = pointer, count = 1),
        trusted core.memory.aligned_for<T>(pointer = pointer),
        trusted core.memory.initialized_as<T>(pointer = pointer),
        trusted core.memory.shared_alias_valid<T>(pointer = pointer, count = 1),
        trusted core.memory.epoch_current<T>(pointer = pointer, count = 1),
        trusted core.memory.synchronized_access<T>(pointer = pointer, count = 1),
        trusted core.memory.movement_stable<T>(pointer = pointer, count = 1),
        trusted core.memory.finalization_pending<T>(pointer = pointer, count = 1),
    )
{
    return trusted std.memory.anchored_view<T, Owner>(owner, pointer);
}

trusted func anchored_write<T, Capability>(
    pos capability: &mut Capability,
    pos pointer: DataPointer<T>,
) -> std.memory.AnchoredViewMut<T, Capability>
    requires(
        trusted core.memory.valid_write<T>(pointer = pointer, count = 1),
        trusted core.memory.aligned_for<T>(pointer = pointer),
        trusted core.memory.initialized_as<T>(pointer = pointer),
        trusted core.memory.exclusive_alias_valid<T>(pointer = pointer, count = 1),
        trusted core.memory.epoch_current<T>(pointer = pointer, count = 1),
        trusted core.memory.synchronized_access<T>(pointer = pointer, count = 1),
        trusted core.memory.movement_stable<T>(pointer = pointer, count = 1),
        trusted core.memory.finalization_pending<T>(pointer = pointer, count = 1),
    )
{
    return trusted std.memory.anchored_view_mut<T, Capability>(capability, pointer);
}

trusted func allocate_words(count: usize) -> Result<std.memory.RawBuffer<u32>, std.memory.MemoryLayoutError>
    uses(layout_reinterpret, manual_alloc)
{
    return trusted std.memory.RawBuffer<u32>.with_capacity(count);
}
```

Trusted code turns raw memory into a borrow by borrowing a raw place. A trusted declaration that returns it gives the borrow the dependency that its result contract states, so the owner or scoped capability it depends on stays borrowed. `anchored_view` and `anchored_view_mut` store such a borrow with its exact authority.

`core.memory.allocate` returns owned writable storage or panics, and deallocation requires the exact pointer, byte count, alignment, and ownership condition. `RawAllocation` is the untyped linear owner. `RawBuffer<T>` is a linear typed-storage owner with a checked initialized prefix. Moving either owner transfers its obligations, while copying an exposed pointer does not.

Allocation lowers through the selected Bray standard-library implementation. Portable code uses `std.memory` owners and layout helpers, while trusted standard-library code reaches target allocators through target-selected `std.platform.heap` declarations.

See [manual allocation](https://github.com/lejmer/bray/blob/develop/docs/language/targets-layout-abi-and-raw-memory/manual-allocation.md), [uninitialized storage and anchored borrows](https://github.com/lejmer/bray/blob/develop/docs/language/targets-layout-abi-and-raw-memory/uninitialized-storage-and-anchored-borrows.md), [the standard-library memory surface](https://github.com/lejmer/bray/blob/develop/docs/language/targets-layout-abi-and-raw-memory/standard-library-memory-surface.md), and [raw allocation and buffers](https://github.com/lejmer/bray/blob/develop/docs/language/targets-layout-abi-and-raw-memory/raw-allocation-and-buffers.md).

## Device memory and operating-system surfaces

Host `DataPointer<T>` and target-address-space `DevicePointer<T>` are distinct protected types. Device memory is not host-accessible until a recognized mapping contract establishes scoped host validity, alignment, initialization, synchronization, and access conditions.

```bray
module target_surfaces;

@target(target.address_space.DEVICE)
trusted module device_access
{
    using core.target;

    trusted func load_status(pos pointer: DevicePointer<u32>) -> u32
        requires(
            trusted core.target.device_valid_read<u32>(pointer = pointer, count = 1),
            trusted core.target.device_aligned_for<u32>(pointer = pointer),
            trusted core.target.device_initialized_as<u32>(pointer = pointer),
        )
        uses(device_memory, raw_memory)
    {
        return trusted core.target.device_volatile_load<u32>(pointer);
    }

    trusted func store_status(pos pointer: DevicePointer<u32>, value: u32)
        requires(
            trusted core.target.device_valid_write<u32>(pointer = pointer, count = 1),
            trusted core.target.device_aligned_for<u32>(pointer = pointer),
        )
        ensures(trusted core.target.device_initialized_as<u32>(pointer = pointer))
        uses(device_memory, raw_memory, unchecked_init)
    {
        trusted core.target.device_volatile_store<u32>(pointer, value);
    }
}

@target(target.identity.SYSTEM == "windows")
module platform_handle
{
    using std.os.windows;

    func retain(pos handle: &std.os.windows.Handle)
    {
        use_handle(handle);
    }
}
```

Device owners, buffers, transfers, synchronization, and mappings use `device_memory` and any additional host-memory or foreign-call capabilities their contracts require. Volatile device access is not atomic and creates no synchronization edge.

Target-specific operating-system modules are `std.os.windows`, `std.os.linux`, and `std.os.darwin`. Their generated raw declarations are exact-target bindings, while their handle, descriptor, owner, and resource types remain distinct even when underlying widths match. Portable code should prefer the corresponding portable standard-library service.

See [device memory](https://github.com/lejmer/bray/blob/develop/docs/language/targets-layout-abi-and-raw-memory/device-memory.md) and [foreign and platform interoperability](https://github.com/lejmer/bray/blob/develop/docs/language/targets-layout-abi-and-raw-memory/foreign-standard-library.md#target-specific-modules).

## Target control

Target-control declarations make volatile access, address exposure, fences, termination, spin hints, and compile-time instruction-feature checks explicit. They are trusted because their optimizer, hardware, provenance, or control-flow effects are not ordinary Bray operations.

```bray
trusted module target_control;

using core.target;
using core.memory;

trusted func observe_register(pos pointer: DataPointer<u32>) -> (u32, usize)
    requires(
        trusted core.memory.valid_read<u32>(pointer = pointer, count = 1),
        trusted core.memory.aligned_for<u32>(pointer = pointer),
        trusted core.memory.initialized_as<u32>(pointer = pointer),
    )
    uses(intrinsic, raw_memory)
{
    let value: u32 = trusted core.target.volatile_load<u32>(pointer);
    let address: usize = trusted core.target.expose_address<u32>(pointer);
    let reconstructed: DataPointer<u32> = trusted core.target.from_exposed_address<u32>(address = address);

    assert(trusted core.target.address_equal<u32>(pointer, reconstructed));

    _ = trusted core.target.address_less<u32>(core.memory.null<u32>(), pointer);

    trusted core.target.single_thread_fence(MemoryOrder.Release);
    trusted core.target.hardware_fence(MemoryOrder.AcquireRelease);
    trusted core.target.spin_loop_hint();

    _ = trusted core.target.feature_enabled("sse2");

    return (value, address);
}

trusted func update_register(pos pointer: DataPointer<u32>, value: u32)
    requires(
        trusted core.memory.valid_write<u32>(pointer = pointer, count = 1),
        trusted core.memory.aligned_for<u32>(pointer = pointer),
    )
    ensures(trusted core.memory.initialized_as<u32>(pointer = pointer))
    uses(intrinsic, raw_memory, unchecked_init)
{
    trusted core.target.volatile_store<u32>(pointer, value);
    trusted core.target.debugger_trap();
}

trusted func stop_now() -> never
    uses(intrinsic)
{
    trusted core.target.abort();
}

func impossible() -> never
    requires(false)
{
    core.target.unreachable();
}
```

Address exposure discards provenance. Reconstruction restores only an address-shaped raw pointer and establishes none of the conditions required for access. `address_equal` and `address_less` compare target-width exposed addresses, not provenance or allocation identity.

A single-thread fence orders observations on the current thread, including code that interrupts it, and creates no hardware synchronization edge. A hardware fence performs a target synchronization fence. Both reject `Relaxed`. `spin_loop_hint` neither yields a task nor observes cancellation. `abort` skips cleanup and propagation, `debugger_trap` may continue after debugger resumption, and `unreachable` has the requirement `false`, so it is valid only where the point is proven unreachable. Use `panic` or `abort` for a point that can't be proven unreachable.

## Inline assembly

Inline assembly is a checked trusted target operation with typed tuple inputs and outputs, literal templates and descriptors, target-validated constraints and clobbers, and explicit continuing, diverging, or branching control flow. A one-element input, output, or label tuple keeps its trailing comma.

```bray
trusted module assembly_example;

using core.target;

func alternate() -> never
{
    loop {}
}

trusted func increment(pos value: i32) -> i32
    uses(device_memory, intrinsic, raw_memory, unchecked_alias, unchecked_init)
{
    let output: (i32,) = trusted core.target.assembly<(i32,), (i32,)>(
        template = "",
        constraints = "+reg",
        clobbers = "",
        features = "",
        options = 1,
        inputs = (value,),
    );

    return output.0;
}

trusted func choose(pos value: i32) -> i32
    uses(device_memory, intrinsic, raw_memory, unchecked_alias, unchecked_init)
{
    let output: (i32,) = trusted core.target.branching_assembly<(i32,), (i32,), (func() -> never,)>(
        template = "",
        constraints = "+reg,label",
        clobbers = "",
        features = "",
        options = 1,
        inputs = (value,),
        labels = (alternate,),
    );

    return output.0;
}

trusted func halt()
    uses(device_memory, intrinsic, raw_memory, unchecked_alias, unchecked_init)
{
    trusted core.target.diverging_assembly<(i32,)>(
        template = "ud2",
        constraints = "reg",
        clobbers = "",
        features = "",
        options = 0,
        inputs = (0,),
    );
}
```

Constraints describe late outputs with `=`, early outputs with `=&`, input-output operands with `+` or `+&`, register classes or physical registers, immediates with `i`, callable symbols with `s`, memory with `m`, and alternate targets with `label`. Output-bearing descriptors precede pure inputs and labels. Immediate and symbol operands are compile-time identities and do not occupy runtime tuple positions.

Clobbers name target registers, portable machine state such as `memory`, `cc`, or `flags`, or an ABI caller-saved set such as `abi:C`. Option bits are `1` for pure, `2` for aligned stack, and `4` for Intel syntax where supported. Bit `8` requests unwinding and is rejected because assembly cannot unwind through Bray frames. Pure assembly cannot declare a memory clobber.

Every feature, register class, physical register, clobber ABI, dialect, operand type, tuple position, and control-flow shape is validated against the selected target before MIR lowering. WebAssembly targets reject inline assembly.

See [target control and inline assembly](https://github.com/lejmer/bray/blob/develop/docs/language/targets-layout-abi-and-raw-memory/target-control-and-inline-assembly.md).

## Choose the boundary by intent

| Need                                      | Use                                                              |
|-------------------------------------------|------------------------------------------------------------------|
| Select source for a target capability     | `@target(...)` on a module contribution                          |
| Observe a target property at compile time | `target.*`                                                       |
| Stabilize Bray data layout                | `@layout(stable)`                                                |
| Match C aggregate layout                  | `@layout(c)`                                                     |
| Preserve one field's layout and ABI       | `@layout(transparent)`                                           |
| Select a foreign calling convention       | `@abi(c)` or `@abi(system)`                                      |
| Import a linked callable                  | `extern` with `@link`, `@symbol`, ABI, trust, and `foreign_call` |
| Import linked native storage              | `extern static` with `@link`, `@symbol`, and trust               |
| Export a Bray callable as a native symbol | A Bray body with `@symbol` and `@abi`                            |
| Export Bray-owned native storage          | An ordinary static with `@symbol`                                |
| Observe size or allocate typed storage    | `std.memory` layout helpers and owners                           |
| Address storage without borrow semantics  | `DataPointer<T>` plus explicit operations                         |
| Build a value in protected storage        | `Uninit<T>`, `Output<T>`, or `InPlace<T>`                        |
| Borrow foreign or mapped storage          | Anchored borrow conversion with exact authority                  |
| Access a non-host address space           | `DevicePointer<T>` and `device_memory` contracts                 |
| Control optimizer or target instructions  | `core.target` operations                                         |
| Express checked machine instructions      | Typed inline assembly                                            |

**Remember:** The selected target decides availability and representation. Layout directives govern data, ABI directives govern calls, raw pointers carry no authority, trusted memory operations require explicit proofs and capabilities, borrows of raw places returned from trusted declarations depend on what the result contract states, device pointers remain separate from host pointers, and target control remains explicit in source and observable behavior.
