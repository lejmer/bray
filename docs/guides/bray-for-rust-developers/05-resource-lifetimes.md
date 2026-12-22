# Bray for Rust developers, part 5: Manage resource lifetimes

The donkey's labels exist, but only on our screen. A donkey can't carry a screen (we asked). In this part, we'll give it a stall to stand in while we load, write a packing slip to a file, get a delivery signed, and wait for a courier to come home. Each of these is something we take and have to give back, and Bray wants to know how giving it back can go wrong.

This part assumes you know Rust ownership, `Drop`, and `Result`, and the Bray structs, unions, propagation, borrowing, and traits covered in [part 1](01-build-and-organize.md), [part 2](02-data-and-control-flow.md), [part 3](03-values-and-storage.md), and [part 4](04-traits-generics-and-overloads.md). Start a fresh project with your installed Bray toolchain:

```sh
bray init pantry_stall --package pantry_stall
cd pantry_stall
```

## Take a stall and give it back

In Rust, we'd write a `new` function to build the value and implement `Drop` to clean up after it:

```rust
struct Stall {
    name: String,
}

impl Stall {
    fn new(name: &str) -> Self {
        println!("Stall taken: {name}");

        Stall { name: name.to_string() }
    }
}

impl Drop for Stall {
    fn drop(&mut self) {
        println!("Stall free: {}", self.name);
    }
}
```

Bray declares both inside the type. Replace `src/main.bray` with:

```bray
module app;

using std.io;

struct Stall
{
    name: string;

    construct(pos name: string) -> Self
    {
        std.io.print("Stall taken: ");
        std.io.print_line(name);

        return
        {
            name = name,
        };
    }

    destruct()
    {
        std.io.print("Stall free: ");
        std.io.print_line(self.name);
    }
}

func load(pos name: string, quantity: i32) -> bool
{
    let stall: Stall = Stall(name);

    if quantity == 0
    {
        std.io.print_line("Nothing to load");

        return false;
    }

    std.io.print_line("Loaded");

    return true;
}

func main()
{
    _ = load("oats", quantity = 3);
    _ = load("rice", quantity = 0);
}
```

Run the application:

```sh
bray run
```

It prints:

```text
Stall taken: oats
Loaded
Stall free: oats
Stall taken: rice
Nothing to load
Stall free: rice
```

`construct` runs when we call the type, as in `Stall(name)`. There is no `self` in its body, because there is no stall yet. The body has to return a complete `Self`, just as a Rust `new` function does. The difference is that `construct` is part of the language and `new` is a habit we all agreed on.

`destruct` runs when ownership of the stall ends. `load` returns early when there's nothing to load, and the stall is freed there too. We didn't write any cleanup at the `return`. It also runs when a panic leaves the function. Local values end in reverse order of declaration, as in Rust.

Much of `Drop` carries over. We can't call the destructor ourselves, and moving a field out of a value whose type declares a destructor is rejected. The other limits are part of the contract. A Bray destructor returns nothing, can't fail, and can't suspend. That suits a stall. It doesn't suit a file.

## Own a file that has to be closed

Closing a file can fail. Rust's `File` closes itself in `drop`, which has nowhere to put an error, so the error is ignored. `BufWriter` has the same problem with its last flush. Careful Rust code calls `flush` or `sync_all` first, and careful Rust programmers remember to do so every time (we all know at least one).

```rust
use std::{fs::File, io::Write, path::Path};

fn write_slip(path: &Path) -> std::io::Result<()> {
    let mut file = File::create(path)?;

    file.write_all(b"oats: 3\n")?;

    file.sync_all()
}
```

Leave out the `sync_all` line, return `Ok(())` instead, and the Rust function still compiles. Let's see what Bray says about that. Add these imports below `using std.io;`:

```bray
using std.fs;
using std.fs.FileWriter;
using std.path;
```

`FileWriter` is the implementation of `std.io.Writer` for files. As we saw in part 4, a trait implementation from another package takes part only after we import it.

Now add a packing slip that owns its file, and a function that writes one:

```bray
struct PackingSlip
{
    mut file: std.fs.File;

    construct create(pos path: &std.path.Path) -> Result<Self, std.io.IoError>
    {
        let file: std.fs.File = try std.fs.File.open(
            path,
            options = std.fs.OpenOptions(
                access = std.fs.FileAccess.Write,
                creation = std.fs.FileCreation.CreateOrTruncate,
            ),
        );

        return Ok(
            {
                file = file,
            }
        );
    }

    mut func add(pos line: string) -> Result<unit, std.io.IoError>
    {
        try self.file(std.io.Writer).write_all(line.as_bytes());

        return self.file(std.io.Writer).write_all("\n".as_bytes());
    }
}

func write_slip(pos path: &std.path.Path) -> Result<unit, std.io.IoError>
{
    let mut slip: PackingSlip = try PackingSlip.create(path);

    try slip.add("oats: 3");
    try slip.add("rice: 3");

    return Ok(unit);
}
```

`create` is a named constructor. It returns a `Result`, so opening the file can fail without leaving half a packing slip behind.

Run `bray check`. The compiler rejects `write_slip`:

```text
error E7125: ownership of app.PackingSlip ends while its finalization can still return an error
```

It points at the final `return Ok(unit);`, where ownership of `slip` ends, and adds this help:

```text
Finish the value before this point with an operation that consumes it, such as `close()`, and handle its error, or move the value to another owner.
```

Here is the part that `Drop` doesn't have. Besides a destructor, a Bray type can have a **finalizer**, which does the cleanup that can fail or suspend. `std.fs.File` has one, because closing can fail. `PackingSlip` owns a `File`, so it inherits the obligation without declaring anything. A value like this is unfinished, and an unfinished value can't end quietly on a successful path. Somebody has to receive the error.

Give the slip an operation that does so. Add this method to `PackingSlip`, after `add`:

```bray
consume mut func finish() -> Result<unit, std.io.IoError>
{
    return self.file.close();
}
```

Then replace `return Ok(unit);` at the end of `write_slip` with:

```bray
return slip.finish();
```

Append this to `main`:

```bray
if let Ok(path) = std.path.Path.from_string(&"slip.txt")
{
    match write_slip(&path)
    {
        case Ok(_)
        {
            std.io.print_line("Slip written");
        }
        case Error(_)
        {
            std.io.print_line("Slip not written");
        }
    }
}
```

Run `bray run`. The new line is:

```text
Slip written
```

The project directory now has a `slip.txt` with these lines:

```text
oats: 3
rice: 3
```

`finish` consumes the slip, so there is no slip left to use or to finish twice, even when closing fails. It can move `file` out of `self` because `PackingSlip` has no destructor of its own. Rust would let us write the same method with `self`, but it couldn't make the caller use it. If you really don't care about the error, `_ = slip.finish();` is accepted. You can ignore the error, but you have to do it on purpose.

## See what happens on a failing path

`write_slip` has three more ways out, one for each `try`. We didn't write `finish` on any of them, and the compiler didn't mind.

That's because propagating an error is a **failing exit**. So are a panic, a cancellation, and returning a value that is known to be `Error`. There, an unfinished value ends by itself. Its finalizer runs, then its destructor. The function is already returning one error and can't return a second, so an error from the finalizer goes to a cleanup report on standard error instead. The original error continues to the caller.

We can watch this with a finalizer of our own. A delivery isn't done until somebody signs for it, and that's an obligation too, even though no operating system is involved. Add:

```bray
union DeliveryError
{
    NobodyHome;
    NotSigned;
}

struct Delivery
{
    contents: string;
    mut signed: bool = false;

    mut func sign()
        ensures(self.signed)
    {
        self.signed = true;
    }

    finalize() -> Result<unit, DeliveryError>
        when(self.signed)
        {
            executes(pure, total)
            ensures(result matches Ok(_))
        }
    {
        if self.signed
        {
            return Ok(unit);
        }

        std.io.print_line("The delivery comes back unsigned");

        return Error(NotSigned);
    }
}

func hand_over(someone_home: bool) -> Result<unit, DeliveryError>
{
    let mut delivery: Delivery =
    {
        contents = "oats",
    };

    if !someone_home
    {
        return Error(NobodyHome);
    }

    delivery.sign();

    std.io.print_line("Signed");

    return Ok(unit);
}
```

Append this to `main`:

```bray
_ = hand_over(someone_home = true);

if hand_over(someone_home = false) matches Error(NobodyHome)
{
    std.io.print_line("Nobody home");
}
```

Run `bray run`. Standard output gains:

```text
Signed
The delivery comes back unsigned
Nobody home
```

Standard error gains one line that starts with `cleanup_error`. That's the report of `NotSigned`. It currently identifies the error type by a long hash and has no useful source location, so treat it as a sign that something went wrong and not as an explanation. The caller still receives `NobodyHome`, the error that started all this.

On the successful path, `delivery` ends without a consuming call like `slip.finish()`. The compiler accepts that because of the two contracts. `sign` promises `self.signed` in its `ensures` clause. The `when` block on the finalizer promises that, once `self.signed` holds, finalization is pure, always completes, and returns `Ok`. Together they prove that nothing is left to do, so the finalizer isn't even called. The compiler checks both promises against the bodies. Remove the call to `delivery.sign()` and `bray check` reports E7125 again. We'll look at contracts properly in part 8.

## Close the gate behind the donkey

Some resources outlive their use. Our loading bay stays where it is, but its gate has to be closed during loading and opened afterward. In Rust, we'd return a guard that borrows the bay and opens the gate in its `drop`, the way `MutexGuard` does for a lock.

Bray lets the resource declare how its use begins and ends. Add:

```bray
struct Bay
{
    mut busy: bool = false;
    mut visits: i32 = 0;

    mut enter() -> Dock
    {
        self.busy = true;

        std.io.print_line("Gate closed");

        return
        {
            bay = &mut self,
        };
    }

    exit(pos dock: Dock)
    {
        dock.bay.busy = false;

        std.io.print_line("Gate open");
    }
}

struct Dock
{
    bay: &mut Bay;

    mut func load(pos name: string)
    {
        self.bay.visits += 1;

        std.io.print_line(name);
    }
}

func load_all(pos bay: &mut Bay, stop_early: bool) -> i32
{
    let visits: i32 = with mut dock = bay
    {
        dock.load("oats");

        if stop_early
        {
            return 0;
        }

        dock.load("rice");

        yield dock.bay.visits;
    };

    std.io.print_line("Counted");

    return visits;
}
```

Append this to `main`:

```bray
let mut bay: Bay = {};

_ = load_all(&mut bay, stop_early = false);
_ = load_all(&mut bay, stop_early = true);

if !bay.busy
{
    std.io.print_line("The bay is free");
}
```

Run `bray run`. The new lines are:

```text
Gate closed
oats
rice
Gate open
Counted
Gate closed
oats
Gate open
The bay is free
```

`with mut dock = bay` calls `enter` on the bay and binds what it returns. `dock` isn't the bay. It's the access that `enter` hands out for the length of the body, and here it carries the mutable borrow. When the body ends, `exit` receives that same `dock` and undoes the work of `enter`.

`with` is an expression, so `yield` gives it a value. Bray holds that value until `exit` has run, which is why `Gate open` comes before `Counted`. In the second call, `return 0` leaves the body and the whole function. `exit` still runs first. It also runs for `break`, `continue`, a propagated error, a panic, and a cancellation.

A guard with a destructor would work in Bray too, and the standard library uses one for its mutex. `enter` and `exit` give you two more things. The scope is visible at the call, and unlike a destructor, `exit` may return an error or suspend. The borrow in `dock` can't outlive the body, and `bay` remains ours. Leaving the `with` body ends the use of the bay. It doesn't end the bay.

## Wait for the courier

One kind of cleanup is left. Sometimes giving a resource back takes a while, and the thread has better things to do. Rust's `Drop` can't `await`, so async Rust code usually has a `close().await` method and a comment asking you to call it.

A Bray finalizer can be `async`. Add this import below the others:

```bray
using std.task;
```

Then add a courier who has to come home before we close up:

```bray
struct Courier
{
    name: string;

    async finalize()
    {
        await std.task.yield_now();

        std.io.print("Back home: ");
        std.io.print_line(self.name);
    }
}
```

`yield_now` suspends once and lets other work run. It stands in for the walk home. Append this to `main`:

```bray
{
    let courier: Courier =
    {
        name = "donkey",
    };

    std.io.print_line("Delivering");
}

std.io.print_line("Closing up");
```

Run `bray check`. It reports:

```text
error E7126: finalization of app.Courier requires asynchronous execution in a synchronous scope
```

The finalizer would have to suspend, and `main` is an ordinary function that can't. The compiler won't quietly block the thread for us here. Change `func main()` to:

```bray
async func main()
```

Run `bray run`. The new lines are:

```text
Delivering
Back home: donkey
Closing up
```

There's no `await` at the closing brace, but the block doesn't finish until the finalizer has. This finalizer can't return an error, so the courier isn't unfinished in the sense of `slip` and needs no `finish` call. It only needs a scope that is able to wait.

You don't need an executor crate or an attribute on `main`. Bray starts an async `main` itself. We'll do more with it than wait for one donkey in part 6.

## Check the whole delivery

Run the completed application:

```sh
bray run
```

Apart from build progress and the `cleanup_error` line on standard error, the full output is:

```text
Stall taken: oats
Loaded
Stall free: oats
Stall taken: rice
Nothing to load
Stall free: rice
Slip written
Signed
The delivery comes back unsigned
Nobody home
Gate closed
oats
rice
Gate open
Counted
Gate closed
oats
Gate open
The bay is free
Delivering
Back home: donkey
Closing up
```

To choose between the three kinds of cleanup, ask what can go wrong. Use `destruct` when cleanup can't fail or suspend. Use `finalize` when it can, and offer an operation such as `finish` that lets the caller handle the error. Use `enter` and `exit` when the resource lives on and only its use ends.

For an optional exercise, let `write_slip` skip the rice. Add a `with_rice: bool` parameter, pass `with_rice = false` in `main`, and put this between the two `slip.add` calls:

```bray
if !with_rice
{
    return Ok(unit);
}
```

Run `bray check`. It must report E7125 at the new `return`, because that's a successful exit with an unfinished slip. Fix it without removing the early return. The last line of `write_slip` shows the way. When you've done so, `bray run` prints the same output as before, and `slip.txt` contains only `oats: 3`.

You can also change `"slip.txt"` to `"missing/slip.txt"`, a path in a directory that doesn't exist. `bray run` then prints `Slip not written` in place of `Slip written`, and everything after it still happens.

## Next up

Part 6 will put the async `main` to work. The courier made us wait, one delivery at a time. With tasks, several deliveries can be on the road at once, and Bray will ask who is responsible for each of them.

The language reference covers [construction](../../language/lifecycle/construction.md), [destruction](../../language/lifecycle/destruction.md), [finalization](../../language/lifecycle/finalization.md), [scoped use](../../language/lifecycle/scoped-use.md), [`with` expressions](../../language/lifecycle/with-expressions.md), and [cleanup reports](../../language/async-and-concurrency/cancellation.md#cleanup-reports).
