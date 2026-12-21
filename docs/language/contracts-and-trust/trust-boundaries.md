# Trust boundaries

A trust boundary shows where a body relies on something that ordinary reasoning can't check. A `uses(...)` clause and
trusted caller obligations say that a declaration does so. The trust boundary shows where.

Expression-level trust boundary syntax is defined in
[Trust boundary expressions](../expressions/trust-boundary-expressions.md).

```bray
trusted expression
```

A **trusted operation** is one of:

- an operation that uses a [trusted implementation capability](trusted-implementation-capabilities.md), such as a raw
  memory read or a foreign call,
- a call of a declaration or callable value with [trusted caller obligations](trusted-caller-obligations.md), also when
  the obligations are established at that program point.

Every trusted operation that a body states must be inside a trust boundary. Its scope is exactly the operand
expression, including the whole block when the operand is a block, so one boundary can cover several operations. The
body of a lambda expression in the operand isn't part of that scope. It states its own trust boundaries.

A trust boundary whose scope has no trusted operation is rejected as redundant.

Ending a value implicitly needs no trust boundary, because no expression states it.

A trust boundary doesn't establish a condition. Each trusted caller obligation must still be established at that
program point or be part of the [public contract](obligation-propagation.md) of the enclosing declaration. Conditions
independently established by the operand's ordinary result, pattern, or `ensures(...)` behavior flow out under ordinary
guarantee-context rules.

Calling a safe wrapper around trusted implementation code is not a trusted operation, so it has no trust boundary.

`trusted expression` does not grant trusted implementation capabilities and does not satisfy ordinary requirements.

## Navigation

- [Language index](../index.md)
- [Contracts and trust index](../contracts-and-trust.md)
- Previous: [Trusted witness values](trusted-witness-values.md)
- Next: [Obligation propagation](obligation-propagation.md)
