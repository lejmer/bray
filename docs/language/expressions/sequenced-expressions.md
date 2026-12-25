# Sequenced expressions

Syntax follows the [block expressions grammar](../syntax-grammar.md#block-expressions).

A **sequenced expression** is an expression evaluated as part of an ordered sequence inside a block expression.

Sequenced expressions are terminated with semicolons.

```bray
{
    log("hello");
    log("world");
}
```

Self-delimiting block-shaped expressions can instead appear directly as block items without becoming sequenced
expressions. These are block, conditional, match, while, for, loop, and with expressions. A trailing semicolon remains
valid and makes such an expression a sequenced expression.

A sequenced expression can be used for its value, effects, lifecycle behavior, control-flow outcome, flow-sensitive
contract changes, or `unit` completion according to the surrounding context.

A conforming implementation should warn about a standalone expression with a non-`unit` result. Expressions of type
`never` produce no result and get no such warning. Use an explicit discard to acknowledge an intentionally unused
result:

```bray
_ = compute_value();
```

Explicit discards preserve the ordinary ownership and lifecycle requirements of the value. They do not resolve pending
finalization obligations by ignoring them.

A conforming implementation should also warn about a local variable or a parameter that nothing reads, and about a
stored value that is replaced or dropped before anything reads it. A pattern can use `_` instead of a name for a value
that the program doesn't need. An explicit discard reads the value, so it acknowledges an intentionally unused parameter
or value:

```bray
func handle(pos event: Event, pos time: Instant)
{
    _ = time;

    record(event);
}
```

Such a warning isn't useful where other code decides that the variable exists or where the value has a use without being
read. That applies to:

- the parameters of a trait member and of its implementations
- the parameters of a lambda
- the parameter of an `exit`, which gets the value of a scoped use
- a value whose end can run a declared finalizer or destructor

A `return` expression used in a sequence is terminated with a semicolon.

```bray
func f() -> i32
{
    return 1;
}
```

A `yield` expression used in a sequence is terminated with a semicolon.

```bray
let x: i32 =
{
    yield 1;
};
```

## Navigation

- [Language index](../index.md)
- [Expressions index](../expressions.md)
- Previous: [Expression context](expression-context.md)
- Next: [Block expressions](block-expressions.md)
