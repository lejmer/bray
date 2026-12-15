# Assertion expressions

Syntax follows the [expression roots and precedence structure
grammar](../syntax-grammar.md#expression-roots-and-precedence-structure).

An **assertion expression** checks an ordinary boolean condition at runtime.

The syntax is:

```text
'assert' '(' boolean-expression [',' message-expression] ')'
```

The condition is an expression that must produce `bool`.

The message, when present, must satisfy [value type acceptance](expression-context.md#value-type-acceptance) for
`string`.

Examples:

```bray
assert(index < length);
assert(index < length, "index out of bounds");
```

An assertion expression that forms a whole entry of `requires(...)` or `ensures(...)` is a
[contract assertion](../contracts-and-trust/preconditions-and-postconditions.md#asserted-conditions). Its message must
be a string literal or `none`, and it is checked as the contract assertion rules say, not where it appears.

The condition expression is evaluated first.

If the condition evaluates to `true`, the assertion expression completes normally with `unit`.

If the condition evaluates to `false`, the assertion fails and panics.

When a failing assertion has a message expression, the message expression is evaluated after the condition fails and
before the panic is raised.

When a passing assertion has a message expression, the message expression is not evaluated.

When a failing assertion has no message expression, the panic report uses an implementation-defined assertion-failure
message.

An assertion expression has type `unit` on its normal continuation.

On the failing path, the assertion expression has no normal continuation.

After a successful assertion, the asserted guarantees are available under
[contract reasoning](../contracts-and-trust/contract-reasoning.md) after the assertion
expression.

An assertion establishes ordinary guarantees, not trusted guarantees.

Condition-context rules are defined in [Contract reasoning](../contracts-and-trust/contract-reasoning.md).

An assertion expression does not satisfy trusted caller obligations and does not grant trusted implementation
capabilities.

The assertion's condition and any evaluated message retain their ordinary type, ownership, borrowing,
mutation-authority, effect, capability, and trusted-obligation requirements under [expression
context](expression-context.md). Successful assertions refine conditions under the contract reasoning rules above.

## Navigation

- [Language index](../index.md)
- [Expressions index](../expressions.md)
- Previous: [Trust boundary expressions](trust-boundary-expressions.md)
- Next: [Nullable and absence expressions](nullable-and-absence-expressions.md)
