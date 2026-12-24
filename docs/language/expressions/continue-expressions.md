# Continue expressions

Syntax follows the [completion expressions grammar](../syntax-grammar.md#completion-expressions).

A **continue expression** starts the next iteration of the nearest loop or iteration region that accepts `continue`.

```bray
continue;
```

`continue` targets the nearest enclosing region that permits `continue`. Without such a region in the same function or
lambda body, it is an error.

`continue` carries no value.

`continue` has type `never` because the current normal continuation does not run.

## Navigation

- [Language index](../index.md)
- [Expressions index](../expressions.md)
- Previous: [Break expressions](break-expressions.md)
- Next: [Await expressions](await-expressions.md)
