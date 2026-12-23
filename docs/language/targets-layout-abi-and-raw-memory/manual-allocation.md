# Manual allocation

The built-in manual allocation declarations are under `core.memory`.

```bray
using core.memory;

trusted func allocate(bytes: usize, align: usize) -> DataPointer<u8>
    ensures(
        trusted core.memory.owned_allocation(pointer = result, bytes = bytes, align = align),
        trusted core.memory.valid_write(pointer = result, count = bytes),
        trusted core.memory.cleanup_resolved(pointer = result, count = bytes),
    )
    uses(manual_alloc);

trusted func deallocate(pos pointer: DataPointer<u8>, bytes: usize, align: usize) -> unit
    requires(
        trusted core.memory.owned_allocation(pointer = pointer, bytes = bytes, align = align),
        trusted core.memory.cleanup_resolved(pointer = pointer, count = bytes),
    )
    executes(total)
    uses(manual_alloc);
```

`allocate` returns raw byte-addressed storage.

`allocate` does not initialize typed values in the returned storage.

On normal completion, `allocate` creates a distinct raw allocation described by the produced `owned_allocation`
condition and writable by the produced `valid_write` condition. It holds no value yet, so `cleanup_resolved` holds for
it.

If `allocate` cannot create an allocation satisfying its contract, it panics.

An allocation larger than the [size limit](layout-contracts.md#size-limit) is one that `allocate` cannot create.

An allocation failure panic is an ordinary panic and can be caught by `catch`.

`allocate` must not return a null pointer or any other sentinel value to report allocation failure.

`deallocate` releases the allocation represented by its trusted ownership condition.

Memory that still holds a value that needs cleanup can't be freed. `deallocate` requires `cleanup_resolved` for the
whole allocation. Trusted code first moves such a value out, destroys it in place, or takes over its cleanup, and then
states `cleanup_resolved`. Memory that never held such a value can be freed without a statement.

Before deallocation, the caller must also satisfy all aliasing and borrowing obligations for values stored in that
allocation.

In particular, `deallocate` must not end storage that an active shared borrow reaches.

After deallocation, trusted guarantees that depend on the allocation are invalidated.

Raw pointers into a deallocated allocation can still exist as raw pointer values, but they carry no valid access
conditions.

## Navigation

- [Language index](../index.md)
- [Targets, layout, ABI, and raw memory index](../targets-layout-abi-and-raw-memory.md)
- Previous: [Raw memory access and copying](raw-memory-access-and-copying.md)
- Next: [Raw memory predicates and capabilities](raw-memory-predicates-and-capabilities.md)
