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

A type condition states what is true of a type. It follows from the type, and no declaration implements it.

| Condition | Meaning |
| --- | --- |
| `transferable<T>()` | A value of type `T` can move to another thread. |
| `self_contained<T>()` | A value of type `T` holds no borrow and hides nothing that could hold one. |
| `disposable<T>()` | A value of type `T` can end anywhere. Its end is synchronous and returns no error. |
| `atomic<T>()` | The target can read, write and replace a value of type `T` in one atomic step. |
| `integer<T>()` | `T` is an integer type. |

The conditions are ambient predicates that are valid in static constraint context. They have no package path and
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

What a type contains are its parts: its fields, payloads and elements, what a `box` owns, and what the
[table of basic types](../targets-layout-abi-and-raw-memory/memory-field-types.md#what-the-basic-types-contain) says.

### Transferable types

- Raw pointers and `Future<T>` are not transferable, because their type doesn't show what they reach.
- A type that states `requires(main_thread_execution())` is not transferable.
- A trait view is transferable when the trait states `transferable<Self>()`.
- Every other type is transferable when everything it contains is. A borrow is transferable when its target is.

Threads can also share a value of a transferable type.

### Self-contained types

- Borrows, raw pointers, `Future<T>` and `Task<T>` are not self-contained. The type of the last three doesn't show every
  borrow that they can hold.
- A trait view is self-contained when the trait states `self_contained<Self>()`.
- A type that ends content which others can reach too is not self-contained when that content can hold a trait view,
  because the view could hide another owner of the same content.
- Every other type is self-contained when everything it contains is.

### Disposable types

- A type with a finalizer that is async or returns `Result` is not disposable, unless the finalizer's graceful step is
  discharged for every value of the type, as
  [finalization](../lifecycle/finalization.md#completion-through-ordinary-operations) describes.
- `Future<T>` and `Task<T>` are not disposable, because someone has to finish them.
- A `box` of a trait view is disposable. Forming one requires the type of the stored value to be disposable.
- Every other type is disposable when everything it ends is. Borrows and raw pointers end nothing.

### Atomic types

- `bool`, integers, raw pointers and function pointers are atomic when the target has atomic operations for their size.
- A transparent structure is atomic when its field is.
- Another structure is atomic when it is plain storage and the target has atomic operations for its size.
- No other type is atomic.

### Integer types

The [signed, unsigned and machine-sized integer types](../types/scalar-types.md) satisfy `integer<T>()`. A structure
around an integer doesn't. The condition gives generic code no operators, because those come from traits.

## Navigation

- [Language index](../index.md)
- [Contracts and trust index](../contracts-and-trust.md)
- Previous: [Predicates and predicate expressions](predicates-and-predicate-expressions.md)
- Next: [Predicate-expression callable calls](predicate-expression-callable-calls.md)
