# Standard-library concurrency and parallelism

Concurrency and parallelism facilities above the built-in computation, task, and run-outcome boundary are ordinary
standard-library declarations. They live under `std`, participate in ordinary visibility and `using` rules, and are not
recognized by name by the language.

Every public declaration written in this chapter is normative. Its module, name, generic parameters, ownership
modifiers, result, and contracts are exact. Representation details are not language-visible and cannot change the public
contract.

These are [required declarations](../conventions.md#required-declarations) under the specification conventions.

General stream, path, filesystem, process-context, raw child-process, clock, and entropy semantics are defined by
[I/O and platform services](../io-and-platform-services.md). This chapter defines the additional concurrency, typed
child-process, and structured ownership contracts built over that surface.

## One-time initialization

`std.sync.Once<T>` is a non-copyable synchronized owner with no public primary construction. Its public declarations
are:

```bray
impl Once<T>
{
    static trusted func empty() -> Self;

    static trusted const func prepare() -> std.sync.once.Prepared<T>;

    func get_or_init(pos initializer: func() -> T) -> &T;

    func get_or_try_init<E>(pos initializer: func() -> Result<T, E>) -> Result<&T, E>;
}
```

`empty()` forms an empty runtime owner with its cleanup backing. `prepare()` returns a `std.sync.once.Prepared<T>`
carrier containing initialized storage and its matching marker without forming the `Once<T>` owner. A static
initializer moves that carrier into the static's `prepared` field, as shown in
[static storage declarations](../declarations/static-storage-declarations.md). Lifecycle obligations attach when the
static owner materializes. Preparation grants no authority over another cell. These trusted declarations expose no
trusted caller obligation merely because their bodies use trusted operations.

The first successful initializer publishes exactly one completely initialized `T`. Concurrent callers wait for that
attempt and observe its synchronization edge before borrowing the value. Normal completion changes the state to
`initialized` and wakes all waiters.

A returned error from `get_or_try_init` or a panic publishes no value, returns the state to `empty`, and wakes waiters.
The active caller alone receives its returned `E` or propagates its panic. Existing waiters do not inherit that outcome.
Each awakened waiter rechecks the cell and competes to start a new attempt with its own initializer and error type. One
eligible caller becomes the next initializer while the others wait again. No priority among eligible callers is
guaranteed. `Once<Result<T, E>>` caches a failure because the `Result` is then the successfully initialized value.

Waiting blocks the native thread and is not a cancellation point. A pending cancellation request remains observable at
the next checkpoint after the accessor returns. Panic and ordinary scope cleanup still roll back an active
initialization attempt before control leaves it.

Direct or indirect reentry into the same `Once<T>` on its current initialization chain panics before waiting and marks
that cell's owning attempt as failed. Catching the panic inside the initializer cannot make the attempt publishable. A
value later returned by that initializer is lifecycle-resolved, the cell returns to `empty`, and the outer accessor
propagates the reentry panic. This rule prevents a reentrant initialization cycle from becoming an indefinite self-wait.

The returned borrow depends on the `Once<T>` owner. When the owner is a product static, that dependency is
product-rooted. When it is a thread-local static, the borrow can't leave the body that creates it. Destroying an
initialized `Once<T>` lifecycle-resolves the contained `T` exactly once. Destroying an empty or rolled-back value
destroys no `T`.

## Run and task utilities

`std.run` provides the universal logical-run surface:

```bray
func cancellation_requested() -> bool;
func checkpoint();
func blocking() -> Blocking;
```

`cancellation_requested()` reports the current run's request state. `checkpoint()` enters cancellation when a request is
pending and otherwise returns normally. Executable roots, tasks, native threads, and conforming child-process roots all
use this state.

`Blocking` is a nonforgeable value for scoped use. While the body of `with _ = std.run.blocking()` runs, the current
thread counts as blocked and other ready tasks can continue on another thread. Outside a thread that runs tasks, it has
no effect. [Blocking](execution-requirements.md#blocking) defines when to use it.

`std.task` provides these async-domain declarations:

```bray
func cancellation_requested() -> bool;
async func checkpoint();
async func yield_now();
```

The task helpers observe the same logical state as `std.run`. `yield_now()` additionally permits another ready task to
execute before the calling task resumes. Native-thread helpers under `std.thread` observe the same logical run state.

## Atomic storage

`std.atomic` provides the ordinary safe wrapper `Atomic<T>` over protected built-in atomic storage. Its value-specific
surface belongs to the owner:

```bray
impl Atomic<T>
{
    construct(pos value: T) -> Self;
    func load(order: LoadOrder) -> T;
    func store(pos value: T, order: StoreOrder);
    func exchange(pos value: T, order: ReadModifyWriteOrder) -> T;

    func compare_exchange(
        pos expected: T,
        pos desired: T,
        order: CompareExchangeOrder,
    ) -> (T, bool);

    func compare_exchange_weak(
        pos expected: T,
        pos desired: T,
        order: CompareExchangeOrder,
    ) -> (T, bool);

    func fetch_add(pos value: T, order: ReadModifyWriteOrder) -> T;
    func fetch_sub(pos value: T, order: ReadModifyWriteOrder) -> T;
    func fetch_and(pos value: T, order: ReadModifyWriteOrder) -> T;
    func fetch_or(pos value: T, order: ReadModifyWriteOrder) -> T;
    func fetch_xor(pos value: T, order: ReadModifyWriteOrder) -> T;
    func wait(pos expected: T, order: LoadOrder);
    func notify_one();
    func notify_all();
}

func fence(order: FenceOrder);
func single_thread_fence(order: FenceOrder);
```

`Atomic<T>(value)` is the primary construction form. `fence` and `single_thread_fence` remain module functions because
they do not act on one atomic owner. Strong and weak compare-exchange remain separately named methods.

The copyable policy unions `LoadOrder`, `StoreOrder`, `ReadModifyWriteOrder`, `FenceOrder`, and `CompareExchangeOrder`
make invalid operation and ordering combinations unrepresentable. Their ordinary exhaustive dispatch invokes built-in
primitives with closed ordering constants. These declarations are not recognized by module or declaration name. Exact
ordering, target, wait, and synchronization behavior is defined by [Atomic operation
contracts](atomic-operation-contracts.md).

## Synchronization owners

`std.sync` provides synchronized owners and guards with ordinary dependency contracts. Its lock declarations are:

```bray
impl SpinLock<T>
{
    construct(pos value: T) -> Self;
    func lock() -> SpinLockGuard<T>;
    func try_lock() -> SpinLockGuard<T>?;
}

impl SpinLockGuard<T>
{
    mut func get() -> &mut T;
    consume mut func unlock();
}

impl Mutex<T>
{
    construct(pos value: T) -> Self;

    func lock() -> MutexGuard<T>;
    func lock_for_repair() -> MutexGuard<T>;

    func try_lock() -> MutexGuard<T>?;
}

impl MutexGuard<T>
{
    predicate settled(guard: &MutexGuard<T>);

    func get() -> &T;
    mut func get_mut() -> &mut T;

    mut func keep()
        ensures(MutexGuard<T>.settled(guard = &self));

    consume func unlock()
        requires(MutexGuard<T>.settled(guard = &self));

    finalize() -> Result<unit, LockError>;
}

union LockError
{
    Interrupted;
}

impl ConditionVariable
{
    construct() -> Self;

    func wait<T>(pos guard: MutexGuard<T>) -> MutexGuard<T>
        requires(MutexGuard<T>.settled(guard = &guard));

    func notify_one();
    func notify_all();
}

impl RwLock<T>
{
    construct(pos value: T) -> Self;

    func read() -> RwLockReadGuard<T>;

    func write() -> RwLockWriteGuard<T>;
    func write_for_repair() -> RwLockWriteGuard<T>;

    func try_read() -> RwLockReadGuard<T>?;
    func try_write() -> RwLockWriteGuard<T>?;
}

impl RwLockReadGuard<T>
{
    func get() -> &T;
    consume mut func unlock();
}

impl RwLockWriteGuard<T>
{
    predicate settled(guard: &RwLockWriteGuard<T>);

    func get() -> &T;
    mut func get_mut() -> &mut T;

    mut func keep()
        ensures(RwLockWriteGuard<T>.settled(guard = &self));

    consume func unlock()
        requires(RwLockWriteGuard<T>.settled(guard = &self));

    finalize() -> Result<unit, LockError>;
}
```

`Mutex<T>` admits contending callers in ticket order. `SpinLock<T>` admits them in no specified order. A spin lock keeps
the native thread active while waiting and is intended for short critical sections. A mutex blocks the native thread
while it waits. A guard exclusively owns access authority until explicit `unlock()` or lifecycle resolution, including
scope exit during panic. Every exit releases the lock. [Unfinished changes](#unfinished-changes) define what the next
acquisition of a mutex or a reader-writer lock does. A spin lock doesn't track changes. Its next acquisition proceeds
with the value as the last guard left it.

`ConditionVariable.wait` releases its supplied mutex guard, waits for a notification or a spurious wake, then reacquires
and returns a guard for the same mutex. The condition variable keeps no borrow of the mutex afterwards. Callers recheck
their predicate after every return. Notification changes the condition generation before waking one or all eligible
waiters, which prevents a notification between guard release and native waiting from being lost.

`RwLock<T>` admits concurrent readers while no writer owns the value. A waiting writer prevents new readers from
entering, so existing readers drain and writer progress takes priority. Simultaneous writers have no specified order.
Read guards provide shared access, write guards provide exclusive mutable access, and guard resolution releases the
corresponding ownership.

### Unfinished changes

`get()` on the guard of a mutex and on the write guard of a reader-writer lock only reads the value. `get_mut()` starts
a change to it, and `keep()` finishes that change. In between, the guard is [unfinished](../lifecycle/finalization.md),
so it can't end on a successful exit. `settled` is true when the guard has no unfinished change. A guard from `lock()`,
`try_lock()`, `write()`, `try_write()` or `wait()` starts settled.

```bray
func deliver(pos total: &std.sync.Mutex<i32>, pos sacks: i32)
{
    let mut guard = total.lock();

    guard.get_mut().* += sacks;
    guard.keep();
}
```

Without the call to `keep()`, this function is rejected.

When a guard ends on a failing exit during a change, its finalizer marks the lock as interrupted and returns
`LockError.Interrupted`, which is [reported](cancellation.md#cleanup-reports). The lock is released. A failing exit
after `keep()`, or by code that only read the value, doesn't mark the lock.

`lock()`, `try_lock()`, `read()`, `write()`, `try_read()` and `try_write()` panic when they acquire an interrupted lock,
and release it again. `wait()` does the same when it reacquires its mutex. `try_lock()`, `try_read()` and `try_write()`
still return `none` when the lock isn't available.

`lock_for_repair()` and `write_for_repair()` acquire the lock whether or not it is interrupted, and remove the mark.
Their guard starts with an unfinished change, so the code must call `keep()` once the value is right. A failing exit
before that marks the lock again.

The signal, permit, and rendezvous declarations are:

```bray
impl ManualResetEvent
{
    construct(set: bool = false) -> Self;

    func wait();

    func set();
    func reset();
    func is_set() -> bool;
}

impl AutoResetEvent
{
    construct(set: bool = false) -> Self;

    func wait();

    func set();
}

union SemaphoreError
{
    ZeroMaximum;
    InitialExceedsMaximum;
    CapacityOverflow;
}

impl Semaphore
{
    construct(initial: usize, maximum: usize) -> Result<Self, SemaphoreError>;

    func acquire();

    func try_acquire() -> bool;
    func release(count: usize = 1) -> Result<unit, SemaphoreError>;
    func available() -> usize;
}

union BarrierWait
{
    Leader;
    Follower;
}

union BarrierError
{
    ZeroParticipants;
}

impl Barrier
{
    construct(participants: usize) -> Result<Self, BarrierError>;

    func wait() -> BarrierWait;
}
```

A manual-reset event releases every waiter while set and remains set until `reset`. An auto-reset event releases one
waiter for an available signal and consumes that signal when the waiter proceeds. Repeated `set` calls coalesce while an
auto-reset signal is already available. Events do not guarantee waiter order.

A semaphore tracks at most its declared maximum. `acquire` consumes one permit, `try_acquire` reports immediate
availability, and `release` publishes the requested count or reports overflow without changing the count. Contending
acquirers have no specified order. `available` is an observation and does not reserve permits.

A barrier accepts a positive fixed participant count and is reusable across generations. The last arrival advances the
generation and receives `BarrierWait.Leader`, while the other arrivals receive `BarrierWait.Follower`. A synchronous
wait on a mutex, condition variable, read-write lock, event, semaphore, barrier, or `Once<T>` is not a cancellation
point. Cancellation remains pending until the run reaches a checkpoint after the wait completes.

## Channels

`std.channel` provides bounded multiple-producer, single-consumer channels. `Sender<T>` and `Receiver<T>` are
nonforgeable owner types with no public primary construction. The public declarations are:

```bray
union SendError<T>
{
    Closed(pos value: T);
}

union TrySendError<T>
{
    Full(pos value: T);
    Closed(pos value: T);
}

union ReceiveResult<T>
{
    Received(pos value: T);
    Closed;
}

union TryReceiveResult<T>
{
    Received(pos value: T);
    Empty;
    Closed;
}

union ChannelError
{
    CapacityOverflow;
}

impl Sender<T>
{
    func duplicate() -> Sender<T> borrows(self);
    async func send(pos value: T) -> Result<unit, SendError<T>>;
    func try_send(pos value: T) -> Result<unit, TrySendError<T>>;
    consume func close();
}

impl Receiver<T>
{
    async func receive() -> ReceiveResult<T>;
    func try_receive() -> TryReceiveResult<T>;
    consume func close() with(disposable<T>());
}

func bounded<T>(capacity: usize) -> Result<(Sender<T>, Receiver<T>), ChannelError>
    with(transferable<T>(), self_contained<T>());
```

The messages of a channel must be transferable and self-contained. `Sender<T>` and `Receiver<T>` state both conditions
about `T` in their `with(...)` clauses, so code that has one can rely on them. A receiver owns the messages that are
waiting in the channel and ends them when it ends. It holds the channel's storage as a `core.memory.SharedOwner`, so a
message type can't contain a receiver of its own channel type, as [types that contain themselves through a shared
owner](../types/type-declarations.md#types-that-contain-themselves) describe. Such a receiver
could never be received, and it and the messages behind it would never end. A sender does not own the messages. It
holds the storage as a `core.memory.SharedPointer`, so a message can contain a sender of its own channel type.

`bounded(capacity)` accepts every `usize` capacity. Capacity zero creates a rendezvous channel in which a send commits
only when it is paired with a receive. A positive capacity is the maximum number of committed messages that can await
receipt. A capacity whose storage layout cannot be represented returns `ChannelError.CapacityOverflow`. Allocation
failure follows the language allocation panic contract. `std.channel` has no unbounded channel constructor, so every
channel has an explicit backpressure bound.

Cancellation-safe channel operations register a waiter before suspension, withdraw an uncommitted waiter during
cancellation, and transfer an owned message only at the operation's atomic commit point. Before commit, the sending
frame still owns the value and normal cancellation cleanup resolves it.

`send` produces `SendError.Closed(value)` without consuming the message into channel storage when the receiver is
closed. `try_send` returns immediately. It produces `TrySendError.Full(value)` when no commit is possible without
suspension and `TrySendError.Closed(value)` when the receiver is closed. `try_receive` returns immediately and
distinguishes a received value, an open channel with no immediately available value, and terminal closure.

Messages are received in send-commit order. Concurrent sends have no ordering before their atomic commit. Suspended
senders and the single receiver are admitted in waiter-registration order. Cancelling an uncommitted operation removes
only that waiter and does not reorder the remaining waiters. These ordering rules prevent starvation among continuously
registered waiters but do not impose an order on operations that race before registration.

Consuming `Sender.close()` closes that sender endpoint. The receiver reports `Closed` only after every sender endpoint
is closed or destroyed and every committed message has been received. Consuming `Receiver.close()` closes the receive
side and causes every uncommitted send to recover its value as `Closed`. Closing the receiver lifecycle-resolves every
queued message before returning. Because it ends the queued messages, `close` asks for `disposable<T>()`. When
`receive()` returns `Closed`, the receiver holds no messages, so it can end on a successful exit even when `T` isn't
disposable. Destroying an endpoint has the same closure effect as consuming `close()`.

The safe synchronization and channel contracts establish the cross-run visibility edges described by
[shared state and synchronization](shared-state-and-synchronization.md).

## Concurrent combinators

`std.concurrent` provides the two ownership-complete combinators over fixed homogeneous arrays:

```bray
async func first<T, const N: usize>(pos computations: [Future<T>; N]) -> RunResult<T>
    with(N > 0);

async func all<T, const N: usize>(pos computations: [Future<T>; N]) -> [RunResult<T>; N];
```

`first` returns the first terminal `RunResult<T>` selected by its atomic winner commit. Simultaneous readiness has no
language-defined winner before that commit. A first panic or cancellation is returned as its corresponding run-result
variant. It is not skipped in search of a completed value. All non-winning computations are cancelled and resolved
before `first` returns.

`all` drives every computation to a terminal outcome and returns results in input-index order. It does not stop after a
panic or cancellation result. The zero-length input returns an empty array without suspending. Cancellation of either
combinator cancels and resolves every owned computation before cancellation leaves the combinator.

Heterogeneous operations map their outputs into an ordinary user-defined common union. A timeout is expressed by
including an ordinary timer future whose result is represented in that union. No race or select expression is required.

## Operating-system threads

The public `std.thread` owner type is `Thread<T>`. `ThreadFailure` is its creation-failure record. Both are nonforgeable
and have no public primary construction. The public operating-system-thread declarations are:

```bray
callable Entry<State, T> = func(pos state: State) -> T;

union ThreadError
{
    Capacity;
    Creation(pos failure: ThreadFailure);
}

union ThreadNameError
{
    Invalid;
    Allocation;
    Platform(pos failure: ThreadFailure);
}

impl ThreadFailure
{
    func native_code() -> i64?;
}

impl Thread<T>
{
    func id() -> Id;
    func wake();

    consume func join() -> RunResult<T>;

    consume func cancel() -> RunResult<T>;

    finalize();
}

func start<State, T>(
    pos entry: Entry<State, T>,
    pos state: State,
) -> Result<Thread<T>, ThreadError>
    with(transferable<State>(), self_contained<State>(), transferable<T>());

func cancellation_requested() -> bool;
func checkpoint();
func park();

func set_current_name(pos name: &string) -> Result<unit, ThreadNameError>;

async func run<State, T>(
    pos entry: Entry<State, T>,
    pos state: State,
) -> Result<T, ThreadError>
    with(transferable<State>(), transferable<T>());
```

These declarations are target-available only when `target.platform.native_threads` is true.

`start` evaluates the non-capturing synchronous entry callable and explicit state in the creating run, transfers the
state to a new operating-system thread, and returns an ordinary standard-library `Thread<T>`. Capacity exhaustion and
operating-system creation failure are recoverable `ThreadError` values. Once creation succeeds, the safe wrapper
invariant makes `join` and `cancel` operationally infallible: failure of the trusted substrate to observe a successfully
created thread is a catastrophic contract bug, not an ordinary resource error. `join` blocks the calling thread until
completion. `cancel` cooperatively requests cancellation and then blocks until completion. The owner's ordinary
synchronous finalization requests cancellation and joins when ownership otherwise ends. `Thread<T>` and `ThreadFailure`
have no public primary construction.

If cancellation of the calling run is observed while consuming `join` or `cancel`, the operation requests child-thread
cancellation, waits for the child to terminate, resolves any completed payload under shielding, and then continues the
caller's cancellation. Consuming the owner can therefore never leave a detached native thread.

`Thread.id()` returns the same observational identity that `std.thread.current_id()` returns inside the child thread.
The identity does not grant cancellation, joining, affinity, or execution authority and remains an ordinary value after
the thread terminates. `ThreadFailure.native_code()` returns a target error code when the operating system supplied one
and `none` otherwise. The numeric code is inspection data and does not change the stable `ThreadError` category.

`Thread.wake()` publishes one wake token. `park()` consumes a pending token immediately or blocks the current
Bray-created native thread until one is published. Repeated wake calls before the next park coalesce into one token.
The token publication and consumption establish release and acquire visibility. Spurious platform wakeups remain inside
the implementation. `set_current_name` names the current operating-system thread using target-native text conversion.
An invalid name, conversion allocation failure, or target failure remains distinguishable through `ThreadNameError`.

After waiting, automatic thread-owner finalization treats an unobserved `Completed(T)` by the payload rules below,
accepts `Cancelled`, and propagates an unobserved thread panic. When another panic is already active, the thread panic
is attached to it. When the owner is being cancelled, the thread panic is [reported](cancellation.md#cleanup-reports).

The entry callable is non-capturing, so everything that enters the thread is visible in `State`.

The `Thread<T>` owner is also the structured scope for dependencies transferred into its child. A borrow passed as
explicit state remains active through that owner, which prevents conflicting source access and prevents the owner from
outliving the borrowed storage. Joining, cancelling, or lifecycle-resolving the owner releases those dependencies only
after the native thread has terminated.

The end of a `Thread<T>` waits for the thread and then ends its result. A `Thread<T>` is
[disposable](../contracts-and-trust/static-constraints.md#type-conditions) when `T` is. Otherwise, source must consume
the owner with `join()` or `cancel()` on a successful exit and handle the completed payload.

Thread cancellation is observed through `std.thread.cancellation_requested()` or `std.run.cancellation_requested()`.
`std.thread.checkpoint()` and `std.run.checkpoint()` terminate the thread run with `RunResult.Cancelled` when a request
is pending and otherwise return normally. Native or noncooperative work can delay cancellation indefinitely. The safe
contracts of `Entry`, `Thread`, and `start` carry every ownership, dependency, and cross-run visibility rule required by
the transferred state.

`run` is the async bridge. It creates an operating-system thread without blocking a thread that runs tasks and suspends
the current task until the thread completes. Creation failure produces `Result.Error(ThreadError)`. Normal thread
completion produces `Result.Ok(value)`. A child cancellation or panic is forwarded into the current async computation
rather than nested inside the outer `Result`. Starting the returned computation creates the ordinary `Task<Result<T,
ThreadError>>` observation boundary. Unlike the synchronously finalized `Thread<T>` owner, `run` can resolve a `T` whose
lifecycle requires an async context.

If cancellation of the current task is observed while `run` is waiting, the bridge requests native-thread cancellation
exactly once, enters shielded cleanup, and waits for the thread to terminate before allowing current-task cancellation
to continue. The current task remains cancelled even if the thread races to normal completion. Any completed `T` is
lifecycle-resolved in the shielded async context. A thread panic or a payload-finalization error encountered during that
cancellation is reported. A noncooperative thread can therefore delay task cancellation indefinitely. If no current-task
cancellation is active, a thread `Cancelled` outcome cancels the awaiting computation and a thread `Panicked` outcome
panics it.

Synchronous programs can use `start` and `Thread<T>` without selecting the async runtime. `std.thread.Thread<T>` is an
ordinary standard-library owner rather than a built-in type, and there is no thread-spawn syntax.

## Child processes

`std.process.Process<T>` is the ordinary standard-library owner for a child process whose selected completion protocol
can produce a value of type `T`. Process binding is explicit and does not depend on reflection, synthesized
serialization, or a recognized entry point shape.

The public `std.process` owner and descriptor types are `Executable`, `Codec<T>`, `TerminationPolicy`,
`Program<Input, T>`, `Process<T>`, and `ProcessFailure`. They are nonforgeable and have no public primary construction.
`CodecFailure` is the public failure value constructed by codec implementations. The public typed-process declarations
are:

```bray
using std.bytes;
using std.path;
using std.time;

struct ProtocolFingerprint
{
    internal bytes: bytes<32>;
}

union ProcessError
{
    Creation(pos failure: ProcessFailure);
    Transport(pos failure: ProcessFailure);
    Protocol(pos failure: ProcessFailure);
    Encoding(pos failure: CodecFailure);
    Decoding(pos failure: CodecFailure);
    ForcedTermination(pos failure: ProcessFailure);
    Reaping(pos failure: ProcessFailure);
}

union CodecFailure
{
    InvalidValue;
    InvalidBytes;
    ResourceUnavailable;
    Application(pos code: u64);
}

impl ProcessFailure
{
    func native_code() -> i64?;
}

impl Process<T>
{
    func id() -> Id;

    mut func take_standard_input() -> ChildInput?;
    mut func take_standard_output() -> ChildOutput?;
    mut func take_standard_error() -> ChildOutput?;

    consume async func join() -> Result<RunResult<T>, ProcessError>;
    consume async func cancel() -> Result<RunResult<T>, ProcessError>;
    async finalize() -> Result<unit, ProcessError>;
}

callable Worker<Input, T> = async func(pos input: Input) -> T;
callable Encoder<T> = func(pos value: &T) -> Result<std.bytes.Buffer, CodecFailure>;
callable Decoder<T> = func(pos bytes: std.bytes.Buffer) -> Result<T, CodecFailure>;

impl Program<Input, T>
{
    mut func argument(pos value: std.path.NativeText) -> Result<unit, ProcessError>;
    mut func environment_policy(policy: EnvironmentPolicy) -> Result<unit, ProcessError>;

    mut func set_environment(
        pos key: std.path.NativeText,
        pos value: std.path.NativeText,
    ) -> Result<unit, ProcessError>;

    mut func remove_environment(pos key: &std.path.NativeText) -> unit;
    mut func working_directory(pos path: std.path.Path) -> unit;
    mut func standard_input(policy: ChildStreamPolicy) -> unit;
    mut func standard_output(policy: ChildStreamPolicy) -> unit;
    mut func standard_error(policy: ChildStreamPolicy) -> unit;
}

func protocol_fingerprint(pos bytes: bytes<32>) -> ProtocolFingerprint;
func declared_product_dependency(pos name: string) -> Result<ProductDependency, ProcessError>;
func executable_from_dependency(pos dependency: ProductDependency) -> Result<Executable, ProcessError>;

func wait_for_cooperative_exit() -> TerminationPolicy;
func force_after(pos grace: std.time.Duration) -> Result<TerminationPolicy, ProcessError>;

func codec<T>(
    pos encode: Encoder<T>,
    pos decode: Decoder<T>,
    pos fingerprint: ProtocolFingerprint,
) -> Codec<T>;

func program<Input, T>(
    pos executable: Executable,
    pos input_codec: Codec<Input>,
    pos output_codec: Codec<T>,
    pos termination: TerminationPolicy,
) -> Result<Program<Input, T>, ProcessError>;

async func serve<Input, T>(
    pos worker: Worker<Input, T>,
    pos input_codec: Codec<Input>,
    pos output_codec: Codec<T>,
) -> Result<unit, ProcessError>;

async func start<Input, T>(
    pos program: Program<Input, T>,
    pos input: Input,
) -> Result<Process<T>, ProcessError>;

func run_blocking<Input, T>(
    pos program: Program<Input, T>,
    pos input: Input,
) -> Result<RunResult<T>, ProcessError>;
```

`ProtocolFingerprint` is an application-defined 256-bit identifier for the complete wire schema and protocol contract.
Constructing one records bytes and does not verify a protocol.

`ProductDependency` is nonforgeable. `declared_product_dependency` resolves an exact dependency name from the current
executable product's selected dependency graph and rejects missing dependencies and dependencies that do not expose an
executable product. It performs no ambient filesystem, registry, or network search.

`Executable` is an authenticated descriptor obtained from a declared product dependency and uses the exact artifact
selected by the product graph. Typed Bray process execution does not accept an ambient path. Arbitrary path-based
external programs use `ChildCommand` and its explicit exit representation instead. `Codec<T>` owns ordinary encoder and
decoder callable witnesses plus a protocol fingerprint. `TerminationPolicy` selects cooperative wait and permitted
target-specific escalation. `Program<Input, T>` stores those four values plus explicit arguments, environment, working
directory, and standard-stream policy. It validates their target, protocol, panic-report, and cancellation
compatibility.

`program` begins with no child arguments, `EnvironmentPolicy.InheritSnapshot`, the current process's startup
working-directory snapshot, and `ChildStreamPolicy.Inherit` for all three standard streams. Configuration is applied
only to the returned program value and never mutates the current process. Configuration allocation or target validation
failure is `ProcessError.Creation(ProcessFailure)`.

The codec byte owner is `std.bytes.Buffer`, and grace periods use `std.time.Duration`. `wait_for_cooperative_exit()`
waits indefinitely after cancellation. `force_after(grace)` constructs a policy only when the target supports the
required termination and reaping behavior. A codec is explicit. No serialization implementation is synthesized, and `T`
is not inspected to invent one.

Program process-context methods have the same snapshot, target-native text, environment-key comparison, and
stream-policy semantics as `ChildCommand`. The typed protocol uses dedicated authenticated transport and never
interprets standard input, output, or error as protocol frames. A piped standard-stream owner can be taken at most once.
Untaken pipes are closed when terminal waiting begins. A taken pipe is independently owned, and failure to drain a taken
child output can delay child completion through ordinary operating-system backpressure.

`CodecFailure.InvalidValue` reports an input value the encoder rejects. `InvalidBytes` reports bytes the decoder
rejects. `ResourceUnavailable` reports failure of a resource required by the codec. `Application(code)` preserves a
codec-defined stable numeric category. `ProcessFailure.native_code()` returns a target error code when the platform
supplied one and `none` otherwise. Target codes are inspection data and do not change the enclosing stable
`ProcessError` variant.

A conforming child executable uses an ordinary async entrypoint that directly awaits `std.process.serve(worker,
input_codec, output_codec)`. `serve` authenticates the parent protocol, decodes the input, and directly awaits
`worker(input)` in the child executable root. Normal completion encodes `T`. A worker or child-root panic or
cancellation is transmitted as the corresponding run outcome. No language directive, built-in process type, callable
reflection, or synthesized child-entry form exists. An input-decoding or output-encoding error is reported through the
protocol as observer-side `ProcessError`, not as a child `Completed(T)`.

The parent handshake authenticates the executable digest and the input, output, panic-report, cancellation, and protocol
fingerprints before transferring the input. A mismatch is `ProcessError.Protocol`.

`start` performs input encoding, process creation, and protocol negotiation without blocking a thread that runs tasks.
`Result.Error` represents creation, transport, protocol, or encoding failure in the observing process.
`Result.Ok(process)` transfers the sole source-level child-process ownership obligation to the returned `Process<T>`. If
failure or current-run cancellation occurs after operating-system creation but before ownership is returned, `start`
applies the program's termination policy and reaps the child before returning the error or continuing cancellation.

`join` waits without requesting cancellation. `cancel` requests cooperative process cancellation and then waits. Their
outer `Result` represents observer-side infrastructure failure. Their inner `RunResult<T>` represents the child run:

- `Completed(value)` is a normally decoded child value,
- `Panicked(report)` is a panic report received through the selected Bray child protocol with matching protocol and
  panic-report contracts,
- `Cancelled` is confirmed cooperative child cancellation.

`Process.id()` returns the same observational process identity as the underlying child owner. The identity does not
preserve or transfer any process ownership or control authority.

A consuming `join` or `cancel` returns only after the operating-system child has terminated and been reaped, including
on `Result.Error`. Protocol or decoding failure cannot discard ownership of a still-running process. Received terminal
payload bytes remain raw protocol storage until termination, reaping, framing, authentication, and all other
infrastructure checks that can produce `ProcessError` have completed. Only then may the decoder construct and commit `T`
or `PanicReport`. A decoder's partial values are ordinarily lifecycle-resolved on error, and after a decoded terminal
payload is committed there is no later outer `ProcessError` path.

If the observing run is cancelled while `join` or `cancel` is suspended, the operation requests child cancellation,
applies the stored termination policy, reaps the child, and resolves every terminal payload under shielding before
continuing the observing run's cancellation. A cleanup failure is reported and does not abandon the child.

If cooperative cancellation fails, the selected `Program` termination policy decides whether to continue waiting or
escalate to a target-supported forced termination. Forced termination is reported by the outer process-error layer and
is not mislabeled `RunResult.Cancelled`. An operation whose policy cannot establish terminal ownership resolution does
not return.

The layers remain intentionally distinct:

```bray
using std.process;

let process = try await std.process.start(program, input);
let child_run = try await process.join();
let value = try child_run;
```

The first two `try` expressions propagate recoverable `ProcessError` values to lexical `Result` boundaries under
[error propagation
conversion](../expressions/result-and-run-result-propagation-expressions.md#error-propagation-conversion). The final
`try` forwards child panic or cancellation to the current run. Source can instead match either layer to apply a
different policy.

An arbitrary external executable uses `ChildCommand`, `ChildProcess`, and `ExitStatus` rather than the typed protocol. A
signal, nonzero status, malformed output, Bray panic, and cooperative cancellation are not silently conflated. Only a
conforming Bray protocol can construct `RunResult.Panicked(PanicReport)`.

`Process<T>` has an explicitly fallible async finalizer. If ownership ends unresolved, cleanup requests cancellation,
waits or escalates according to the stored termination policy, reaps the operating-system child, and resolves any
terminal payload. Because that cleanup can return `ProcessError`, an unresolved `Process<T>` can't end on a successful
exit. Source must consume the process with `join()` or `cancel()` and handle the outer infrastructure result. On a
failing exit, shielded cleanup attempts the same policy, and a failure is reported.

`Process<T>` cannot detach or transfer its ownership obligation to the operating system. It resolves only through
`join`, `cancel`, or abnormal-exit finalization.

`run_blocking` provides the synchronous composition path. It creates, waits for, observes, and reaps the child as one
call and never publishes a `Process<T>` owner. It is available without selecting an async runtime. It returns
`ProcessError.Creation` without spawning when any standard stream policy is `Piped`, because the operation has no result
surface through which to return pipe owners.

Process isolation prevents direct sharing of Bray borrows or memory capabilities. Values cross the boundary only through
the checked protocol. This contract provides no shared-memory or inherited-handle transfer.

## Parallel algorithms and resource budgets

`std.parallel` provides ordinary Bray algorithms over explicit execution resources. Parallelism is not inferred from an
ordinary loop and no algorithm creates an unbounded private worker pool.

`TaskDomain`, `ThreadDomain`, and `ProcessDomain` are public `std.parallel` domain marker types. `Budget<Domain>` and
`Permit<Domain>` are nonforgeable owners with no public primary construction. The public resource-policy declarations
are:

```bray
struct TaskDomain {}
struct ThreadDomain {}
struct ProcessDomain {}

union BudgetError
{
    Zero;
    Insufficient(pos requested: usize, pos available: usize);
}

impl Budget<Domain>
{
    func maximum_active() -> usize;
    func try_acquire() -> Permit<Domain>?;
    async func acquire() -> Permit<Domain>;

    func acquire_blocking() -> Permit<Domain>;

    mut func split(pos maximum_active: usize) -> Result<Budget<Domain>, BudgetError>;
}

impl Permit<Domain>
{
    consume func release();
}

func task_budget(pos maximum_active: usize) -> Result<Budget<TaskDomain>, BudgetError>;
func thread_budget(pos maximum_active: usize) -> Result<Budget<ThreadDomain>, BudgetError>;
func process_budget(pos maximum_active: usize) -> Result<Budget<ProcessDomain>, BudgetError>;
```

`Budget<Domain>` is an owned synchronized algorithm bound, not a copyable integer hint and not global machine or product
authority. Its domain parameter prevents passing a task budget to a thread or process operation. One live
`Permit<Domain>` authorizes one active child in that domain. The child operation retains the permit until its terminal
outcome and payload lifecycle have been resolved.

Independent budgets can collectively request more work than the machine or product can supply. Runtime limits bound the
number of threads that run tasks and queue excess ready tasks without changing the infallible source contract of
`Future<T>.start()`. Native-thread and child-process hard limits are enforced through their recoverable creation errors.
`Future<T>.start()` does not consult or charge a `Budget<TaskDomain>`. An operation using a budget acquires a permit
before calling `start()`. Thread and process operations likewise acquire a permit before invoking their fallible
creation operations and release it only after terminal observation.

`try_acquire` returns `none` immediately when no capacity is available. `acquire` admits waiters in registration order
and suspends until a permit is available. `acquire_blocking` uses the same admission order while blocking its
operating-system thread. Cancelling an uncommitted asynchronous acquisition removes that waiter without consuming
capacity or reordering the remaining waiters. Consuming `Permit.release()` and destroying a permit both return its
capacity exactly once.

`split` rejects zero. It reserves unacquired, unreserved capacity from the mutable parent and returns a child budget
carrying a dependency on that parent. `BudgetError.Insufficient` reports the requested capacity and the capacity
available for reservation at the operation's atomic commit point. A failed split leaves the parent unchanged. The parent
cannot end while the child or any child permit exists. Destroying the child after all its permits have ended returns its
entire reserved capacity to the parent.

A parallel operation receives or owns a domain-specific budget and states its cancellation, failure, ordering, and
deterministic-result policy in its ordinary callable contract or explicit policy value. It uses runtime tasks, native
threads, or child processes according to the budget's explicit domain:

- task parallelism uses `Future<T>`, `Task<T>`, and structured task cleanup,
- thread parallelism uses `std.thread.Thread<T>` or its async bridge,
- process parallelism uses `std.process.Process<T>` and explicit value protocols.

The algorithm's ordinary generic dependency contract proves which values can be borrowed within its scope, transferred
to another thread, or encoded for another process. Scoped task or thread parallelism can borrow caller storage only
while the algorithm statically owns every child and joins it before returning. Process parallelism cannot borrow caller
memory. It transfers encoded values or uses an explicit shared-memory contract.

Cancellation is hierarchical. Cancelling a parallel operation broadcasts cancellation to all owned runs before waiting
for any of them. A policy can collect terminal outcomes, stop after a failure, or reduce successful values, but it
cannot silently discard a panic, cancellation, recoverable error, or payload lifecycle obligation.

A thread-domain algorithm handles `ThreadError` as its recoverable creation layer. Its async bridge can return that
error while forwarding a successfully created child's later panic or cancellation into the algorithm run. Process-domain
algorithms preserve the distinct `ProcessError` and `RunResult<T>` layers.

This chapter standardizes budget and permit ownership rather than a closed collection-algorithm catalog. Parallel
collection algorithms are ordinary standard-library declarations. Every such declaration must identify its domain
through its budget type and must state its input ordering, output ordering, early-stop behavior, recoverable-error
behavior, and reduction determinism in its public contract.

## Navigation

- [Language index](../index.md)
- [Async and concurrency index](../async-and-concurrency.md)
- Previous: [Capability transfer across run boundaries](capability-transfer-across-run-boundaries.md)
- Next: [Low-level runtime](low-level-runtime.md)
