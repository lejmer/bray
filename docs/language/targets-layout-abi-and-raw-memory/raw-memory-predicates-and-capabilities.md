# Raw memory predicates and capabilities

The built-in trusted raw memory predicates are under `core.memory`.

```bray
trusted predicate valid_read<T>(pointer: DataPointer<T>, count: usize);

trusted predicate valid_write<T>(pointer: DataPointer<T>, count: usize);

trusted predicate initialized_as<T>(pointer: DataPointer<T>);

trusted predicate initialized_range_as<T>(pointer: DataPointer<T>, count: usize);

trusted predicate nul_terminated_read(pointer: DataPointer<u8>);

trusted predicate wide_nul_terminated_read(pointer: DataPointer<u16>);

trusted predicate aligned_for<T>(pointer: DataPointer<T>);

trusted predicate non_overlapping<T>(
    left: DataPointer<T>,
    left_count: usize,
    right: DataPointer<T>,
    right_count: usize,
);

trusted predicate owned_allocation(pointer: DataPointer<u8>, bytes: usize, align: usize);

trusted predicate cleanup_resolved<T>(pointer: DataPointer<T>, count: usize);

trusted predicate same_allocation<T>(left: DataPointer<T>, right: DataPointer<T>);

trusted predicate shared_alias_valid<T>(pointer: DataPointer<T>, count: usize);

trusted predicate exclusive_alias_valid<T>(pointer: DataPointer<T>, count: usize);

trusted predicate epoch_current<T>(pointer: DataPointer<T>, count: usize);

trusted predicate synchronized_access<T>(pointer: DataPointer<T>, count: usize);

trusted predicate movement_stable<T>(pointer: DataPointer<T>, count: usize);

trusted predicate finalization_pending<T>(pointer: DataPointer<T>, count: usize);

trusted predicate callable_address_valid<F>(pointer: FunctionPointer<F>);

trusted predicate sole_ownership<T>(pointer: DataPointer<T>);

trusted predicate shared_access<T>(pointer: DataPointer<T>);

trusted predicate shared_ownership<T>(pointer: DataPointer<T>);

trusted predicate cleanup_taken_over<T>(value: &T);

trusted predicate part_of<T, Owner>(value: &T, owner: &Owner);

trusted predicate finished<T>(value: &T);
```

`valid_read` means the range can be read as raw storage for `count` values of `T`.

`valid_write` means the range can be written as raw storage for `count` values of `T`.

`initialized_as` means the pointed-to storage contains an initialized value of type `T`.

`initialized_range_as` means the pointed-to range contains `count` initialized values of type `T`.

`nul_terminated_read` means the pointer reaches a finite, live byte sequence that is readable and initialized through
its first NUL byte. It describes storage, without granting ownership or extending the storage's lifetime. A bounded
native string measurement can expose the exact readable and initialized prefix through ordinary range conditions.

`wide_nul_terminated_read` describes the corresponding finite, live sequence of aligned, initialized `u16` code units
through its first zero code unit. Its extent is measured in code units. A native UTF-16 byte view includes two bytes
per code unit, including the terminator. It does not grant ownership or extend the storage's lifetime.

`aligned_for` means the pointer satisfies the alignment requirements of `T`.

`non_overlapping` means the two typed ranges cannot overlap.

`owned_allocation` means the caller owns the allocation described by the pointer, byte count, and alignment.

`cleanup_resolved` means that no value in the range still needs cleanup. A value needs cleanup when its end does
something, such as running a destructor or a finalizer, for itself or for one of its parts. Each such value was moved
out or destroyed in place, or trusted code has taken over its cleanup. Memory that never held a value satisfies the
condition, and so does memory that holds only values that need no cleanup.

`same_allocation` means both pointers are derived from the same allocation.

`callable_address_valid` requires `F` to be an ABI-qualified capture-free callable type and means the pointer is
non-null, denotes executable code with exactly that callable contract, uses a target-supported code-address
representation, and retains every provider dependency needed to call it.

`sole_ownership` means that only the value that holds the pointer can reach the memory or release it.

`shared_access` means that several threads can use the pointer, and that every access through it is synchronized.

`shared_ownership` means that the value that holds the pointer ends the `T` behind it, while others can still reach that
`T` with synchronized access.

`cleanup_taken_over` means that trusted code ends the value or moves it out again, because the storage that receives it
doesn't.

`part_of` means that `value` was a part of `owner`, so ending it ends that part.

`finished` means that the end of `value` can't return an error, for example because trusted code moved out everything
whose end could.

The next six predicates describe the borrow state of `count` values of `T` starting at the pointer. A [borrow of a raw
place](../expressions/path-expressions.md#raw-places) needs them. `shared_alias_valid` and `exclusive_alias_valid`
state that creating the corresponding language borrow preserves ordinary alias rules. `epoch_current` ties the storage
to its current allocation or mapping epoch. `synchronized_access` states that mutable access is covered by active
synchronization authority. `movement_stable` prevents relocation while a dependent borrow is active.
`finalization_pending` prevents access after finalization or destruction begins.

When trusted evidence shows that `valid_read`, `valid_write`, `initialized_range_as`, `cleanup_resolved`,
`device_valid_read`, `device_valid_write` or one of the six borrow state predicates holds for a pointer and a count `n`,
it also shows it:

- for the same pointer and any smaller count.
- for the pointer `i` elements later and the count `n - i`, when `i <= n`.

`initialized_range_as` with a count of at least 1 also shows `initialized_as` for the same pointer. `aligned_for<T>` for
a pointer also shows it for the pointer any number of elements later, because each element of a contiguous range of `T`
is aligned for `T`.

The count of `valid_read`, `valid_write`, `initialized_range_as` and the borrow state predicates, and the `bytes` of
`owned_allocation`, are within the [size limit](layout-contracts.md#size-limit). Trusted code that establishes one of
these conditions is responsible for this.

An `owned_allocation` condition can establish `aligned_for<T>` for pointers into the allocation when the allocation
alignment, offset, and target type alignment prove the typed pointer is aligned for `T`.

Trusted raw memory conditions are tied to the allocation, storage state, pointer value, element type, count, alignment,
capability state, and epoch they mention.

A trusted raw memory condition ends only when an operation can change the property it states:

- `initialized_as` and `initialized_range_as` end on operations that change the initialization of the storage they
  mention: moving out, unchecked initialization operations, raw writes or copies into it, layout reinterpretation,
  destruction, finalization and deallocation. A write that replaces the contents with a value of their type, such as an
  assignment to a raw place, keeps them.
- `valid_read`, `valid_write`, `aligned_for`, `owned_allocation` and `same_allocation` depend only on the allocation and
  its epoch. Deallocation, reallocation, device transfer and other operations that end the allocation or its epoch end
  them.
- `cleanup_resolved` ends when a value whose type may need cleanup is written into the range. Moving that value out
  again doesn't restore it, so trusted code states when the cleanup is resolved. It also ends with the allocation.
- Alias predicates, such as `shared_alias_valid` and `exclusive_alias_valid`, depend on borrow and capability state.
- Any other condition ends on an operation that can change the property it states.

Foreign calls and unchecked aliasing end a condition when they can affect its property.

## Capability mapping

Raw memory operations use trusted capabilities according to the operation they perform.

| Operation kind                                          | Required trusted capability |
|---------------------------------------------------------|-----------------------------|
| Raw read, write, and copy                               | `raw_memory`                |
| Manual initialization or uninitialized storage handling | `unchecked_init`            |
| Pointer and callable-address reinterpretation           | `layout_reinterpret`        |
| Manual allocation and deallocation                      | `manual_alloc`              |
| Aliasing beyond ordinary proof power                    | `unchecked_alias`           |
| Foreign memory or calls outside ordinary Bray semantics | `foreign_call`              |
| Device-owned or accelerator-owned memory                | `device_memory`             |
| Built-in target operations | `intrinsic` |

A trusted declaration must declare exactly the trusted capabilities it uses.

A standard-library wrapper over a trusted raw memory operation must preserve the same trusted caller obligations unless
it proves or establishes those obligations itself.

## Navigation

- [Language index](../index.md)
- [Targets, layout, ABI, and raw memory index](../targets-layout-abi-and-raw-memory.md)
- Previous: [Manual allocation](manual-allocation.md)
- Next: [Memory field types](memory-field-types.md)
