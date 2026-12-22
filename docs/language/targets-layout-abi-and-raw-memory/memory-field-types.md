# Memory field types

A raw pointer says nothing about who owns the memory or who can reach it. The types on this page say it. A type with
such a field can therefore be [transferable and
self-contained](../contracts-and-trust/static-constraints.md#type-conditions), which a type with a raw pointer can't.

```bray
using core.memory;

struct OwnedPointer<T>
    requires(trusted core.memory.sole_ownership<T>(pointer = self.address))
{
    address: DataPointer<T>;
}

@copy
@layout(transparent)
struct SharedPointer<T>
    requires(trusted core.memory.shared_access<T>(pointer = self.address))
{
    address: DataPointer<T>;
}

struct SharedOwner<T>
    requires(trusted core.memory.shared_ownership<T>(pointer = self.address))
{
    address: DataPointer<T>;
}

struct Guarded<T> {}

const func guarded<T>(pos value: T) -> Guarded<T>
    executes(pure, total);

func guarded_address<T>(pos storage: &Guarded<T>) -> DataPointer<T>
    executes(pure, total);
```

The [trusted predicates](raw-memory-predicates-and-capabilities.md) in these requirements are the responsibility of the
trusted code that creates the value.

- `OwnedPointer<T>` is the address of memory that the value owns alone.
- `SharedPointer<T>` is the address of memory that several threads can access. The value doesn't own the values stored
  there.
- `SharedOwner<T>` is the address of a `T` that the value owns, while other values can still reach it and put values
  into it.
- `Guarded<T>` is protected storage inside a value. It contains an initialized `T` that can change behind a shared
  borrow.

The pointer types don't end what they point to. The type that contains one releases the memory in its own lifecycle
declarations.

The pointer types are ordinary structs, not indirections, so [`.*`](../expressions/path-expressions.md#target-paths)
doesn't apply to them. For `pointer: OwnedPointer<T>`, the target is the raw place `pointer.address.*`.

A null address satisfies the requirement of each pointer type.

`SharedPointer<T>` has the layout of its address, so an
[`Atomic`](../async-and-concurrency/atomic-operation-contracts.md) can hold one, for example as a link that threads
change atomically.

## What the basic types contain

The fields of some basic types don't say what a value contains. This table does, and rules about types use its answers.

| Type | Contains | Ends it | Others can reach it too | Can change behind a shared borrow |
| --- | --- | --- | --- | --- |
| `OwnedPointer<T>` | `T` | yes | no | no |
| `SharedPointer<T>` | `T` | no | yes | no |
| `SharedOwner<T>` | `T` | yes | yes | no |
| `Guarded<T>`, `Atomic<T>` | `T` | yes | no | yes |
| `Uninit<T>` | `T` | yes | no | no |
| `Task<T>` | `T` | yes | yes | yes, its own run stores the result |

Every other type gets its answers from its fields. A list with an `OwnedPointer<T>` field contains a `T` and ends it.

**Open storage** is storage inside a value that can change behind a shared borrow. Only `Guarded<T>` and `Atomic<T>`
have it.

## Guarded storage

`guarded` stores a value, and `guarded_address` returns its address. Access through the address is a raw memory
operation, so the trusted code that performs it decides who has access at a time. The content ends with the
`Guarded<T>`.

A function value or a trait view in the content can lead back to the same `Guarded<T>`, so calling it can go on forever.
Trusted code that hands out content of type `T` therefore needs at least one step that doesn't promise `total`, such as
taking a lock, unless `T` holds no `total` function value or trait view with a `total` method.

Code that hands out a borrow of the content keeps the kind of access in its type. A guard that gives mutable access
holds a `&mut T`, and a guard that gives shared access holds a `&T`.

## Example

A container owns its memory, so it uses `OwnedPointer<T>`. It is transferable when its elements are:

```bray
using core.memory;

struct Buffer<T>
{
    pointer: core.memory.OwnedPointer<T>;
    capacity: usize;
}
```

## Navigation

- [Language index](../index.md)
- [Targets, layout, ABI, and raw memory index](../targets-layout-abi-and-raw-memory.md)
- Previous: [Raw memory predicates and capabilities](raw-memory-predicates-and-capabilities.md)
- Next: [Uninitialized storage and anchored borrows](uninitialized-storage-and-anchored-borrows.md)
