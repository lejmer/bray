# Dependency contracts

Bray does not have source-level lifetime parameters or source-level lifetime annotations.

Lifetime and capability dependency contracts are semantic conditions. Inside a body, the operations that produce a
value determine its dependency contract. Across a call, the callee's declaration determines it, as
[result dependencies](#result-dependencies) describes.

A dependency contract records the non-local requirements that must remain true for a value, access path, callable value,
trait view, async computation, task handle, or stored field to remain valid.

A dependency contract can include:

- storage that must remain alive,
- storage that must remain initialized,
- borrow capability that must remain active,
- mutation authority that must remain exclusive,
- scoped capability that must remain live,
- finalization or destruction obligations that must remain attached to the value,
- conditions whose validity depends on the same storage, capability, or ownership state.

The non-lexical storage roots include exact product instances and exact native-thread attachments. A product-static
borrow records the product and static instance that must remain available. A thread-local static borrow also records the
attachment on which the storage exists and can be used.

It can also contain an open run-transfer requirement. Such a requirement states that an owned subject and every
dependency it can carry must remain valid if ownership or access moves to a distinct task, native thread, or
synchronized shared owner. It identifies the destination run class and rejects creating-run borrows, incompatible thread
affinity, unsynchronized shared mutation, and lifecycle obligations that the destination cannot drive.

A structured thread owner can instead retain a creating-run borrow until the child terminates. The retained dependency
prevents conflicting source access and prevents the owner from outliving the reached storage. A detached or otherwise
unscoped independent run has no such owner and therefore cannot carry that borrow.

Source code doesn't write the dependency contract of each value. A declaration states the dependency contract of its
calls through its parameter modes and types, its result type, and its `borrows(...)` and `writes(...)` clauses. A
caller relies on that declaration and never on the callee's body. Changing a body therefore cannot change which calls
are accepted.

A generic body is checked with open dependency subjects for its type and value parameters. When an ordinary operation
transfers a generic value to a possibly independent run or shared owner, the operation carries an open run-transfer
requirement. The generic declaration neither assumes the value is transferable nor is rejected solely for that
transfer. The generic declaration's contract carries that requirement. Each concrete call or movement
instantiates it with the actual value contract and is accepted only when the destination preserves every resulting
dependency.

This rule applies to user code and standard-library code equally. A trusted private runtime operation that creates a
thread or publishes synchronized storage obtains the same boundary from the selected product ABI's compiler-readable
semantic contract. The private binding is associated with a closed binary ABI role during the trusted
product-and-standard-library build. Its source name or package receives no special recognition. Ordinary wrappers
are checked against that contract, and the substrate implementation is trusted. Public wrappers expose only their own
declared contracts, not the private role.

Open run-transfer requirements and the related synchronization, callback-root, cancellation, and visibility terms are
semantic contract metadata. They are not source predicates, traits, compiler-known types, implicit implementations, or
new syntax.

Each expression that produces a value or access path also produces a dependency contract.

Owned values carry the dependency contracts of their initialized subvalues.

Borrow values carry the reached storage, borrow capability, and invalidation requirements of the borrow.

Nullable values carry the dependency contract of their contained value only while present.

Product, union, tuple, array, and box values carry the dependency contracts of the parts they currently own or borrow.

Callable values carry the dependency contract of the callable declaration or lambda expression that produced them.

Lambda expressions do not capture enclosing local state.

A trait view carries the dependency contract of the access or storage form that contains the view, plus the requirements
of the implementation witness needed for the selected trait application.

A `Future<T>` carries the dependency contract of its retained computation state. A `Task<T>` preserves that contract
across the independent run boundary and adds the task-resolution obligation represented by the handle. Their value
contracts also preserve the deferred execution contract and guaranteed normal-completion postcondition template.
[Flow-state merging](../expressions/expression-results.md#flow-state-merge) retains only guarantees common to every
reachable producer.

An owned cleanup report carries the dependencies of its retained error values, including incidents left behind by a
normally completed call. A report can carry the dependencies of owned values moved into the call. It cannot retain a
borrow that the caller lent to the call through a shared or mutable borrow parameter or receiver. A borrow lent to a
synchronous call therefore ends at its normal return unless the call's [result dependencies](#result-dependencies) keep
it. This rule applies equally to calls through callable values. A call through a callable value relies on the callable
type's contract, even when the producer of the value is statically known.

Moving a value moves its dependency contract with the value.

Product-rooted dependencies can escape a callable and cross package or dynamic-library boundaries only when the
destination retains the provider product. Exact-thread-rooted dependencies can escape a callable only into an owner that
remains on that attachment. They pin a retained task while live.

An extern static reference and a dynamically resolved symbol carry the exact provider dependency on their raw pointer
result. A thread-local extern static additionally carries the exact native-thread attachment. Converting a raw code
pointer into a callable or anchoring a raw data pointer into a borrow preserves those roots on the resulting value.

A provider product cannot close or unload while a live external transitive dependency can reach its storage, entries,
callbacks, callable values, or code. A dependency owned by a static in the active teardown set instead orders consumer
cleanup before provider cleanup and is released when the consumer is destroyed. A native-thread attachment cannot detach
while a live dependency outside its scheduled thread-local static cleanup can reach its storage.

Static dependency templates, including generic selected-witness and target-dependent terms, are recorded in compiled
interfaces. Closed templates contribute lifecycle graph edges for product and thread cleanup.

Destroying, finalizing, cancelling, joining, assigning `none`, or otherwise resolving a value resolves or invalidates
the dependency contract carried by that value according to the operation's contract.

## Result dependencies

A call's result depends on the call's inputs only as the callee's declaration states.

A call **lends** a borrow through each parameter and receiver that its declaration takes by shared or mutable borrow.
Any other borrow in an input was already inside that input. It can be part of an owned argument, or it can be stored in
the storage that a lent borrow reaches.

The result can always depend on the borrows that were already inside the inputs, when its type can contain a borrow. It
can depend on a lent borrow only when its declared type has a place for a borrow. A borrow type is such a place, and a
type has one when one of its parts does. A type parameter, a type-valued trait member, and `Self` in a trait have none,
whatever type a call selects for them, unless the declaration's `with(...)` clause equates them to a type that has one.

```bray
func take<T>(pos slot: &mut Slot<T>) -> T
{
    ...
}

func get<T>(pos slot: &Slot<T>) -> &T
{
    ...
}
```

The result of `take` doesn't keep `slot` borrowed, also when `T` is a borrow type. That borrow was already inside the
slot, so the result still depends on the storage that it reaches. The result of `get` keeps `slot` borrowed.

A `borrows(...)` clause lists the lent borrows that the result can depend on. Each entry is an access path whose root is
a parameter, `self`, a static, or `external`. The result can depend on that root, and through it the result reaches only
storage within what the path reaches. `borrows()` states that the result depends on no lent borrow. A clause replaces
the rule about the declared type, so it can also name a borrow that the declared type has no place for.

```bray
func take_item(pos slot: &mut Slot<(&Item)>) -> &Item
    borrows()
{
    ...
}
```

Without the clause, the result of `take_item` could be a borrow of something inside the slot, so it would keep `slot`
borrowed.

An implementation of a trait member has the result dependencies of the trait's declaration. Its own `borrows(...)`
clause can narrow them.

The declaration behind a callable value can know the type that a type parameter stands for. The result of a call through
a callable value can therefore depend on every lent borrow when its type can contain a borrow, unless the callable type
has a `borrows(...)` clause.

The result dependencies of an async callable describe its completion value. The `Future<T>` that the call creates
depends on every input.

A result can depend on product-static storage without naming it. A result that depends on thread-local static storage
must name that static in its `borrows(...)` clause, because the dependency ties the result to the current native thread.

The kind of each dependency follows from the entry's type and the parameter's mode. A dependency through a borrow
requires the reached storage to stay alive and the borrow to stay active. An owned value moved into the call carries its
own dependency contract to the result.

```bray
func pick(pos left: &Item, right: &Item, use_left: bool) -> &Item
    borrows(left, right)
    when(use_left)
    {
        borrows(left)
    }
{
    if use_left
    {
        return left;
    }

    return right;
}
```

A `borrows(...)` clause is an upper limit. Every applicable clause holds, including clauses in `when(...)` groups whose
guards hold at entry. The result depends only on what every applicable clause allows. In the example, a caller that
passes `use_left = true` can change `right` while it keeps the result.

The body is checked against its declaration on every normal completion. A result that depends on a lent borrow that the
declaration doesn't allow is rejected.

## Navigation

- [Language index](../index.md)
- [Ownership and borrowing index](../ownership-and-borrowing.md)
- Previous: [Reborrowing and borrow values](reborrowing-and-borrow-values.md)
- Next: [Partial moves](partial-moves.md)
