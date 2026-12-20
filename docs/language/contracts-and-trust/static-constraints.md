# Static constraints

A `with(...)` clause is a comma-separated list of static predicate expressions.

```bray
func first_token<I>(pos iter: I) -> Token?
    with(
        I: Iterable,
        I(Iterable).Element == Token,
    )
{
    ...
}
```

Static predicate expressions are checked in static constraint context.

They are compile-time conditions.

They do not read runtime storage, execute runtime code, allocate, mutate, move, borrow, perform I/O, dispatch
dynamically, or establish trusted runtime conditions.

Allowed in static predicate expressions:

- references to generic parameters,
- type expressions,
- trait applications and [trait refinements](../types/traits.md#trait-refinements),
- type-valued member references,
- compile-time constants and constant generic values,
- boolean operators,
- equality and comparison operators whose operands are valid in static constraint context,
- calls to predicates, functions, and methods that are valid in static constraint context.

A predicate, function, or method is valid in static constraint context only when its parameters, body, selected callable
contract, and result are valid in static constraint context.

Static constraint conditions become available while checking the constrained declaration body, its signature, and its
contract clauses.

They do not become runtime conditions unless a separate value predicate or contract clause establishes a runtime
condition.

A type-valued member reference in static constraint context is valid only when the exact implementation subject and
exact trait application are established by the same constraint set or by an enclosing constraint context.

This is rejected because the selected `Iterable` application is not established:

```bray
func first_token<I>(pos iter: I) -> Token?
    with(
        I(Iterable).Element == Token,
    )
{
    ...
}
```

Type equality does not select an implementation, create a trait satisfaction condition, or choose an arm from an
implementation overload family.

Result type and expected type do not infer missing static constraints.

## Type conditions

A type condition states what is true of a type. It follows from the parts of the type, and no declaration implements it.

| Condition | Meaning |
| --- | --- |
| `transferable<T>()` | A value of type `T` can move to another thread. |
| `self_contained<T>()` | A value of type `T` holds no borrow and hides nothing that could hold one. |
| `disposable<T>()` | A value of type `T` can end anywhere. Its end is synchronous and returns no error. |

The three conditions are ambient predicates that are valid in static constraint context. They have no package path and
need no `using`.

In a generic declaration, a condition about a type parameter holds only when a `with(...)` clause states it or when it
follows from a stated one.

```bray
func start<State, T>(pos entry: Entry<State, T>, pos state: State) -> Result<Thread<T>, ThreadError>
    with(transferable<State>(), self_contained<State>(), transferable<T>());
```

A `with(...)` clause of a `struct` or `union` can state a type condition about `Self`. It is checked against the parts
of the type. A `with(...)` clause of a trait can also state one. Every type that implements the trait must then satisfy
it, and it holds for views of the trait.

```bray
struct Order
    with(transferable<Self>())
{
    id: u64;
    lines: std.collection.List<Line>;
}

trait Job
    with(transferable<Self>())
{
    consume func run();
}
```

Type conditions don't select an arm of an implementation overload family.

A type that contains itself satisfies a condition unless one of its other parts prevents it.

### Transferable types

Threads can share a value of type `T` when `&T` is transferable.

- Scalar types, `string`, `PanicReport` and callable values are transferable, and so are shared borrows of them.
- `&mut T` is transferable when `T` is. A shared borrow of `&mut T` or of `&T` is transferable when `&T` is.
- `Atomic<T>` and [`Guarded<T>`](../targets-layout-abi-and-raw-memory/memory-field-types.md) are transferable when `T`
  is, and so are shared borrows of them.
- `OwnedPointer<T>` and `Uninit<T>` are transferable when `T` is. Shared borrows of them are transferable when `&T` is.
- `SharedPointer<T>` and `SharedOwner<T>` are transferable when both `T` and `&T` are, and so are shared borrows of
  them.
- `Task<T>` is transferable when `T` is, and a shared borrow of it when `&T` is.
- `Future<T>` is not transferable, because its type doesn't show what it holds.
- Raw pointers are not transferable.
- A trait view is transferable when the trait states `transferable<Self>()`. A shared borrow of it is transferable when
  the trait states `transferable<&Self>()`.
- A type that states `requires(main_thread_execution())` is not transferable, and neither is a shared borrow of it.
- Every other product, union, tuple, array, slice, nullable or `box` type is transferable when all its parts are. A
  shared borrow of it is transferable when shared borrows of all its parts are.

### Self-contained types

- Borrow types and raw pointers are not self-contained.
- `Future<T>` and `Task<T>` are not self-contained, because they can hold borrows that their type doesn't show.
- A trait view is self-contained when the trait states `self_contained<Self>()`.
- `SharedOwner<T>` is self-contained when `T` is and no part of `T` is a trait view.
- Every other type is self-contained when all its parts are. The parts of `OwnedPointer<T>` and `SharedPointer<T>`
  include `T`.

### Disposable types

- A type with a finalizer that is async or returns `Result` is not disposable, unless the finalizer's graceful step is
  discharged for every value of the type, as
  [finalization](../lifecycle/finalization.md#completion-through-ordinary-operations) describes.
- `Future<T>` and `Task<T>` are not disposable.
- A `box` of a trait view is disposable. Forming one requires the type of the stored value to be disposable.
- `OwnedPointer<T>`, `SharedOwner<T>`, `Guarded<T>` and `Uninit<T>` are disposable when `T` is, because the value that
  holds one ends what it holds.
- Every other type is disposable when all its parts are. Borrows, raw pointers and `SharedPointer<T>` have no parts for
  this rule, because they don't end what they reach.

## Navigation

- [Language index](../index.md)
- [Contracts and trust index](../contracts-and-trust.md)
- Previous: [Predicates and predicate expressions](predicates-and-predicate-expressions.md)
- Next: [Predicate-expression callable calls](predicate-expression-callable-calls.md)
