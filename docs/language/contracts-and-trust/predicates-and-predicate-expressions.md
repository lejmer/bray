# Predicates and predicate expressions

A predicate is a contract-level relation.

It is not an ordinary runtime function.

Predicate declaration syntax is defined in [Predicate declarations](../declarations/predicate-declarations.md).

Predicate expressions are contract-level expressions checked in predicate-expression context.

Predicate expressions are used in:

- predicate bodies,
- `requires(...)` clauses,
- `ensures(...)` clauses,
- `when(...)` entry guards,
- `with(...)` clauses,
- trusted obligations,
- static constraint contexts,
- contract-level condition reasoning.

Predicate expressions are not ordinary runtime Bray expressions.

A predicate expression must be pure, deterministic, total, terminating, and observational.

Predicate expressions are checked in one of these contexts:

- value predicate context,
- static constraint context.

Value predicate context is used for value predicate bodies, `requires(...)`, `ensures(...)`, `when(...)` entry guards,
and trusted obligations. Entry guards use the inputs described in
[conditional execution guarantees](execution-guarantees.md#entry-and-completion).

Static constraint context is used for `with(...)` clauses on generic declarations and static predicate bodies.

Both contexts use the same purity and determinism rules.

Each context decides which names, entities, and built-in predicate forms are available.

Allowed in predicate expressions:

- literals,
- references to predicate parameters,
- `self` where applicable,
- `result` in postcondition predicate contexts,
- `old` in `ensures(...)` clauses that aren't asserted,
- constants and constant-valued members,
- field access through observable access paths,
- tuple, array, nullable, and union inspection by observation,
- arithmetic using contract arithmetic semantics,
- boolean operators,
- comparisons,
- calls to predicates,
- calls to functions and methods whose selected callable contract is valid in predicate-expression context,
- conditional expressions whose condition and branches are valid predicate expressions,
- generator expressions whose bodies use only predicate-valid expressions, `each` iteration over sources whose cursors
  implement [`FiniteIterator`](../types/implementations.md#finite-iteration), and `yield`.

Forbidden in predicate expressions:

- block expressions other than generator expressions,
- local binding declarations,
- assignment,
- mutation,
- movement or consumption,
- destruction,
- finalization,
- allocation,
- I/O,
- function calls whose selected callable contract is not valid in predicate-expression context,
- method calls whose selected callable contract is not valid in predicate-expression context,
- async execution, `await`, task start, `try`, or `catch`,
- `with` expressions and resource-scope behavior,
- runtime loops other than `each` iteration in generator expressions,
- dynamic dispatch with effects,
- trusted capability use,
- reading mutable global state,
- depending on time, randomness, address layout, scheduler state, or thread scheduling.

These restrictions apply to the predicate expression's source operations. A called const function can change storage
that the predicate's own computation owns, as the [const rules](../callables/const-functions.md) allow. This grants no
permission to mutate the predicate's observed inputs or storage reached through them.

Because ordinary Bray blocks are expressions, block expressions are explicitly excluded from predicate expressions.

```bray
predicate valid(length: usize, capacity: usize) =
{
    yield length <= capacity;
};
```

This is rejected.

```bray
predicate valid(length: usize, capacity: usize) =
    length <= capacity;
```

This is valid.

## Navigation

- [Language index](../index.md)
- [Contracts and trust index](../contracts-and-trust.md)
- Previous: [Trusted caller obligations](trusted-caller-obligations.md)
- Next: [Static constraints](static-constraints.md)
