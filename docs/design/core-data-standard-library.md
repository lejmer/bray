# Core data standard library

Core data modules provide ordinary Bray abstractions for text, bytes, iteration, collections, formatting, hashing,
ordering, and numeric utilities. They reuse language-owned types and traits. Widespread use alone does not make a
library declaration compiler-known.

## Modules and dependencies

| Module                          | Responsibility                                                            |
|---------------------------------|---------------------------------------------------------------------------|
| `core.string`, `core.character` | Text observation, conversion, and Unicode operations                      |
| `core.bytes`                    | Byte storage, search, and encoding support                                |
| `core.format`                   | Typed formatting requests and sinks                                       |
| `core.numeric`                  | Number limits, conversions, integer arithmetic and numbers read from text |
| `core.order`                    | Picking a value by its order                                              |
| `core.simd`                     | Operations on several numbers at once                                     |
| `std.iteration`                 | Lazy adapters and traversal algorithms                                    |
| `std.collection`                | Owning containers and their borrowed views                                |
| `std.hash`, `std.order`         | Hashing and ordering policies and algorithms                              |

Compiler-known contracts and `core.memory` support bytes, text, and traversal. Hashing and ordering support collections.
Formatting consumes these lower-level abstractions, and I/O and other service libraries adapt them. Shared contracts
belong with their lowest semantic owner rather than being hidden behind module cycles or broad re-exports.

## Ownership and representation

Owning containers expose allocation and movement through their APIs. Borrowed views use existing structural forms when
those forms already express the invariant, such as `&string` and slices. A wrapper needs a stronger contract than a new
name. Views retain their source dependency, while transformations that allocate or transfer ownership say so.
Fixed byte data uses ordinary fixed `u8` arrays. The `bytes` spelling and byte string literals introduce no separate
storage or runtime type.

Safe buffers and collections build on trusted memory operations with an initialized-storage invariant. Length and
capacity remain distinct. Growth and element movement respect ordinary lifecycle rules, and consuming iteration owns
cleanup of elements it has not produced. Bulk byte transfer uses the recognized memory operation instead of duplicating
it as library loops.

Collections have focused representations. Contiguous sequences favor indexed traversal, deques support both ends, hash
tables use probing and deletion that preserves probe reachability, and ordered maps and sets share balanced-tree
machinery. Stack and queue adapters reuse sequence storage. Sets store their values directly rather than fabricating map
payloads. Collections whose elements don't form a prefix keep them in a slot buffer. The metadata that finds an element
is also the only record that it exists, so a slot has the size of its element. These choices support each family's
operation costs without exposing private layout as a caller contract.

## Text and portability

`string` keeps its language-owned UTF-8 identity. Text operations distinguish scalar positions from byte offsets, and
basic comparison does not hide locale collation or normalization. Malformed external bytes cross a typed validation
boundary. Unicode classification uses pinned data packaged with the standard library, with version, source digests, and
generator provenance participating in artifact identity.

Portable operations have target-independent results. Target-width behavior is explicit in types and target properties.
Host locale, native endianness, and private handle representation do not become hidden inputs to core data operations.

## Reusable algorithms

Iterator adapters own their cursors and callables, retain borrowed dependencies, and evaluate lazily. Algorithms request
additional capabilities when they need multiple passes, random access, or finite traversal. They do not infer those
properties from the basic iterator contract. Default trait methods supply common traversal behavior across
implementations.

Formatting separates typed value formatting, policy options, and the destination sink. Streaming to a sink avoids an
intermediate allocation for every value. I/O provides sink adapters, while compiler diagnostics keep their separate
message-catalog system. A template literal keeps its fixed text and its values apart until a receiver takes them, so a
destination such as a database query can treat values differently from text. Formatting preserves the order promised by
the value's own contract.

Hashing separates semantic contributions from the selected algorithm. Equality and hashing use compatible policies. Hash
collections protect themselves with random hashing unless a program explicitly chooses reproducible hashing, and
unspecified hash iteration order cannot determine reproducible output. Ordering algorithms similarly distinguish stable
and unstable policies and share comparison contracts across containers.

Numeric utilities build on the language's exact types and conversion rules. Typed bounds and default checked-arithmetic
methods share behavior across integer implementations. Policy-bearing operations expose rounding, saturation, or
wrapping explicitly rather than weakening the language's ordinary arithmetic.

## Vectors

`Simd` and `SimdMask` are ordinary structures around an array, and their operators and methods are written in Bray. The
compiler knows a small set of internal functions on the elements of arrays, not the types. So layout, passing, storage
and package interfaces need no rules for vectors, and packages built for different CPUs agree on them. Code generation
loads an array into a vector register for each operation, and LLVM removes the memory between two operations. Bray
functions pass and return any array of numbers in one vector register if it has the size of the registers that every
supported CPU has. Two general registers would split a vector, even after LLVM inlines the function.

Constant evaluation and code generation define each operation on elements independently of the target. LLVM splits a
vector that is larger than the registers.

Vectors of integers have no `/` or `%`, because no supported CPU divides several integers at once and an operator that
is slower than a loop would mislead.

## Related documents

- [Standard-library design](standard-library.md)
- [Core data behavior](../language/core-data-standard-library.md)
- [Memory and allocation](../language/targets-layout-abi-and-raw-memory/memory-helpers.md)
