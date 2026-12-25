# Raw allocation and buffers

`RawAllocation` is the standard-library linear owner for one untyped raw allocation.

```bray
trusted module std.memory;

using core.memory;

struct RawAllocation
    requires(
        trusted core.memory.owned_allocation(pointer = self.pointer.address, bytes = self.bytes, align = self.align),
        trusted core.memory.cleanup_resolved(pointer = self.pointer.address, count = self.bytes),
    )
{
    pointer: core.memory.OwnedPointer<u8>;
    bytes: usize;
    align: usize;
}

trusted func allocate(pos layout: MemoryLayout) -> RawAllocation
    ensures(
        trusted core.memory.valid_write(pointer = result.pointer.address, count = result.bytes),
    )
    uses(manual_alloc);

trusted func deallocate(pos allocation: RawAllocation) -> unit
    executes(total)
    uses(manual_alloc);
```

`RawAllocation` is not copyable.

A `RawAllocation` value carries the trusted allocation ownership condition for its allocation.

The trusted allocation ownership condition is not implied by the visible field values.

Only recognized allocator declarations, trusted declarations that establish the required conditions, or movement of an
existing `RawAllocation` can create a `RawAllocation` value that carries allocation ownership.

Constructing a `RawAllocation` value from arbitrary field values is rejected unless the surrounding trusted context
establishes the required allocation ownership conditions for those fields.

`std.memory.allocate(layout)` calls or wraps `core.memory.allocate(bytes = layout.bytes, align = layout.align)`.

On normal completion, `std.memory.allocate(layout)` returns a `RawAllocation` whose fields identify the allocation and
whose value carries the allocation ownership conditions.

Allocation failure panics.

`std.memory.allocate` must not report allocation failure through null pointers, sentinel layouts, partially initialized
allocation owners, or target-specific status codes.

`std.memory.deallocate(allocation)` consumes a `RawAllocation`.

`std.memory.deallocate` releases the allocation ownership condition carried by the consumed value.

Before deallocation, no value in the allocation may still need cleanup, and every borrow, scoped capability, and trusted
guarantee tied to the allocation must already be resolved or invalidated according to its contract. A `RawAllocation`
requires `cleanup_resolved` for its memory, so code that stores a value that needs cleanup there takes over that cleanup.

Destroying a live `RawAllocation` deallocates the allocation when its contract proves that no value that needs cleanup,
borrow, scoped capability, or unresolved trusted guarantee remains tied to the allocation.

If those obligations cannot be proven resolved at the destruction point, destruction of the `RawAllocation` is rejected.

Moving a `RawAllocation` transfers the allocation ownership condition.

Observing `allocation.pointer`, `allocation.bytes`, or `allocation.align` does not transfer the allocation ownership
condition.

Copying the address in the pointer field does not copy allocation ownership.

## Raw buffers

`RawBuffer<T>` is the standard-library linear owner for contiguous raw storage intended to hold values of `T`.

```bray
trusted module std.memory;

using core.memory;

struct RawBuffer<T>
    requires(
        self.initialized <= self.capacity,
        trusted core.memory.valid_write<T>(pointer = self.pointer.address, count = self.capacity),
        self.capacity == 0 || trusted core.memory.owned_allocation(
            pointer = core.memory.byte_address<T>(self.pointer.address),
            bytes = stride_of<T>() * self.capacity,
            align = align_of<T>(),
        ),
        trusted core.memory.initialized_range_as<T>(pointer = self.pointer.address, count = self.initialized),
    )
{
    pointer: core.memory.OwnedPointer<T>;
    capacity: usize;
    initialized: usize;

    const construct() -> Self
        ensures(result.capacity == 0, result.initialized == 0);

    trusted construct with_capacity(pos capacity: usize) -> Result<Self, MemoryLayoutError>
        uses(manual_alloc);
}

func capacity<T>(pos buffer: &RawBuffer<T>) -> usize;

func initialized_count<T>(pos buffer: &RawBuffer<T>) -> usize
    ensures(result == buffer.initialized);

func pointer<T>(pos buffer: &RawBuffer<T>) -> DataPointer<T>;

trusted func initialized_slice<T>(pos buffer: &RawBuffer<T>) -> &[T]
    ensures(trusted core.memory.initialized_range_as<T>(pointer = buffer.pointer.address, count = buffer.initialized))
    uses(raw_memory);

trusted func initialized_slice_mut<T>(pos buffer: &mut RawBuffer<T>) -> &mut [T]
    ensures(trusted core.memory.initialized_range_as<T>(pointer = buffer.pointer.address, count = buffer.initialized))
    uses(raw_memory);

trusted func spare_pointer<T>(pos buffer: &mut RawBuffer<T>) -> DataPointer<T>
    ensures(
        trusted core.memory.valid_write(pointer = result, count = buffer.capacity - buffer.initialized),
        trusted core.memory.aligned_for<T>(pointer = result),
    )
    borrows(buffer.pointer.address[buffer.initialized..buffer.capacity])
    writes()
    uses(raw_memory);

trusted func set_initialized_count<T>(pos buffer: &mut RawBuffer<T>, count: usize) -> unit
    requires(
        count <= buffer.capacity,
        trusted core.memory.initialized_range_as<T>(pointer = buffer.pointer.address, count = count),
    )
    ensures(
        buffer.initialized == count,
    )
    uses(unchecked_init);
```

`RawBuffer<T>` is not copyable.

`RawBuffer<T>()` creates a buffer without memory. It allocates nothing and can run at compile time.

`RawBuffer<T>.with_capacity(capacity)` computes `layout_of<T>(count = capacity)`.

If the layout cannot be represented for the selected target profile, `with_capacity` returns the corresponding
`MemoryLayoutError`.

When `with_capacity` returns `Result.Error`, no allocation owner is created.

If allocation fails after the layout is valid, `with_capacity` panics according to the allocation rules.

When `with_capacity` returns `Result.Ok(buffer)`, `buffer.capacity == capacity` and `buffer.initialized == 0`.

`RawBuffer<T>` owns its allocation and deallocates it when destroyed.

`RawBuffer<T>` tracks an initialized prefix of `initialized` contiguous `T` values starting at `pointer`, with
`initialized <= capacity`. Slots from `initialized` up to `capacity` are spare raw storage.

Safe buffer operations can observe, borrow, mutate, move, destroy, and initialize only according to that prefix
contract. Safe slice-producing helpers expose only the initialized prefix.

For example, a function that lends the initialized elements can state that its result reaches only them:

```bray
func initialized_elements<T>(pos buffer: &RawBuffer<T>) -> &[T]
    borrows(&buffer.pointer.address[0..buffer.initialized])
{
    ...
}
```

The entry borrows a [raw place](../expressions/path-expressions.md#raw-places), so it needs no trust. It reaches only
the initialized elements. The `owned_allocation` requirement of `RawBuffer<T>` and the `sole_ownership` requirement of
its `OwnedPointer<T>` show that those elements don't overlap `buffer.pointer.address`, `buffer.capacity` or
`buffer.initialized`, so the borrow that the result keeps covers only the elements.

`spare_pointer` exposes the beginning of the spare storage and preserves the trusted caller obligations needed to write
into that storage. It borrows the buffer mutably, because the spare storage is
[reachable](../ownership-and-borrowing/storage-and-access-paths.md#reachable-storage) from the buffer, and storage
behind a shared borrow doesn't change. The result keeps that borrow while it is used.

`set_initialized_count` is trusted because the caller must prove that the new initialized prefix truly contains
initialized `T` values and that every removed initialized value has had its destruction and finalization obligations
resolved.

Destroying a `RawBuffer<T>` destroys or finalizes initialized elements in reverse initialization order, then deallocates
the raw allocation.

Moving a `RawBuffer<T>` transfers the allocation ownership condition and the initialized-prefix contract.

The standard library uses one internal `RawBuffer<T>` reservation policy for growable contiguous storage.

When growth is required, exact reservation selects `initialized + additional` after checked addition. Amortized
reservation starts at four elements and doubles until it reaches the required length. If the next doubling would exceed
the [size limit](layout-contracts.md#size-limit), it selects the already-validated required length. A request that fits
the existing spare capacity does not allocate.

Reservation uses the recognized internal `raw_buffer_grow<T>(&mut buffer, capacity)` operation. It either extends the
allocation in place or moves the initialized prefix to a larger one as one representation range. It does not invoke
element copy behavior, constructors, finalizers, or destructors. If the memory can't be provided, it returns `false`,
and the buffer keeps its allocation and its values.

The recognized internal relocation moves the initialized prefix from one buffer to another. It requires distinct mutable
buffer owners and enough destination capacity. It transfers the initialized values as one representation range, sets the
destination initialized length, and clears the source initialized length as one semantic ownership operation. This
contract permits native bulk transfer while ensuring the old allocation cannot destroy relocated non-copy values.

Zero-sized values follow the same element-count and initialized-prefix rules even though their transferred byte count is
zero. The selected target layout supplies the alignment for non-zero bulk transfers.

Observing `buffer.pointer.address`, `buffer.capacity`, or `buffer.initialized` does not transfer ownership of the
allocation or initialized elements.

Code that builds a `RawBuffer<T>` from its fields proves its requirement, as for any type requirement.

Field construction transfers the allocation authority into the linear owner. Copying the pointer and counts cannot
reuse that authority to construct another owner.

The recognized internal `allocate_buffer<T>(capacity, bytes, align)` operation creates an empty buffer from the
validated element layout. It requires `bytes == stride_of<T>() * capacity` and `align == align_of<T>()`. A zero-capacity
buffer does not allocate. A nonzero-capacity buffer uses the selected standard-library allocator and its normal panic
contract.

The recognized internal `raw_buffer_push<T>(&mut buffer, value)` and `raw_buffer_pop<T>(&mut buffer)` operations
transfer one value and update the initialized-prefix count as one ownership operation. Push requires
`buffer.initialized < buffer.capacity`. Pop requires `buffer.initialized > 0`. The standard-library wrappers check these
bounds before invoking the internal operations. Push initializes the first spare slot. Pop transfers the last
initialized value out. Neither operation copies the value or invokes its destruction or finalization behavior.

`RawBuffer<T>` is a low-level storage owner, not a growable collection contract.

Higher-level collections can use `RawBuffer<T>` internally while exposing their own ownership, indexing, iteration, and
capacity contracts.

## Navigation

- [Language index](../index.md)
- [Targets, layout, ABI, and raw memory index](../targets-layout-abi-and-raw-memory.md)
- Previous: [Standard-library memory surface](standard-library-memory-surface.md)
- Next: [Device memory](device-memory.md)
