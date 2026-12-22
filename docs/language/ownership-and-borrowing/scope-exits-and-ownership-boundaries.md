# Scope exits and ownership boundaries

A scope exit resolves local ownership state for that scope.

Initialized local owned values whose ownership remains in the scope are destroyed when the scope exits.

Values moved out of the scope are not destroyed as local owned values.

Partially initialized local values resolve only initialized subparts.

Reachable exits can carry different ownership and initialization states. Exits reaching the same continuation follow
[flow-state merging](../expressions/expression-results.md#flow-state-merge). A later operation must be valid for every
state that can reach it. Each exit separately resolves its destruction, finalization, capability, and other ownership
obligations.

A value can cross a boundary only when the destination can preserve every dependency contract carried by that value.

Boundaries include:

- returning from a callable,
- yielding from a value-producing region,
- storing into a field, variant payload, tuple element, array element, or box storage,
- assigning to an existing access path,
- passing an argument to a callable,
- transferring into an async computation or task,
- forming a trait view,
- using or exporting a declaration surface.

A destination preserves a dependency contract when every required storage, borrow, capability, and obligation stays
valid until the destination no longer uses or owns the value. Each use of the value, including cleanup that observes it,
is a use of the borrows in its dependency contract, so [borrow rules](borrow-rules.md) keep the borrowed storage from
ending before then.

Storing a dependency-carrying value never extends the source storage or scoped capability that the dependency requires.

If the destination could outlive required storage or a required scoped capability, the transfer is rejected.

If a dependency contract cannot be represented in the destination's declared semantic contract, the transfer is
rejected.

Storing into a product static requires every carried dependency to be rooted in the same product or in a provider
product that it retains. The [lifecycle dependency
graph](../declarations/static-storage-declarations.md#lifecycle-dependency-graph) cleans a retained provider after its
consumers. An exact-thread-rooted dependency cannot be stored in product-static storage.

Storing into a thread-local static requires every carried dependency to be rooted in the same exact attachment, its
owning product, or a provider product that the attachment's domain retains.

Function, method, constructor, lifecycle, lambda, async, and implementation bodies are checked against their declared
dependency contracts, including the [result dependencies](dependency-contracts.md#result-dependencies) and
[write sets](../callables/effects-and-capabilities.md#write-sets) their declarations state.

At each normal exit, the result value's dependency contract must be derived from parameters, receiver state, owned input
values, async or task state available to that body, or other storage and capabilities that outlive the returned value.

Returning a borrow of local storage that ends at the callable exit is rejected.

Returning a value that owns local state is valid when ownership moves into the result and the value's dependency
contract no longer depends on the local binding.

When multiple control-flow exits can produce a value, the merged dependency contract conservatively preserves every
dependency that can be required by any reachable exit unless language-defined contract reasoning establishes a narrower
alternative at the use site.

The expected result type, assignment target type, or overload result type does not invent missing dependency contracts.

Inside a body, the producing expression determines a value's dependency contract, which is checked against the
destination.

A declaration whose result, stored value, callable value, trait view, async computation, task handle, or lifecycle
value carries non-local dependencies exposes them through its declared contract: its parameter modes and types, its
result type, and its `borrows(...)` clause or the default it implies.

Callers must satisfy the exposed dependency contract when they use the declaration.

This is valid because the returned borrow depends on the `item` parameter:

```bray
func unchanged(pos item: &u8) -> &u8
{
    return item;
}
```

The returned borrow remains valid only while the storage reached through `item` remains valid and while the returned
borrow's capability requirements remain satisfied.

This is rejected because the returned borrow depends on local storage that ends at the function exit:

```bray
func bad() -> &u8
{
    let value: u8 = 1;

    return &value;
}
```

This type carries the dependency contract of its `data` field:

```bray
struct Cursor
{
    data: &[u8];
    index: usize;
}
```

A `Cursor` value cannot outlive the storage reached by `data`.

Example: these alternative fragments assume a mutable owned `file: File`, where `File.write(pos text: string)` is an
ordinary mutable method. A lambda cannot capture a borrow from an enclosing local binding:

```bray
let output = &mut file;

let writer = lambda (pos text: string)
{
    output.write(text);
};
```

This fragment is rejected because `output` is an enclosing local binding. Passing the state explicitly is accepted:

```bray
let write_line = lambda (pos output: &mut File, pos text: string)
{
    output.write(text);
};
```

## Navigation

- [Language index](../index.md)
- [Ownership and borrowing index](../ownership-and-borrowing.md)
- Previous: [Partial moves](partial-moves.md)
- Next: [Condition and borrow invalidation](contract-and-borrow-validity.md)
