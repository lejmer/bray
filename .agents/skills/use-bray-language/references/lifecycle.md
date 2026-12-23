# Lifecycle

The detailed rules are defined in the following sections:

- [Lifecycle requirement fulfillment](https://github.com/lejmer/bray/blob/develop/docs/language/types/traits.md#lifecycle-requirements-in-traits).
- [Lifecycle selection](https://github.com/lejmer/bray/blob/develop/docs/language/lifecycle/lifecycle-selection.md).
- [With lifecycle behavior](https://github.com/lejmer/bray/blob/develop/docs/language/lifecycle/with-expressions.md).

**Specification:** [Lifecycle](https://github.com/lejmer/bray/blob/develop/docs/language/lifecycle.md)

## Contents

- [Lifecycle model and order](#lifecycle-model-and-order)
- [Construction](#construction)
- [Finalization and destruction](#finalization-and-destruction)
- [Cleanup backing](#cleanup-backing)
- [Scoped use](#scoped-use)
- [Lifecycle requirements in traits](#lifecycle-requirements-in-traits)
- [Partial values and replacement](#partial-values-and-replacement)
- [Scope exit, cancellation, and static cleanup](#scope-exit-cancellation-and-static-cleanup)
- [Choose the lifecycle mechanism by intent](#choose-the-lifecycle-mechanism-by-intent)

## Lifecycle model and order

**Core model:** A fully initialized owned value carries the construction, finalization, destruction, represented-part, scoped-capability, and dependency obligations declared by its concrete type. Bray tracks those obligations through moves, partial states, control flow, panic, cancellation, and static ownership so each live obligation is transferred or resolved exactly once.

When every lifecycle kind applies, the order is:

```text
construct -> ordinary use -> enter -> with body -> exit -> finalize -> destruct -> represented-part destruction
```

Only applicable stages run. `enter` and `exit` belong to `with`, finalization belongs to values with finalization obligations, destruction belongs to fully initialized values with destruction behavior, and represented-part destruction resolves remaining initialized fields or the active union payload.

Lifecycle declarations can live in an eligible type body or inherent implementation. The type body and all inherent implementations share one typed slot for the primary constructor, finalizer, destructor, scope enter, and scope exit. Named constructors use ordinary type-associated names. Lifecycle declarations, ordering, contracts, execution mode, and result shape are part of public API compatibility.

## Construction

```bray
struct Connection
{
    handle: Handle;
    mut open: bool;

    construct(pos endpoint: &Endpoint) -> Result<Self, ConnectError>
    {
        let handle: Handle = try connect(endpoint);

        return Ok(
            {
                handle = handle,
                open = true,
            }
        );
    }

    internal construct detached(pos handle: Handle) -> Self
    {
        return
        {
            handle = handle,
            open = false,
        };
    }
}

func create_connections(pos endpoint: &Endpoint, pos handle: Handle) -> Result<ConnectionPair, ConnectError>
{
    let active: Connection = try Connection(endpoint);
    let detached: Connection = Connection.detached(handle);

    return Ok(
        {
            active = active,
            detached = detached,
        }
    );
}
```

`construct(...)` is the primary [constructor](https://github.com/lejmer/bray/blob/develop/docs/language/lifecycle/construction.md) and is selected through `Connection(...)`. `construct detached(...)` is a named constructor and is selected through `Connection.detached(...)`. A constructor is synchronous, has no receiver or `self` binding, and returns `Self` or `Result<Self, E>`.

A constructor declared with `const construct` can also run at compile time, under the same rules as a `const func`. A static or a constant can then use it directly, as in `static TOTAL: std.sync.Mutex<i32> = std.sync.Mutex<i32>(0);`. `const` is always written, never inferred.

Defaults and represented parts are initialized before the value becomes observable as a complete value. If construction exits through `Result.Error`, panic, or cancellation, Bray resolves only the temporaries, capabilities, and represented parts that were initialized before the exit.

## Finalization and destruction

The [completion and ownership-end contrast](https://github.com/lejmer/bray/blob/develop/docs/language/lifecycle/finalization.md#completion-and-ownership-end-example)
shows an unresolved fallible finalizer rejected at normal scope exit and an ordinary operation that establishes
completion before that exit.

```bray
struct BufferedLog
{
    mut buffer: Buffer;
}

impl BufferedLog
{
    finalize() -> Result<unit, FlushError>
    {
        return flush_buffer(&mut self.buffer);
    }
}

impl Connection
{
    async finalize() -> Result<unit, CloseError>
    {
        if self.open
        {
            try await flush_and_close(&mut self.handle);
            self.open = false;
        }

        return Ok(unit);
    }

    trusted destruct()
        uses(foreign_call)
    {
        if self.open
        {
            trusted abandon_handle(self.handle);
            self.open = false;
        }
    }
}
```

A `BufferedLog` flush can fail but does not suspend, so its finalizer is synchronous. A `Connection` close can suspend, so its finalizer is asynchronous.

A [finalizer](https://github.com/lejmer/bray/blob/develop/docs/language/lifecycle/finalization.md) receives an implicit mutable `self`, can be synchronous or asynchronous, and returns `unit` or `Result<unit, E>`. It leaves the value fully initialized. Checked postconditions determine completion even after `Result.Error`. A retryable error retains or returns the unresolved owner. A terminal error can remain observable after cleanup completes.

Available facts proving `executes(pure, total)` and a known `unit` or `Ok(unit)` outcome discharge the completed whole-value
finalizer step before optimization. Destruction, represented parts and backing release keep their obligations. `total`
alone permits errors and proves neither cleanup completion nor safe ordinary destruction. Pending possibly fallible
implicit finalization is rejected at normal ownership end. Complete the obligation, transfer it or explicitly adopt a
valid fallback ownership form. Result and nullable wrappers preserve the contained obligation.

A [destructor](https://github.com/lejmer/bray/blob/develop/docs/language/lifecycle/destruction.md) receives an implicit consuming mutable `self`, is synchronous and infallible, and returns `unit`. It can consume or destroy represented parts. Any represented parts still initialized when it returns are then destroyed in their type-defined order.

Finalization and destruction are selected from the concrete value. A trait view does not replace the type-wide lifecycle behavior.

## Cleanup backing

An owner secures physical backing for mandatory cleanup before its obligation becomes live. Concrete size, alignment and
lifetime govern admission. Scalar credits alone are insufficient. A concrete type's local allowance remains uniform
through ownership even when current-value completion evidence skips a finalizer. Moves and wrapping transfer existing
allowances, while aggregates admit only additional local needs. Transferred activation, result or incident backing stays
owned through its last user. Application finalizer allocations and explicit retries remain ordinarily fallible.

See [cleanup capacity](https://github.com/lejmer/bray/blob/develop/docs/language/async-and-concurrency/async-representation-and-storage.md#cleanup-capacity).

## Scoped use

```bray
struct Database
{
    mut state: DatabaseState;

    mut enter() -> Result<Transaction, TransactionError>
    {
        return begin_transaction(&mut self.state);
    }

    async exit(pos transaction: Transaction) -> Result<unit, TransactionError>
    {
        return await finish_transaction(transaction);
    }
}

async func update_record(pos database: &mut Database, pos record: Record) -> Result<usize, TransactionError>
{
    let count: usize = try with transaction: Transaction = database
    {
        try transaction.write(record);

        yield transaction.changed_count();
    };

    return Ok(count);
}
```

The initializer is evaluated once. The selected [`enter`](https://github.com/lejmer/bray/blob/develop/docs/language/lifecycle/scoped-use.md) declaration receives access according to its receiver mode and produces the scoped capability matched by the binding pattern. A default receiver is shared. `mut`, `consume`, and `consume mut` select mutable, consuming, and consuming-mutable entry.

`exit` has no receiver. Its single parameter receives the capability produced by the matching `enter`, and it can reach the original value only through access carried by that capability. Both declarations can be synchronous or asynchronous. `enter` requires a result clause, while `exit` can omit `-> unit`.

The `with` body runs after successful `enter`. In value-producing context it yields exactly one result, which remains pending until `exit` completes. `exit` runs on every path leaving an entered body, including normal completion, `yield`, `return`, loop control, propagation, panic, and cancellation. The matching `exit` runs before body-local destruction, expression completion, and propagation of the body's control-flow outcome. An `enter` failure completes the `with` expression before capability binding and body evaluation.

An irrefutable pattern can unpack the capability:

```bray
func read_snapshot(pos store: &Store) -> Snapshot
{
    return with (stored, version): (&StoreView, Version) = store
    {
        yield Snapshot.from_view(stored, version = version);
    };
}
```

The annotation describes the capability value produced by `enter`. It does not select the lifecycle declaration.

## Lifecycle requirements in traits

```bray
trait DurableResource<Lease>
{
    async finalize() -> Result<unit, ResourceError>;

    destruct();

    mut enter() -> Result<Lease, ResourceError>;

    async exit(pos lease: Lease);
}

trait Openable
{
    static func open(pos path: &Path) -> Result<Self, ResourceError>;
}

impl File(DurableResource<FileLease>)
{
    mut enter() -> Result<FileLease, ResourceError>
    {
        return acquire_file_lease(&mut self);
    }

    async exit(pos lease: FileLease)
    {
        await release_file_lease(lease);
    }
}
```

[Trait lifecycle requirements](https://github.com/lejmer/bray/blob/develop/docs/language/lifecycle/lifecycle-requirements-in-traits.md) end with a semicolon. Traits can require `finalize`, `destruct`, and paired `enter` plus `exit`. Constructor requirements use static callable members returning `Self` or `Result<Self, E>`.

The concrete subject supplies compatible type-wide finalization and destruction. A trait implementation can define only the `enter` and `exit` bodies required by that exact trait, as shown above.

## Partial values and replacement

```bray
struct Packet
{
    mut payload: Payload;
    receipt: Receipt;

    destruct()
    {
        record_packet_close(&self.receipt);
    }
}

func replace_payload(pos mut packet: Packet, pos replacement: Payload) -> Packet
{
    let previous: Payload = packet.payload;

    consume_payload(previous);
    packet.payload = replacement;

    return packet;
}
```

Under the [partial-value rules](https://github.com/lejmer/bray/blob/develop/docs/language/lifecycle/partial-values-and-replacement.md), moving `packet.payload` makes `packet` partial. Because `Packet` declares a whole-value destructor, every reachable path must reinitialize that field before ownership ends or the packet is used as a complete value. Reinitializing the field restores a complete value before returning it. A type without whole-value lifecycle behavior may remain partial at scope exit, where only its initialized represented parts are resolved.

Whole-value replacement first resolves the old complete value through finalization, destruction, and represented-part destruction, then initializes the new value at that access path. Union replacement does the same for the old active payload. Assigning `none` resolves the old present value before making a nullable access path absent.

## Scope exit, cancellation, and static cleanup

Every reachable scope exit must agree on ownership, initialization, borrows, capabilities, effects, task obligations, and lifecycle state. A moved value is no longer resolved by its old scope. A partial value resolves only initialized represented parts.

Async block exit first broadcasts cancellation to unresolved tasks owned by that boundary. Lifecycle resolution then waits according to dependency order before storage and capabilities used by those tasks are released.

Panic and cancellation preserve ordinary lifecycle order. Cleanup that can suspend runs in a cancellation-shielded context. If fallible finalization fails during abnormal cleanup, Bray records a suppressed cleanup incident and continues through the synchronous destructor and represented-part destruction fallback. Normal ownership end follows checked completion state and cannot silently abandon an unresolved obligation.

[Product and thread-local statics](https://github.com/lejmer/bray/blob/develop/docs/language/declarations/static-storage-declarations.md#static-lifecycle-state) use the same value-level order. Their product host or exact native-thread attachment resolves each materialized instance once in dependency order with deterministic structural ties. Registration order is not semantic. A static needed by cleanup stays live until that work and its internal incidents finish. Exact-thread cleanup stays on its attachment thread.

## Choose the lifecycle mechanism by intent

| Intent                                    | Bray surface                                                                                                                            |
|-------------------------------------------|-----------------------------------------------------------------------------------------------------------------------------------------|
| Establish a complete value                | [`construct(...) -> Self` or `Result<Self, E>`](https://github.com/lejmer/bray/blob/develop/docs/language/lifecycle/construction.md)    |
| Complete fallible or asynchronous cleanup | [`finalize`](https://github.com/lejmer/bray/blob/develop/docs/language/lifecycle/finalization.md)                                       |
| Perform universal synchronous teardown    | [`destruct`](https://github.com/lejmer/bray/blob/develop/docs/language/lifecycle/destruction.md)                                        |
| Grant temporary scoped authority          | [`enter` plus `exit`](https://github.com/lejmer/bray/blob/develop/docs/language/lifecycle/scoped-use.md)                                |
| Use a scoped capability                   | [`with pattern = initializer { ... }`](https://github.com/lejmer/bray/blob/develop/docs/language/lifecycle/with-expressions.md)         |
| Require lifecycle behavior generically    | [Trait lifecycle requirements](https://github.com/lejmer/bray/blob/develop/docs/language/lifecycle/lifecycle-requirements-in-traits.md) |
| Move one represented part                 | [Partial values](https://github.com/lejmer/bray/blob/develop/docs/language/lifecycle/partial-values-and-replacement.md)                 |

**Remember:** Construct complete values, finalize obligations that can fail or suspend, destruct synchronously and infallibly, pair scoped entry with exit, and run whole-value lifecycle behavior only while the value is fully initialized.
