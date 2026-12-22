# Bray for Rust developers, part 7: Share state between threads

The donkey can't be everywhere, so we've hired help. Several carts will go out at the same time, and at the end of the day we want one total that nobody has to argue about. We'll send carts out on threads of the operating system, let them update a shared count, see what happens when one of them drops a crate, and make sure that everybody is back before we lock the gate.

This part assumes you know `std::thread::spawn`, `Mutex`, and what `Send` and `Sync` are for. From Bray, you'll need ownership and borrowing from [part 3](03-values-and-storage.md), generic functions from [part 4](04-traits-generics-and-overloads.md), and `try` with a `Result` from [part 2](02-data-and-control-flow.md). Two things come up that part 2 only mentioned. A `destruct()` body in a type runs when ownership of a value ends, like `Drop`. A `RunResult<T>` is the outcome of work that ran on its own: `Completed`, `Panicked`, or `Cancelled`. Near the end, we'll use an `async` main function and tasks, which work much like the async functions and spawned tasks you know from Rust. Start a fresh project with your installed Bray toolchain:

```sh
bray init pantry_carts --package pantry_carts
cd pantry_carts
```

## Send out a cart

In Rust, we give a thread its data by moving it into a closure:

```rust
let cart = Cart { oats: 1, rice: 2 };
let counting = std::thread::spawn(move || cart.oats + cart.rice);
let sacks = counting.join().unwrap();
```

A Bray thread runs a named function and gets one value to start with. Replace `src/main.bray` with:

```bray
module app;

using std.io;
using std.thread;

struct Cart
{
    oats: i32;
    rice: i32;
}

func count_sacks(pos state: Cart) -> i32
{
    return state.oats + state.rice;
}

func main() -> Result<unit, std.thread.ThreadError>
{
    let cart: Cart =
    {
        oats = 1,
        rice = 2,
    };

    let mut counting: std.thread.Thread<i32> = try std.thread.start<Cart, i32>(count_sacks, cart);
    let sacks: i32 = try counting.join();

    if sacks == 3
    {
        std.io.print_line("The cart carries three sacks");
    }

    return Ok(unit);
}
```

Run the application:

```sh
bray run
```

It prints:

```text
The cart carries three sacks
```

`start<Cart, i32>` says what goes into the thread and what comes back. `cart` moves into the thread, so using it afterward is an error (E7035), just as it is after a Rust `move` closure. The difference is that nothing can sneak in. A thread function can't capture anything, so everything that it receives is in that one value. If you need more, put it in a struct.

The parameter of the thread function has to be called `state`. A Bray function type includes its parameter names, and `std.thread` chose that one. Call it `cart`, and the compiler tells you that the function has the wrong type.

The two uses of `try` deal with different things. `start` returns a `Result`, because the operating system may refuse to create a thread. Rust's `spawn` panics in that case, unless you use `thread::Builder`. `join` waits and returns a `RunResult<i32>`. Here, `try` gives us the number if the thread completed. If the thread panicked, `try` continues that panic in our own thread.

`join` consumes the thread and needs mutable access to do its work, which is why `counting` is `let mut`.

## Keep one total

A Rust program can keep a shared count in a static mutex:

```rust
static TOTAL: Mutex<i32> = Mutex::new(0);
```

Bray has a mutex too, but its constructor isn't a `const func`, so it can't initialize a static directly. We wrap it in `std.sync.Once`, which creates the value the first time somebody asks for it. It does the job of Rust's `OnceLock`. Add this import below `using std.io;`:

```bray
using std.sync;
```

Then add the total and the functions that use it:

```bray
static TOTAL: std.sync.Once<std.sync.Mutex<i32>> =
{
    prepared = std.sync.Once<std.sync.Mutex<i32>>.prepare(),
};

func new_total() -> std.sync.Mutex<i32>
{
    return std.sync.Mutex<i32>(0);
}

func deliver(pos state: i32)
{
    let total: &std.sync.Mutex<i32> = TOTAL.get_or_init(new_total);
    let mut guard: std.sync.MutexGuard<i32> = total.lock();
    let value: &mut i32 = guard.get();

    value.* += state;
}

func delivered() -> i32
{
    let mut guard: std.sync.MutexGuard<i32> = TOTAL.get_or_init(new_total).lock();

    return guard.get().*;
}
```

Add this to `main`, above `return Ok(unit);`:

```bray
let mut left: std.thread.Thread<unit> = try std.thread.start<i32, unit>(deliver, 3);
let mut right: std.thread.Thread<unit> = try std.thread.start<i32, unit>(deliver, 4);

try left.join();
try right.join();

if delivered() == 7
{
    std.io.print_line("Seven sacks delivered");
}
```

Run `bray run`. The new line is:

```text
Seven sacks delivered
```

A static can't be changed directly, and Bray has no `static mut` to regret later. The mutex is what makes the change valid. `lock()` blocks the thread until it's our turn and returns a guard. `guard.get()` lends us the value for as long as we hold the guard, and `.*` reaches the number behind the borrow. When the guard's ownership ends, the mutex is unlocked. You can also call `guard.unlock()` to do it earlier.

That's the Rust model with one step written out. Rust's guard acts like a reference through `Deref`. Bray's guard has a method for it.

The threads don't print anything, because we can't know which one comes first. The total doesn't care about the order. Our output does.

## Drop a crate

Time for an accident. This cart adds its sacks to the total before it arrives, which is optimistic. Add:

```bray
func hurry(pos state: i32)
{
    let total: &std.sync.Mutex<i32> = TOTAL.get_or_init(new_total);
    let mut guard: std.sync.MutexGuard<i32> = total.lock();
    let value: &mut i32 = guard.get();

    value.* += state;

    panic("The crate is on the floor");
}
```

Add this to `main`, above `return Ok(unit);`:

```bray
let mut hurrying: std.thread.Thread<unit> = try std.thread.start<i32, unit>(hurry, 100);

match consume hurrying.join()
{
    case Completed(_)
    {
        std.io.print_line("The cart arrived");
    }
    case Panicked(_)
    {
        std.io.print_line("The cart didn't arrive");
    }
    case Cancelled
    {
        std.io.print_line("The cart turned around");
    }
}

if delivered() == 107
{
    std.io.print_line("The total says it did");
}
```

Run `bray run`. The new lines are:

```text
The cart didn't arrive
The total says it did
```

We matched on the outcome instead of using `try`, so the panic stays in the thread and `main` continues. That part resembles the `Err` that Rust's `join` returns.

The mutex is different. The thread panicked while it held the guard. The guard was released during cleanup, and our next `lock()` worked as if nothing had happened. A Rust `Mutex` would be poisoned, and `lock()` would return an error to warn us that the data may be half finished. Bray doesn't warn us. Here, the total counts 100 sacks that are on the road somewhere. If a panic can leave your data in a state that others shouldn't see, make the change last, after everything that can fail.

## Get everybody back before closing

In Rust, dropping a `JoinHandle` detaches the thread. It keeps running, unless `main` ends first and takes the whole process with it. Let's see what a Bray thread does when we walk away. Add a watchman with a lantern:

```bray
struct Lantern
{
    destruct()
    {
        std.io.print_line("Lantern out");
    }
}

static ON_WATCH: std.sync.Once<std.sync.ManualResetEvent> =
{
    prepared = std.sync.Once<std.sync.ManualResetEvent>.prepare(),
};

func new_event() -> std.sync.ManualResetEvent
{
    return std.sync.ManualResetEvent();
}

func keep_watch(pos state: Lantern)
{
    ON_WATCH.get_or_init(new_event).set();

    loop
    {
        std.thread.checkpoint();
    }
}
```

Add this to `main`, above `return Ok(unit);`:

```bray
{
    let watchman: std.thread.Thread<unit> = try std.thread.start<Lantern, unit>(keep_watch, {});

    ON_WATCH.get_or_init(new_event).wait();

    std.io.print_line("Closing the gate");
}

std.io.print_line("Everybody is back");
```

Run `bray run`. The new lines are:

```text
Closing the gate
Lantern out
Everybody is back
```

The block owns `watchman`. When that ownership ends, Bray asks the thread to stop and waits until it has. A thread can't be detached. The wait also covers the thread's own cleanup, so the lantern is out before anybody says that we're done.

Stopping is a request. An ordinary thread that is busy won't notice it by itself. `std.thread.checkpoint()` is the place where our watchman looks up and leaves. Remove the checkpoint, and the program waits at the end of the block forever. A long computation should therefore call `checkpoint()` now and then. If you want to stop a thread at a moment of your own choosing and see its outcome, call `cancel()` instead of `join()`.

`ManualResetEvent` tells `main` that the watchman has started. `wait()` blocks until another thread calls `set()`. Without it, we might close the gate before the watchman has even arrived.

## Lend the total to a thread

A static outlives everything, which makes it easy to share and hard to test. We'd rather keep the total in a local variable and lend it to each thread. Rust's `thread::spawn` doesn't allow that because the closure has to be `'static`, and `thread::scope` exists to solve it.

Add a struct that carries the borrow and a function that uses it:

```bray
struct Round
{
    total: &std.sync.Mutex<i32>;
    sacks: i32;
}

func deliver_round(pos state: Round)
{
    let mut guard: std.sync.MutexGuard<i32> = state.total.lock();
    let value: &mut i32 = guard.get();

    value.* += state.sacks;
}
```

Add this to `main`, above `return Ok(unit);`:

```bray
let today: std.sync.Mutex<i32> = std.sync.Mutex<i32>(0);

let mut morning: std.thread.Thread<unit> = try std.thread.start<Round, unit>(
    deliver_round,
    {
        total = &today,
        sacks = 3,
    },
);

try morning.join();
```

Run `bray check`. It rejects the call to `start`:

```text
error E7156: app.Round doesn't satisfy 'self_contained'
```

You'll also see a few E7002 errors about types that can't be inferred. They follow from this one.

`start` has two conditions on the value that enters the thread. It must be `transferable`, which is close to Rust's `Send`, and `self_contained`, which means that it holds no borrow. Like `Send`, both follow from what's inside the type. You don't implement them. `Round` holds a borrow, so it can't go in.

The operation that accepts a borrow is `std.thread.run`. It creates a native thread too, but it's an async function, and the current task waits for the thread without blocking. Replace the code you just added to `main` with:

```bray
let today: std.sync.Mutex<i32> = std.sync.Mutex<i32>(0);

let morning: Task<Result<unit, std.thread.ThreadError>> = std.thread.run<Round, unit>(
    deliver_round,
    {
        total = &today,
        sacks = 3,
    },
).start();

let evening: Task<Result<unit, std.thread.ThreadError>> = std.thread.run<Round, unit>(
    deliver_round,
    {
        total = &today,
        sacks = 4,
    },
).start();

try try await morning.join();
try try await evening.join();

let mut guard: std.sync.MutexGuard<i32> = today.lock();

if guard.get() == 7
{
    std.io.print_line("Seven sacks today");
}
```

We need an async context for this, so change the first line of `main` to:

```bray
async func main() -> Result<unit, std.thread.ThreadError>
```

Run `bray run`. The new line is:

```text
Seven sacks today
```

`std.thread.run` returns a `Future`, and `.start()` turns it into a task, so both threads run at the same time. Each task keeps the borrow of `today` until it's joined. The compiler won't let us move or end `today` before that. If we left the block early, the tasks would be cancelled and waited for, together with their threads. That's the guarantee that `thread::scope` gives you in Rust.

Each join needs two `try`s. The first takes the result out of the task's outcome. The second handles the `ThreadError` for a thread that couldn't be created.

Several threads can hold `&today` because a shared borrow of a mutex gives them only the right to lock it. A thread that gets `&mut` has the value to itself. We'll test that in the exercise.

## Choose between a task and a thread

Tasks and threads now look alike. Both have an owner, both end with a `RunResult`, and both are cancelled and waited for when their owner ends. They differ in what happens while they wait and in what they accept:

- A native thread does one job until it ends. It can block or compute for as long as it likes without holding up any task. The operating system has to create it, and that can fail.
- Tasks share a set of threads that the runtime manages. At an `await`, a waiting task makes room for another one. A task that computes for a long time doesn't, so others may have to wait for it.
- A task notices cancellation at an `await`. A native thread notices it at a checkpoint.
- `std.thread.start` works in ordinary functions, and its handle blocks when you join it. Starting a task needs an async context, and its join is awaited.
- A task can borrow from its owner. A thread can do so only through `std.thread.run`.

Use tasks for work that mostly waits. Use a thread for a blocking call or a long computation. From async code, `std.thread.run` lets you do that without blocking the other tasks.

`std.sync` has more to offer than a mutex, including `RwLock`, `Semaphore`, `Barrier`, and `ConditionVariable`. For a single number, an atomic in `std.atomic` may be enough. Waiting for one of these types blocks the whole thread, not only the task. The runtime can continue other tasks on another thread meanwhile, but it's still wise to keep the locked part short in async code and to unlock before an `await`.

## Check the final count

Run the completed application:

```sh
bray run
```

Apart from build progress, the full output is:

```text
The cart carries three sacks
Seven sacks delivered
The cart didn't arrive
The total says it did
Closing the gate
Lantern out
Everybody is back
Seven sacks today
```

Run it a few more times. The threads can run in a different order each time, but the output must stay the same.

For an optional exercise, try to share a number without a mutex. Add this function:

```bray
func add_sack(pos state: &mut i32)
{
    state.* += 1;
}
```

Then add this to `main`, above `return Ok(unit);`:

```bray
let mut sacks_left: i32 = 0;

let first: Task<Result<unit, std.thread.ThreadError>> = std.thread.run<&mut i32, unit>(add_sack, &mut sacks_left).start();
let second: Task<Result<unit, std.thread.ThreadError>> = std.thread.run<&mut i32, unit>(add_sack, &mut sacks_left).start();

try try await first.join();
try try await second.join();

if sacks_left == 2
{
    std.io.print_line("Two sacks left");
}
```

Run `bray check`. It must report E7036, because both threads want `sacks_left` for themselves at the same time. Fix it by changing only the order of the statements. When the second thread starts after the first one has given the borrow back, `bray run` adds `Two sacks left`. No mutex is needed, because the threads never overlap.

## Next up

Part 8 will look at promises. We've relied on a few already. The compiler knew that a borrow lasts as long as a task, and that a cart is safe to send to a thread. Next, we'll write contracts of our own, see which ones the compiler can prove, and find out what `trusted` means when it can't.

The language reference covers [standard-library concurrency](../../language/async-and-concurrency/standard-library-concurrency.md#operating-system-threads), [shared state and synchronization](../../language/async-and-concurrency/shared-state-and-synchronization.md), [data-race prevention](../../language/async-and-concurrency/data-race-prevention.md), [type conditions](../../language/contracts-and-trust/static-constraints.md#type-conditions), [cancellation](../../language/async-and-concurrency/cancellation.md), and [atomic operations](../../language/async-and-concurrency/atomic-operation-contracts.md).
