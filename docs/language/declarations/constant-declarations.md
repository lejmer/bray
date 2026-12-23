# Constant declarations

Syntax follows the [constant declarations grammar](../syntax-grammar.md#constant-declarations).

A constant declaration introduces a named compile-time value.

```bray
const MAX_COUNT: usize = 1024;
const DEFAULT_PREFIX: string = "tmp";
```

The ordinary constant declaration syntax is:

```text
const identifier ':' type-expression '=' constant-expression ';'
```

A visibility modifier can appear before `const` in declaration contexts that support visibility.

```bray
internal const PAGE_SIZE: usize = 4096;
```

The required type annotation supplies the expected type for literal adaptation. The initializer is checked in
constant-initializer context and must be a compile-time constant expression satisfying
[value type acceptance](../expressions/expression-context.md#value-type-acceptance) for the declared type.

A module-level constant declaration introduces a declaration in the current logical module.

A block-level constant declaration introduces a constant scoped to the block expression.

A type-body constant declaration introduces a type-associated constant.

A trait constant-valued member declares a constant-valued member of the trait contract.

A trait constant-valued member without an initializer is required.

A trait constant-valued member with an initializer supplies a default value.

A trait implementation constant-valued member definition supplies the value for a required or defaulted trait
constant-valued member.

Constant declarations can be referenced from constant expressions, predicate expressions, type expressions where
constant arguments are accepted, and ordinary expressions.

The constant name must be unique in the ordinary lookup namespace of its declaration scope.

A constant declaration introduces an unqualified lookup name into its declaration scope.

That unqualified lookup name must not already resolve as an ordinary name from that scope.

A constant declared in a module is reached through ordinary module path resolution.

A constant declared in a type body or inherent implementation is associated with that type and can be reached through a
type path according to path-expression rules.

A constant declared in a trait body or trait implementation is a constant-valued member governed by
[Traits](../types/traits.md#constant-valued-members-in-traits).

The initializer is checked as a
[declaration-owned constant definition
template](declaration-owned-expressions.md#constant-definition-templates-and-instances). It is evaluated in compile-time
constant context, with a value fixed for each declaration instance. A constant depending on generic parameters is fixed
separately for each concrete generic instantiation.

A closed non-generic constant has one instance with an empty generic substitution. A generic, trait-selected, or
target-dependent constant is evaluated separately for each exact substitution, selected implementation, and target
profile required by a use. Checking the generic definition template does not eagerly enumerate or evaluate every
possible concrete instance.

A constant has no runtime storage identity. Runtime use materializes its value for that use without evaluating the
initializer at runtime.

A constant cannot be assigned, mutably borrowed, moved from as storage, consumed as a unique storage identity, or
destroyed as a declaration.

`mut const` is not a declaration form.

The declared constant type must support constant materialization.

A value with unique runtime identity, runtime-owned resource state, finalization obligations, destructor side effects,
or mutable storage identity cannot be a constant value.

## Compile-time constant expressions

A compile-time constant expression can use:

- literals,
- constants already visible in the current scope,
- const parameters visible in the current generic context,
- [target properties](../targets-layout-abi-and-raw-memory/target-profiles-and-properties.md) visible for the selected
  target profile,
- tuple, array, nullable, product, and union variant construction whose components are constant expressions and whose
  selected construction is valid for the constant-evaluation destination,
- unary and binary expressions whose operands are constant expressions and whose selected operation is built-in and
valid in constant-initializer context,
- calls to const callables whose arguments are constant expressions and whose callable contract is valid in
  constant-initializer context,
- field access, tuple projection, and array element access over constant expressions when the selected sub-value is
  itself valid as a constant.

A compile-time constant expression is evaluated before the program runs, using ordinary Bray expression semantics in a
restricted constant-evaluation context.

A constant declaration destination requires a freely materializable constant value and therefore rejects unique runtime
identity, runtime-owned resource state, finalization obligations, destructor side effects, and mutable storage identity.

A static initializer destination materializes one owned runtime storage instance. It can therefore hold a type with
stable runtime identity or lifecycle behavior. The initializer creates that value by
[const construction](../lifecycle/construction.md), without executing runtime work, acquiring a runtime resource, or
performing cleanup. The resulting lifecycle obligations, and the cleanup capacity they require, belong to the static
owner rather than to constant evaluation.

Constant evaluation is not a macro system, source rewriting system, or separate compile-time language.

Normal expression typing, overload selection, result propagation, panic rules, ownership rules, borrowing rules, and
evaluation order apply unless a constant-evaluation rule explicitly rejects the expression form.

A compile-time constant expression cannot read runtime storage, borrow runtime storage, assign, mutate, move from a
runtime access path, allocate storage, perform I/O, start tasks, await, suspend, catch or raise panics as runtime
behavior, use runtime dynamic dispatch, depend on address identity, or call a non-const callable.

A static-initializer destination has one narrow address-formation exception. It can form a shared borrow of another
demanded static instance without observing that instance's value. The borrow records the exact product or exact-thread
dependency and the required target relocation. A product-static initializer cannot address thread-local static storage.
A thread-local static initializer can address a product static or another static from the same exact attachment. Finite
address-only cycles follow the static lifecycle rules.

Control-flow expressions are valid in constant-evaluation context only when their selected path can be evaluated without
runtime storage, runtime effects, or runtime dispatch.

A [const callable](../callables/const-functions.md) can use loops and selected iteration when every selected operation
is valid in constant-evaluation context and its body terminates by the rule of
[total execution](../contracts-and-trust/execution-guarantees.md#total-execution). A constant initializer with its own
loops or recursion follows the same termination rule. Mutation must remain confined to the computation's own storage. A
locally stored cursor does not establish that the storage it reaches is local.

A total iterator step does not by itself establish finite iteration. Iteration terminates only when the cursor type
implements [`FiniteIterator`](../types/implementations.md#finite-iteration). This applies to selected iterable
operations used by loops, generators and Boolean folds.

Finite aggregate construction is still valid when every element or field initializer is itself a valid compile-time
constant expression.

Only built-in operations and const callables explicitly defined as valid in constant-initializer context can be
evaluated by a constant initializer.

For unary and binary expressions in constant-initializer context, every operand must be a valid constant expression and
the selected operation must be `const`. Built-in operations over built-in scalar types, `string`, and `unit` are
`const`. A built-in implementation for a type form is `const` when the implementations of its parts are, as [type
forms](../built-ins-and-standard-library/built-in-trait-implementations.md#type-forms) describe. A source implementation
is `const` when its selected member is a const callable.

Integer-valued constant arithmetic uses contract arithmetic semantics and is exact while the constant expression is
checked.

The final constant value must be representable in the declared constant type.

Floating-point constant arithmetic uses the same semantics as the selected runtime floating-point type.

Floating-point constants do not use unbounded precision.

A constant initializer that evaluates to `never`, panics, fails a contract, fails a conversion, divides by zero,
overflows after conversion into the declared type, doesn't meet the termination rule, exceeds implementation resource
limits, or depends on a target property unavailable for the selected target profile is rejected.

Implementation resource limits for constant evaluation must be deterministic for a given program, selected target
profile, and set of limits. Exceeding one causes compile-time rejection, not runtime behavior.

Target properties can participate in constant evaluation.

A constant whose initializer reads target properties is target-dependent.

A target-dependent constant is evaluated separately for each selected target profile.

Compiled interface metadata for a target-dependent constant records its dependency on the target-profile properties that
affect its value.

A target-dependent constant is not evaluated once globally and reused across targets.

Constant declarations cannot be cyclic.

A constant initializer cannot reference the constant being declared, directly or through another constant initializer
cycle.

## Navigation

- [Language index](../index.md)
- [Declarations index](../declarations.md)
- Previous: [Declaration bodies and requirements](declaration-bodies-and-requirements.md)
- Next: [Static storage declarations](static-storage-declarations.md)
