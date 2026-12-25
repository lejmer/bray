# Generic functions

Syntax follows the [generic parameters grammar](../syntax-grammar.md#generic-parameters).

Generic functions are parameterized by type parameters, const parameters, or both.

The generic parameter list is written after the function name and before the function parameter list.

```bray
func identity<T>(pos value: T) -> T
{
    return value;
}

func element_count<T, const N: usize>(pos items: &[T; N]) -> usize
{
    return N;
}
```

Bare generic parameter names declare type parameters.

Const parameters are declared with `const NAME: Type`.

Generic function parameter lists can contain type parameters, const parameters, or both.

Capability requirements and caller-visible effects are represented by the ordinary callable surface and contract
clauses.

A call can write its generic arguments, in the order of the generic parameters.

```bray
let value = identity<i64>(10);
let count = element_count<u8, 4>(&bytes);
```

## Generic arguments that a call leaves out

A call can leave out generic arguments that its ordinary arguments decide. It can also write the first ones and leave
out the rest.

```bray
func parsed<Value, Source>(pos source: Source) -> Value?
{
    ...
}

let same_count = element_count(&bytes);
let port = parsed<u16>(text);
```

The type of an ordinary argument is compared with the type of its parameter. Where the parameter type names a generic
parameter, the argument type decides it. A value of type `T` for a parameter of type `T?` decides `T`.

- The first argument that decides a generic parameter settles it. Every other argument must then
  [match its parameter type](../expressions/arguments.md#argument-type-matching).
- A numeric literal decides a generic parameter only when no other argument does. It then has its
  [default type](../expressions/literal-expressions.md#literal-defaults).
- An argument of type `never` also decides a generic parameter only when no other argument does.
- `none` and default values decide nothing.

The type that the surrounding code expects, the result type and the constraints of the function decide nothing either. A
call that leaves out a generic argument is rejected when its ordinary arguments don't decide it.

```bray
func empty<T>() -> T?
{
    return none;
}

let first = empty<i32>();
let second: i32? = empty(); // Rejected: no argument decides T.
```

The same rules apply to methods and to each arm of an overload.

## Constraints

A generic function body is checked against its declared constraints.

Generic function constraints are written with `with(...)` clauses.

`with(...)` clauses contain static predicate expressions.

Generic code can use the operations, ownership behavior, effects, capabilities, and contracts guaranteed by its
constraints.

Generic instantiation must satisfy the generic function's full callable contract.

## Navigation

- [Language index](../index.md)
- [Callables index](../callables.md)
- Previous: [Function overloading](function-overloading.md)
- Next: [Contract clauses on functions](contract-clauses-on-functions.md)
