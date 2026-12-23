# Construction

Constructors create fully initialized values of `Self`.

Constructor bodies have no `self` binding.

A constructor's successful result is a fully initialized `Self` value or a `Result.Ok` carrying a fully initialized
`Self` value, according to its declared result type. The body returns that result under the ordinary
[callable result rules](../callables/callable-results-and-bodies.md).

The constructed `Self` value can come from:

- a construction expression,
- another constructor call,
- another expression whose result type is `Self`.

Constructor failure produces no constructed `Self`. A recoverable failure returns `Result.Error(error)`, preserving
the error payload. Panic, cancellation, and other non-returning exits produce no ordinary constructor result.

Values, temporaries, and partially initialized storage created before such an exit are resolved by ordinary ownership,
destruction, and finalization rules.

A successfully constructed value carries:

- lifecycle obligations declared by the type,
- lifecycle obligations of initialized represented parts,
- lifecycle obligations produced by defaults,
- lifecycle obligations produced by constructor body expressions.

Defaults used during construction are evaluated before the value becomes fully initialized.

Initialization performed by construction is initialization, not ordinary mutation.

A value being constructed has no stable observable identity until construction is complete.

Field and payload mutability controls post-initialization mutation.

It does not restrict initialization of represented parts during construction.

A constructor can be declared with the `const` modifier. It then follows the rules of
[const functions](../callables/const-functions.md), and a call to it is valid wherever a call to a const function with
the same contract and result is valid.

```bray
struct Pool
{
    connections: usize;

    const construct(connections: usize = 100) -> Self
    {
        return { connections = connections };
    }
}

static POOL: Pool = Pool();
```

A **const construction** creates a value in constant-evaluation context. It is one of:

- a construction expression whose parts, including the defaults it uses, are constant expressions,
- a call to a `const` constructor or another `const` callable that returns the value.

Constructors can be trusted when they use trusted implementation capabilities or expose trusted caller obligations.

Trusted constructor behavior follows [trusted implementation
capabilities](../contracts-and-trust/trusted-implementation-capabilities.md) and [trusted caller
obligations](../contracts-and-trust/trusted-caller-obligations.md).

## Navigation

- [Language index](../index.md)
- [Lifecycle index](../lifecycle.md)
- Previous: [Lifecycle ordering](lifecycle-ordering.md)
- Next: [Finalization](finalization.md)
