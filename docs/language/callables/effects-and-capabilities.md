# Effects and capabilities

Function signatures include effects and capability contracts.

A function can use only the capabilities available through its parameters, local bindings, including pattern-introduced
bindings, generic constraints, execution mode, lifecycle state, trusted declarations, and surrounding context.

An effect is a semantic property of evaluating, driving, or resolving a callable that matters to call checking, context
validity, generic satisfaction, dynamic dispatch, or public API compatibility.

The caller-visible effect surface is:

- `const`,
- `async`,
- receiver and parameter modes,
- `requires(...)`,
- `ensures(...)`,
- `executes(...)` and guarded `when(...)` guarantees,
- `borrows(...)` and `writes(...)`,
- `with(...)`,
- the `trusted` modifier,
- lifecycle contracts,
- task and async-computation contracts,
- parameter and result type contracts.

Effects and capability contracts are part of:

- function signatures,
- function types,
- call checking,
- behavioral contract satisfaction,
- generic constraints,
- dynamic dispatch,
- public API compatibility.

A callable body's effects and capabilities include those arising from:

- selected callable contracts of calls and method calls,
- selected lifecycle declaration contracts,
- construction, destruction, finalization, and resource-scope behavior,
- assignments and mutation,
- allocation and deallocation,
- I/O,
- async computation creation, `await`, task start, task joins, and task cancellation,
- current-run panic and cancellation propagation,
- panic-catching boundaries,
- trusted capability use.

The body's effects and capabilities must be valid for the callable's declaration surface and surrounding context.

Constant-evaluation eligibility is declared with the `const` function modifier.

`requires(...)` declares caller obligations and preconditions. For an async callable, requirements about supplied values
and invocation state are checked while constructing the frame, while requirements about the execution context are
carried by the resulting computation until execution.

`ensures(...)` declares established conditions after normal completion.

`uses(...)` declares trusted implementation capabilities used by a trusted callable body.

A trusted callable's `uses(...)` clause must exactly describe the trusted implementation capabilities used by its body.
These are implementation permissions. They do not impose the same capabilities on callers or have to match during
[callable conversion](callable-types-and-values.md#callable-contract-conversion). Conversion does preserve the
`trusted` modifier and the callable's caller obligations.

Trusted implementation capabilities cover low-level operations named by the trust rules.

Ordinary safe allocation, ordinary I/O, and ordinary mutation are checked as body effects and as caller-visible effects
when they cross the callable boundary or are constrained by the surrounding context.

### Mutation effects

Mutation authority is represented by receiver and parameter modes.

Caller-reachable mutation occurs when a callable can mutate storage reachable by the caller before or after the call.

Caller-reachable mutation must be within the call's [write set](#write-sets). The authority for it comes from one of:

- a mutable receiver mode,
- a mutable borrow parameter,
- an owned parameter consumed by the callable,
- a static whose contract permits the change,
- a trusted raw-memory contract,
- a type, lifecycle, or trait contract that exposes mutation authority.

Internal mutation occurs when a callable mutates storage that is created inside the callable or owned exclusively by the
callable and is not reachable by the caller except through the callable's returned value.

Internal mutation is still a runtime effect.

Mutation confined to the current computation's exclusively owned storage can be pure under
[pure execution](../contracts-and-trust/execution-guarantees.md#pure-execution). Const functions can use such local
mutation when they meet the remaining constant-evaluation requirements. Predicate expressions and static constraints
still forbid assignment and mutation as source operations. A selected const call can use confined local state under
the [predicate-expression rules](../contracts-and-trust/predicates-and-predicate-expressions.md).

Internal mutation is represented in callable types only when it creates a caller-visible requirement through the
ordinary callable surface.

### Write sets

A call's **write set** is the storage the call can change that its caller can reach before or after the call. The
callee's declaration states it, and callers rely on nothing else.

Each entry of a `writes(...)` clause is an access path whose root is a parameter, `self`, a static, or `external`. An
entry `p` lets the call replace any writable storage
[reachable](../ownership-and-borrowing/storage-and-access-paths.md#reachable-storage) from `p` with a value of its type.
The replaced value is disposed, and its cleanup runs with the effects its own contract states. Whether a call disposes a
value, and the cleanup duties that follow, are therefore part of its write set. No other kind of change needs its own
syntax.

With a clause, a call can change only what its entries allow and storage that the call creates. `writes()` states that
the call changes no storage its caller can reach. Clauses in `when(...)` groups apply when their guards hold at entry,
and the call changes only what every applicable clause allows.

Without a clause, the write set is all writable storage reachable from the parameters and the receiver, plus every
static and `external`. A [const function](const-functions.md) has the same default without statics and `external`.

```bray
func reset(pos counter: &mut Counter, log: &mut Log)
    writes(counter.value)
{
    counter.value = 0;
}
```

A call to `reset` can change `counter.value` and nothing else the caller can reach, so conditions about `counter.limit`
and `log` stay available across it.

A parameter binding is local to the callee. For `counter: &mut Counter`, `writes(counter)` and `writes(counter.*)`
therefore allow the same changes that a caller can see. A [target path](../expressions/path-expressions.md#target-paths)
adds precision where the caller can see the indirection itself:

```bray
struct Node
{
    mut value: i32;
}

struct Tree
{
    mut root: box Node;
    mut size: usize;
}

func bump_root(pos tree: &mut Tree)
    writes(tree.root.*)
{
    tree.root.value += 1;
}
```

A call to `bump_root` can change the `Node` that `tree.root` owns, but it can't replace the box in `tree.root` or change
`tree.size`.

`external` stands for storage outside the program, as [contract clauses](../contracts-and-trust/contract-clauses.md)
define. That includes operating system and device state, the storage of calls whose bodies the program doesn't contain,
the storage of other tasks and threads, and storage the program has handed to code it can't see. A call that may touch
any of these writes `external`. Foreign declarations and callable types without a `writes(...)` clause write `external`
by default, like any other callable.

A write through a raw pointer changes storage reachable from the access path the pointer was derived from, and it is
charged to that path. A pointer derived from a parameter's field reaches only what that field reaches, which excludes
the fields around it. A pointer read from a static is charged to that static. A pointer read from `external` storage, or
obtained from a call whose write set includes `external`, is charged to `external`. A write to a [raw
place](../expressions/path-expressions.md#raw-places) such as `p.*` or `p[i]` is an ordinary write to the storage that
the place names.

An atomic operation that can change its value writes the access path of the atomic storage. The kind of change follows
from the atomic type. Atomic storage reached through a raw pointer follows the raw-pointer rule above.

A call can connect any input to any storage in its write set. After the call, storage in the write set can reach the
storage of any input whose dependency contract permits it to be stored there. An
[`isolated`](../contracts-and-trust/contract-reasoning.md#isolation-and-identity) postcondition states that a
particular connection wasn't made.

### Allocation and I/O effects

Allocation creates runtime storage or asks a storage policy to create runtime storage.

Deallocation releases runtime storage.

Safe allocation and safe deallocation are ordinary runtime effects.

Low-level allocation, raw allocation conditions, and allocator manipulation require trusted capabilities such as
`manual_alloc` or `raw_memory` when the selected operation's contract names those capabilities.

Constant-evaluation context, predicate-expression context, static constraint context, and other allocation-free contexts
require callables without allocation or deallocation.

Allocation and deallocation become caller-visible when the callable's signature, type contracts, lifecycle contracts, or
result obligations require the caller to preserve, destroy, finalize, join, cancel, or otherwise resolve storage
produced by the call.

I/O is any interaction with external state outside the Bray abstract machine, including files, terminals, network
connections, devices, clocks, environment state, fresh entropy, and foreign callbacks with externally visible behavior.
Deterministic computation from an explicitly supplied timestamp or seed is not itself I/O.

I/O enters Bray through built-in, standard-library, foreign, or user declarations whose contracts describe the resource,
capability, ownership, borrowing, finalization, and panic behavior involved.

Constant-evaluation context, predicate-expression context, static constraint context, and other effect-free contexts
require callables without I/O.

I/O becomes caller-visible when the callable's signature or contracts require an I/O resource, return an I/O resource,
mutate an I/O resource, transfer an I/O obligation, or state conditions about external behavior.

### Cancellation effects

Cancellation is an async and run-boundary effect.

There are two distinct cancellation properties:

- ownership authority to request cancellation of another run,
- abnormal control propagation that ends the current run.

Authority is represented by the ordinary owner or host contract, such as `Task<T>`, `Thread<T>`, `Process<T>`, or a
trusted product binding. It cannot be manufactured by a callable modifier.

Current-run cancellation is a panic-like implicit abnormal-control effect. A runtime callable can enter it by observing
a pending request at a checkpoint or cancellation-aware operation, or by forwarding `RunResult.Cancelled` with `try`. It
propagates through ordinary synchronous calls and direct awaits while executing lexical cleanup until the current run
boundary. `catch` does not intercept it.

No source-level `cancel` effect modifier or callable-type clause exists. Like panic propagation, current-run
cancellation does not change overload selection or callable assignment compatibility. Current-run cancellation remains
an effect of the body and must be accounted for in effect-free contexts and compiled declarations. The absence of this
effect does not guarantee that arbitrary foreign or catastrophic host termination cannot occur.

An `async` callable type carries suspendable execution and cooperative request-observation participation. This means its
computation can be cancelled by its owning task or root according to the async observation rules. It is separate from
the implicit effect of a synchronous callable that explicitly checkpoints or forwards an observed child cancellation.

Calling an async function creates an async computation whose cancellation behavior is governed by
[Async and concurrency](../async-and-concurrency.md). Body effects, body capabilities, execution-context requirements,
and normal-completion conditions belong to the computation's execution contract. They are not effects or conditions of
inactive-frame construction.

Awaiting an async computation, starting it as a task, joining a task, cancelling a task, and observing a run boundary
must satisfy the async computation's ownership, borrowing, capability, effect, finalization, and cancellation
obligations.

A synchronous callable can request another task's cancellation only through an owner operation whose execution contract
permits it. It cannot drive an async cancellation computation or end an unresolved task obligation without an async
execution context. It can still end its own current run through `std.run.checkpoint()`, a cancellation-aware synchronous
operation, or `try RunResult`.

That authority is represented by the parameter, receiver, or field type that carries the task obligation.

Cancellation authority is represented through task, thread, process, and host ownership contracts. Current-run
cancellation propagation is part of checked control flow and of the body's effects, not another keyword.

`main_thread_execution()` and `same_thread_execution()` are built-in context predicates used in `requires(...)`. For
synchronous calls they are immediate preconditions. Async invocation defers them into `Future<T>` because invocation
does not execute the body. Direct await checks them and task start selects a thread that satisfies them. The same phase
distinction applies to body effects and capabilities: direct await requires them from the current execution context,
while task start proves that the selected thread and every dependency transferred into the task satisfy them.

### Effects in callable types

A callable type includes every caller-visible contract clause needed to call a value of that type.

Two callable declarations with the same parameter and result shape but incompatible caller-visible contracts have
different callable types.

Callable types represent caller-visible effects through the ordinary callable type surface:

- `const` for constant-evaluation eligibility,
- `async` for suspendable execution and cancellation participation,
- `@abi(...)` for explicit callable ABI contracts,
- receiver and parameter modes for ownership, borrowing, movement, and mutation requirements,
- the `trusted` modifier for implementation trust,
- contract clauses for preconditions, postconditions, result dependencies, write sets, static constraints, trusted
  caller obligations, conditions, and resource obligations,
- parameter and result types for task handles, async computations, storage obligations, lifecycle obligations, and
  resource ownership.

A verified `executes(total)` guarantee promises normal completion on its declared domain. Callable assignment
preserves the evidence required by the target contract.
See [conditional execution guarantees](../contracts-and-trust/execution-guarantees.md).

Callable type assignment, trait implementation checking, dynamic dispatch, and public API compatibility preserve
caller-visible effects.

An ordinary runtime callable that allocates internally, mutates internal temporary storage, or performs internal safe
bookkeeping can match an ordinary runtime callable type when those effects remain internal and impose no caller-visible
obligations.

A callable can match a callable type or context when its declared contract, including its write set, satisfies every
effect requirement of that type or context.

After overload resolution selects exactly one overload arm by explicit argument mapping and [argument type
matching](../expressions/arguments.md#argument-type-matching), receiver rules, explicit generic substitution and static
constraints, and target availability, contract checking verifies that the caller's context satisfies the selected arm's
caller-visible obligations.

Overload resolution does not rank or distinguish overloads by effect or capability contracts.

If multiple overloads remain applicable after argument matching, the call is ambiguous.

## Navigation

- [Language index](../index.md)
- [Callables index](../callables.md)
- Previous: [Async functions and computations](async-functions-and-computations.md)
- Next: [Visibility and paths](visibility-and-paths.md)
