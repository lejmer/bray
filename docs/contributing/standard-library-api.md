# Design an API for the standard library

Public modules of the standard library follow one pattern, so a name that a user learned on one type means the same on
every other type. Read this page before you add or change a public declaration. The [Bray source style
guide](bray-style-guide.md) covers spelling, parameters and constructors.

An exception needs a reason, and the documentation of the declaration states it.

## Names

Use the abbreviation when it is the name that programmers expect, such as `len`, `min`, `abs` or `sqrt`. Write everything
else out. So it is `max` and not `maximum`, but `checked_subtract`, `arguments` and `create_directory`.

## Bugs and failures

A state that can't occur in a correct program is a bug, so it is a panic. An index that is out of range is an example.
Running out of memory is a panic too, and so is a size that no allocation can have. Calls that grow a collection
therefore return no error.

What can go wrong in a correct program is part of the result:

- Return a nullable when there is only one obvious reason. A checked addition returns `none` when the sum doesn't fit.
- Return a `Result` when there are several reasons, or when the caller needs details. Decoding text reports where the
  first wrong byte is.

A function named `try_*` does something only if it works right now, and returns `none` otherwise. It never returns an
error. Give a function that can return an error or panic a name without `try_`, even if it is internal.

## Collections

The same operation has the same name and result on every collection. A type leaves out operations that don't suit it. A
stack has no `push_first`, for example.

| Operation                                         | Name                               | Result                      |
|---------------------------------------------------|------------------------------------|-----------------------------|
| Create from existing values                       | `from(items)`                      | The collection              |
| Add many values                                   | `append(items)`                    | Nothing                     |
| Read the first or the last element                | `first()`, `last()`                | A borrow, or `none`         |
| Add at the end or at the start                    | `push(value)`, `push_first(value)` | Nothing                     |
| Remove from the end or from the start             | `pop()`, `pop_first()`             | The value, or `none`        |
| Read an element that must exist                   | `values[index]`                    | The element, or a panic     |
| Read an element that may be missing               | `get(key)`                         | A borrow, or `none`         |
| Read an element, or a default                     | `get(key, default = other)`        | A borrow                    |
| Change an element that may be missing             | `get_mut(key)`                     | A mutable borrow, or `none` |
| Change a value, and add it first if it is missing | `get_or_insert(key, value)`        | A mutable borrow            |
| Store or remove                                   | `insert(...)`, `remove(...)`       | Nothing                     |
| Store or remove, and return the old value         | `replace(...)`, `take(...)`        | The old value, or `none`    |
| Exchange two elements                             | `swap(left, right)`                | Nothing                     |

- `from` and `append` take everything that a loop can go through and that is known to end. There are no variants for each
  kind of source.
- Lists use an index where maps use a key. An index that is out of range is a panic, except for `get` and `get_mut`.
- On a map, `insert` overwrites the value of a key that exists. A missing key is normal, so maps can't be read with
  `map[key]`.
- `get_mut` takes no default, because a change to a temporary value would be lost.
- A lookup that takes its key by borrow states `borrows(&self)`. Without it, the result would also keep the key borrowed,
  and a function couldn't return what it found with a key of its own.

Everything else that is read by position or key also has `get`, such as slices, program arguments and environment
variables. A slice gets its functions from a trait, which can't have two functions with one name, so its `get` takes no
default.

An iterator has no elements to remove, so its functions say what the loop goes through. `first()` gives the next element,
`take(count = n)` stops after `n` elements, `skip(count = n)` leaves out the first `n`, and `nth(index = n)` goes to the
element at that position.

A vector has `v[index]` but no `get`, because the number of its elements is part of its type.

## Abilities of every type

A type supports each of these where it makes sense:

- comparing with `==`,
- ordering with `<`,
- use as the key of a map,
- printing,
- copying with `clone()`,
- copying automatically.

An open file can't be compared or copied, and a type that owns memory isn't copied automatically. A collection supports
the first five if its elements do. A hash map and a hash set have no order, so they only support `==` and printing. Every error
can be printed.

The numbers and strings of `core.ffi.c` and `std.ffi.c` only carry values to and from C, so they support comparing,
ordering and copying. `value()` and `to_string()` give a Bray value for everything else.

Name these traits in `@parts(...)` when a type gets them from its parts, as in `@parts(Equatable, std.hash.Hashable)`.
Write an implementation only when it does something else.

Add a trait only when generic code needs it. Types can share names without one.

## Names

- `as_*` gives a view, `to_*` makes a new value and keeps the original, and `into_*` uses up the original.
- `clone()` makes an equal value that is independent of the original. It's the one name for a copy that a program asks
  for, and it belongs to the trait `std.clone.Cloneable`. Every type that is copied automatically has it without an
  implementation. `from` creates a value from another kind of source.
- `Type.parse(text)` reads a value from text.
- What a program does with a value is a method of its type. A free function is for what belongs to no value, such as
  `std.fs.metadata(path)`, or for what works on a value of any type, such as `print(value)`.
- The low-level functions of `core.memory` are free functions. The caller promises more about the memory than its type
  says.
- `close()` ends what is open, such as a file or a channel. `finish()` completes work, such as that of a buffered
  writer.
- A type that has `close()` or `finish()` because its end can return an error also has `enter` and `exit`, so that
  `with` ends the value on every path and gives the error to the caller when the body completes. A type whose end can't
  fail needs neither. A block already ends the guard of a lock.
- A name ends with `_async` only if a blocking function with the same name exists.

## Code that teaches

Users read the standard library and the runtime to learn how to write Bray, so their code uses only patterns that we
recommend. Where speed or safety needs something else, a comment says why.

A change of the API also updates all code that benefits from it. That includes places where a new function replaces
something written by hand, not only places that use an old name.
