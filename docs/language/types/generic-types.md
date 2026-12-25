# Generic types

A type declaration can be generic.

```bray
struct Pair<TLeft, TRight>
{
    left: TLeft;
    right: TRight;
}
```

A generic type declaration is parameterized by declared generic parameters.

The generic parameter list is written after the type name.

Bray has two generic parameter kinds:

- **type parameters:** declared by a bare generic parameter name,
- **const parameters:** declared with `const NAME: Type`.

All explicit generic parameter lists use this parameter-kind set.

```bray
struct Pair<TLeft, TRight>
{
    left: TLeft;
    right: TRight;
}

struct FixedBuffer<T, const N: usize>
{
    items: [T; N];
}
```

A type parameter denotes a type.

A const parameter denotes a compile-time value of its declared type.

Const parameters have no runtime storage, cannot be borrowed, cannot be moved, and cannot be assigned.

Const parameters can be used in type-form arguments and static predicate expressions where their declared type is valid.

Capabilities, effects, lifetimes, and storage policies are not generic parameter kinds.

A storage policy is supplied as an ordinary type parameter when a declaration needs to abstract over storage.

The body of a generic type declaration is checked against its declared parameters and constraints.

A concrete instantiation supplies arguments for the generic parameters.

```bray
Pair<i32, r64>
FixedBuffer<u8, 32>
```

Generic arguments are supplied explicitly and in parameter order.

A type parameter argument must be a type expression.

A const parameter argument must be a compile-time constant expression that satisfies
[value type acceptance](../expressions/expression-context.md#value-type-acceptance) for the const parameter's declared
type.

Generic arguments are not inferred from expected type, field initializers, result type, constraints, or surrounding
expression context.

A `with(...)` clause constrains declared generic parameters.

A `with(...)` clause does not introduce generic parameters.

A generic declaration body is checked once against the operations, type relationships, const conditions, ownership
behavior, capabilities, effects, and contracts established by its declared parameters and `with(...)` constraints.

A concrete instantiation is valid only when every supplied generic argument has the required kind and every `with(...)`
constraint is satisfied.

## Generic argument matching and variance

Bray does not have source-level variance annotations.

Generic type parameters are invariant.

Generic const parameters match by exact compile-time value and declared const parameter type.

Closed const arguments use stable typed value identity. Integer arguments compare by their exact value in the declared
type. Real and complex arguments compare by their exact selected runtime-format bits. Strings and aggregate arguments
compare by exact typed content recursively.

An open generic context can use const parameters and checked constant expressions whose concrete values depend on a
later substitution. Open const arguments retain their checked operation structure after closed subexpressions are
evaluated. The language does not assume arbitrary algebraic rewrites when deciding whether two open arguments are the
same.

A static constraint can prove two otherwise distinct open const arguments equal for an operation in that constraint
context. Such a proof does not globally identify the two open type expressions outside the context. After concrete
substitution, exact closed values determine type identity.

Two concrete generic instantiations are the same type only when they use the same generic declaration, the same ordered
generic arguments and the same implementations for the trait constraints of the declaration. Two open instantiations
have the same global stable identity when their ordered open argument terms are stable matches. A contextual proof of
equality does not change that global identity.

```bray
Pair<i32, string>
Pair<i32, string> // same type
Pair<string, i32> // different type
```

The implementation that satisfies a trait constraint can differ between packages, because each package has its own
[coherence domain](implementations.md#trait-coherence). A package that writes `Set<Key>` means the implementation of
`Key(Hashable)` that participates in its own coherence domain. A value from another package keeps the type that the other
package gave it. Its members, finalizer and destructor use the implementation of that type, also where the using package
can't name the implementation or the trait.

```bray
struct Set<T>
    with(T: Hashable)
{
    ...
}
```

If the two packages use different implementations of `Key(Hashable)`, their types `Set<Key>` are different types. A set
that was filled with one hash function can therefore never be searched with another.

One generic instantiation is never coerced to another by covariance, contravariance, or structural similarity.

Callable parameter and result types do not use variance to select assignment or overload compatibility. Callable
assignment instead checks [callable-contract
preservation](../callables/callable-types-and-values.md#callable-contract-conversion).

User-declared generic types have no variance. A borrow ends at its last use, because it is
[active](../ownership-and-borrowing/borrow-rules.md) only until then. A callable value converts to a callable type whose
result dependencies and write set cover its own, under
[callable-contract conversion](../callables/callable-types-and-values.md#callable-contract-conversion). Built-in type
forms can also define narrow weakening rules required by their own contracts. None of these rules creates variance for
user-declared generic types.

An unused generic parameter remains part of the declared type identity.

An unused type parameter does not create storage, ownership, destruction, finalization, copy, lifetime, or capability
obligations by itself.

An unused const parameter does not create runtime storage by itself.

Unused generic parameters can still appear in static constraints, associated behavior, implementation selection, and
public API identity.

## Navigation

- [Language index](../index.md)
- [Types index](../types.md)
- Previous: [Type declarations](type-declarations.md)
- Next: [Copy contracts](copy-contracts.md)
