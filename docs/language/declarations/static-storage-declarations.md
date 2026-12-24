# Static storage declarations

Syntax follows the [static declarations grammar](../syntax-grammar.md#static-declarations).

A static declaration introduces address-bearing storage owned by a Bray product or by one attached native thread within
a product.

```bray
static PROCESS_STATE: ProcessState = ProcessState.empty();

@thread_local
static THREAD_STATE: ThreadState = ThreadState.empty();
```

`static` declares product-static storage.

`@thread_local` changes a static declaration to thread-local storage with one realized instance for each exact
native-thread attachment.

A static declaration is valid only at module level. It occupies the ordinary lookup namespace and has ordinary
declaration visibility.

## Declaration surface

A Bray-owned static declaration has a required type and constant initializer.

```bray
internal static METRICS: Metrics = Metrics.empty();

@thread_local
static BUFFER<T, const CAPACITY: usize>: Buffer<T, CAPACITY>
    with(T: Element, disposable<T>()) = Buffer<T, CAPACITY>.empty();
```

Static declarations can have type parameters, const parameters, and `with(...)` constraints.

`extern static` composes the same address-bearing storage concept with provider-owned native storage. It has a required
type, no initializer, no generic parameters, and no Bray-owned lifecycle. Referencing it produces a provider-rooted raw
pointer rather than reading the value or creating a borrow.

```bray
using std.ffi.c;

@link(name = "c")
@symbol(name = "errno")
@thread_local
extern trusted static mut errno: std.ffi.c.Int;
```

The complete foreign-data contract is defined in
[Foreign data and symbols](../targets-layout-abi-and-raw-memory/foreign-data-and-symbols.md).

The declared type must have statically known finite size and alignment for every demanded closed instance. Dynamically
sized state is stored through a sized owner such as `box [T]`, `string`, or another sized storage representation.

The declared type must be [disposable](../contracts-and-trust/static-constraints.md#type-conditions), because no code
can finish a static when the product ends. The type of a product static must be
[transferable](../contracts-and-trust/static-constraints.md#transferable-types), because every thread can reach it. What
the [open storage](../targets-layout-abi-and-raw-memory/memory-field-types.md#what-the-basic-types-contain) in a static
contains must be self-contained. Neither the type of a thread-local static nor any part of it can state
`requires(main_thread_execution())`, because the static has an instance on every thread.

The initializer is checked as a generic constant-expression template under the declaration's constraints. Each demanded
closed instance evaluates that template under its exact substitution, selected implementation witnesses, and target
profile.

The initializer can create a type with runtime identity or lifecycle behavior, because the destination is one owned
storage instance. It does so by [const construction](../lifecycle/construction.md), which establishes the complete value
without runtime execution or resource acquisition. Lifecycle obligations attach to the static owner after
materialization. The static owner supplies the cleanup capacity they require.

The initializer must produce one fully initialized value of the declared type. It cannot perform runtime work, fail at
runtime, read a runtime value, or acquire a runtime resource. It can form a shared borrow of another demanded static
without reading that value, which records the exact dependency and target relocation.

Declaring, importing, re-exporting, or referencing a module never executes a static initializer. Static materialization
is product formation, not module execution.

Runtime construction remains explicit. A program that needs lazy, fallible, retrying, cached, or synchronized
initialization stores an ordinary state-machine value such as `std.sync.Once<T>` in the static and invokes that value
through an explicit source operation.

```bray
using std.sync;

static STATE: std.sync.Once<State> = std.sync.Once<State>();

func state() -> &State
{
    return STATE.get_or_init(create_state);
}
```

The state-machine contract determines concurrent publication, retry, cached failure, panic, cancellation, and reentrant
access. Only a completely initialized contained value can be published. A reentrant attempt to initialize the same state
machine must produce its specified failure outcome instead of waiting on itself indefinitely.

The exact standard
[Once-style contract](../async-and-concurrency/standard-library-concurrency.md#one-time-initialization) makes reentrancy
deterministic. Reaching the same cell again invalidates its owning initialization attempt and panics before waiting.
Catching that nested panic cannot make the invalidated attempt publishable, so an initialization cycle cannot become a
self-wait or publish a partial value.

Cross-static dependencies declared by initialization callables contribute lifecycle dependency templates. A closed
dependency cycle is rejected before execution. Runtime initialization cannot create an undeclared static dependency or
use dynamic control flow to weaken that rejection.

## Declaration identity and realized instance identity

The source-visible static declaration identity is its package identity, logical module path, declaration name, and
declaration kind. It is the identity preserved by lookup, visibility, re-export, and compiled interfaces. It does not by
itself identify live storage.

One declaration can produce multiple realized instances across substitutions, targets, products, and native threads.

The **canonical static instance identity** is the formally unique tuple containing:

1. the static declaration identity,
2. the normalized closed type and const substitution,
3. the exact selected implementation witnesses required by the declaration type, constraints, initializer, and retained
   value,
4. the selected target-profile identity,
5. the owning product-instance identity,
6. for a thread-local static, the exact native-thread attachment identity.

Product-static identity omits the sixth component.

Normalization follows the language's ordinary type, const, declaration, implementation, and target identities. No
source-unit order, call site, symbol spelling, or other order or grouping chosen by a conforming implementation is an
identity component.

Exactly one live storage instance exists for one canonical static instance identity. Every reference to that identity
observes the same address while the instance is available. Distinct closed substitutions, selected witnesses, target
profiles, product instances, or exact native-thread attachments produce distinct identities.

A type or const parameter that does not appear in the stored type still participates in identity. It can affect
constraints, initializer selection, implementation witnesses, or public API identity.

## Open templates and demand

A generic static declaration defines an open static-instance template. It does not allocate one type-erased instance and
does not allocate one instance per use.

A closed reference demands the one instance identified by its canonical identity. Demand can originate in source, an
imported generic body, an exported static surface, a retained callable or lifecycle contract, or another demanded static
initializer.

Compiled package interfaces preserve every reachable open static-instance template. A template records:

- declaration identity and visibility,
- generic parameters and constraints,
- declared type and constant initializer template,
- selected-witness requirements,
- target-property dependencies,
- product-rooted or exact-thread-rooted dependency template,
- lifecycle dependency template,
- whether the declaration is an externally retained product surface.

A consuming product instantiates imported and source-defined templates by the same rules. The consuming product does not
reinterpret the defining package's source origin, and demand that crosses a package or interface boundary does not
create another instance.

Realization is demand-driven. A private instance with no demand and no export or lifecycle retention requirement need
not be materialized. A demanded, exported, or lifecycle-bearing instance remains reachable until its ownership and
cleanup obligations are resolved.

Recursive specialization is valid when the transitive demand graph reaches a finite set of closed instance identities. A
demand chain that continually creates new substitutions is rejected. A direct or indirect initializer value cycle is
rejected when it requires reading a value before that value is fully materialized.

Constant address formation can participate in a finite cycle only when every use observes an address and no use reads an
unmaterialized value. Such a cycle must still satisfy the cleanup dependency rules.

## Storage access and movement

A static name or qualified static path produces an access path to the selected static instance.

The access path is fully initialized and observable while its product and, for thread-local statics, exact native-thread
attachment remain available.

Bray-owned static storage is an owner. Source expressions cannot move its value out, consume it, replace it, assign to
the whole storage, or destroy it directly.

An ordinary Bray static does not have a `mut` form. Direct mutable borrowing is rejected.

`static mut` is reserved for native-symbol storage that foreign code can mutate. It grants no source mutation authority,
and a source reference produces a raw pointer rather than a safe access path. Interior-mutation types remain the
ordinary source model for mutable product-static state.

Shared access can observe the value, copy a copyable subvalue, or form a shared borrow. Mutation is valid only through
interior mutation whose type or declaration contract provides the necessary atomic, synchronization, single-assignment,
or unique scoped capability.

A mutable borrow projected through an interior-mutation abstraction depends on the scoped capability that grants
exclusivity. It does not become an unrestricted mutable borrow of the static declaration.

Moving a borrow value obtained from a static moves only that borrow and its dependency contract. It never moves the
static value.

## Visibility and export

Static declarations are public by default. `internal` applies the ordinary declaration and module access rules.

A re-export preserves the static declaration identity. It does not create storage, duplicate an instance, change the
owning product, or perform initialization.

A reachable public static exports its declaration and open instance template through the compiled package interface.
Public access to a product static carries a dependency on the provider product. Public access to a thread-local static
additionally carries the exact native-thread attachment dependency.

A Bray source export is not an ABI data-symbol export. `@symbol(...)` explicitly publishes one non-generic Bray-owned
static as a native data symbol. `extern static` explicitly imports provider-owned native storage. Both follow the
foreign-data representation, trust, mutability, provider-retention, and target-availability rules. No foreign caller can
acquire an untracked safe Bray borrow merely from a symbol address.

## Product-rooted dependencies

A borrow from product-static storage has a product root in its inferred dependency contract. It remains an ordinary
borrow type in source and requires no source lifetime parameter.

The product root records the exact owning product instance and static instance that must remain live and initialized.

Such a borrow can escape a function, survive a creating run, and be stored in another value when the destination
preserves the provider-product dependency. The borrow can also enter another run, because the type of a product static
is shareable between threads.

A value stored into a product static can depend only on storage rooted in the same product or in a provider product that
it retains. The [lifecycle dependency graph](#lifecycle-dependency-graph) cleans a retained provider after its
consumers, so that storage outlives the stored dependency. It cannot carry a dependency on lexical storage, a task, a
native-thread attachment, an unretained foreign entry, or another shorter-lived root.

A dependency on a dynamically loaded provider retains that provider product. An external borrow, callable, callback
registration, loaded-data view, owner, or static outside the active teardown set prevents the provider from entering
cleanup or unloading while it can reach provider storage or code.

Every provider dependency retains code and product statics together. Reports, typed payloads, symbols, callbacks and
borrowed data follow this rule. There is no code-only retention exception or selective static-cleanup proof. Closing
entry rejects new admission while existing owners keep the authority needed for completion and disposal.

A dependent static inside the active teardown set is different. Its retained provider edge participates in cleanup
ordering, so the consumer static is destroyed and releases the edge before provider cleanup begins. Waiting for that
internal edge before cleaning the consumer would deadlock and is not a valid shutdown step.

Dependency retention is transitive. Entry closes admission but does not invalidate any dependency. Runtime services and
provider code remain available until external roots have resolved and every internal consumer cleanup edge has been
released in dependency order.

## Exact-thread-rooted dependencies

A thread-local static instance belongs to one exact native-thread attachment in one product.

For a Bray-owned native thread, the attachment spans that thread's Bray entry through its exit cleanup. For a foreign
native thread, the product attachment begins at the outermost successful attach and ends at its matching detach.
Reattaching after a completed detach establishes a new exact attachment identity.

A borrow from thread-local static storage carries both the owning product root and the exact attachment root. It can't
leave the body that creates it, like a borrow of a local variable. The body can lend it to calls, and to tasks and
threads that end before the borrow does. The same rules apply to a borrow of thread-local storage that a body reads from
another thread-local static.

An async body that keeps such a borrow across an `await` must declare
[`requires(same_thread_execution())`](../async-and-concurrency/execution-requirements.md#which-thread-runs-a-task).
Otherwise the body could continue on another thread, and the thread that owns the storage could end before the borrow
does. A borrow that the awaited computation or an unfinished task still holds counts as kept.

A product static cannot retain a thread-local dependency. One thread-local static instance can retain a dependency on
another instance from the same exact attachment or on a product static whose product outlives the attachment.

Prefer explicit state transfer through `std.thread.start` or `std.thread.run` when the state belongs to one child thread
and does not need ambient lookup. The creating run transfers the `State` value to the entry callable, which keeps
ownership and lifecycle visible in ordinary source. Use a thread-local static when independently called code needs the
attachment-local storage identity.

## Product ownership forms

A compiled library interface contains static templates but owns no live runtime storage by itself.

A static-library archive contains realizations and retention metadata for later product formation. Its selected static
instances belong to each final consuming product instance.

An executable product owns its realized product statics until executable product cleanup completes.

A test product owns one set of realized product statics across all of its test entries. An individual test does not own
or clean those statics.

A shared-library product owns instances distinct from every executable, test, static-link consumer, and separately
loaded shared-library product. Two independently loaded product instances never coalesce static storage, even when their
source package, substitution, witnesses, and target profile match.

A dynamic-library handle owns or retains the loaded product instance. Exported entries, borrows, callbacks, callable
values, and data views retain that product according to their dependency contracts.

A foreign entry is a run within the entered product, not another static owner. It must acquire the product entry
dependency and a native-thread attachment before accessing product or thread-local statics.

## Static lifecycle state

A demanded product-static instance proceeds through these semantic states:

```text
demanded
    -> materialized and initialized
    -> available to product entries
    -> entries closed
    -> finalized
    -> destroyed
```

A demanded thread-local static instance proceeds through the corresponding states within one exact attachment:

```text
attached and demanded
    -> materialized and initialized
    -> available on the exact thread
    -> attachment closing
    -> finalized on the exact thread
    -> destroyed on the exact thread
```

Materialization evaluates only the constant initializer. Runtime initialization managed inside the stored value has that
type's ordinary initialization and publication state. Cleanup resolves only the contained state that the value actually
owns.

An instance becomes unavailable through static access paths before its finalizer or destructor runs. Its lifecycle
operation keeps direct cleanup authority over the owned value and can access dependencies declared by its lifecycle
contract. Cleanup code cannot create new static instances, begin new runtime initialization, publish a new escaping
static borrow, or reopen product entry.

Each materialized static instance has exactly one cleanup owner. The product host owns product-static cleanup. The exact
native thread attachment owns thread-local static cleanup, with the product host retaining the attachment obligation
until cleanup completes.

## Lifecycle dependency graph

Every realized static instance is a node in a lifecycle dependency graph.

An edge `A -> B` means that cleanup of `A` can require `B` to remain available. Therefore `A` is finalized and destroyed
before `B`.

Edges arise from:

- stored dependencies that lifecycle resolution can observe or release,
- constant-initializer dependency templates whose reached value or lifecycle can be observed,
- finalizer and destructor access contracts,
- selected implementation witnesses used by lifecycle behavior,
- callable or callback dependencies retained in the static,
- provider-product ownership retained by the static.

Generic and imported templates retain open dependency edges. Product formation instantiates closed edges. A safe
operation that installs a runtime-selected provider dependency must retain that provider and preserve an acyclic cleanup
relation before the dependency becomes reachable.

One **static cleanup domain** contains the statics directly owned by one product instance or one exact native-thread
attachment. Product statics and each attachment's thread-local statics therefore belong to separate domains.

Within one cleanup domain, cleanup uses a deterministic topological order. When independent nodes are simultaneously
eligible, the least static cleanup order key runs next. The key is the tuple of the instance identity's declaration
identity, normalized closed substitution, selected implementation witnesses, and target-profile identity, compared in
that order. The product or attachment identity is not compared because it is constant within the domain.

Substitution entries follow generic-parameter declaration order. Selected-witness entries are sorted by requirement
declaration identity, and each entry compares its requirement identity, selected implementation identity, and closed
implementation substitution. Target-profile terms follow target-property path order.

Each key component uses the language-defined stable structural total order. Named identities compare package identity,
logical module path segments, declaration name, and declaration-kind name in that order. Each textual identity atom
compares its exact UTF-8 spelling as unsigned bytes. Sequences compare element by element, with a shorter equal prefix
first. Normalized type, const, witness, and target terms compare their normalized constructor identity first, then
arity, then ordered child terms recursively. Boolean leaves order `false` before `true`. Integer leaves compare
mathematical value. Character and string leaves compare Unicode scalar sequences. Floating-point leaves use the IEEE 754
`totalOrder` relation for their declared width. Other fixed byte leaves compare lexicographically as unsigned bytes.
This order never uses hashes, addresses, demand order, allocation order, symbol spelling, or any other order chosen by a
conforming implementation.

An edge between domains imposes domain precedence. A thread-local consumer domain completes before a product domain it
retains, and a consumer-product domain completes before a retained provider-product domain. Independent domains may
clean concurrently, so the language defines no global execution order between them. Each domain retains its own
deterministic node order. A report from static cleanup names its domain and node.

A lifecycle dependency cycle is rejected. An address-only dependency cycle with no initialization read, retained owner,
finalizer, destructor, represented-part cleanup, or other ordering requirement can coexist for the common enclosing
lifetime. Its nodes become unavailable together at their common owner closure, and no cleanup precedence edge requires
one node to outlive another.

## Entry closure and product cleanup

A teardown operation has a **teardown set** containing the cleanup domains whose product or attachment owners are
closing in that operation. An external root is a live dependency whose owner is not a static node in that set. A
static-owned dependency between two domains in the set is an internal cleanup edge, not an external root.

The host fixes the teardown set before closing admission. Starting from the requested product owners and their
attachments, it repeatedly includes a retained provider domain exactly when every remaining owner that can keep that
provider live is a static node already in the set. A provider with any owner outside the set stays outside it. Releasing
an edge to that provider during consumer cleanup does not close the provider unless a later teardown operation
independently makes it eligible.

A product with runtime storage follows this order:

1. Materialize demanded product statics and the product host tables needed to own them.
2. Open source and foreign entry.
3. Execute roots and allow demand-driven thread-local static materialization on attached threads.
4. Close new source entry, foreign entry, callback entry, and native-thread attachment for the teardown set.
5. Check cleanup eligibility against in-flight runs and external roots reaching domains in the teardown set.
6. Clean each eligible attachment domain on its exact thread and complete detachment.
7. Clean eligible product domains. Each consumer domain completes before a provider domain it retains.
8. Shut down runtime threads, platform services, loaders, and host resources that static cleanup could require.

Step 5 does not wait for external roots to disappear. A blocked explicit shutdown attempt returns a retryable retained
status with the caller's unresolved owner. The resident host keeps product storage and its admitted fallback duty.
Steps 6 and 7 begin only for eligible domains. They destroy consumer statics and release internal provider edges without
waiting on those edges beforehand. Merely transferring an external owner preserves its dependency. Cleanup remains
blocked until that dependency ends or becomes a valid internal cleanup edge in a subsequent teardown set.

The report handler and any required scheduler, threads, platform services, allocator and provider products remain
available until all static finalization, destruction, and represented-part cleanup that can use them is complete.

For a test product, step 4 begins only after every selected test root has resolved. Static cleanup failure is reported
for the test product and is not assigned to an arbitrary test entry.

## Thread attachment and detachment

A Bray-owned thread attaches to each entered Bray product before executing product code. Normal or abnormal thread exit
closes its entries, resolves its runs, and cleans its thread-local statics before the native thread lifetime ends.

An exported ABI entry attaches an otherwise foreign native thread before establishing the Bray run. Nested entries reuse
the same attachment and increment its entry ownership. The matching outer detach can complete only after nested and
asynchronous work, callbacks, tasks that stay on that thread, and exact-thread-rooted dependencies have resolved.

Thread-local static cleanup executes on the exact attached native thread. Detach cannot transfer that work to another
native thread.

Product teardown closes new attachments. Existing attachments prevent terminal release until their exact-thread cleanup
and detachment complete. A blocked shutdown attempt preserves pending ownership and the services required for that work.
If a foreign host abandons an attachment or ends a thread without satisfying its detach contract, graceful product
unload cannot claim to have completed. Catastrophic process or host termination remains outside source lifecycle
guarantees.

## Cleanup failures

Static values use ordinary lifecycle selection and ordering. A finalizer runs before the destructor and represented-part
destruction. The type of a static is disposable, so its finalizer can't return an error. Cleanup can still panic.

Cleanup for one materialized instance begins at most once. Once it begins, the cleanup owner drives that instance to
`destroyed` exactly once, including when finalization panics.

The static cleanup boundary catches a panic and [reports](../async-and-concurrency/cancellation.md#cleanup-reports) it.
Synchronous destruction and represented-part destruction then complete exactly once.

Cleanup continues for other eligible nodes in the domain's deterministic order.

An executable or test host maps a panic in static cleanup to a product-level failure after cleanup finishes. A
shared-library unload operation reports cleanup failure through its host contract. No failure permits code or provider
storage to unload while a dependency can still reach it.

## Navigation

- [Language index](../index.md)
- [Declarations index](../declarations.md)
- Previous: [Constant declarations](constant-declarations.md)
- Next: [Predicate declarations](predicate-declarations.md)
