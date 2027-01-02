# Bray for Rust developers, part 8: State contracts and mark trust

The donkey carries what we put on it and complains later. We'd like to know about a problem before the cart leaves. So far, we've let the compiler check types and borrows. In this part, we'll tell it what our numbers have to look like, let it reject a crate that's too full, and check the rest while the program runs. At the end, we'll read a byte through a raw pointer, where the compiler can't see what's true and somebody has to give their word.

This part assumes you know Rust's `assert!`, const generics, and what `unsafe` is for. From Bray, you'll need functions and structs from [part 1](01-build-and-organize.md), `catch` from [part 2](02-data-and-control-flow.md), borrowing from [part 3](03-values-and-storage.md), and `with(...)` clauses from [part 4](04-traits-generics-and-overloads.md). Start a fresh project with your installed Bray toolchain:

```sh
bray init pantry_crates --package pantry_crates
cd pantry_crates
```

## Reserve room in a crate

A Rust function that depends on its arguments usually says so in a comment and checks it with `assert!`:

```rust
/// `count` must fit in the free room.
fn reserve(used: usize, count: usize, capacity: usize) -> usize {
    assert!(used <= capacity && count <= capacity - used);

    used + count
}
```

The caller finds out when the program runs. The comment is for people who read comments. In Bray, both can be part of the function's contract. Replace `src/main.bray` with:

```bray
module app;

using std.io;

func reserve(pos used: usize, count: usize, capacity: usize) -> usize
    requires(used <= capacity, count <= capacity - used)
    ensures(result == used + count, result <= capacity)
{
    return used + count;
}

func main()
{
    let oats: usize = reserve(0, count = 3, capacity = 10);
    let reserved: usize = reserve(oats, count = 4, capacity = 10);

    std.io.print_line(f"Sacks with a reserved place: {reserved}");
}
```

Run the application:

```sh
bray run
```

It prints:

```text
Sacks with a reserved place: 7
```

`requires` lists what must be true when the function is called. That's the caller's job. `ensures` lists what is true when the function returns, and that's the function's job. `result` stands for the returned value.

The compiler checks both sides. It proves the `ensures` conditions from the body and from `requires`. At each call, it proves the `requires` conditions from what it knows there. For the second call, it knows that `oats` is `0 + 3`, because the first call promised so. It doesn't look into the body of `reserve` to find that out. The contract is all that a caller gets to see.

Now ask for too much. Change `count = 4` to `count = 8` and run `bray check`:

```text
error E7149: cannot establish call requirement `(8 <= 10 - oats)`
```

Nothing has run yet. There's no `assert!` in the program that could fail, because a call that isn't proven doesn't compile. A proven one needs no check at run time. Change the count back to `4`.

## Prove a number that you didn't pick

Constants are easy. Real numbers come from somewhere else. Add this function, which pretends to count the sacks at the door:

```bray
func sacks_waiting() -> usize
{
    return 12;
}
```

Append this to `main`:

```bray
let waiting: usize = sacks_waiting();
let more: usize = reserve(0, count = waiting, capacity = 10);
```

Run `bray check`. It reports:

```text
error E7149: cannot establish call requirement `(waiting <= 10 - 0)`
```

We can see that 12 is too many. The compiler only sees a function that returns a `usize` and promises nothing about it. The call would be rejected even if the function returned `2`. "Can't prove it" is enough.

The fix is to handle the case. Replace the last line with:

```bray
if waiting <= 10
{
    _ = reserve(0, count = waiting, capacity = 10);
}
else
{
    std.io.print_line("Too many sacks for one crate");
}
```

Run `bray run`. The new line is:

```text
Too many sacks for one crate
```

Inside the first branch, `waiting <= 10` is known to be true, so the call is proven. This is an ordinary `if`. You don't need a special type that carries the proof around, as you might build in Rust.

You could also write `assert(waiting <= 10);` before the call. After an assertion, its condition is known too. The difference is what happens to the 12 sacks. The branch gives you a place to deal with them, and the assertion panics.

## Give the condition a name

`count <= capacity - used` says what we compare, but not why. In Rust, we'd move it into a small function that returns a `bool`. In a Bray contract, we can use a predicate. Add:

```bray
predicate fits(count: usize, free: usize) = count <= free;
```

Then change the `requires` line of `reserve` to:

```bray
requires(used <= capacity, fits(count = count, free = capacity - used))
```

Run `bray run`. The output stays the same. The compiler looks through the name, so our `if waiting <= 10` still proves the call.

A predicate looks like a function, but it exists only in contracts. Writing `if fits(count = waiting, free = 10)` in `main` is an error (E7012). A predicate has no side effects, always gives the same answer, and always finishes, so the compiler can reason about it.

## Put the promise in the type

Passing `used` and `capacity` around separately works until somebody swaps them. A crate should know its own limits. In Rust, we'd use a const generic, keep the field private, and be careful in every method. Bray lets us write down what we're being careful about. Add:

```bray
struct Crate<const CAPACITY: usize>
    with(CAPACITY > 0)
    requires(self.used <= CAPACITY)
{
    mut used: usize = 0;

    mut func pack(pos count: usize)
        requires(fits(count = count, free = CAPACITY - self.used))
        ensures(self.used == old.self.used + count)
    {
        self.used += count;
    }
}
```

Append this to `main`:

```bray
let mut crate: Crate<10> = {};

crate.pack(3);
crate.pack(4);

std.io.print_line(f"Sacks packed: {crate.used}");
```

Run `bray run`. The new line is:

```text
Sacks packed: 7
```

There are two kinds of conditions on `Crate`, and they're about different things.

`with(CAPACITY > 0)` is a static constraint. It's the same clause that required `T: Label` in part 4, and it can only use what's known at compile time. It's about the type, before any crate exists. Change `Crate<10>` to `Crate<0>`, and `bray check` answers:

```text
error E7158: app.Crate<0> doesn't meet the with clause of its type
```

`requires(self.used <= CAPACITY)` is about every value of the type. Code that uses a whole crate may rely on it, and code that creates or changes one has to keep it true. That's why `pack` compiles only with its own `requires`. Without it, `self.used += count` could overfill the crate, and the compiler reports E7149 there. Private fields can hide `used` from other modules. This condition also holds inside our own.

In `ensures`, `old.self.used` is the value from before the call. Without this promise, the compiler wouldn't know how full the crate is after `crate.pack(3)`, and it couldn't prove that four more sacks fit. Change `Crate<0>` back to `Crate<10>` before you continue.

## Check while the program runs

Sometimes a proof is more trouble than the mistake. If you're fine with a panic, write `assert` around the condition in the contract. Add:

```bray
func carry(pos sacks: usize) -> usize
    requires(assert(sacks <= 5, "The donkey carries at most five sacks"))
{
    return sacks;
}
```

Append this to `main`:

```bray
let attempt: Result<usize, PanicReport> = catch carry(waiting);

if attempt matches Error(_)
{
    std.io.print_line("The donkey refuses");
}
```

Run `bray run`. The new line is:

```text
The donkey refuses
```

The caller doesn't have to prove an asserted requirement. If the compiler can't prove it, the call checks it after evaluating the arguments and before entering the function. If the condition is false, the call panics. We caught that panic here. Without `catch`, the program would write our message to standard error and end with exit code 1.

This is the closest relative of Rust's `assert!` at the top of a function. It has two advantages over an `assert!` in the body. Callers can see it in the signature, and the body can rely on the condition in its own proofs.

You choose this per condition. A plain condition in `requires` is never checked at run time. It's proven, or the program doesn't compile.

## Read a byte through a pointer

Every condition so far was about numbers. The compiler can reason about those. It can't look at an address and know whether anything lives there. Rust deals with that by putting the read in `unsafe`:

```rust
/// # Safety
/// `pointer` must be valid for reads, aligned, and initialized.
unsafe fn read_code(pointer: *const u8) -> u8 {
    unsafe { pointer.read() }
}
```

Our crates have a one-byte code on the side. Nobody needs a pointer to read it, but it's a small enough thing to practice on. Change the first line of `src/main.bray` to:

```bray
trusted module app;
```

A module says up front that it contains trusted declarations. Whoever builds the program also has to accept them, and that covers dependencies too, so no package can bring in trusted code unnoticed. In `bray-workspace.json`, add `"trusted": true` to the entry of our package:

```json
"packages": [
  {
    "path": ".",
    "role": "root",
    "features": [],
    "trusted": true
  }
]
```

Add this import above `using std.io;`:

```bray
using core.memory;
```

Then add a function that reads a byte:

```bray
trusted func read_code(pos pointer: DataPointer<u8>) -> u8
    uses(raw_memory)
{
    return trusted core.memory.read<u8>(pointer);
}
```

Run `bray check`. There are two uses of `trusted` and a `uses` clause, and the compiler still isn't satisfied. It reports three errors, one for each condition of `core.memory.read`:

```text
error E7123: cannot establish call requirement `initialized_as<u8>(pointer)`
```

```text
error E7123: cannot establish call requirement `aligned_for<u8>(pointer)`
```

```text
error E7123: cannot establish call requirement `valid_read<u8>(pointer, 1)`
```

That's the biggest difference from Rust. In Rust, the `Safety` comment lists the conditions, and an `unsafe` block says that you've read it. In Bray, the conditions are part of the contract, and `trusted` doesn't make them go away. Our function can't know anything about its pointer, so it has to ask its own caller. Replace `read_code` with:

```bray
trusted func read_code(pos pointer: DataPointer<u8>) -> u8
    requires(
        trusted core.memory.valid_read<u8>(pointer = pointer, count = 1),
        trusted core.memory.aligned_for<u8>(pointer = pointer),
        trusted core.memory.initialized_as<u8>(pointer = pointer),
    )
    uses(raw_memory)
{
    return trusted core.memory.read<u8>(pointer);
}
```

Append this to `main`:

```bray
let code: u8 = 7;
let pointer: DataPointer<u8> = core.memory.address_of<u8>(&code);

std.io.print_line(f"Crate code: {trusted read_code(pointer)}");
```

Run `bray run`. The new line is:

```text
Crate code: 7
```

Now that it works, let's take the pieces apart:

- `uses(raw_memory)` is about the body. It names the low-level power that the implementation uses. It asks nothing of the caller. Leave it out, and you get E7062.
- `requires(trusted ...)` is about the caller. Each entry is a condition that ordinary reasoning can't check, and the caller has to have it or pass it on.
- `trusted` in front of an expression is a trust boundary. It marks the exact place where the code relies on such things. Leave it out, and you get E7180. Put it where nothing needs it, and you get E7181.

A boundary acknowledges the trust. It doesn't prove anything, and it doesn't hide anything from our callers. In `main`, the conditions come from `address_of`. It takes a borrow of a live, initialized `u8`, and its contract promises that a pointer to it can be read. Pass `core.memory.null<u8>()` instead, and you're back at the three E7123 errors, even with `trusted` in front.

## Give your word

Something has to be the first to say that a pointer is fine. When `address_of` can't, that's us. Suppose that the codes of several crates are in a slice, and we want to read one by its position. Add:

```bray
trusted func code_address(pos codes: &[u8], index: usize) -> DataPointer<u8>
    requires(index < codes.length())
    ensures(
        trusted core.memory.valid_read<u8>(pointer = result, count = 1),
        trusted core.memory.aligned_for<u8>(pointer = result),
        trusted core.memory.initialized_as<u8>(pointer = result),
    )
{
    let first: DataPointer<u8> = core.memory.address_of<u8>(&codes[0]);

    return core.memory.offset<u8>(first, elements = index.truncate_to<isize>());
}

func code_at(pos codes: &[u8], index: usize) -> u8
    requires(index < codes.length())
{
    return trusted read_code(code_address(codes, index = index));
}
```

Append this to `main`:

```bray
let codes: [u8; 3] = [4, 5, 6];

std.io.print_line(f"Third crate code: {code_at(&codes[..], index = 2)}");
```

Run `bray run`. The new line is:

```text
Third crate code: 6
```

`offset` calculates an address and promises nothing about it. We know that the new address is good, because the elements of a slice are next to each other and `index` is inside the slice. The compiler doesn't make that step. The `ensures(trusted ...)` clause of `code_address` makes it, and the compiler takes our word for it. It can do so only because the function is `trusted`. The same clause on an ordinary function is rejected.

This is the line to stare at in a review. If we add 1 to `index` by mistake, everything still compiles, and the program reads a byte that isn't ours. A plain `ensures` condition would still be checked.

`code_at` is an ordinary function again. Its caller needs no `trusted`, only a proof that the index is in range. Ask for `index = 3`, and `bray check` rejects the call with E7149, before any pointer exists. That's the shape to aim for. Keep the trusted part small, and give it a contract that the compiler can check from the outside.

## Compare it with `unsafe`

It's tempting to read `trusted` as Bray's spelling of `unsafe`. They have the same purpose. Both mark the places where a person is responsible, both let you build a safe function on top, and a wrong claim can corrupt memory or crash in both. The mechanics differ, though:

- An `unsafe` block lets you call any unsafe operation, and the conditions stay in the documentation. A `trusted` expression lets you rely on trust, and the conditions still have to come from somewhere.
- Rust's `unsafe fn` always asks something of its callers. A Bray `trusted func` might not. `code_address` is trusted and can be called without a boundary, because its `requires` is an ordinary condition. Only a `trusted` condition in `requires` makes the caller write `trusted`.
- `uses(...)` has no counterpart in Rust. It tells a reviewer whether a function touches raw memory, calls foreign code, or uses another low-level power.
- `trusted` doesn't turn off an ordinary requirement. `trusted reserve(0, count = 12, capacity = 10)` is still rejected.

## Check the finished crates

Run the completed application:

```sh
bray run
```

Apart from build progress, the full output is:

```text
Sacks with a reserved place: 7
Too many sacks for one crate
Sacks packed: 7
The donkey refuses
Crate code: 7
Third crate code: 6
```

For an optional exercise, let sacks leave the crate again. Add a `mut func unpack(pos count: usize)` to `Crate` that lowers `used`, with contracts strong enough for these lines at the end of `main`:

```bray
crate.unpack(2);
crate.pack(5);

if crate.used == 10
{
    std.io.print_line("The crate is full");
}
```

You've got it when `bray run` adds `The crate is full`. If `bray check` rejects `crate.pack(5)`, your `ensures` doesn't tell the caller how much room is left. Then change the first line to `crate.unpack(8);`. `bray check` must reject it with E7149, because the crate holds only seven sacks. If it doesn't, look at your `requires`.

## Where to go from here

This is the last part of the series. You've built a project, modeled data, moved and borrowed values, written generic APIs, cleaned up after yourself, run tasks and threads, and stated what has to be true along the way. The donkey has carried all of it and would like some oats.

For more about the subjects of this part, the language reference covers [preconditions and postconditions](../../language/contracts-and-trust/preconditions-and-postconditions.md), [predicates](../../language/contracts-and-trust/predicates-and-predicate-expressions.md), [static constraints](../../language/contracts-and-trust/static-constraints.md), [type requirements](../../language/types/type-declarations.md#type-requirements), [contract reasoning](../../language/contracts-and-trust/contract-reasoning.md), [trust boundaries](../../language/contracts-and-trust/trust-boundaries.md), [trusted implementation capabilities](../../language/contracts-and-trust/trusted-implementation-capabilities.md), and [trusted caller obligations](../../language/contracts-and-trust/trusted-caller-obligations.md). If you have real pointers to deal with, continue with [raw memory access](../../language/targets-layout-abi-and-raw-memory/raw-memory-access-and-copying.md) and [foreign functions](../../language/targets-layout-abi-and-raw-memory/extern-declarations-and-ffi.md).
