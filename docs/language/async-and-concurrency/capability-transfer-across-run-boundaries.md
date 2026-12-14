# Capability transfer across run boundaries

A value can enter a started task or a native thread, and the result can come back, when its type is
[transferable](../contracts-and-trust/static-constraints.md#type-conditions) or when the run stays on the same thread.

Copyability does not make a type transferable.

The owner of the run keeps the borrows and scoped capabilities that entered it. They stay active until the run has
ended. Moving the owner is valid only when the new owner doesn't outlive them.

A borrow of thread-local static storage can't leave the body that creates it, like a borrow of a local variable.

A borrow of product-static storage can cross a run boundary while the product stays loaded. The type of a product static
[can be shared](../declarations/static-storage-declarations.md#declaration-surface) between threads.

There is no detached capability category. Work can outlive its creating block only by moving its `Task<T>`,
`std.thread.Thread<T>`, or `std.process.Process<T>` owner to another statically valid owner. The owner and all
dependencies remain source-visible obligations.

`std.thread` states in its `with(...)` clauses which values can enter a thread.

Child-process execution supplied by `std.process` is an ordinary library boundary whose checked protocol states which
values can be encoded, transferred, decoded, and owned on each side. A borrow, raw pointer, process-local resource, or
shared-memory authority cannot cross, also when its type is copyable.

The executable root itself is established by the product host. It owns the initial process and main-thread lifetime
guarantees but does not expose self-owning `Process<T>` or `Thread<T>` values to source.

## Navigation

- [Language index](../index.md)
- [Async and concurrency index](../async-and-concurrency.md)
- Previous: [Cancellation and memory visibility](cancellation-and-memory-visibility.md)
- Next: [Standard-library concurrency](standard-library-concurrency.md)
