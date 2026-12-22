# Bray for Rust developers, part 6: Run work with async and tasks

The donkey is back, the bay is swept, and now everyone is hungry. We'll cook. A kitchen is a fine place to learn about async code, because most of cooking is waiting, and because leaving something on the stove and walking away has consequences. We'll roast oats, simmer two pots at once, burn one on purpose, and turn off an oven that would otherwise stay on forever.

This part assumes you know `async fn`, `.await`, and roughly what a Rust executor does. It doesn't assume a specific Rust runtime. From Bray, you'll need functions and control flow from [part 1](01-build-and-organize.md) and [part 2](02-data-and-control-flow.md), especially `try` and `catch`, and ownership and borrowing from [part 3](03-values-and-storage.md). We'll also use a destructor, which works like `Drop`: a `destruct()` body in a type runs when ownership of the value ends. Start a fresh project with your installed Bray toolchain:

```sh
bray init pantry_kitchen --package pantry_kitchen
cd pantry_kitchen
```

## Write a recipe without cooking it

In Rust, calling an `async fn` doesn't run its body. It gives us a future, and the body runs once something polls it:

```rust
async fn roast(name: &str) -> i32 {
    println!("Roasting {name}");

    3
}
```

Calling `roast("oats")` and doing nothing else prints nothing (the compiler warns about it, having seen this before). Bray works the same way. Replace `src/main.bray` with:

```bray
module app;

using std.io;
using std.task;

async func roast(pos name: string) -> i32
{
    std.io.print("Roasting ");
    std.io.print_line(name);

    await std.task.yield_now();

    return 3;
}

async func main()
{
    let oats: Future<i32> = roast("oats");

    std.io.print_line("Nothing is roasting yet");

    let minutes: i32 = await oats;

    if minutes == 3
    {
        std.io.print_line("Oats roasted for three minutes");
    }
}
```

Run the application:

```sh
bray run
```

It prints:

```text
Nothing is roasting yet
Roasting oats
Oats roasted for three minutes
```

`roast("oats")` creates a `Future<i32>`. It holds the argument and is ready to run, but it's inactive. `await oats` consumes the future, runs its body as part of the current work, and gives us the `i32`. `await` goes in front of the expression instead of behind it.

The type is always `Future<T>`. In Rust, each `async fn` returns its own anonymous type that implements the `Future` trait. Here, `Future<i32>` is a type we can write down, store in a struct, and pass to a function. There's no `poll`, `Pin`, or `Waker` for us to deal with.

`yield_now` pauses the function once so other work can run. It stands in for something worth waiting for. There's also no executor to choose. Bray's `async func main` is started by the runtime that the toolchain links into the program.

## Cook two things at once

Awaiting one future after another does one thing at a time. To do two things at once, Rust programs usually hand futures to a spawn function. That function comes from a runtime crate, not from the standard library, so its rules depend on the crate.

In Bray, starting independent work is a method on every future. Add this function to `src/main.bray`:

```bray
async func simmer(minutes: i32) -> i32
{
    let mut elapsed: i32 = 0;

    while elapsed < minutes
    {
        elapsed += 1;

        await std.task.yield_now();
    }

    return elapsed;
}
```

Append this to `main`:

```bray
let rice: Task<i32> = simmer(minutes = 2).start();
let beans: Task<i32> = simmer(minutes = 4).start();

let rice_minutes: i32 = try await rice.join();
let bean_minutes: i32 = try await beans.join();

if rice_minutes + bean_minutes == 6
{
    std.io.print_line("Two pots, six minutes on the stove");
}
```

Run `bray run`. The new line is:

```text
Two pots, six minutes on the stove
```

`start()` consumes the inactive future and returns a `Task<i32>`. The task can run right away, possibly on another thread. That's why `simmer` doesn't print anything. Lines printed by two running tasks can come out in either order, and we'd like our output to match this page.

`join()` consumes the task and returns another future, so we have to await it. Calling `rice.join()` alone waits for nothing. Awaiting it doesn't give us the `i32` either. It gives us a `RunResult<i32>`, and `try` takes the number out of that. We'll come back to what happens when there's no number.

You could also `await simmer(minutes = 2)` directly. The difference is who does the work. A direct await runs the body inside the current task, and a panic in the body is our panic. A started task is a separate run with its own outcome. Start a task when work can proceed on its own. Otherwise, await it and save yourself a pot.

## Look at an outcome or pass it on

Somebody has to burn something. Add:

```bray
async func burn() -> i32
{
    await std.task.yield_now();

    panic("The porridge is on fire");
}

func describe(pos outcome: RunResult<i32>) -> string
{
    return match consume outcome
    {
        case Completed(_)
        {
            yield "Ready to eat";
        }
        case Panicked(_)
        {
            yield "Burned";
        }
        case Cancelled
        {
            yield "Never finished";
        }
    };
}
```

Append this to `main`:

```bray
let good: Task<i32> = simmer(minutes = 1).start();
let bad: Task<i32> = burn().start();

std.io.print_line(describe(await good.join()));
std.io.print_line(describe(await bad.join()));
```

Run `bray run`. The new lines are:

```text
Ready to eat
Burned
```

A `RunResult<T>` has three cases. The task completed with a value, it panicked with a report, or it was cancelled. A panic in a task doesn't reach us by itself. It stays in the outcome until we decide what to do with it. In Rust, `std::thread::JoinHandle::join` does something similar by returning an `Err` with the panic payload.

`describe` inspects the outcome. It's an ordinary value, so we can match on it and nothing else happens. `try` forwards the outcome instead:

- `Completed(value)` gives us `value`.
- `Panicked(report)` continues the same panic in our own run.
- `Cancelled` cancels our own run.

The last two aren't returned as errors. That's why `main` could use `try await rice.join()` without returning a `Result`. With a `Result`, `try` behaves as it did in part 2 and returns the error to a caller that accepts it. The keyword is the same, but what it forwards depends on the operand.

Because `try` continues a panic, `catch` can stop it. Append this to `main`:

```bray
let dinner: Task<i32> = burn().start();
let rescued: Result<i32, PanicReport> = catch try await dinner.join();

if rescued matches Error(_)
{
    std.io.print_line("Ordering takeout");
}
```

Run `bray run` to add:

```text
Ordering takeout
```

Read it from the right. `await dinner.join()` waits and produces a `RunResult<i32>`. `try` finds a panic and continues it. `catch` turns that panic into an `Error(PanicReport)`. Leave out `try`, and `catch` would return `Ok` with a panicked `RunResult` inside it, because nothing panicked in our run.

`catch` stops panics only. If `dinner` had been cancelled, `try` would have cancelled `main`, straight past the `catch`. When cancellation is a normal answer, inspect the outcome with `match` or `matches` and leave `try` out of it.

## Turn off the oven

Some work doesn't end by itself. In Rust, we stop a future by dropping it, and it disappears at the `.await` where it was paused. For a task that was already spawned, the rules depend on the runtime.

In Bray, we ask the task to stop and then wait until it has. Let's add an oven that has to be turned off, and a task that keeps it warm forever:

```bray
struct Oven
{
    name: string;

    destruct()
    {
        std.io.print("Oven off: ");
        std.io.print_line(self.name);
    }
}

async func keep_warm(pos name: string, ready: &std.sync.ManualResetEvent)
{
    let oven: Oven =
    {
        name = name,
    };

    ready.set();

    loop
    {
        await std.task.yield_now();
    }
}

async func wait_for(pos ready: &std.sync.ManualResetEvent)
{
    while !ready.is_set()
    {
        await std.task.yield_now();
    }

    ready.reset();
}
```

The event comes from `std.sync`, so add this import above `using std.task;`:

```bray
using std.sync;
```

Append this to `main`:

```bray
let ready: std.sync.ManualResetEvent = std.sync.ManualResetEvent();
let warm_rice: Task<unit> = keep_warm("rice", ready = &ready).start();

await wait_for(&ready);

let stopped: RunResult<unit> = await warm_rice.cancel();

if stopped matches Cancelled
{
    std.io.print_line("The rice is getting cold");
}
```

Run `bray run`. The new lines are:

```text
Oven off: rice
The rice is getting cold
```

`cancel()` consumes the task, like `join()`. When we await it, it requests cancellation and waits for the task to end. The task notices the request at an `await`, stops there, and cleans up its values. The oven is off before `cancel()` gives us an answer.

Cancellation is a request. A task that computes without ever reaching an `await` or a checkpoint won't notice it. A task can also finish before the request arrives, and then the outcome is `Completed`. Our loop never finishes, so here we know better.

The event is there for our output. A task can be cancelled before its body has started. Then no oven is turned on, and no oven has to be turned off. `wait_for` makes sure the oven is on first. It checks and yields in a loop, which is fine for a kitchen this small. (`ready.wait()` also exists. It blocks the whole thread instead of pausing the task, so we'll save it for threads of our own.)

## Leave the kitchen

What if we forget to join or cancel? Depending on the runtime, dropping a task handle in Rust may leave the task running with nobody watching it. In Bray, a task always has an owner, and there's no way to detach it. Append this to `main`:

```bray
{
    let warm_beans: Task<unit> = keep_warm("beans", ready = &ready).start();

    await wait_for(&ready);

    std.io.print_line("Leaving the kitchen");
}

std.io.print_line("Kitchen closed");
```

Run `bray run`. The new lines are:

```text
Leaving the kitchen
Oven off: beans
Kitchen closed
```

The block owns `warm_beans`. When we leave the block, Bray cancels every task that it still owns and waits for each of them to end. The same happens when we leave through `return`, `break`, an error, or a panic. If a block owns several tasks, all of them get the request before it waits for the first one.

This isn't a substitute for `join`. Leaving a block means that we no longer want the work, so unfinished work is cancelled. If you want the result, ask for it. A task that panicked while nobody was looking also isn't forgotten. On an ordinary exit, its panic continues in the owner.

The waiting has no time limit. A task that never reaches an `await` keeps you in the kitchen.

## Lend the shelf to a task

Rust runtimes that may run a task on another thread commonly require a spawned future to be `'static`. It can't borrow a local variable, so we move the data in or wrap it in an `Arc`. A Bray task can borrow from us, because its owner always waits for it. Add:

```bray
struct Shelf
{
    mut trays: i32;
}

async func fill(pos shelf: &mut Shelf)
{
    await std.task.yield_now();

    shelf.trays += 1;
}
```

Append this to `main`:

```bray
let mut shelf: Shelf =
{
    trays = 0,
};

let filling: Task<unit> = fill(&mut shelf).start();

shelf.trays += 1;

try await filling.join();

if shelf.trays == 2
{
    std.io.print_line("Two trays on the shelf");
}
```

Run `bray check`. It rejects our own update:

```text
error E7036: conflict with an active borrow: read of local storage.trays with type i32
```

The mutable borrow didn't end when `fill(&mut shelf)` returned. It's part of the future, and `start()` moved it into the task. As long as `filling` exists, the shelf is lent out. Joining the task ends the borrow. Move `shelf.trays += 1;` below the `join`, so that part of `main` reads:

```bray
try await filling.join();

shelf.trays += 1;
```

Run `bray run`. The new line is:

```text
Two trays on the shelf
```

The same dependency stops a task from outliving what it borrows. If a function creates a shelf and returns the task that's filling it, the compiler reports E7113. The task would leave while its shelf stays behind.

## Check the whole kitchen

Run the completed application:

```sh
bray run
```

Apart from build progress, the full output is:

```text
Nothing is roasting yet
Roasting oats
Oats roasted for three minutes
Two pots, six minutes on the stove
Ready to eat
Burned
Ordering takeout
Oven off: rice
The rice is getting cold
Leaving the kitchen
Oven off: beans
Kitchen closed
Two trays on the shelf
```

Run it a few more times. The order must not change, because every line is either printed by `main` or printed while `main` is waiting for it.

For an optional exercise, let a task return a `Result`. Add these declarations:

```bray
union KitchenError
{
    PotEmpty;
}

async func weigh(pos cups: i32) -> Result<i32, KitchenError>
{
    await std.task.yield_now();

    if cups == 0
    {
        return Error(PotEmpty);
    }

    return Ok(cups);
}
```

Write an `async func weigh_both() -> Result<i32, KitchenError>` that starts `weigh(2)` and `weigh(0)` as tasks, joins both, and returns the sum. The join of each task produces a `RunResult<Result<i32, KitchenError>>`, and each `try` takes off one layer. Then append this to `main`:

```bray
let weighed: Result<i32, KitchenError> = await weigh_both();

if weighed matches Error(PotEmpty)
{
    std.io.print_line("A pot is empty");
}
```

You've got it when `bray run` adds `A pot is empty`. If you use one `try` where two are needed, `bray check` reports E7001 and tells you that it expected `i32` but found `Result<i32, app.KitchenError>`. The first `try` forwards a panic or a cancellation of the task. The second one returns the empty pot to the caller.

## Next up

Part 7 will leave the runtime's threads alone and start some of our own. We'll pass a delivery to a native thread, let several threads update one total, and see which of the rules from this kitchen still apply.

The language reference covers [async functions and computations](../../language/async-and-concurrency/async-functions-and-computations.md), [starting tasks](../../language/async-and-concurrency/starting-tasks.md), [task handles and obligations](../../language/async-and-concurrency/task-handles-and-obligations.md), [structured task scope exit](../../language/async-and-concurrency/structured-task-scope-exit.md), [cancellation](../../language/async-and-concurrency/cancellation.md), [`try` with results and run results](../../language/expressions/result-and-run-result-propagation-expressions.md), and [`catch`](../../language/expressions/catch-expressions.md).
