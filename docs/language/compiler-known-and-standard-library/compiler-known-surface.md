# Compiler-known surface

The compiler-known surface consists of:

- the built-in scalar type names `bool`, `char`, `unit`, and `never`, together with the integer, real, complex, and
  machine-sized integer type families defined by the scalar-type rules,
- the compiler-known text type `string`,
- the compiler-known half-open integer range type `Range<T>`,
- the compiler-known raw pointer type `DataPointer<T>` and `FunctionPointer<F>`,
- the compiler-known device pointer type `DevicePointer<T>` and protected storage type `Uninit<T>`,
- the compiler-known ordering policy type `MemoryOrder`,
- the structural tuple, fixed-size array, incomplete-extent array, slice, nullable, borrow, trait-view,
  owned-indirection, and callable type forms,
- the compiler-provided `length()` and `is_empty()` members on fixed-size arrays and slices,
- the compiler-provided `is_present()` and `is_absent()` members on nullable types,
- the compiler-known `Heap` storage-policy type used by default-storage owned indirection,
- compiler-known async and run-boundary types `Future<T>`, `Task<T>`, `RunResult<T>`, and `PanicReport`,
- the compiler-known result and conversion types `Result<T, E>` and `ConversionError`,
- compiler-known execution-context predicates `main_thread_execution()` and `same_thread_execution()`,
- compiler-known type conditions `transferable<T>()`, `self_contained<T>()`, and `disposable<T>()`,
- compiler-known storage predicates `same(a, b)` and `isolated(storage = x, from = y)`,
- compiler-known raw memory declarations and trusted predicates under `core.memory`,
- compiler-known memory field types `OwnedPointer<T>`, `SharedPointer<T>`, `SharedOwner<T>`, and `Guarded<T>` under
  `core.memory`,
- target-conditional atomic storage and operations under `core.atomic`,
- target-control operations and trusted predicates under `core.target`,
- compiler-known target properties under the ambient `target` path,
- the compiler-known type-form support trait `Storage<T>`,
- the compiler-known iteration traits `Iterable`, `Iterator`, and `FiniteIterator`,
- the compiler-known boolean folds `all(values)` and `any(values)`,
- the compiler-known conversion traits `ConvertTo<Target>` and `CheckedConvertTo<Target>`,
- compiler-known indexing traits `ElementIndex<Selector>`, `MutableElementIndex<Selector>`, `SliceIndex<Bound>`, and
  `MutableSliceIndex<Bound>`,
- the compiler-known `Copyable` contract used by static constraints,
- the compiler-known `RangeElement` marker implemented only by target-available integer scalar types,
- the compiler-known operator traits defined by the type rules, including `Add<Rhs>`, `Equatable<Rhs>`, and
  `Comparable<Rhs>`,
- the compiler-known `Ordering` result used by relational comparison,
- the compiler-known literals and special values `true`, `false`, `unit`, and `none`.

`Heap` is an ambient compiler-known struct declaration with the stable compiler-known declaration key `Heap`.
Default-storage owned indirection refers to that exact declaration identity, not to a source declaration that happens to
use the same spelling.

Each compiler-known entity is governed by the owning rules for that entity.

Some compiler-known entities have target availability rules.

When a compiler-known entity is target-unavailable, source that uses it is rejected before code generation.

## Navigation

- [Language index](../index.md)
- [Compiler-known and standard library index](../compiler-known-and-standard-library.md)
- Previous: [Target-conditional declarations](target-conditional-declarations.md)
- Next: [Compiler-known trait implementations](compiler-known-trait-implementations.md)
