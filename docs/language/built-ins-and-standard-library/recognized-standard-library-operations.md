# Recognized standard-library operations

The standard library can provide operations whose contracts are language-defined.

The exact recognized identities are listed by the [conformance catalog](conformance-catalog.md).

`std.convert<Target, Source>(source)` is an ordinary standard-library facade over `CheckedConvertTo<Target>` and is not
recognized.

The recognized numeric-policy operations are `std.numeric.round_to`, `std.numeric.truncate_to`,
`std.numeric.saturate_to`, `std.numeric.wrap_to`, the [integer arithmetic policies](#integer-arithmetic-policies), and
the [integer bit operations](#integer-bit-operations).

`std.numeric.truncate_to` exposes `const`. Integer-to-integer truncation retains the low target bits under the integer
truncation policy. Real-to-integer truncation discards the fractional part toward zero. Its ordinary requirement accepts
exactly finite inputs whose truncated result is representable in the target integer type. This includes negative
fractions that truncate to unsigned zero and fractions that truncate to the minimum signed integer. A call must
establish this requirement, so NaN, infinity and other out-of-domain inputs never reach the conversion.

Conversions targeting a real type require a lossless source-to-target type conversion. Precision-losing real conversions
belong to an explicitly named rounding policy. Boolean, character, complex and aggregate types do not participate.
`std.numeric.supports_truncation<Target, Source>()` reports the supported type domain, and
`std.numeric.in_truncation_domain<Target, Source>(source)` observes the value domain for a supported pair.

Ordinary calls, callable values, constant evaluation and imported contracts use the same domains. Predicate calls must
establish the selected input requirements. The `const` modifier does not itself confer totality.

`std.numeric.round_to` accepts the recognized `std.numeric.RoundingRule` union.

The public string API consists of `string.length()`, `string.is_empty()`, `string.get(index)`, `string.slice(start,
end)`, `string.characters()`, `string.as_bytes()`, and `string.from_utf8(bytes)`. These are ordinary standard-library
implementations over the built-in `string` type. String equality and ordering are
[built-in implementations](built-in-trait-implementations.md#built-in-implementations).

Their exact implementation and member identities are recognized, together with the internal primitive declarations that
implement scalar counting, emptiness, scalar access and slicing, UTF-8 byte observation, and validated UTF-8 decoding. A
public member is never replaced because of its spelling. The member's ordinary Bray body selects the recognized internal
primitive.

The public character API consists of `char.code_point()`, `char.from_code_point(value)`, `char.encode_utf8()`,
`char.is_alphabetic()`, `char.is_numeric()`, and `char.is_whitespace()`. `std.character.Utf8Encoding.as_slice()` returns
a slice of the initialized encoded bytes. Their exact standard-library identities and internal character primitives are
recognized in the same way.

The recognized raw-memory operations, layout declarations, allocation owner, and raw-buffer declarations are the exact
`std.memory` declarations listed by the conformance catalog.

The recognized callback-context operation is `std.ffi.callback_state<State>(context)`. It can reconstruct a state borrow
only for the live context parameter of an exported ABI callback entry and never synthesizes a callable capture.

Device-memory helpers are not recognized.

These operations are not syntax.

They are ordinary declarations with ordinary name resolution.

If the relevant standard-library declaration is not visible, the call is rejected by ordinary name resolution.

If a visible declaration is not the recognized standard-library declaration, it is checked as an ordinary call to that
declaration.

## Integer arithmetic policies

These operations give integer arithmetic a result where the operators have an
[asserted requirement](../expressions/unary-and-binary-expressions.md#integer-arithmetic). Each takes two operands of
the same type `T`, has [`with(integer<T>())`](../contracts-and-trust/static-constraints.md#integer-types), and is `pure`
and `total`.

- `wrapping_add(left, right)`, `wrapping_subtract(left, right)`, and `wrapping_multiply(left, right)` return the exact
  result reduced modulo two to the power of the bit width of `T`, read in the two's complement range of `T`.
- `saturating_add(left, right)`, `saturating_subtract(left, right)`, and `saturating_multiply(left, right)` return the
  exact result when it fits, and otherwise the minimum or maximum value of `T` that is nearest to it.
- `checked_add(left, right)`, `checked_subtract(left, right)`, `checked_multiply(left, right)`,
  `checked_divide(left, right)`, `checked_remainder(left, right)`, `checked_shift_left(left, right)`, and
  `checked_shift_right(left, right)` return a `T?`. It holds the operator's result when the operator's requirement
  holds, and is absent otherwise.

## Integer bit operations

These operations work on the two's complement bits of an integer type `T`. Each has
[`with(integer<T>())`](../contracts-and-trust/static-constraints.md#integer-types), returns a `T`, and is `const`, `pure`
and `total`.

- `count_ones(value)` returns how many bits are set.
- `count_leading_zeros(value)` and `count_trailing_zeros(value)` return how many zero bits come before the most
  significant set bit and after the least significant one. Both return the bit width for zero.
- `rotate_left(value, count)` and `rotate_right(value, count)` move the bits toward the most and the least significant
  end. A bit that leaves at one end enters at the other. `count` has the type `T` and counts modulo the bit width, so a
  left rotation by -1 is a right rotation by one.
- `reverse_bytes(value)` returns the bytes in the opposite order.

## Navigation

- [Language index](../index.md)
- [Built-in and standard library index](../built-ins-and-standard-library.md)
- Previous: [Standard-library recognition](standard-library-recognition.md)
- Next: [Availability summary](availability-summary.md)
