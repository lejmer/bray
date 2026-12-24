# Async and Concurrency

**Specification:** [Async and concurrency](https://github.com/lejmer/bray/blob/develop/docs/language/async-and-concurrency.md)

## Contents

- [Async computations](#async-computations)
- [Awaiting and starting](#awaiting-and-starting)
- [Task results and obligations](#task-results-and-obligations)
- [Execution requirements and entrypoints](#execution-requirements-and-entrypoints)
- [Product shutdown ownership](#product-shutdown-ownership)
- [Trusted runtime boundaries](#trusted-runtime-boundaries)
- [Cooperative cancellation](#cooperative-cancellation)
- [Cross-run state and synchronization](#cross-run-state-and-synchronization)
- [Atomic storage and ordering](#atomic-storage-and-ordering)
- [Standard-library concurrency](#standard-library-concurrency)
- [Choose the boundary](#choose-the-boundary)

## Async computations

**Core model:** An async call evaluates its receiver and arguments, then returns an inactive owned `Future<T>`. Its owner carries every captured dependency and lifecycle obligation until the computation is driven or resolved.

The examples assume suitable application types, ordinary imports, and the helper functions named in their bodies.

```bray
async func fetch(pos request: Request) -> Response
{
    return await send(request);
}

func deferred_fetch(pos request: Request) -> Future<Response>
{
    return fetch(request);
}

struct Client
{
    endpoint: Endpoint;

    async func request(pos request: Request) -> Response
    {
        return await send_to(&self.endpoint, request);
    }
}

func request_handler() -> async func(pos request: Request) -> Response
{
    return async lambda(pos request: Request) -> Response
    {
        return await fetch(request);
    };
}

struct Session
{
    connection: Connection;

    async finalize() -> Result<unit, CloseError>
    {
        return await close_connection(&self.connection);
    }
}
```

An `async func(...) -> T` and an ordinary `func(...) -> Future<T>` are different callable types. The ordinary function above merely forwards an existing future.

`Future<T>` is move-only protected state. Storing an inactive future transfers its captured values, borrows, capabilities, and lifecycle obligations into the new owner. Resolving that owner without driving the future destroys its captures without executing the async body.

See [async functions and computations](https://github.com/lejmer/bray/blob/develop/docs/language/async-and-concurrency/async-functions-and-computations.md), [async representation and storage](https://github.com/lejmer/bray/blob/develop/docs/language/async-and-concurrency/async-representation-and-storage.md), and [captured state](https://github.com/lejmer/bray/blob/develop/docs/language/async-and-concurrency/captured-state.md).

## Awaiting and starting

`await` consumes a `Future<T>` and composes the computation directly into the current asynchronous run. `.start()` consumes the future, creates an independent structured task, and returns the sole `Task<T>` owner.

```bray
async func direct(pos request: Request) -> Response
{
    let pending: Future<Response> = fetch(request);

    return await pending;
}

async func concurrent(pos first: Request, pos second: Request) -> (Response, Response)
{
    let first_task: Task<Response> = fetch(first).start();
    let second_task: Task<Response> = fetch(second).start();

    let first_result: Response = try await first_task.join();
    let second_result: Response = try await second_task.join();

    return (first_result, second_result);
}
```

Call `.start()` in an active async context to begin a task. The selected execution lane must satisfy the async callable's requirements.

Write recursive async calls directly. The compiler supplies stable frame storage for suspended recursive depth, and `start()` establishes task-owned storage before the first resume.

See [await expressions](https://github.com/lejmer/bray/blob/develop/docs/language/async-and-concurrency/await-expressions.md) and [starting tasks](https://github.com/lejmer/bray/blob/develop/docs/language/async-and-concurrency/starting-tasks.md).

## Task results and obligations

`Task<T>` is a move-only handle and a structured obligation. Both observation methods consume the handle and return an inactive `Future<RunResult<T>>`. Driving a join future observes the run. Driving a cancellation future first requests cooperative cancellation and then observes the run.

```bray
async func inspect(pos task: Task<Response>)
{
    match await task.join()
    {
        case Completed(response) { use_response(response); }
        case Panicked(report) { report_failure(report); }
        case Cancelled { record_cancellation(); }
    }
}

async func stop(pos task: Task<Response>) -> RunResult<Response>
{
    let cancellation: Future<RunResult<Response>> = task.cancel();

    return await cancellation;
}

async func propagate(pos task: Task<Response>) -> Response
{
    return try await task.join();
}

async func recover_panic(pos task: Task<Response>) -> Result<Response, PanicReport>
{
    return catch try await task.join();
}
```

`try` forwards `Panicked` and `Cancelled` into the current run. `catch` can recover the forwarded panic, but cancellation continues to propagate.

Every lexical scope is a structured task boundary. On scope exit, Bray first broadcasts cancellation to every task still owned by that scope, then resolves those obligations. A task may move to another owner only when that owner can preserve its dependencies, capabilities, affinity, and async finalization requirements.

```bray
async func update(pos counter: &mut Counter)
{
    counter.value += 1;
}

async func scoped_update(pos counter: &mut Counter)
{
    let task: Task<unit> = update(counter).start();

    try await task.join();

    counter.value += 1;
}
```

The second mutation is legal only after joining releases the task's dependency on `counter`.

See [task handles and obligations](https://github.com/lejmer/bray/blob/develop/docs/language/async-and-concurrency/task-handles-and-obligations.md), [task transfers and escapes](https://github.com/lejmer/bray/blob/develop/docs/language/async-and-concurrency/task-transfers-and-escapes.md), and [structured task scope exit](https://github.com/lejmer/bray/blob/develop/docs/language/async-and-concurrency/structured-task-scope-exit.md).

## Execution requirements and entrypoints

The [invocation and execution contrast](https://github.com/lejmer/bray/blob/develop/docs/language/async-and-concurrency/execution-requirements.md#invocation-and-execution-example)
separates valid frame construction from an incompatible direct await. The
[deferred cancellation contrast](https://github.com/lejmer/bray/blob/develop/docs/language/async-and-concurrency/task-handles-and-obligations.md#deferred-cancellation-example)
distinguishes constructing a cancellation future from driving it.

Execution requirements are ordinary callable predicates. Synchronous calls must satisfy them immediately. Async calls defer the check until `await`, while `.start()` selects a thread that satisfies them.

Code can block its thread or calculate for a long time without declaring it. The blocking operations of the standard library announce themselves, so other tasks continue on another thread. Announce other blocking work, such as a foreign call, with `with _ = std.run.blocking() { ... }`.

```bray
async func read_file(pos path: Path) -> Data
{
    return blocking_read(path);
}

async func analyze(pos data: Data) -> Report
{
    return calculate_report(data);
}

func update_window(pos report: &Report)
    requires(main_thread_execution())
{
    render(report);
}

@entrypoint
async func main() -> Result<unit, ApplicationError>
{
    let loading: Task<Data> = read_file(input_path()).start();
    let data: Data = try await loading.join();

    let analysis: Task<Report> = analyze(data).start();
    let report: Report = try await analysis.join();

    update_window(&report);

    return Ok(unit);
}
```

An async entrypoint runs on the main thread for its lifetime, so it satisfies `main_thread_execution()` and `same_thread_execution()`. Move long blocking or compute work to a child task with `start()`.

The entrypoint run is a product execution root. Generated root cleanup resolves lexical owners before terminal
publication. Product shutdown follows terminal observation and preserves pending ownership when dependencies block
cleanup.

See [execution requirements](https://github.com/lejmer/bray/blob/develop/docs/language/async-and-concurrency/execution-requirements.md), [execution roots and product shutdown](https://github.com/lejmer/bray/blob/develop/docs/language/async-and-concurrency/execution-roots-and-product-shutdown.md), and [entrypoints and runtime](https://github.com/lejmer/bray/blob/develop/docs/language/async-and-concurrency/entrypoints-and-runtime.md).

## Product shutdown ownership

Every provider dependency retains code and product statics together, including reports, symbols, callbacks and borrows.
Entry closure rejects new work while existing owners keep completion and disposal authority. A blocked explicit shutdown
returns a retryable status with the caller's unresolved graceful owner instead of waiting on caller-held dependencies.
`total` return does not discharge that owner's normal finalization obligation. Follow the ordinary completion rules in
[lifecycle](lifecycle.md#finalization-and-destruction).

The resident host retains product storage and fallback cleanup admitted at formation. It shares one terminal state with
the caller owner and preserves required services and exact-thread execution through completion. Internal teardown edges
and incidents cannot block their own domain. Drain incidents before their dependencies become unavailable.

See [shutdown ownership and normal finalization](https://github.com/lejmer/bray/blob/develop/docs/language/async-and-concurrency/execution-roots-and-product-shutdown.md#shutdown-ownership-and-normal-finalization).

## Trusted runtime boundaries

Trusted runtime declarations receive runtime or platform roles only through build metadata. Source spelling,
package identity, native symbol names, and `trusted` do not grant a role. Keep target thread storage beneath the runtime
attachment model. The target creates, loads, stores, clears, and destroys the destructor-bearing slot. Trusted Bray owns
attachment identities and nested entry. TLS cleanup follows dependency order and deterministic structural ties on the
exact attachment thread. Internal-use acknowledgement changes accessibility, not ownership, witness validity or role
authority. Bootstrap uses explicit startup backing and cannot admit cleanup through the service being formed.

The compiler owns source facts, cleanup plans, concrete layouts and immutable descriptors. Bray owns linked runtime and
platform policy through explicit system ABIs, with the pinned temporal provider as the exception. Resolve missing ABI
support in the compiler or target support. Native implementation gaps do not change the specified ownership contracts.

Runtime and foreign callbacks return explicit completed, cancelled, or panicked outcomes. A panicked outcome transfers
one owned `PanicReport`. Forward that handle without reconstructing it, consume it exactly once, and contain every panic
or cancellation before returning through a C or target callback ABI.

See [low-level runtime](https://github.com/lejmer/bray/blob/develop/docs/language/async-and-concurrency/low-level-runtime.md).

## Cooperative cancellation

Cancellation is an idempotent request observed at explicit or implicit checkpoints. Cleanup runs under a shield so it can restore invariants without being interrupted by the same request.

```bray
using std.run;
using std.task;

async func process(pos items: &mut Queue<Item>) -> Result<unit, ProcessError>
{
    while !items.empty()
    {
        if std.task.cancellation_requested()
        {
            await std.task.checkpoint();
        }

        handle(items.pop());
        std.run.checkpoint();
        await std.task.yield_now();
    }

    return Ok(unit);
}
```

`std.run.cancellation_requested()` and `std.task.cancellation_requested()` observe the current logical run. `std.run.checkpoint()` is synchronous. The task checkpoint and yield operations are async and therefore must be awaited.

A cancellation request proves neither completion nor memory visibility.

See [cancellation](https://github.com/lejmer/bray/blob/develop/docs/language/async-and-concurrency/cancellation.md) and [cancellation and memory visibility](https://github.com/lejmer/bray/blob/develop/docs/language/async-and-concurrency/cancellation-and-memory-visibility.md).

## Cross-run state and synchronization

A value may cross a run boundary only when its type, ownership, and capabilities make that transfer valid. Copyability alone is not enough. Ordinary shared mutable state requires a synchronization contract, usually exposed through a scoped guard whose enter and exit establish the relevant memory ordering.

```bray
async func record(pos journal: &SynchronizedJournal, pos entry: Entry)
{
    with guard = journal.lock()
    {
        guard.entries.push(entry);
    }
}

async func record_both(pos journal: &SynchronizedJournal, pos first: Entry, pos second: Entry)
{
    let first_task: Task<unit> = record(journal, first).start();
    let second_task: Task<unit> = record(journal, second).start();

    try await first_task.join();
    try await second_task.join();
}
```

The `with` expression guarantees the guard exits on normal return, early return, panic, and cancellation cleanup. The synchronization semantics come from the guard type's contract, not from `with` itself. A blocking guard may cross suspension only when its contract explicitly permits it.

Starting a task synchronizes parent writes before child execution. Successful completion observation synchronizes child writes before the observer continues. Raw pointers, internal visibility acknowledgements, and trusted syntax do not create exceptions to cross-run memory validity.

See [cross-run memory model](https://github.com/lejmer/bray/blob/develop/docs/language/async-and-concurrency/cross-run-memory-model.md), [data-race prevention](https://github.com/lejmer/bray/blob/develop/docs/language/async-and-concurrency/data-race-prevention.md), [shared state and synchronization](https://github.com/lejmer/bray/blob/develop/docs/language/async-and-concurrency/shared-state-and-synchronization.md), and [capability transfer across run boundaries](https://github.com/lejmer/bray/blob/develop/docs/language/async-and-concurrency/capability-transfer-across-run-boundaries.md).

## Atomic storage and ordering

Use `std.atomic.Atomic<T>` for the safe ordinary atomic surface. Operations are available only for target-supported representations and never fall back to locks.

```bray
using std.atomic;

func new_counter() -> Atomic<u64>
{
    return std.atomic.Atomic<u64>(0);
}

func atomic_surface(pos counter: &Atomic<u64>)
{
    let initial: u64 = counter.load(order = LoadOrder.Acquire);

    counter.store(initial + 1, order = StoreOrder.Release);

    let replaced: u64 = counter.exchange(10, order = ReadModifyWriteOrder.AcquireRelease);

    let (observed, exchanged): (u64, bool) = counter.compare_exchange(
        replaced,
        20,
        order = CompareExchangeOrder.AcquireReleaseAcquire,
    );

    let (weak_observed, weak_exchanged): (u64, bool) = counter.compare_exchange_weak(
        observed,
        30,
        order = CompareExchangeOrder.AcquireReleaseAcquire,
    );

    let before_add: u64 = counter.fetch_add(2, order = ReadModifyWriteOrder.AcquireRelease);
    let before_sub: u64 = counter.fetch_sub(1, order = ReadModifyWriteOrder.AcquireRelease);
    let before_and: u64 = counter.fetch_and(0xff, order = ReadModifyWriteOrder.AcquireRelease);
    let before_or: u64 = counter.fetch_or(0x10, order = ReadModifyWriteOrder.AcquireRelease);
    let before_xor: u64 = counter.fetch_xor(0x01, order = ReadModifyWriteOrder.AcquireRelease);

    std.atomic.fence(order = FenceOrder.SequentiallyConsistent);
    std.atomic.single_thread_fence(order = FenceOrder.AcquireRelease);

    observe_atomic_results(
        exchanged,
        weak_observed,
        weak_exchanged,
        before_add,
        before_sub,
        before_and,
        before_or,
        before_xor,
    );
}

func wait_until_ready(pos ready: &Atomic<u32>)
{
    while ready.load(order = LoadOrder.Acquire) == 0
    {
        ready.wait(0, order = LoadOrder.Acquire);
    }
}

func publish_one(pos ready: &Atomic<u32>)
{
    ready.store(1, order = StoreOrder.Release);
    ready.notify_one();
}

func publish_all(pos ready: &Atomic<u32>)
{
    ready.store(1, order = StoreOrder.Release);
    ready.notify_all();
}
```

Loads cannot use release ordering. Stores cannot use acquire ordering. Compare-exchange failure ordering may not contain release semantics and may not be stronger than success ordering. Weak compare-exchange may fail spuriously. `wait` and notification exist only for `Atomic<u32>`. Atomic wait may also wake spuriously, and notification is advisory rather than a memory-ordering operation.

See [atomic operation contracts](https://github.com/lejmer/bray/blob/develop/docs/language/async-and-concurrency/atomic-operation-contracts.md).

## Standard-library concurrency

The concurrency library exposes ordinary declarations for synchronization owners, one-time initialization, bounded channels, task combinators, threads, child processes, and typed parallelism budgets.

```bray
using std.channel;
using std.concurrent;
using std.process;
using std.run;
using std.sync;
using std.task;
using std.thread;
using std.time;

static CONFIGURATION: std.sync.Once<Configuration> = std.sync.Once<Configuration>();

func configuration() -> &Configuration
{
    return CONFIGURATION.get_or_init(load_configuration);
}

async func channel_round_trip(pos first: Message, pos second: Message) -> Result<unit, ChannelError>
{
    let (sender, receiver) = try std.channel.bounded<Message>(capacity = 2);

    let duplicate = sender.duplicate();

    let first_send = sender.send(first).start();
    let second_send = duplicate.try_send(second);
    let received = await receiver.receive();
    let first_result = await first_send.join();

    inspect_channel(first_result, second_send, received);

    duplicate.close();
    sender.close();
    receiver.close();

    return Ok(unit);
}

async func race(pos left: Request, pos right: Request) -> RunResult<Response>
    requires(same_thread_execution())
{
    return await std.concurrent.first<Response, 2>([fetch(left), fetch(right)]);
}

async func fetch_within(pos request: Request, limit: std.time.Duration) -> Response?
    requires(same_thread_execution())
{
    return try await std.concurrent.first<Response?, 2>([respond(request), expire(limit)]);
}

async func respond(pos request: Request) -> Response?
{
    return await fetch(request);
}

async func expire(pos limit: std.time.Duration) -> Response?
{
    return match await std.time.sleep_async(limit)
    {
        case Ok(_) { yield none; }
        case Error(_) { panic("the clock is not available"); }
    };
}

async func collect(pos left: Request, pos right: Request) -> [RunResult<Response>; 2]
    requires(same_thread_execution())
{
    return await std.concurrent.all<Response, 2>([fetch(left), fetch(right)]);
}

func hash_on_thread(pos data: Data) -> Result<Hash, ThreadError>
{
    let thread = try std.thread.start<Data, Hash>(hash_entry, data);

    return Ok(try thread.join());
}

async func hash_without_blocking(pos data: Data) -> Result<Hash, ThreadError>
{
    return await std.thread.run<Data, Hash>(hash_entry, data);
}

async func run_child(pos program: Program<Request, Response>, pos request: Request) -> Result<Response, ProcessError>
{
    let process = try await std.process.start<Request, Response>(program, request);
    let child_run = try await process.join();

    return Ok(try child_run);
}

async func budgeted(pos budget: &Budget<TaskDomain>) -> RunResult<Report>
{
    let permit: Permit<TaskDomain> = await budget.acquire();
    let task: Task<Report> = create_report().start();
    let result: RunResult<Report> = await task.join();

    permit.release();

    return result;
}
```

`Mutex<T>` uses ticket ordering and `SpinLock<T>` has no specified order, while `RwLock<T>` gives waiting writers priority over new readers. Guards carry access authority and release it through `unlock()` or lifecycle resolution. On a mutex guard and a write guard, `get()` reads the value, `get_mut()` starts a change and `keep()` finishes it. Such a guard can't end on a successful exit during a change. A failing exit during a change is reported and marks the lock, and later acquisitions panic until `lock_for_repair()` or `write_for_repair()` takes over. A spin lock doesn't track changes. Condition waits return with their mutex reacquired and may wake spuriously. Events, semaphores, and barriers follow target waiter scheduling. Their blocking operations and `Once<T>` accessors announce that they block and defer pending cancellation to the next checkpoint.

`Once<T>` publishes one initialized value, detects direct and indirect reentry, and retries after initializer failure. Bounded channels make backpressure explicit, preserve send-commit order, and return unsent values when the receiver closes. Their async waits withdraw uncommitted operations during cancellation. `first` cancels and resolves losers before returning, while `all` returns every run result in input order. A caller that awaits either one directly keeps the futures across the `await`, so it declares `requires(same_thread_execution())`. A timeout is a race against a future that waits: `fetch_within` returns `none` when the limit passes first. `sleep_async` can't be cancelled yet, so the race returns only after the whole limit even when the response comes first. A `Thread<T>` retains transferred dependencies until `join`, `cancel`, or owner cleanup terminates the child. `wake` and `park` exchange one coalescing token. Child processes communicate through codecs and expose both transport failure and child `RunResult`. Budgets provide domain-specific admission rather than global execution authority, and they do not automatically charge `.start()`.

See [standard-library concurrency](https://github.com/lejmer/bray/blob/develop/docs/language/async-and-concurrency/standard-library-concurrency.md) and [low-level runtime](https://github.com/lejmer/bray/blob/develop/docs/language/async-and-concurrency/low-level-runtime.md).

## Choose the boundary

| Need                                                   | Use                                            | Result boundary                                              |
|--------------------------------------------------------|------------------------------------------------|--------------------------------------------------------------|
| Continue one async computation directly                | `await future`                                 | `T`                                                          |
| Run async work independently within a structured owner | `future.start()`                               | `Task<T>`                                                    |
| Observe or cancel a task                               | `task.join()` or `task.cancel()`               | `Future<RunResult<T>>`                                       |
| Coordinate several futures                             | `std.concurrent.first` or `std.concurrent.all` | `Future<RunResult<T>>` or ordered run results                |
| Run blocking or thread-affine native work              | `std.thread`                                   | `Result<T, ThreadError>` or `Future<Result<T, ThreadError>>` |
| Isolate work in another process                        | `std.process`                                  | `Result<RunResult<T>, ProcessError>`                         |
| Share mutable state across runs                        | Synchronization owner or atomics               | Guarded access or atomic operation result                    |
| Bound resource admission                               | `std.parallel.Budget<D>`                       | `Permit<D>`                                                  |

**Remember:** Async calls create inactive owned futures. Await composes one future into the current run. Start creates a structured task whose owner must eventually join, cancel, transfer, or resolve it at scope exit. Cross-run state must remain valid for the whole run, and visibility comes from task boundaries or explicit synchronization contracts rather than scheduling accidents.
