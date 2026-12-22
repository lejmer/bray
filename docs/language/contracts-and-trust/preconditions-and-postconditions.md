# Preconditions and postconditions

An ordinary requirement is a predicate expression in a `requires(...)` clause.

```bray
requires(
    length <= capacity,
)
```

Ordinary requirements are checked in value predicate context.

They must be pure, deterministic, total, terminating, and observational.

Calls inside ordinary requirements must resolve to predicates, built-in predicate-valid operations, or const callables
valid in predicate-expression context.

An ordinary requirement must hold at each call. The caller establishes it through
[contract reasoning](contract-reasoning.md) from the conditions available at the call. A call whose ordinary
requirement isn't established is rejected. Only an [asserted requirement](#asserted-conditions) is checked at
runtime.

A declaration states postconditions in `ensures(...)`.

```bray
func clamp(pos value: i32, min: i32, max: i32) -> i32
    requires(
        min <= max,
    )
    ensures(
        result >= min,
        result <= max,
    )
{
    ...
}
```

[Contract reasoning](contract-reasoning.md) defines condition availability after normal completion.
[Contract and borrow validity](../ownership-and-borrowing/contract-and-borrow-validity.md) defines when those conditions
remain usable.

Postconditions are not available on panic, cancellation, or any path that does not complete normally through the
declaration result described by the clause. A returned `Result.Error`, including one that result propagation returns, is
a normal completion.

After a successful assertion, its asserted condition is available for subsequent contract reasoning.

Assertion expressions are defined in [Assertion expressions](../expressions/assertion-expressions.md).

## Asserted conditions

A contract assertion asks for a runtime check where a proof is missing. It is an
[assertion expression](../expressions/assertion-expressions.md) that forms a whole entry of `requires(...)` or
`ensures(...)`. Its condition is an ordinary predicate expression. Its message, when present, must be a string literal
or `none`, and `none` means no message.

```bray
func area(pos side: u32) -> u32
    requires(assert(side * side <= 100, "the side is at most 10"))
{
    return side * side;
}
```

A caller doesn't have to establish an asserted requirement. When the condition isn't available at the call, the call
checks it after evaluating the arguments and before entering the callable. A false condition panics. In the body, the
condition is available as for any requirement.

An asserted postcondition is checked when the declaration completes normally, unless the body establishes it. A false
condition panics before control returns to the caller. After normal completion, the caller can rely on it as on any
postcondition. An asserted postcondition can't use `old`, because a check at runtime would need a copy of the earlier
value.

A declaration that promises [`total`](execution-guarantees.md#total-execution) can't panic, so its body has to
establish the condition. An asserted postcondition is therefore an error where the promise always covers it:

- in a `const` declaration, because `const` establishes `total`,
- in a declaration with `executes(total)` outside any `when(...)` group,
- in a `when(...)` group that states `executes(total)` itself or is nested in one that does.

State the condition without `assert` there. Callers can rely on it in the same way.

```bray
func next(pos value: u32) -> u32
    requires(value < 1000)
    ensures(result > value)
    executes(total)
{
    return value + 1;
}
```

`assert` is allowed when a separate `when(...)` group states `executes(total)`. The body has to establish the asserted
condition for the inputs on which the guards of both groups hold.

`assert` doesn't change the condition. It only changes how the condition may be satisfied. A trusted condition or an
[execution requirement](../async-and-concurrency/execution-requirements.md) can't be asserted, in `requires(...)` or
`ensures(...)`, because a runtime check can't establish it.

A failed check panics. The panic report uses the message when there is one, and otherwise names the condition. In
constant evaluation, a false asserted requirement fails the contract, and
[constant evaluation rejects it](../declarations/constant-declarations.md).

## Ordinary requirement example

Example: this ordinary function has a checkable requirement:

```bray
func positive(pos value: i32) -> i32
    requires(value > 0)
{
    return value;
}
```

In a runtime body whose `input: i32` parameter has no established sign, this call is rejected, because nothing
establishes `input > 0`:

```bray
let checked = positive(input);
```

The caller can establish the condition first. After a successful assertion, the requirement holds at the call:

```bray
assert(input > 0);
let checked = positive(input);
```

A nonpositive input fails the assertion and panics before the call.

A trust boundary doesn't help, because `positive` has no trusted caller obligation:

```bray
let checked = trusted positive(input);
```

[Trust boundaries](trust-boundaries.md) cover trusted operations and a redundant boundary is rejected. They don't
establish ordinary requirements.

## Navigation

- [Language index](../index.md)
- [Contracts and trust index](../contracts-and-trust.md)
- Previous: [Contract clauses](contract-clauses.md)
- Next: [Trusted implementation capabilities](trusted-implementation-capabilities.md)
