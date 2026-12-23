# Conditional execution guarantees

`executes(pure, total)` declares execution properties as a comma-separated list of property names. The properties are
`pure`, `confined` and `total`. They are independent and can be declared separately. `when(condition) { ... }` groups
guarantees under a predicate that holds at execution entry.

```bray
func identity(pos value: bool) -> bool
    when(value)
    {
        executes(pure, total)
        ensures(result)
    }
{
    return value;
}
```

A group contains `executes(...)`, `ensures(...)`, `borrows(...)`, `writes(...)`, and nested `when(...)` groups. The ordinary callable body defines
execution and produces the result.

These clauses apply to functions, methods, static methods, lambdas, constructors, lifecycle declarations, trait
requirements and defaults, callable types, and foreign declarations. Each declaration retains its ownership, result,
execution, ABI, and trust rules.

## Entry and completion

An unguarded execution property holds for every valid input satisfying the declaration's requirements. A guarded
property holds when its guard holds at execution entry. Nested guards are conjunctions at that same entry.
Every applicable group holds, independently of declaration order.

Guards follow the [predicate-expression rules](predicates-and-predicate-expressions.md). Their value inputs are the
declaration's parameters and receiver, where present. Common requirements and enclosing guards are available while
checking a group. `result` belongs to postcondition context.

A guard can also be a [static condition](static-constraints.md), as an entry of a `with(...)` clause is, such as
`T: TotalOrder<T>` or `disposable<T>()`. It doesn't depend on values at entry. It holds for a set of generic arguments
that satisfy it, and in a generic body when the body's static constraints establish it. The group is checked with the
condition added to the declaration's static constraints. A type that contains other types uses such a guard to pass a
[trait refinement](../types/traits.md#trait-refinements) on from its parts.

A group's postconditions describe normal-exit state and the returned value. Its entry state determines which
guarantees apply throughout execution, including when the body mutates a value observed by the guard.

A caller can use a guarded guarantee when available conditions prove its entry predicate. This is a compile-time
decision. Ordinary requirements follow the [precondition rules](preconditions-and-postconditions.md).

## Pure execution

`pure` execution observes its permitted inputs and computes values without runtime effects. Externally observable
mutation, allocation, deallocation, I/O, synchronization, task operations, inactive async-frame creation, suspension,
and cancellation observation make execution impure. So do observations of changing ambient information through clocks,
entropy, mutable global state, addresses, or scheduler state.

Mutation confined to storage belonging exclusively to the current computation can be pure. The proof follows the
reached storage through references and selected calls. A local reference or cursor does not make its referent local.
Selected operations must preserve observational behavior, including on cleanup and every completion path. Returning a
computed value is permitted. Publishing local storage identity or changing storage observable outside the computation
is not.

A selected call takes part in pure execution when its declaration promises `executes(pure)`. It also takes part when its
declaration promises `executes(confined)` and every entry of its write set, at the call, reaches only storage that
belongs exclusively to the current computation. Either promise can be unguarded or in a `when(...)` group whose guard is
available at the call. Checked `const` eligibility establishes `confined`, so a call to a `const` function takes part
under the same write-set condition. The callee's body is never consulted. Built-in operations supply their specified
semantics directly.

Computing with a supplied timestamp or seed can be pure. Obtaining fresh entropy or advancing generator state
observable outside the current computation is impure. A generator confined to the computation follows the local
mutation rules above.

Purity is determined by the selected operations and their observation dependencies. Selected construction, local
cleanup, and owned-input cleanup contribute to execution effects. Ownership transfer follows the ordinary ownership
rules. Later cleanup of a returned owner belongs to its caller.

Uniform [cleanup capacity](../async-and-concurrency/async-representation-and-storage.md#cleanup-capacity) admission and
discharge contribute their actual effects. A current-value completion proof can omit a finalizer invocation without
making the owner's construction or disposal pure. Ordinary moves transfer the existing allowance without new admission.

Forming a pointer to supplied storage with `address_of`, `address_of_mut`, `uninit_pointer`, or
`uninit_pointer_mut`, and borrowing a [raw place](../expressions/path-expressions.md#raw-places), are pure and total on
their valid input domains. Trusted guarantees on the pointer remain valid only while their source storage and capability
conditions remain valid. The raw address does not extend the source lifetime or create ordinary borrow protection. An
anchored borrow retains the source storage and capability dependencies. Exposing or comparing numerical addresses
remains an address observation.

## Confined execution

`confined` execution follows the rules of pure execution, except that it can also change the storage its
[write set](../callables/effects-and-capabilities.md#write-sets) names. Any other effect makes it unconfined. A
declaration that promises `pure` also satisfies `confined`.

A selected call takes part in confined execution when its declaration promises `pure`. It also takes part when its
declaration promises `confined` and every entry of its write set, at the call, reaches only storage in the caller's
write set or storage that belongs exclusively to the current computation.

`confined` lets a caller that owns the changed storage stay pure. This function changes its argument, so it can't
promise `pure`:

```bray
func swap_ends(pos pair: &mut Pair)
    writes(pair)
    executes(confined, total)
{
    let first = pair.first;
    pair.first = pair.last;
    pair.last = first;
}
```

This function calls it on its own local copy, so it stays pure:

```bray
func reversed(pos pair: Pair) -> Pair
    executes(pure, total)
{
    let mut local = pair;
    swap_ends(&mut local);
    return local;
}
```

The `next` method of a cursor is the most common confined declaration. A pure body can run a `for` loop over a cursor
it owns when the cursor's `next` promises `confined` and writes only the cursor.

## Total execution

`total` execution terminates normally for valid inputs satisfying the declaration's requirements, including
owned-input and local cleanup. A reachable uncaught language panic, current-run cancellation, divergence, or unresolved
cleanup exit violates this guarantee. Process termination and hardware failure are outside Bray's execution model.

Every returned result case, including `Result.Error`, counts as normal completion. Postconditions describe the
result case and state guaranteed at completion.

An asserted requirement that isn't available at a call can panic, so a `total` body establishes it like an ordinary
requirement. An asserted postcondition is an error where a `total` promise
[always covers it](preconditions-and-postconditions.md#asserted-conditions). Inside predicate expressions, an asserted
requirement of a call must be available.

A call takes part in total execution only when its declaration promises `executes(total)` on a domain available at
the call. Each cleanup step that can run needs the same promise from its lifecycle declaration.

Termination itself is verified without a written measure. Every cycle in the body's control flow, and every cycle of
calls among declarations that call each other, must decrease a measure. A cycle is a path back to a loop's start, a
recursive call, or a call back into the group, including through implicit cleanup. A measure compares values at the
start of each pass with values at the next start. It can be built from:

- unsigned integer values,
- lengths of arrays and slices,
- the difference `b - a` of a condition `a < b` or `a <= b` that holds on each pass that makes the difference smaller,
- a part of a value, which is smaller than the value that contains it,
- the number of elements left in a value whose type implements `FiniteIterator`, which gets smaller with each call to
  `next` that returns an element.

The values in a measure can be parameters, locals, literals, and lengths of slices, and the cycle can change them. A
binary search ends because each pass moves one end of the difference `high - low` towards the other:

```bray
while low < high
{
    let middle = low + (high - low) / 2;

    if is_before(middle)
    {
        low = middle + 1;
    }
    else
    {
        high = middle;
    }
}
```

Several measures can be ordered one after another, so a pass can keep the first one equal while it decreases the next.
The evidence for each decrease comes from the [contract reasoning rules](contract-reasoning.md), applied to the
operations of the body, its branch conditions and assertions, and the declared postconditions of its callees. When no
measure decreases on some cycle, the declaration cannot promise `total` on a domain where that cycle is reachable.

A `for` loop terminates when its cursor type implements
[`FiniteIterator`](../types/implementations.md#finite-iteration). A guarded promise can cover only the inputs on which
every reachable cycle decreases a measure, such as the base-case domain of a recursive function.

Open generic dependencies remain attached to the promise and are checked with the actual implementation witnesses.
A call through a callable value relies on the `executes(...)` promises of the callable type.

Naming a function in a body counts as a call to it, for example when the body stores it in a callable value. Converting
a value to a trait view counts as a call to each method of the trait. Reading a static counts as a call to each function
that its initializer names.

A type can't contain a `total` function value that takes that same type, directly or through other types:

```bray
struct Step
{
    run: func(pos step: &Step) executes(total);
}
```

This declaration is rejected. A function stored in `run` could call `step.run(step)`, which never ends, and no
declaration would show the cycle. The type is valid without `executes(total)`.

For this rule, a type contains the types of its fields, payloads and elements, the types that its borrows and pointers
lead to, and the results of its function values. A trait view contains a function value for each method of its trait.
That function value takes the method's parameters, but not its receiver. A promise in a `when(...)` group counts too.

## Relationship to `const`

[`const`](../callables/const-functions.md) makes a callable eligible for constant evaluation. Its body, operations,
arguments, and result must satisfy the rules of the constant or predicate context in which it is used.
Calls in those contexts require an explicit `const` contract on the selected callable.

`pure` describes the effects of ordinary execution on the promised input domain. That execution can observe
permitted runtime inputs and transfer owners under the ordinary ownership rules. A guarded `pure` promise can
cover one input domain while the same body performs effects for other inputs. Termination is the separate
`total` property.

Checked `const` eligibility establishes the corresponding `confined` and `total` properties on its valid input domain.
A `const` function whose write set is empty is also `pure`.

`const` does not establish these properties for a callable whose declared result can contain an owner that requires
[cleanup capacity](../async-and-concurrency/async-representation-and-storage.md#cleanup-capacity), because securing
that capacity in ordinary execution has effects and can fail. A value of a type parameter in the declared result is not
such an owner, because only the caller can supply it. An implementation of a `const` trait member must keep the
properties that the member's declaration establishes. Such a callable can still state properties with `executes(...)`.

Note: `executes(pure)` is not conditional `const`. Even `executes(pure, total)` leaves constant-evaluation and
predicate-call eligibility subject to their own rules.

## Checking and interfaces

Each guarantee is checked against the ordinary body under common requirements and each declared guard domain. Reachable
operations, branches, matches, calls, returns, and cleanup must satisfy every applicable promise. Acceptance requires
sufficient evidence for each guarantee, including the contracts of selected operations and implicit lifecycle steps.

All Bray source bodies undergo this verification, including `trusted` bodies. Explicit trusted premises follow
[trusted guarantee establishment](trusted-caller-obligations.md#establishing-trusted-guarantees). Their provenance does
not turn an ordinary postcondition or an execution-property promise into an unchecked assertion. A trusted foreign
declaration can assert guarantees across the foreign boundary. Those assertions carry the declaration's trust
obligations.

A declaration's guards, guarantees, and execution properties are part of its contract, and callers rely only on them.
Foreign assertions remain distinguished from checked Bray guarantees and preserve `extern`, module trust, ABI,
`foreign_call`, and caller-obligation contracts. Built-in declarations must also satisfy their closed role contracts.

Callable conversions may forget guarantees. Every guarantee in the target contract must follow from the source
contract. Trait implementations establish each required guarantee on its required input domain and may provide
additional guarantees. Their result dependencies and write sets must stay within those of the requirement they
implement. The rules in [contract reasoning](contract-reasoning.md#required-evidence-and-proof-limits)
decide whether a guarantee follows.
Generic substitution and dynamic dispatch preserve these requirements. Concrete type-wide lifecycle selection
follows the [lifecycle selection rules](../lifecycle/lifecycle-selection.md).

## Async execution and finalization

An async call creates an inactive owned `Future<T>`. Its execution guarantees apply when its body begins execution, and
its postconditions become available after normal completion. Explicit `await` requires an async context. Execution
requirements, task-start boundaries, cancellation checkpoints, and ownership obligations follow the ordinary async
rules.

The [finalization rules](../lifecycle/finalization.md) use verified `pure` and `total` execution with a known `unit` or
`Ok(unit)` outcome to discharge an already-completed whole-value graceful step.

## Constant eligibility example

Example: this ordinary function is pure and total:

```bray
func runtime_identity(pos value: bool) -> bool
    executes(pure, total)
{
    return value;
}
```

This predicate declaration is rejected because its call selects a function without a `const` contract:

```bray
predicate unchanged(value: bool) = runtime_identity(value);
```

Adding `const` before `func` in the function declaration makes the same predicate call valid. The body is eligible
for constant and predicate evaluation, but `pure` and `total` alone do not expose that eligibility.
[Predicate-expression callable calls](predicate-expression-callable-calls.md) require the explicit `const` contract.

## Navigation

- [Language index](../index.md)
- [Contracts and trust index](../contracts-and-trust.md)
- [Contract clauses](contract-clauses.md)
- [Finalization](../lifecycle/finalization.md)
