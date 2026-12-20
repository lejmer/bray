# Contract clauses

Syntax follows the [callable contract clauses grammar](../syntax-grammar.md#callable-contract-clauses).

Contract lists use parentheses and commas.

```bray
using core.memory;

requires(
    length <= capacity,
    trusted core.memory.owned_allocation(pointer = pointer, bytes = capacity, align = align),
)
```

The same list form applies to `requires(...)`, `ensures(...)`, `with(...)`, `uses(...)`, `borrows(...)`, and
`writes(...)`.

`executes(...)` lists execution-property names. A `when(condition) { ... }` group contains conditional guarantees.
It accepts only `executes(...)`, `ensures(...)`, `borrows(...)`, `writes(...)`, and nested `when(...)` groups. Its
condition is a predicate expression or a static condition. See
[conditional execution guarantees](execution-guarantees.md) for entry-state semantics, property verification, and
callable compatibility.

```bray
ensures(
    result.length == length,
    result.capacity == capacity,
)

uses(raw_memory, manual_alloc)
```

A `requires(...)` clause lists conditions that must hold before the declaration body executes. On a type or trait
declaration, it lists conditions that are true of every value, as
[type requirements](../types/type-declarations.md#type-requirements) and
[trait requirements](../types/traits.md#trait-requirements) define.

Each condition in a `requires(...)` or `ensures(...)` list can rely on the conditions before it, as the right side of
`&&` relies on its left side.

An `ensures(...)` clause describes the state when the declaration completes normally. It can't mention an owned
parameter that the body changes or moves.

Inside an `ensures(...)` clause for a declaration that completes with a value, `result` is the implicit postcondition
binding for that normal completion value.

`result` is available only in postcondition predicate contexts.

Inside callable contract clauses, `external` names storage outside the program. It can be the root of a `borrows(...)`
or `writes(...)` entry and an argument of a predicate. [Write sets](../callables/effects-and-capabilities.md#write-sets)
describe what it covers. Like `result`, it is not available in ordinary expression contexts, and it is not a reserved
word.

`result` is not available in `requires(...)`, `with(...)`, predicate declaration bodies, guard expressions, ordinary
expression contexts, or declarations whose normal completion does not produce a value.

Bray does not support named result bindings.

A `with(...)` clause lists static constraint conditions required by a generic declaration.

Predicate expressions in callable contract clauses are
[declaration-owned expressions](../declarations/declaration-owned-expressions.md). They are checked with the declaration
whose semantic contract they define.

A `uses(...)` clause lists trusted implementation capabilities used by a trusted declaration body.

A `borrows(...)` clause lists what a call's result can depend on.
[Result dependencies](../ownership-and-borrowing/dependency-contracts.md#result-dependencies) defines its meaning.

A `writes(...)` clause lists the storage a call can change.
[Write sets](../callables/effects-and-capabilities.md#write-sets) defines its meaning.

Each entry of a `writes(...)` clause is an access path, read like the operand of a [borrow
expression](../expressions/borrow-expressions.md). Each entry of a `borrows(...)` clause is read like an expression: an
access path, or a borrow expression whose operand is one. The root of an entry is a parameter, `self`, a static, or
`external`. An empty list states that nothing is reached. For example, `borrows()` states that the result depends on no
input, and `writes()` states that the call changes no storage its caller can reach.

```bray
func label(pos item: &Item, style: &Style) -> &string
    borrows(&item.name)
    writes()
{
    ...
}
```

The result of `label` borrows only `item.name`, and a call to `label` changes nothing the caller can reach. As in an
expression, `item` names the parameter binding, `item.*` names the borrowed `Item`, and `item.name` names a field of
that `Item`.

Contract clauses are part of a declaration's semantic surface when they affect callers, implementers, dynamic dispatch,
separate compilation, or public API compatibility.

## Navigation

- [Language index](../index.md)
- [Contracts and trust index](../contracts-and-trust.md)
- Previous: [Overview](overview.md)
- Next: [Ordinary requirements and postconditions](preconditions-and-postconditions.md)
