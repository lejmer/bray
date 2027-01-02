# Const functions

A function can be declared with the `const` modifier:

```bray
const func max(pos a: i32, pos b: i32) -> i32
{
    if a >= b
    {
        return a;
    }

    return b;
}
```

`const func` means the callable body and the defaults of its parameters are valid in constant-evaluation context.

A [constructor](../lifecycle/construction.md) can be `const` with the same meaning. The rules for const functions in
this chapter apply to it.

A const function is valid in constant expressions, predicate expressions, contract expressions, and static constraint
contexts when its arguments are valid in that context and its ordinary callable contract is satisfied.

A const function must be confined, deterministic, total for valid inputs, observational, and allocation-free.

[Integer arithmetic](../expressions/unary-and-binary-expressions.md#integer-arithmetic) in a const function is total too.
Each result has to fit its type for every input that the contract admits. A result that depends on the number of steps of
a loop has no such bound, so a const function that adds up in a loop says what happens beyond the limits of the type:

```bray
const func total_weight(pos weights: &[u32]) -> u32
{
    let mut total: u32 = 0;

    for weight in weights.*
    {
        total = total.saturating_add(weight.*);
    }

    return total;
}
```

A const function can create an owner that requires
[cleanup capacity](../async-and-concurrency/async-representation-and-storage.md#cleanup-capacity) only when every path
that creates the owner returns it as the result or as part of the result. In a static initializer, the static owner
supplies the capacity, and the initializer must make the created owner part of the static's value. In ordinary
execution, the call secures the capacity where it creates the owner. In every other constant-evaluation context, a call
that creates such an owner is rejected.

A const function can compute with its supplied values and mutate storage confined to its own computation, subject to
the [purity rules](../contracts-and-trust/execution-guarantees.md#pure-execution). A local reference does not establish
that its referent is local. The proof includes selected calls, cleanup and every completion path.

A const function can also change the storage its [write set](effects-and-capabilities.md#write-sets) names. Every entry
of a `writes(...)` clause on a const function must be rooted in a parameter or the receiver. A const declaration whose
clause names a static, `static` or `external` is rejected. Without a clause, the write set follows the [default for
const functions](effects-and-capabilities.md#write-sets), which leaves out statics and `external`. A call to a const
function in a constant, predicate, contract or static constraint context is valid only when its write set, at the call,
reaches only storage that belongs exclusively to the evaluating computation. A cursor method such as `const mut func
next()` is valid on a cursor the computation owns.

A const function cannot change storage outside its write set, read changing ambient state, perform I/O, start tasks,
await, suspend, catch or raise panics as runtime behavior, use effectful runtime dynamic dispatch, or depend on
runtime identity.

The body of a const function is checked in constant-evaluation context. So are the defaults of its parameters.

Every reachable result-producing path must use only expressions, operations, and calls valid in constant-evaluation
context.

Callable declarations and lambda expressions invoked in constant expressions, predicate expressions, contract
expressions, or static constraints must expose an explicit `const` contract. This applies to direct calls and calls
through callable values, aliases, selected implementations, and compiled interfaces.

Ordinary runtime functions can call const functions with runtime arguments without being declared `const`.
A callable's body availability, visibility, or `pure` and `total` guarantees do not supply a const contract.

When a declaration is exported or otherwise used through compiled interface metadata, const-context callers can depend
on that declaration only when its interface exposes `const`.

[Built-in declarations](../built-ins-and-standard-library/built-in-declarations.md) and [recognized standard-library
declarations](../built-ins-and-standard-library/standard-library-recognition.md) can be `const` when their
language-defined declaration contract marks them as `const`.

`const` composes with ordinary function modifiers only where the combined contract is valid.

`trusted const func` is valid only when the trusted capability use is itself permitted by constant-evaluation and trust
rules.

`async const func` is rejected.

Async evaluation implies suspension or runtime execution machinery, which is not valid in constant-evaluation context.

`const` is part of a callable's caller-visible contract.

Changing whether a public function or constructor exposes `const` is a public API change.

A const function's body is part of its declaration. Callers can reason with what the body establishes, as the
[call rule](../contracts-and-trust/contract-reasoning.md#required-evidence-and-proof-limits) describes, so changing the
body of a public const function is a public API change too.

## Navigation

- [Language index](../index.md)
- [Callables index](../callables.md)
- Previous: [Callable ABI and FFI](callable-abi-and-ffi.md)
- Next: [Callable results and bodies](callable-results-and-bodies.md)
