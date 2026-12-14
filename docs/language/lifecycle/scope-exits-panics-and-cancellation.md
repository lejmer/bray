# Scope exits, panics, and cancellation

Scope exit resolves local ownership and lifecycle state for the scope being left. Initialized owned values whose
ownership remains in the scope are resolved. Moved values are not. Partially initialized values resolve only initialized
represented parts.

Reachable exits can carry different ownership and initialization states. Exits reaching the same continuation follow
[flow-state merging](../expressions/expression-results.md#flow-state-merge). A later operation must be valid for every
state that can reach it. Each exit separately resolves its lifecycle, capability, and task obligations.

In async execution, each lexical block is also a structured task boundary. Before ordinary reverse lifecycle resolution,
every unresolved task obligation whose owner ends at that boundary receives cancellation. Only after all requests have
been issued does normal lifecycle resolution wait for individual tasks. Dependency ordering ensures tasks resolve before
storage and capabilities they use.

Panic propagation and cancellation use ordinary lifecycle ordering after the task cancellation-broadcast phase. Cleanup
executes in a cancellation-shielded context when it can suspend.

An [unfinished value](finalization.md) ends by itself only on a failing exit. On a successful exit it must be finished
or moved to another owner.

A cleanup panic becomes or is attached to the task's `PanicReport` according to whether another panic is already active.

If a scope cannot resolve a lifecycle obligation or transfer it to a valid owner, the program is rejected.

For an unresolved `Task<T>`, `std.thread.Thread<T>`, or `std.process.Process<T>`, the check of a successful exit
includes the lifecycle of a possible unobserved `Completed(T)` payload. The finalizer of the standard-library process
owner can always return an error, so an unresolved `Process<T>` is rejected on every successful exit. Source consumes it
through `join()` or `cancel()` and handles the outer `Result`.

The executable root performs the same ownership and lifecycle checks before product shutdown. Root return does not
detach an unresolved child run.

After all root and foreign runs are quiescent, the product host resolves static owners. This is a terminal lifecycle
boundary rather than an ordinary source scope. It catches a static cleanup panic and
[reports](../async-and-concurrency/cancellation.md#cleanup-reports) it. Synchronous destruction and represented-part
destruction then complete exactly once, and cleanup continues for independent static nodes.

The same rule applies to thread-local static owners at native-thread detachment. Cleanup remains on the exact attached
thread.

## Navigation

- [Language index](../index.md)
- [Lifecycle index](../lifecycle.md)
- Previous: [Partial values and replacement](partial-values-and-replacement.md)
- Next: [Lifecycle requirements in traits](lifecycle-requirements-in-traits.md)
