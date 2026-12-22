# Standard Library

Bray's standard library is the ordinary `std` package. It provides public modules for common data handling, memory, concurrency, I/O, platform services, interoperability, and testing. The package is explicit rather than ambient, and selected declarations receive compiler-recognized behavior only through stable declaration identity.

**General specifications:** [Standard-library declarations](https://github.com/lejmer/bray/blob/develop/docs/language/built-ins-and-standard-library/standard-library-declarations.md), [standard-library recognition](https://github.com/lejmer/bray/blob/develop/docs/language/built-ins-and-standard-library/standard-library-recognition.md), and [recognized operations](https://github.com/lejmer/bray/blob/develop/docs/language/built-ins-and-standard-library/recognized-standard-library-operations.md)

## Public module map

| Surface                                             | Public modules                                                                                                                      | Additional specification                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                |
|-----------------------------------------------------|-------------------------------------------------------------------------------------------------------------------------------------|-------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------|
| Root and recognition                                | `std`                                                                                                                               |                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                         |
| Data, text, formatting, collections, and algorithms | `std.bytes`, `std.character`, `std.collection`, `std.format`, `std.hash`, `std.iteration`, `std.numeric`, `std.order`, `std.string` |                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                         |
| Memory                                              | `std.memory`                                                                                                                        | [Standard-library memory surface](https://github.com/lejmer/bray/blob/develop/docs/language/targets-layout-abi-and-raw-memory/standard-library-memory-surface.md), [raw allocation and buffers](https://github.com/lejmer/bray/blob/develop/docs/language/targets-layout-abi-and-raw-memory/raw-allocation-and-buffers.md), and [uninitialized storage and anchored borrows](https://github.com/lejmer/bray/blob/develop/docs/language/targets-layout-abi-and-raw-memory/uninitialized-storage-and-anchored-borrows.md) |
| Concurrency and execution                           | `std.atomic`, `std.run`, `std.task`, `std.sync`, `std.channel`, `std.concurrent`, `std.thread`, `std.parallel`                      | [Standard-library concurrency and parallelism](https://github.com/lejmer/bray/blob/develop/docs/language/async-and-concurrency/standard-library-concurrency.md), [cancellation](https://github.com/lejmer/bray/blob/develop/docs/language/async-and-concurrency/cancellation.md), and [atomic operation contracts](https://github.com/lejmer/bray/blob/develop/docs/language/async-and-concurrency/atomic-operation-contracts.md)                                                                                       |
| I/O and portable platform services                  | `std.io`, `std.path`, `std.fs`, `std.process`, `std.time`, `std.random`                                                             | [I/O and platform services][io-platform]                                                                                                                                                                                                                                                                                                                                                                                                                                                                                |
| Foreign interoperability and dynamic loading        | `std.ffi`, `std.ffi.c`, `std.dynamic`                                                                                               | [Extern declarations and FFI](https://github.com/lejmer/bray/blob/develop/docs/language/targets-layout-abi-and-raw-memory/extern-declarations-and-ffi.md), [foreign data and symbols](https://github.com/lejmer/bray/blob/develop/docs/language/targets-layout-abi-and-raw-memory/foreign-data-and-symbols.md), and [I/O and platform services][io-platform]                                                                                                                                                            |
| Target-specific operating-system access             | `std.os.windows`, `std.os.linux`, `std.os.darwin`                                                                                   | Generated raw declarations are exact-target bindings. See [foreign and platform interoperability](https://github.com/lejmer/bray/blob/develop/docs/language/targets-layout-abi-and-raw-memory/foreign-standard-library.md#target-specific-modules).                                                                                                                                                                                                                                                                           |

For numeric formatting, activate `std.format.R32Format`, `R64Format`, `C64Format`, or `C128Format`. The corresponding
`R16Format`, `R128Format`, `C32Format`, and `C256Format` implementations follow target availability. Omitted real precision
selects shortest round-trip decimal output, while explicit precision counts fractional digits and rounds ties to even.
Binary, octal, and hexadecimal use normalized `p` exponent notation. Complex values share real conversion and apply
width to the whole `real+imaginaryi` value. See the authoritative [real and complex formatting contract](https://github.com/lejmer/bray/blob/develop/docs/language/core-data-standard-library.md#real-and-complex-values).

```bray
using std.format;
using std.format.C128Format;
using std.format.FixedSinkFormatting;
using std.format.R64Format;

func write_numbers(pos destination: &mut [u8]) -> Result<usize, std.format.FixedSinkError>
{
    let real: r64 = 1.25;
    let complex_part_real: r64 = 1.0;
    let complex_part_imaginary: r64 = -2.0;
    let complex: c128 = (complex_part_real, complex_part_imaginary) as c128;
    let mut sink: std.format.FixedSink = std.format.FixedSink(destination);
    let precision: std.format.Options = std.format.Options(precision = 2);

    try std.format.write_to<r64, std.format.FixedSink, std.format.FixedSinkError>(
        &mut sink,
        std.format.Argument<r64>(&real, options = precision)
    );

    try std.format.write_to<c128, std.format.FixedSink, std.format.FixedSinkError>(
        &mut sink,
        std.format.Argument<c128>(&complex)
    );

    return Ok(std.format.finish_fixed(sink));
}
```

For text output, pass `string` directly to `print` or `print_line`. Both return `unit` and panic on output failure. Use a standard-output writer to handle synchronous failures as `IoError`. `print_async` and `print_line_async` return `Result<unit, IoError>`. Call `writer.write_all`, `reader.read_exact`, or their async methods to complete an entire borrowed byte range with exact failure progress. These are default trait methods over the individual partial-transfer operations. Buffered streams coalesce small writes, bypass empty buffers for transfers at least as large as their capacity, and flush only when requested. Blocking I/O announces that it blocks, so other tasks continue on another thread. See [I/O and platform services][io-platform] for detailed transfer, synchronization, and cleanup rules.

Use `string` methods for text: `length`, `is_empty`, `get`, `slice`, `characters`, and `as_bytes`. Construct validated text with `string.from_utf8`. Characters provide `code_point`, `char.from_code_point`, `encode_utf8`, and Unicode classification methods. `encode_utf8` returns `std.character.Utf8Encoding`. Borrow its initialized bytes with `as_slice`.

Use `char.is_alphabetic`, `is_numeric`, and `is_whitespace` for allocation-free Unicode 17.0.0 classification. Results are independent of the host locale and target. Numeric classification includes Decimal, Digit and Numeric values. Construct a character from external integers with `char.from_code_point` and handle `none` for invalid scalars. See the authoritative [text and character contract](https://github.com/lejmer/bray/blob/develop/docs/language/core-data-standard-library.md#text-and-characters).

Import `std.iteration.IteratorDefaultOperations` to use `first`, `nth`, `take`, `skip`, and `enumerate` as methods on any iterator. `OrderedSequence` supplies its search and sort algorithms as default members. `std.numeric` supplies wrapping, saturating, and checked integer arithmetic as functions such as `std.numeric.checked_add`.

For shared mutable state, use `std.sync` guards or `std.atomic` operations. Synchronous waits announce that they block and defer pending cancellation to the next checkpoint. Use `std.channel.bounded<T>` for cancellation-safe async transfer with explicit backpressure, including capacity-zero rendezvous.

Use `std.collection.Deque<T>` for owning double-ended storage with constant-time logical indexing and amortized constant-time pushes and pops at either end. Shared, mutable, and consuming iteration follows logical front-to-back order even when storage wraps. `std.collection.Stack<T>` and `std.collection.Queue<T>` are one-field adapters over `Deque<T>` with their own capacity methods. Queue iteration follows `dequeue` order and stack iteration follows `pop` order. View the deque with `as_deque`, and convert explicitly with `from_deque` and `into_deque`. Neither offers indexing or mutable access to its deque, because that would break its order. See the [double-ended sequence surface](https://github.com/lejmer/bray/blob/develop/docs/language/core-data-standard-library.md#bytes-and-sequences) and [collection adapters](https://github.com/lejmer/bray/blob/develop/docs/language/core-data-standard-library.md#bytes-and-sequences).

Use `std.collection.HashMap<Key, Value>` and `HashSet<Value>` for owning hash collections with borrowed lookup. Keys require `Hashable<StableHasher>` and `Equatable`, whose implementations must be imported when needed. Construct with an optional retained-entry capacity, use `reserve` for additional capacity, and handle `MemoryLayoutError` from allocating operations. Map `get`, `get_mut`, `contains_key`, `insert`, `remove`, `remove_entry`, and `entry` avoid key copies. Set `get`, `contains`, `insert`, `replace`, `remove`, and `take` store values without a dummy map payload. Shared and consuming iteration is available for both, mutable iteration only changes map values, and iteration order is unspecified. See the [hash collection surface](https://github.com/lejmer/bray/blob/develop/docs/language/core-data-standard-library.md#maps-and-sets).

Use `std.collection.OrderedMap<Key, Value>` and `OrderedSet<Value>` when traversal must be ascending and lookup, insertion, and removal must remain logarithmic. Keys require `Comparable`. Use `first`, `last`, `lower_bound`, and `upper_bound` for ordered lookup. Pass `Bound.Unbounded`, `Bound.Included(&value)`, or `Bound.Excluded(&value)` to `range`. Map iteration keeps keys shared and may mutate only values. Set iteration never uses a dummy map payload. Construction, `reserve`, and insertion can return `MemoryLayoutError`. See the [ordered collection surface](https://github.com/lejmer/bray/blob/develop/docs/language/core-data-standard-library.md#maps-and-sets).

For C interoperability, use only the `std.ffi.c` wrapper selected by that wrapper's exact `target.c` property. Use its `*_exact` constructor for the already exact Bray scalar, `*_checked` for range-checked integer conversion, and `*_wrapping` only when wrapping is the intended policy. Use `OwnedNarrowString.from_bytes` for raw narrow units and `OwnedNarrowString.from_utf8` for UTF-8 text. Use `OwnedWideString.from_string` and `BorrowedWideString.to_string` for target-width wide text. Borrow owned C strings with `as_borrowed`, and observe raw storage with `as_bytes`, `as_bytes_with_nul`, `as_units`, or `as_units_with_nul`. Raw unit construction does not imply text encoding. See [foreign and platform interoperability](https://github.com/lejmer/bray/blob/develop/docs/language/targets-layout-abi-and-raw-memory/foreign-standard-library.md#c-values-and-strings) and [target profiles and properties](https://github.com/lejmer/bray/blob/develop/docs/language/targets-layout-abi-and-raw-memory/target-profiles-and-properties.md).

Open dynamic libraries with `DynamicLibrary.open`, resolve typed symbols through `library.symbol<T>(name)`, mutably borrow the owner with `close` for release, inspect completion with `is_complete`, or use `into_handle` only to transfer native ownership. `DynamicSymbol<T>` remains borrowed from its library. See [foreign and platform interoperability](https://github.com/lejmer/bray/blob/develop/docs/language/targets-layout-abi-and-raw-memory/foreign-standard-library.md#dynamic-libraries).

Use `std.thread.start` and consume the returned owner with `join` or `cancel` for synchronous native-thread work. The owner retains transferred borrows until termination. `wake` publishes one coalescing token for the child to consume with `park`, and `set_current_name` reports invalid names, allocation failure, and platform failure separately. Use `std.thread.run` as the async bridge.

`std.platform` is an internal implementation module, not part of the public standard-library surface. The built-in `core` namespace is also separate from `std`. Consult [built-in declarations](built-ins.md) when a task concerns protected representations or built-in operations rather than ordinary library APIs.

Internal allocation, owned-text, and character helpers are Bray declarations under `std.runtime`. Public code uses their owning `std.memory`, `std.string`, and `std.character` surfaces.

[io-platform]: https://github.com/lejmer/bray/blob/develop/docs/language/io-and-platform-services.md

**Remember:** Start with the module group that owns the operation and read its linked specification. A declaration's `std` spelling does not imply compiler recognition.
