# Core data standard library

Core data APIs are ordinary declarations in `std`. They reuse the language's text, numeric, iteration, comparison, and
memory contracts. This chapter collects caller-visible behavior that is specific to these library operations.

## Text and characters

Text positions count Unicode scalars unless an operation explicitly accepts UTF-8 byte offsets. `string.get` returns its
`default`, or `none` without one, outside the scalar sequence. `as_bytes` returns a dependent view, while `from_utf8`
validates external bytes and returns an owning string or a `Utf8Error`. The `offset()` of the error is the index of the
first byte that doesn't begin a complete, valid character. All bytes before it are valid text.

A `core.string.TextSlice` is a view of a part of a text and holds whole scalars. It depends on that text and copies
nothing. `to_string` returns a string of its own with the same scalars. A text slice has every method that this
section describes for a string. `==` compares the scalars of a text slice on the left with those of a string or a text
slice on the right.

`slice` views a half-open range of scalars and panics for reversed or out-of-bounds ranges. `trim`, `trim_start` and
`trim_end` view the text without the scalars at its ends for which `char.is_whitespace` returns `true`.

The other functions look for a part, which is a `string`, a `TextSlice` or a `char`. `find` returns the position of the
first scalar of the first match, or `none`. An empty part matches at the start. `contains`, `starts_with` and
`ends_with` report whether the text has the part at any place, at its start or at its end. `split` goes through the
parts between the separators, so a text with `n` separators has `n + 1` parts and two neighboring separators have an
empty part between them. `split_first` returns the parts before and after the first separator, or `none` without one.
`replace_all` returns a string with every match replaced. `split`, `split_first` and `replace_all` go through the matches
from the start, let no two of them overlap, and panic for an empty part. `lines` goes through the lines. `\n` and
`\r\n` end a line and don't belong to it. A text that ends with one of them has no empty line behind it.

`to_lowercase` and `to_uppercase` return a string with every scalar in lower or upper case. They use the full case
conversion of the Unicode Standard and leave out the rules for single languages. The result can have more scalars than
the text, because `ß` becomes `SS`. A capital sigma becomes `ς` at the end of a word and `σ` everywhere else.
`char.is_lowercase` and `char.is_uppercase` report whether a scalar has the Unicode property `Lowercase` or
`Uppercase`. Most scalars have neither.

Scalar cursors preserve scalar order and remain exhausted after returning `none`. Byte traversal uses the ordinary byte
slice contract. Basic equality and ordering do not implicitly normalize text or apply locale-sensitive collation.

Example: in a body whose module declares `using core.string`, these calls are accepted:

```bray
let text: string = "é";
let scalars = text.length();
let bytes = text.as_bytes().length();
```

`scalars` is one and `bytes` is two. The string contains one Unicode scalar encoded as two UTF-8 bytes.
The byte view retains its dependency on `text` under the
[string contract](expressions/literal-expressions.md#string-literals) and ordinary borrow rules.

Character conversion rejects values outside the Unicode scalar domain. UTF-8 encoding produces exactly one scalar's
encoding. Character classification and case conversion use Unicode 18.0.0 data selected with the standard-library artifact
and are independent of host locale. Normalization has a separate policy contract.

## Bytes and sequences

The constructor without a name of each type in `std.collection` that owns its elements creates an empty value. It
allocates nothing, can't fail and can run at compile time, so a static can hold an empty collection. `with_capacity`
also reserves memory for the given number of elements.

`std.collection.List<u8>` owns a sequence of bytes. It implements `core.format.Sink`, so formatted values can be written
to its end.

An operation that reserves memory for a collection panics when the allocation fails, and also when it asks for more
elements than any allocation can hold.

`reserve` provides capacity for the current length plus the requested additional amount without changing contents.
`reserve_exact` requests only the required capacity. `resize` keeps the elements at the start of a list. It truncates a
list that is longer than the new length, and appends copies of the given value to a shorter one. `append` also takes one
value and a `count`, and appends that many copies of it. Truncating to a length no smaller than the current length
changes nothing. Mutation and reallocation require the ordinary exclusive access, so a live view that overlaps the
storage of a list cannot be used as its append source under [borrow rules](ownership-and-borrowing/borrow-rules.md).

Every slice of bytes has `find`, `contains`, `starts_with`, `ends_with`, `split`, `split_first` and `lines` too. The
part is a `u8` or a slice of bytes, and positions count bytes. The other rules are the ones for
[texts](#text-and-characters). The trait `core.bytes.ByteSearch` holds these functions.

Every slice has the functions of a list that keep its length, through the trait `std.collection.SliceElements`. `first`,
`last`, `get`, `first_mut`, `last_mut` and `get_mut` return `none` for an element that doesn't exist. `get` takes no
default. `replace` and `swap` panic when an index is out of range. `reverse` turns the order of the elements around, and
`is_empty` says whether there are none.

Every collection is created with `from` and extended with `append`. Both take each value that a `for` loop can go
through and whose cursor implements [`FiniteIterator`](types/implementations.md#finite-iteration). They keep the values
that the source gives, and copy the elements of a source that gives borrows. When the cursor knows how many elements are
left, a collection with a capacity first reserves room for all of them.

`std.collection.List<T>` and `Deque<T>` keep the order of their elements. `first`, `last` and `get` borrow an element
and return `none` when it doesn't exist. `get` takes a `default` that it returns instead of `none`. `first_mut`,
`last_mut` and `get_mut` borrow an element for changes. `push` and `pop` work at the end, `push_first` and `pop_first` at
the start of a deque. A `pop` of an empty collection returns `none`.

The `insert`, `replace`, `remove`, `take` and `swap` of a list or a deque take indexes and panic when one is out of range.
`insert` accepts each index up to the length. `replace` and `take` return the element that was there before. `insert`,
`remove` and `take` keep the order of the other elements. A list moves the elements after the index, and a deque moves
the elements on the side that has fewer of them. Truncation drops the removed elements from the last to the first.
Shared, mutable and consuming iteration give borrows, mutable borrows and owned values in order. A consuming cursor drops
the elements that it hasn't given before it releases the storage.

A `Deque<T>` keeps its order when the elements wrap around the end of its storage. Access by index takes constant time.
`Stack<T>` wraps a list and gives the value that was added last. `Queue<T>` wraps a deque and gives the value that was
added first. Both are iterated in the order in which `pop` and `pop_first` return their values. `into_list` and
`into_deque` return the wrapped collection.

Two collections of the same type are equal when they have equal elements at the same positions. `<` compares the
elements by position, and the first pair that differs decides. When one collection runs out first, it is the smaller
one. The capacity and the place of the elements in memory don't matter.

When a sequence collection ends or is cleared, it ends its remaining elements from the last one to the first one. A
stack ends them from top to bottom.

## Iteration

Adapters retain their source cursor, callable, and borrowed dependencies. They advance lazily. `take` yields at most its
count, `skip` consumes at most its count before yielding the remainder, and `enumerate` preserves order with zero-based
`usize` indexes. Adapters remain exhausted after their sources are exhausted.

`skip` and `nth` pass the elements that they leave out with the
[`advance`](types/implementations.md#iteration-traits) of their source. Over a range and over the borrowed elements of an
array, a slice or a list, that takes constant time.

Selection, search, and predicate operations such as `first`, `nth`, `find`, `any`, and `all` consume a cursor without
allocation and stop when their result is known. Operations requiring complete traversal require a contract establishing
finiteness. The basic iterator contract alone does not promise random access, repeated traversal, or a finite sequence.

## Maps and sets

`get` and `get_mut` borrow the value of a key and return `none` when the key doesn't exist. `get` takes a `default` that
it returns instead of `none`. `get_or_insert` stores a value for a missing key and borrows the value of the key for
changes. `insert` and `remove` return nothing. `replace` and `take` do the same and return the value that was stored
before, or `none`. The `take_entry` of a map also returns the key. `replace` keeps the key that a map already holds.

A map is iterated as tuples of a key and its value, both borrowed. Mutable iteration borrows only the values for
changes. `from` and `append` accept the same tuples, and the last value of a repeated key stays.

Hash collections require equal keys to produce the same hash under the selected hashing policy. Hash collisions do not
establish equality. These collections provide expected constant-time lookup under healthy load. Borrowed lookup does not
allocate or copy the queried value. Stored keys cannot be mutated through collection access. Hash iteration order is
unspecified.

A hash collection mixes a random secret into the hashes of its keys. The secret differs between collections and between
runs, and the program can't read it. Whoever chooses the keys can't choose many with equal hashes, so they can't make
the collection slow. The first insertion panics when the system has no random bytes. `reproducible` creates an empty
collection without a secret, which hashes with `std.hash.StableHasher`. The same operations then give the same order in
every run of a program. Only keys that the program trusts belong in it.

Ordered collections require a consistent, transitive total key ordering. They iterate in ascending order unless reverse
traversal is explicit. Range bounds distinguish inclusion and exclusion. Lookup, insertion, and removal are logarithmic,
including for already sorted input. `first` and `last` borrow the entry with the smallest or the largest key, and
`pop_first` and `pop` remove it. They return `none` for an empty collection.

Two hash collections are equal when they have the same keys, and maps also need an equal value for each key. A hash
collection has no order, so it supports neither `<` nor hashing. Two ordered collections compare their elements or
entries in the order of their keys, as sequences do. An entry compares its key first, then its value.

## Hashing and ordering

Equal values under the selected equality policy must contribute equal hashes under its matching hashing policy. A hash
is not an identity or serialization unless a named stable algorithm supplies that contract.

`std.hash.StableHasher` starts at `14695981039346656037`. For each contributed `u128` component, its mathematical update
is `((state + component) * 1099511628211) mod 170141183460469231731687303715884105727`. This uses modular arithmetic
without intermediate machine overflow. Compound values contribute semantic components in their documented order. Equal
contributions produce equal hashes across processes and targets. Changing this algorithm requires a separately named
API.

An integer that isn't negative contributes itself. A negative integer `n` contributes `2 ** 128 - 2 + n`, which is
congruent to `n` for this modulus. Equal integers of different types contribute the same component.

A struct, a union or a tuple that gets `Hashable`
[from its parts](declarations/directives.md#traits-from-the-parts-of-a-type) contributes each part in order. A union
contributes the [index of its variant](types/union-types.md#variant-index-and-name) before its parts. A borrow and a box contribute the value behind them.

A string contributes its UTF-8 bytes in blocks of 15. Each component holds the bytes of one block, with the first byte
in the lowest eight bits. The number of bytes in the block follows from bit 120 on, or from bit 56 on in a block of
fewer than eight bytes. The last block always has fewer than 15 bytes. It is empty when the byte length is a multiple of
15.

A slice, a sequence collection or an ordered collection contributes its length and then its elements in order. An entry
of a map contributes its key and then its value. Arrays and tuples contribute only their elements, because their type
gives their number. A nullable value contributes `true` and then its value, or only `false` for `none`. An `Ordering`
contributes `0` for `Less`, `1` for `Equal` and `2` for `Greater`.

Every type that implements `Comparable` for itself has these functions of `core.order`:

| Function | Result |
| --- | --- |
| `min(other)` | the smaller value, or the receiver when both are equal |
| `max(other)` | the larger value, or the receiver when both are equal |
| `clamp(min = ..., max = ...)` | the receiver, or the nearest limit when it lies outside of them |

They consume their receiver and their arguments, so a copyable value stays usable. `clamp` has the asserted requirement
`min <= max`. A value such as NaN has no order, not even with itself. Between such a value and another one, `min` and
`max` return the one without an order, and `clamp` returns such a receiver unchanged.

Stable and unstable sorting are distinct policies. Comparisons must use one consistent ordering with transitive results.
Reversing a comparison must reverse `Less` and `Greater` and preserve `Equal`. Algorithms do not repair inconsistent
callbacks. Formatting or tests cannot assume stable order for an unordered container.

## Explicit copies

`std.clone.Cloneable` has the method `clone()`, which returns an equal value that is independent of the original. Every
type with a [copy contract](types/copy-contracts.md) has an implementation, and `clone()` copies such a value. The
implementation for these types needs no `using`.

A struct or a union whose parts can be cloned takes the implementation from them with `@parts(std.clone.Cloneable)`. The
copy has a clone of each part, internal fields included. A copyable type already has `clone()`, so it can't ask for it
too. A box can be cloned when its value can. A tuple has `clone()` only when it is copyable.

The collections in `std.collection` have an implementation when their elements do. The copy holds a clone of each
element. A cloned hash collection gives its elements in the same order as the original. `std.path.Path`,
`std.path.NativeText` and the owned C strings can be cloned too.

```bray
using std.collection;

func with_total(pos prices: &std.collection.List<u64>, pos total: u64) -> std.collection.List<u64>
{
    let mut result: std.collection.List<u64> = prices.clone();

    result.push(total);

    return result;
}
```

## Formatting and numeric policy

Formatting options retain typed radix, precision, width, alignment, sign, and escaping choices. Ordinary construction
uses defaults, and named options override them. Omitted precision differs from an explicit zero. Formatting streams to a
sink, while convenience operations returning a string make allocation explicit. Equal values and options produce equal
output when the value's ordering contract is defined.

A [template literal](expressions/literal-expressions.md#template-literals) makes a `string` of any printable value, as in
`f"{value}".to_string()`.

A `Result` is written like the variant that it is, such as `Ok(3)`, and a `Range` like its literal, such as `0..3`. The
values in them follow the same options as the elements of a sequence.

The width of a text or a character is its number of Unicode scalar values. A quoted text or character is written like a
literal. In place of the quote, the backslash, a control character, a line separator or a mark for the reading direction
stands its escape, so text of unknown origin can't change how the output around it appears.

### Templates

A [template literal](expressions/literal-expressions.md#template-literals) makes a `core.format.Template`. A template
formats like other printable values, so every function that prints a value takes one. Its text is written as it is, and
each value with its own options. The options for the whole template have no effect.

```bray
using std.io;

std.io.print_line(f"{name}: {price: precision = 2}");
```

`Template.to_string` returns the text. `Template.send` passes the parts to a `TemplateReceiver`. It calls `text` for
each piece of fixed text that isn't empty and `value` for each value, in the order of the literal, and stops at the
first failure.

Every `Sink` is a `TemplateReceiver` and writes the values as text. A type for which text and values must stay apart
implements `TemplateReceiver` itself, and `Receives<Value>` for each type of value that it takes. It then never
takes a value for a part of the fixed text:

```bray
struct Query
{
    mut text: string;
    mut values: List<string>;
}

impl Query(core.format.TemplateReceiver)
{
    type Failure = never;

    mut func text(pos text: &string) -> Result<unit, never>
    {
        self.text = f"{self.text}{text}".to_string();

        return Ok(unit);
    }
}

impl Query(core.format.Receives<string>)
{
    mut func value(pos value: &string) -> Result<unit, never>
    {
        self.text = f"{self.text}?".to_string();
        self.values.push(value.*);

        return Ok(unit);
    }
}
```

A template with a value of any other type is an error where it is sent to this type. A receiver gets a borrowed value
itself, not the borrow. A type that takes several types of values names its implementations of `Receives` and lists them
in an [overload](types/implementations.md#trait-implementation-overload-families).

### Values with parts

A slice, an array or a sequence collection formats as its elements in square brackets, such as `[1, 2]`. A set uses
curly braces, such as `{1, 2}`, and a map gives each entry as `key: value`, such as `{1: 5, 2: 7}`. A tuple uses
parentheses, such as `(1, 2)`, or `(1,)` for one element. A comma and a space separate the parts.

A struct or a union can take `Format` from its parts with `@parts(core.format.Format)`:

```bray
@parts(core.format.Format)
struct Version
{
    major: u32;
    minor: u32;
}

@parts(core.format.Format)
union Shape
{
    Empty;
    Circle(pos radius: u32);
    Box(width: u32, height: u32);
}
```

A struct is written as its name and its fields, such as `Version(major = 1, minor = 2)`. A union is written as the name
of its variant and the payload, such as `Circle(3)` or `Box(width = 1, height = 2)`. A variant without a payload and a
struct without fields are only a name, which follows the options as a text does.

Internal fields are written too. A type that has to keep a field out of texts, such as a password, needs an
implementation by hand.

The options apply to each part, not to the whole text. With width three, the list `[1, 2]` formats as `[  1,   2]`. A
text within such a value is always quoted, so that a comma in the text can't be taken for the end of a part.

A nullable value formats as its content, or as `none`. The options apply to both, and a text isn't quoted for being
nullable.

### Real and complex values

The standard `Format` implementations cover `r32`, `r64`, `c64`, and `c128`, and the corresponding `r16`, `r128`, `c32`,
and `c256` forms when the selected target provides them. Formatting is independent of locale and native endianness.

For a finite real value in decimal radix, omitted precision selects the shortest significant decimal that rounds back
to that value in its real type. Among equally short candidates, choose the nearest, with ties to an even last digit.
Use the shorter of ordinary decimal and scientific notation, preferring ordinary notation when their lengths match.
Scientific notation uses lowercase `e`, omits a positive exponent sign and leading exponent zeroes, and omits a decimal
point when there is only one significant digit. Thus `1.25` formats as `1.25`, while `1000.0` formats as `1e3`.

Explicit decimal precision counts digits after the decimal point and uses fixed notation. Round the exact binary value
to that precision, with ties to even, and retain the requested trailing zeroes. Explicit zero precision produces an
integer without a decimal point. For example, the `r64` value `2.675` formats with precision two as `2.67`, because that
binary value is slightly below the decimal midpoint.

Binary, octal, and hexadecimal radix select normalized binary-exponent notation with `0b`, `0o`, or `0x` prefixes and a
`p` exponent. A nonzero finite significand lies in `[1, 2)`. Omitted precision retains its exact fraction and removes
trailing zeroes. Explicit precision counts fractional digits in the selected radix and rounds with ties to even.
Hexadecimal uppercase uses `0X`, uppercase digits and `P`. Exponents omit a positive sign and leading zeroes. For
example, hexadecimal `1.5` formats as `0x1.8p0`.

Zero has significand and exponent zero. Preserve the sign of zero, including after rounding.

Infinities format as `inf` and NaNs as `nan`, preserving their sign but omitting NaN payloads and the signaling
distinction. Hexadecimal uppercase selects `INF` and `NAN`. Precision does not add fractional digits to these special
values. The selected sign policy applies to every real value.

Complex values format as `real+imaginaryi` or `real-imaginaryi`. Each component uses the same real formatting rules,
radix and precision. The sign policy applies to the real component, and the imaginary component always has its own
`+` or `-` separator, including for signed zero and special values. Width and alignment apply to the entire complex
output, with no component padding. For example, `1.25 - 2.5i` with precision two formats as `1.25-2.50i`.

Real and complex formatting use the sink-generic protocol with bounded local conversion storage. A fixed destination
performs no heap allocation. Precision and width beyond the significant digits produce bulk repeated writes, and sink
failures retain their original type and partial-output behavior.

### Numeric operations

Numeric utilities preserve their stated operand and result types. Target-sized integers use the selected target width,
and parsing is locale-independent. Checked arithmetic reports failure rather than silently applying another rounding,
wrapping, or saturation policy. Those policies require explicit operations.

Signed integers and reals have `abs()`, which returns the value without its sign. The smallest value of a signed integer
type has no positive counterpart, so `abs()` has the same asserted requirement as the prefix operator `-`.

Reals also have these functions:

| Function | Result |
| --- | --- |
| `sqrt()` | the square root, or NaN for a negative number |
| `floor()` | the nearest whole number that is not larger |
| `ceil()` | the nearest whole number that is not smaller |
| `trunc()` | the number without its fraction |
| `round()` | the nearest whole number, where a half gives the even neighbor |

The result of each has the type of the number. `round(rule = ...)` selects another
[rounding rule](built-ins-and-standard-library/recognized-standard-library-operations.md), as for `round_to`. Whole
numbers, infinities and NaN stay as they are, and a result of zero keeps the sign of the number.

## Vectors

`core.simd.Simd<T, N>` holds `N` elements of one type and works on all of them at once. `core.simd.SimdMask<N>` holds
one `bool` for each element of a comparison.

```bray
let tags = core.simd.Simd<u8, 16>.load(bytes);
let found = tags.equal_elements(core.simd.Simd<u8, 16>.splat(wanted));

if found.any()
{
    return found.bits().count_trailing_zeros();
}
```

`T` satisfies [`vector_element<T>()`](contracts-and-trust/static-constraints.md#vector-elements), so it is an integer
type of 8 to 64 bits, `r32` or `r64`. `N` is 2, 4, 8, 16, 32 or 64. Both types are copyable. A vector has the layout of
the array `[T; N]`, and a mask has the layout of `[bool; N]`. The layout doesn't depend on the selected CPU, so packages
that were built for different CPUs can pass vectors to each other.

A vector is therefore aligned like `T`. The vector types of C, such as `__m128i` on x86, need a stricter alignment, so a
foreign declaration can't use `Simd` in their place.

Every vector is available on every target. An operation gives the same result on every target, for every CPU and in
constant evaluation. Each element gets the result that the operation gives for one value, so the bits of a NaN are as
open as they are there. An operation that is an error in a constant for one value, such as a division by zero, is an
error there for a vector too. A constant expression can't use `value[index]`, but it can index the result of
`value.to_array()`. A CPU without an instruction for an operation takes several steps for it.

An [asserted requirement](contracts-and-trust/preconditions-and-postconditions.md#asserted-conditions) of a vector
operation covers all elements. A false one panics.

### Creating and reading vectors

| Form | Result |
| --- | --- |
| `Simd<T, N>(array)` | The elements of a `[T; N]` in order. |
| `Simd<T, N>.splat(value)` | `value` in every element. |
| `Simd<T, N>.load(slice)` | The first `N` elements of a `&[T]`. The slice must have that many. |
| `Simd<T, N>.load_or(slice, fill = value)` | The elements of the slice, up to `N`, and `value` in the others. |
| `value.store(slice)` | Writes the elements to the start of a `&mut [T]`, which must have at least `N` elements. |
| `value.to_array()` | The elements as a `[T; N]`. |
| `value[index]` | One element. `index` must be less than `N`. |
| `value.with_element(element, index = i)` | The vector with element `i` replaced. `i` must be less than `N`. |

No operation accesses storage outside its slice. A slice needs no alignment beyond that of `T`.

### Vector arithmetic

| Operator | Elements | Right operand |
| --- | --- | --- |
| `+`, `-`, `*` | all | the same vector type |
| `/` | real | the same vector type |
| `&`, `\|`, `^` | integer | the same vector type |
| `<<`, `>>` | integer | one `T` that shifts every element |
| prefix `-` | signed integer, real | |
| prefix `~` | integer | |

Each element has the result and the asserted requirement of the operator for one value. `add_fits`, `subtract_fits`,
`multiply_fits`, `negate_fits` and `shift_fits` tell whether the requirement holds. Vectors of integers also have the
methods `wrapping_add`, `wrapping_subtract`, `wrapping_multiply`, `saturating_add`, `saturating_subtract` and
`saturating_multiply`. They work on each pair of elements as the [integer arithmetic
policies](built-ins-and-standard-library/recognized-standard-library-operations.md#integer-arithmetic-policies) of
an integer do.

`min_elements(other)` and `max_elements(other)` return the smaller and the larger integer of each pair.

`sum()` adds all elements. It adds the upper half of the vector to the lower half and repeats this until one element is
left. For real elements this order determines the rounding. For integers, the result of every addition must fit, which
`sum_fits()` tests. `wrapping_sum()` wraps instead. `min()` and `max()` return the smallest and the largest integer
of a vector.

### Comparing vectors

`==` compares two vectors as a whole and returns one `bool`, as it does for arrays. Vectors have no order. A vector or
a mask is written like the array of its elements, such as `[1, 2, 3, 4]`.

`equal_elements(other)`, `less_elements(other)` and `less_or_equal_elements(other)` compare the elements at the same
positions and return a mask. A comparison with a NaN is false.

| Mask operation | Result |
| --- | --- |
| `mask.any()` | Whether at least one element is true. |
| `mask.all()` | Whether every element is true. |
| `mask.bits()` | A `u64` whose bit `i` is set when element `i` is true. |
| `mask.select(when_true = first, when_false = second)` | A vector with each element taken from `first` or `second`. |

Masks can be created from an array or with `splat`, and support `&`, `|`, `^`, `~` and `==`.

### Moving elements

`value.rearrange(positions)` takes a `[u8; N]`. Element `i` of the result is the element at `positions[i]`. Every
position must be less than `N`, which `Simd<T, N>.positions_fit(positions)` tests. The positions can be known only at
run time. With `positions.to_array()` they come from a second vector.

`first.interleave_low(second)` and `first.interleave_high(second)` alternate the elements of the lower or upper halves,
starting with an element of `first`.

### Changing the element type

`value as Simd<U, N>` is available when `T` has a [built-in plain conversion](expressions/conversion-expressions.md) to
`U`, and converts each element that way. `value.truncate_to<U>()` converts each element as `truncate_to` of a number
does. Every element must belong to its input domain, which `in_truncation_domain<U>()` tests.

`value.reinterpret<U, M>()` reads the bytes of a vector as elements of another type. Both vectors have the same size.
The bytes are in little-endian order on every target. Sixteen `u8` become two `u64`, and the first `u8` is the least
significant byte of the first `u64`.

### Speed of vectors

A vector is fastest when the selected CPU has registers of its size. Every supported CPU has registers of 16 bytes. On
x86, registers of 32 bytes need `x86-64-v3` and registers of 64 bytes need `x86-64-v4`.

Moving bytes to positions that are known only at run time takes many steps on the oldest x86 CPU and one from
`x86-64-v2` on. Turning a mask into bits takes one step on x86 and several on Arm, so a search should ask `any()` first.

## Test helpers

`std.testing` provides consuming state-selection helpers for results, nullable values, and run results. `assert_ok`,
`assert_error`, `assert_present`, `assert_completed`, and `assert_panicked` return the expected payload and fail the
test when the state differs. The failure of `assert_ok` shows the error, so the error type has to be printable.
`assert_absent` and `assert_cancelled` require their payload-free state. `assert_not_completed` accepts either panic or
cancellation.

`assert_equal` borrows two values of a type that can be compared and printed. When they differ, it fails the test and
shows both. A text is shown in quotes.

`std.testing.fail` evaluates its borrowed message once and ends the current test with an explicit failure at the call
source. It requires no I/O capability and writes no stream output. Outside a test root, it panics with the owned failure
payload and never returns. Ordinary `assert` remains the primary assertion expression. Reporting does not reevaluate its
operands.

## Related chapters

- [Language index](index.md)
- [Built-in declarations](built-ins-and-standard-library.md)
- [Memory and allocation](targets-layout-abi-and-raw-memory/memory-helpers.md)
- [I/O and platform services](io-and-platform-services.md)
