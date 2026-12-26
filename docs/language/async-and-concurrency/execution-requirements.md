# Execution requirements

`main_thread_execution()` and `same_thread_execution()` are ambient predicates about the thread that runs the code. They
have no package path, require no `using`, and can appear in `requires(...)` clauses.

`main_thread_execution()` means that the code runs on the thread that the process started with.

`same_thread_execution()` means that a computation runs on one thread from its start to its completion.

```bray
func dispatch_application_event(pos event: Event)
    requires(main_thread_execution())
{
    ...
}
```

The executable root establishes `main_thread_execution()`. A native thread, a foreign callback, or a test root
establishes it only when its contract says that it runs on the main thread. Source can't establish either predicate with
an assertion or with trusted code.

Synchronous code never changes thread, so it satisfies `same_thread_execution()`. A computation that runs on the main
thread stays there, so it satisfies both predicates.

A synchronous call checks these requirements like other preconditions. An async call doesn't execute the body, so it
moves them into the `Future<T>`. Awaiting the future checks them. Starting it selects a thread that satisfies them. The
`Task<T>` keeps them for product validation.

A type can state `requires(main_thread_execution())`. Creating a value then requires the main thread. The type isn't
[transferable](../contracts-and-trust/static-constraints.md#type-conditions), so the value never leaves that thread, and
code that receives the value can rely on the requirement.

```bray
struct Window
    requires(main_thread_execution())
{
    ...
}

func redraw(pos window: &mut Window)
{
    ...
}
```

## Which thread runs a task

A task can continue on another thread after each `await` when its inputs and its result are transferable. Otherwise it
stays on the thread that started it. While cleanup waits for an async finalizer, the task stays on the thread that
runs it.

An async body that keeps a value or an active borrow that isn't transferable across an `await` must declare
`requires(same_thread_execution())`, unless the value came in through a parameter. A value that the body moves into the
call it awaits counts as kept across that `await`.

The body doesn't need the requirement for a value whose type is transferable for all type arguments for which the types
of the receiver and of every parameter are. Its task changes thread only for those type arguments. A body with a
parameter that isn't transferable for any type argument, such as `[Future<T>; N]`, therefore never needs it. The type of
the result doesn't replace the requirement. The declaration therefore always shows that a computation stays on one
thread.

## Blocking

Code can block its thread, and can calculate for a long time, without declaring it.

When a thread that runs tasks blocks in an announced operation, another thread continues with the tasks that aren't
bound to the blocked thread. The blocking operations of the standard library are announced. `std.run.blocking()`
announces the body of a `with` expression, such as a call to a foreign function:

```bray
with _ = std.run.blocking()
{
    trusted wait_for_device(handle);
}
```

A missing announcement can delay other tasks and has no other effect.

A product runs tasks on only as many threads as its target lets it start. When the target can't start another, the
tasks of a blocked thread wait for the other threads.

A program can wait forever. This can happen when:

- runs wait for each other, or a run waits for itself,
- an endpoint of a channel stays alive but is never used again,
- a thread blocks until a task that is bound to it makes progress,
- every thread that the product allows is blocked until waiting work makes progress.

## Invocation and execution example

This async function must run on the main thread:

```bray
async func show(pos message: string)
    requires(main_thread_execution())
{
    ...
}
```

In a task that can run on any thread, constructing `pending` is valid, but the direct await is rejected:

```bray
let pending = show(message);

await pending;
```

Starting the computation is accepted. The child runs on the main thread, and the parent waits for its outcome:

```bray
let task = show(message).start();
let outcome: RunResult<unit> = await task.join();
```

## Navigation

- [Language index](../index.md)
- [Async and concurrency index](../async-and-concurrency.md)
- Previous: [Cancellation](cancellation.md)
- Next: [Execution roots and product shutdown](execution-roots-and-product-shutdown.md)
