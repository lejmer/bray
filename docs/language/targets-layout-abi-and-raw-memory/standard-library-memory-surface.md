# Standard-library memory surface

The standard library provides the ordinary user-facing raw memory surface under `std.memory`.

The standard-library root for these declarations is `std.memory`.

The raw-memory-facing standard-library surface consists of:

- raw pointer helpers,
- allocator and allocation-owner helpers,
- raw buffer helpers,
- device memory helpers,
- ABI and layout helpers.

All `std.memory` declarations use ordinary import and path visibility rules. An unavailable name is rejected by ordinary
name resolution. Recognition does not make a declaration ambient.

Once a declaration is visible, its stable standard-library identity is recognized for checking, const evaluation, target
availability, and trusted guarantee propagation. A conforming implementation can also use that identity in any way that
preserves the declaration's semantics. A visible declaration with the same name but a different identity is checked as
an ordinary declaration.

A `std.memory` declaration that directly wraps a `core.memory` declaration must preserve that declaration's trusted
capability, trusted predicate, ownership, borrowing, initialization, destruction, finalization, aliasing, panic,
cancellation, memory-ordering, evaluation-order, and condition-invalidation contract.

A `std.memory` declaration can expose an ordinary safe API only when it proves, owns, or establishes every trusted
guarantee required by the `core.memory` operation it performs.

A `std.memory` declaration that exposes a trusted caller obligation must write that obligation in its own contract.

Calling a trusted `std.memory` declaration follows the ordinary trust rules.

The standard library cannot create new raw-memory trusted guarantees except through trusted declarations
whose contracts are defined by this chapter.

The internal `copy_bytes` and `fill_bytes` helpers operate on initialized slices and check the destination extent
before bulk copying or filling. `copy_bytes_from_pointer` exposes readable, initialized source storage as caller
obligations and checks its destination slice. These helpers share the existing overlap-safe copy and bulk fill
operations.

The internal trusted `fill_spare_bytes` and `copy_spare_bytes` helpers initialize a contiguous byte-buffer suffix
after checking the source and available capacity. They report the resulting initialized prefix so its owner can
commit the initialized count. Filling uses the existing bulk fill operation and copying uses overlap-safe byte copying.
They have ordinary Bray bodies and require no separate native implementation.

The internal trusted `mutex_guard_pointer`, `spin_lock_guard_pointer`, and `rw_lock_guard_pointer` declarations
publish writable, initialized, exclusive access to storage protected by their corresponding live guards. Guard
construction follows successful exclusive acquisition, and consuming release ends that authority. Their guarantees
depend on the guard and protected lock remaining live. An inactive guard cannot produce storage access.

The internal trusted `slice_pointer<T>` and `slice_pointer_mut<T>` helpers produce an address for a checked prefix of an
initialized slice. They check the requested element count against the slice length before returning. Shared slices
establish readable, aligned, initialized storage for that prefix. Mutable slices also establish writable storage. An
empty prefix returns the null pointer and grants no access to an element. Their Bray bodies use the ordinary slice
bounds and address operations. These helpers require no built-in identity or native implementation.

These addresses retain the ordinary raw-pointer copy and lifetime rules. Their trusted access conditions depend on
the source storage and capability remaining valid. The address itself does not extend the source borrow or lifetime.

## Raw pointer helpers

The raw pointer helper family mirrors the pointer-producing, pointer-observing, pointer-offsetting, reinterpretation,
access, copy, allocation, and deallocation operations of `core.memory`.

```bray
module std.memory;

using core.memory;

func address_of<T>(pos value: &T) -> DataPointer<T>
    ensures(
        trusted core.memory.valid_read<T>(pointer = result, count = 1),
        trusted core.memory.aligned_for<T>(pointer = result),
        trusted core.memory.initialized_as<T>(pointer = result),
        trusted core.memory.shared_alias_valid<T>(pointer = result),
        trusted core.memory.epoch_current<T>(pointer = result),
        trusted core.memory.synchronized_access<T>(pointer = result),
        trusted core.memory.movement_stable<T>(pointer = result),
        trusted core.memory.finalization_pending<T>(pointer = result),
    );

func address_of_mut<T>(pos value: &mut T) -> DataPointer<T>
    ensures(
        trusted core.memory.valid_read<T>(pointer = result, count = 1),
        trusted core.memory.valid_write<T>(pointer = result, count = 1),
        trusted core.memory.aligned_for<T>(pointer = result),
        trusted core.memory.initialized_as<T>(pointer = result),
        trusted core.memory.exclusive_alias_valid<T>(pointer = result),
        trusted core.memory.epoch_current<T>(pointer = result),
        trusted core.memory.synchronized_access<T>(pointer = result),
        trusted core.memory.movement_stable<T>(pointer = result),
        trusted core.memory.finalization_pending<T>(pointer = result),
    );

func null<T>() -> DataPointer<T>;

const func is_null<T>(pos pointer: DataPointer<T>) -> bool;

func offset<T>(pos pointer: DataPointer<T>, elements: isize) -> DataPointer<T>;

func byte_offset<T>(pos pointer: DataPointer<T>, bytes: isize) -> DataPointer<T>;

trusted func reinterpret<Target, Source>(pos pointer: DataPointer<Source>) -> DataPointer<Target>
    uses(layout_reinterpret);

trusted func callable_from_pointer<F>(pos pointer: FunctionPointer<F>) -> F
    requires(trusted core.memory.callable_address_valid<F>(pointer = pointer))
    uses(layout_reinterpret);

trusted func function_address<F>(pos value: F) -> FunctionPointer<F>
    ensures(trusted core.memory.callable_address_valid<F>(pointer = result))
    uses(layout_reinterpret);

trusted func read<T>(pos pointer: DataPointer<T>) -> T
    requires(
        trusted core.memory.valid_read(pointer = pointer, count = 1),
        trusted core.memory.aligned_for<T>(pointer = pointer),
        trusted core.memory.initialized_as<T>(pointer = pointer),
    )
    uses(raw_memory);

trusted func write<T>(pos pointer: DataPointer<T>, pos value: T) -> unit
    requires(
        trusted core.memory.valid_write(pointer = pointer, count = 1),
        trusted core.memory.aligned_for<T>(pointer = pointer),
    )
    ensures(
        trusted core.memory.initialized_as<T>(pointer = pointer),
    )
    uses(raw_memory, unchecked_init);

trusted func copy<T>(
    pos source: DataPointer<T>,
    pos destination: DataPointer<T>,
    count: usize,
) -> unit
    requires(
        trusted core.memory.valid_read(pointer = source, count = count),
        trusted core.memory.valid_write(pointer = destination, count = count),
        trusted core.memory.initialized_range_as<T>(pointer = source, count = count),
        trusted core.memory.non_overlapping(
            left = source,
            left_count = count,
            right = destination,
            right_count = count,
        ),
    )
    ensures(
        trusted core.memory.initialized_range_as<T>(pointer = destination, count = count),
    )
    uses(raw_memory, unchecked_init);

trusted func copy_overlapping<T>(
    pos source: DataPointer<T>,
    pos destination: DataPointer<T>,
    count: usize,
) -> unit
    requires(
        trusted core.memory.valid_read(pointer = source, count = count),
        trusted core.memory.valid_write(pointer = destination, count = count),
        trusted core.memory.initialized_range_as<T>(pointer = source, count = count),
    )
    ensures(
        trusted core.memory.initialized_range_as<T>(pointer = destination, count = count),
    )
    uses(raw_memory, unchecked_init);
```

The non-trusted pointer helpers preserve the same semantics as the matching `core.memory` declarations.

The trusted pointer helpers preserve the same caller obligations as the matching `core.memory` declarations.

The callable-address helpers accept ABI-qualified capture-free callable types on targets that support their code-address
representation. The callable or raw pointer result retains the dependencies carried by the source value.

`std.memory` also exposes protected uninitialized storage and dependency-anchored borrow helpers. `uninit_write` and
`uninit_from` require trusted code to take over the cleanup of the stored value. `assume_initialized` and
`move_initialized` remain trusted and require the matching initialization state. `borrow_from` and `borrow_mut_from`
remain trusted and require explicit owner or scoped-capability authority in addition to the raw memory predicates.

Sparse collections store owned nullable elements in initialized raw buffers. Access and removal inspect the actual
nullable payload before borrowing or moving an element. Hash-table bucket words and ordered-tree links describe the
search structure and do not establish initialization authority over a separate buffer. Ordinary field construction or
replacement therefore cannot turn absent storage into a usable element. Remaining present elements retain ordinary
buffer ownership and cleanup even when search metadata is inconsistent or an earlier element's cleanup panics.

The result of an anchored borrow retains the exact authority argument as a dependency. Synchronization guard, mapped
region, output wrapper, and foreign owner names are not recognized. Ordinary library products build safe accessors by
storing authority and using these operations.

`Output<T>` owns one protected output slot. `InPlace<T>` borrows an existing protected slot for scoped construction.
Their safe `write` operations commit Bray values. Native boundaries use the trusted pointer and value-extraction methods
after establishing the initialization predicate. `destroy_initialized` consumes the tracked value through ordinary
lifecycle cleanup. `AnchoredView<T, Owner>` and `AnchoredViewMut<T, Capability>` store the checked borrow with its exact
authority. Their safe accessors use ordinary reborrowing and never perform another raw-to-borrow conversion.

`borrow_box` and `borrow_box_mut` borrow the value stored in a box for any storage policy.

```bray
func borrow_box<T, S>(pos owner: &box[S] T) -> &T
    with(S: Storage<T>)
    executes(pure, total);

func borrow_box_mut<T, S>(pos owner: &mut box[S] T) -> &mut T
    with(S: Storage<T>)
    executes(pure, total);
```

Each performs the same projection as a borrowing `box(inner)` pattern, through the policy's `Storage<T>.borrow` or
`Storage<T>.borrow_mut`. For a box `b`, each borrows the same value as `&b.*` or `&mut b.*`, which borrow its [target
path](../expressions/path-expressions.md#target-paths). Neither allocates, copies or moves the stored value. The result
reaches the stored value itself and keeps its ownership and capability dependencies. It retains the box borrow, so it
cannot outlive the box. A mutable result keeps exclusive access to the box for as long as it is used.

```bray
let mut counter: box Counter = box(Counter { value = 1 });

std.memory.borrow_box_mut<Counter, Heap>(&mut counter).value += 1;

let current: i32 = std.memory.borrow_box<Counter, Heap>(&counter).value;
```

The helper declarations can add ordinary checked convenience around argument validation, but they cannot weaken the
trusted guarantees required by the raw operation they perform.

Examples of recognized helper calls:

```bray
using std.memory;

let next = std.memory.offset(pointer, elements = 1);
let value = trusted std.memory.read<u32>(pointer);

trusted std.memory.write<u32>(pointer, value);
trusted std.memory.copy(source, destination, count = count);
```

The standard library can expose method-style wrappers when the corresponding declarations are visible:

```bray
let next = pointer.offset(elements = 1);
let value = trusted pointer.read();
trusted pointer.write(value);
```

Method-style wrappers are ordinary standard-library declarations.

They do not grant raw memory capabilities.

They do not hide trusted caller obligations.

They do not make raw pointers behave like references.

`std.memory.byte_address<T>` accepts `DataPointer<T>` and preserves the exact address and existing dependencies without
accessing storage or granting access authority. It has the same observational contract as `core.memory.byte_address`.

The recognized `std.memory.function` declarations `from_data<F>`, `to_data<F>` and `reinterpret<Target, Source>` have
the exact signatures, `layout_reinterpret` requirement, dependency preservation and target support of their
[core counterparts](core-memory-declarations.md). They convert raw representations and grant no callable validity.
Ordinary callable reconstruction still requires the exact callable contract and live provider.

## Navigation

- [Language index](../index.md)
- [Targets, layout, ABI, and raw memory index](../targets-layout-abi-and-raw-memory.md)
- Previous: [Uninitialized storage and anchored borrows](uninitialized-storage-and-anchored-borrows.md)
- Next: [Raw allocation and buffers](raw-allocation-and-buffers.md)
