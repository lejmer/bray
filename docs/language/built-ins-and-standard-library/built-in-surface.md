# Built-in surface

The built-in surface consists of:

- the built-in scalar type names `bool`, `char`, `unit`, and `never`, together with the integer, real, complex, and
  machine-sized integer type families defined by the scalar-type rules,
- the built-in text type `string`,
- the built-in half-open integer range type `Range<T>`,
- the built-in raw pointer type `DataPointer<T>` and `FunctionPointer<F>`,
- the built-in device pointer type `DevicePointer<T>` and protected storage type `Uninit<T>`,
- the built-in ordering policy type `MemoryOrder`,
- the structural tuple, fixed-size array, incomplete-extent array, slice, nullable, borrow, trait-view,
  owned-indirection, and callable type forms,
- the built-in `length()` and `is_empty()` members on fixed-size arrays and slices,
- the built-in `is_present()` and `is_absent()` members on nullable types,
- the built-in `Heap` storage-policy type used by default-storage owned indirection,
- built-in async and run-boundary types `Future<T>`, `Task<T>`, `RunResult<T>`, and `PanicReport`,
- the built-in result and conversion types `Result<T, E>` and `ConversionError`,
- built-in execution-context predicates `main_thread_execution()` and `same_thread_execution()`,
- built-in type conditions `transferable<T>()`, `self_contained<T>()`, `disposable<T>()`, `atomic<T>()`, and
  `integer<T>()`,
- built-in storage predicates `same(a, b)` and `isolated(storage = x, from = y)`,
- built-in raw memory declarations and trusted predicates under `core.memory`,
- built-in memory field types `OwnedPointer<T>`, `SharedPointer<T>`, `SharedOwner<T>`, and `Guarded<T>` under
  `core.memory`,
- target-conditional atomic storage and operations under `core.atomic`,
- target-control operations and trusted predicates under `core.target`,
- built-in target properties under the ambient `target` path,
- the built-in type-form support trait `Storage<T>`,
- the built-in iteration traits `Iterable`, `Iterator`, and `FiniteIterator`, and the built-in refinements
  `IndependentIterator` and `CountedIterator`,
- the built-in boolean folds `all(values)` and `any(values)`,
- the built-in conversion traits `ConvertTo<Target>` and `CheckedConvertTo<Target>`,
- built-in indexing traits `ElementIndex<Selector>`, `MutableElementIndex<Selector>`, `SliceIndex<Bound>`, and
  `MutableSliceIndex<Bound>`,
- the built-in `Copyable` contract used by static constraints,
- the built-in `RangeElement` marker implemented only by target-available integer scalar types,
- the built-in operator traits defined by the type rules, including `Add<Rhs>`, `Equatable<Rhs>`, and `Comparable<Rhs>`,
  and the built-in refinement `TotalOrder<Rhs>`,
- the built-in `Ordering` result used by relational comparison, with its methods `reverse` and `then`,
- the [built-in implementations](built-in-trait-implementations.md#built-in-implementations) of `Equatable` and
  `Comparable` for scalar types, `string`, and type forms, of the arithmetic operator traits for numeric types, and of
  `CheckedConvertTo` between integer types,
- the built-in literals and special values `true`, `false`, `unit`, and `none`.

`Heap` is an ambient built-in struct declaration with the stable built-in declaration key `Heap`. Default-storage owned
indirection refers to that exact declaration identity, not to a source declaration that happens to use the same
spelling.

Each built-in entity is governed by the owning rules for that entity.

Some built-in entities have target availability rules.

When a built-in entity is target-unavailable, source that uses it is rejected.

## Navigation

- [Language index](../index.md)
- [Built-in and standard library index](../built-ins-and-standard-library.md)
- Previous: [Target-conditional declarations](target-conditional-declarations.md)
- Next: [Built-in trait implementations](built-in-trait-implementations.md)
