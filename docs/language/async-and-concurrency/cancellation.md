# Cancellation

Cancellation is a cooperative abnormal exit from an incomplete run. Every executable root, async task, standard-library
native thread, and conforming child-process root has a logical cancellation state.

A run enters cancellation in either of two ways:

- an owner or host requests cancellation and the run later observes the pending request,
- `try RunResult.Cancelled` forwards an already observed child-run cancellation into the current run.

A request marks the run's cancellation state and wakes it when its execution domain supports a cancellation-aware wait.
Repeated requests are idempotent. Requesting cancellation does not itself prove completion.

Forwarding `RunResult.Cancelled` marks the current run as cancellation-requested and immediately commits the current
control path to cancellation cleanup. It does not wait for another checkpoint. Lifecycle bodies therefore observe
cancellation as requested while resolving that path.

The public `std.run` declarations for cancellation are:

```bray
func cancellation_requested() -> bool;
func checkpoint();
```

These declarations belong to `std.run`. `cancellation_requested()` reports the current run's logical request state.
Outside [shielded cleanup](#cleanup-shielding), `checkpoint()` enters cancellation when a request is pending. Otherwise
it returns normally. Neither declaration is built-in.

Each run domain adds its own observation operations:

- an async task observes before await suspension, after await resumption, at `std.task.checkpoint()`, and in
  cancellation-aware async operations.
- a native thread observes at `std.thread.checkpoint()`, `std.run.checkpoint()`, and cancellation-aware blocking
  operations.
- an async executable root uses the task observation rules on the main thread.
- a synchronous executable root observes at `std.run.checkpoint()` and cancellation-aware synchronous standard-library
  operations.
- a conforming child-process host maps a parent cancellation message into cancellation of its executable root.
- a trusted foreign execution root observes only at points declared by its trusted contract.

After observation or forwarding, the run stops ordinary body execution and resolves initialized state through
abnormal-exit lifecycle ordering. An async task also cancels its currently directly awaited child computation.
Cancellation does not produce the callable's ordinary result type. An uncaught cancellation reaches the current run
boundary as `RunResult.Cancelled` unless cleanup panics or normal completion won a permitted request race before
cancellation was committed.

Pure computation containing no checkpoint or cancellation-aware operation can delay a request indefinitely. Bray does
not preempt arbitrary source instructions. A conforming implementation should warn about a reachable async cycle that
has no cancellation observation opportunity. Such a cycle does not affect program validity.

## Cleanup shielding

Cancellation cleanup executes in a shielded context. The original request remains observable, but automatic delivery of
further cancellation is masked until cleanup completes. Cleanup can await asynchronous finalizers and runtime
operations. Repeated requests do not interrupt a finalizer halfway through.

## Cleanup reports

Cleanup can produce a failure that no code can receive. Examples are an error from a finalizer on a [failing
exit](../lifecycle/finalization.md), an error from an `exit` body while another outcome is already pending, and a panic
of a child run whose owner is being cancelled.

Such a failure is reported when it happens, on the thread where it happens. A report contains the error value or the
panic report, its type, the declaration that failed, and the source location.

The product has one report handler. Unless the product selects another one, it writes each report to the standard error
stream. The handler gets the failure by shared borrow. When the handler returns, the failure ends like a value on a
failing exit.

A report doesn't change the result of the function, task or thread. A finalizer that returns an error therefore doesn't
change `Cancelled` into `Panicked`.

A cleanup panic is different. The run boundary then reports `RunResult.Panicked`. The cleanup panic becomes the primary
`PanicReport` unless a panic was already active. Later panics are attached to the primary report in order. Destroying a
`PanicReport` also ends the attached reports.

Destructors therefore remain synchronous, infallible, and last-resort representational cleanup. No cancellation-specific
lifecycle declaration, parameter, or modifier exists.

A lifecycle body that needs to select graceful behavior can call `std.run.cancellation_requested()`. Task- and
thread-specific helpers delegate to the same logical state. These functions are ordinary standard-library declarations,
not keywords or built-in source names.

## Navigation

- [Language index](../index.md)
- [Async and concurrency index](../async-and-concurrency.md)
- Previous: [Structured task scope exit](structured-task-scope-exit.md)
- Next: [Execution requirements](execution-requirements.md)
