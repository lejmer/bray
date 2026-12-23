# Binding patterns

## Discard pattern

The discard pattern matches the subject and introduces no binding.

```bray
_
```

The discard pattern is irrefutable.

It is used to match a value or part of a value without naming it.

## Mutable binding pattern

A mutable owned binding pattern uses `mut` before the binding name.

```bray
mut value
```

`mut value` introduces a mutable owned local binding when the pattern operation produces an owned value.

The `mut` applies to the binding introduced by the pattern. It does not change the mutability of the original subject.

The pattern operation determines whether the binding receives an owned value, a copy, or an access path.

A binding that receives an access path also needs `mut` before the matched part can change through it. The subject and
each field on the way to the matched part must permit the change too:

```bray
match pair
{
    case (mut count, name)
    {
        count += 1;
    }
}
```

This changes the first element of `pair`, which must be mutable. An assignment to `name` is rejected. A binding without
`mut` that holds a `&mut T` still permits changes to the `T` behind it.

## Pattern bindings

A pattern binding names a value or access path. The [pattern operation mode](pattern-operation-modes.md) determines
which kind the binding receives.

For example, a binding pattern can introduce:

```text
an owned value,
a copied value,
a shared borrowed access path,
a mutable borrowed access path,
or an observed access path.
```

Every pattern binding has a type, lifetime, capability set, initialization state, and ownership state. Its scope is the
region introduced by the construct that applied the pattern.

## Navigation

- [Language index](../index.md)
- [Patterns index](../patterns.md)
- Previous: [Pattern resolution](pattern-resolution.md)
- Next: [Literal patterns](literal-patterns.md)
