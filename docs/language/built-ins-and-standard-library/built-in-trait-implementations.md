# Built-in trait implementations

Built-in traits can be implemented by ordinary packages when the trait contract permits it.

An implementation of a built-in trait is still an ordinary implementation declaration.

It participates in a coherence domain only when it is declared in that domain or explicitly imported into it according
to implementation coherence rules.

A package dependency does not silently activate dependency implementations for built-in traits.

The trait identity and member contracts are language-defined. Implementations are never inferred from names, structure,
or similar-looking members.

Implementations of built-in traits obey ordinary implementation visibility, coherence, overload-family, import,
ownership, borrowing, contract, and target availability rules.

## Built-in implementations

Bray provides the implementations in this section as built-in behavior. They participate in every coherence domain
without a `using` declaration. A source implementation therefore can't have the exact coherence key of one of them.
Each belongs to the [implementation overload family](../types/implementations.md#trait-implementation-overload-families)
of its subject and trait, and a source implementation for the same subject and trait with another trait application
joins that family through an overload declaration.

### Scalar types and strings

For each target-available integer type `T`, `T(Equatable<T>)` compares values, and `T(Comparable<T>)` orders them by
size.

`bool(Equatable<bool>)` and `bool(Comparable<bool>)` order `false` before `true`.

`char(Equatable<char>)` and `char(Comparable<char>)` compare code points.

`string(Equatable<string>)` holds when both strings contain the same characters in the same order.
`string(Comparable<string>)` compares characters by code point from the start. The first pair that differs decides. When
one string is a prefix of the other, the shorter string comes first.

For each target-available real type `T`, `T(Equatable<T>)` uses IEEE equality. Positive and negative zero are equal,
and NaN is unequal to every value, itself included. `T(Comparable<T>)` uses IEEE ordering. Its `compare` returns
`Ordering?`, with no value when either operand is NaN, so real types don't meet `TotalOrder`.

For each target-available complex type `T`, `T(Equatable<T>)` holds when both components are equal under IEEE equality.
Complex types have no `Comparable` implementation.

The `compare` of every other `Comparable` implementation for scalar types and strings returns `Ordering`, so these
types meet `TotalOrder`. These `Equatable` and `Comparable` implementations promise `pure` and `total`.

### Arithmetic

For each target-available integer type `T`, these implementations have the operand and result type `T` and the
[asserted requirements](../expressions/unary-and-binary-expressions.md#integer-arithmetic) of their operators:

- `T(Add<T>)`, `T(Subtract<T>)`, `T(Multiply<T>)`, `T(Divide<T>)`, `T(Remainder<T>)`, and `T(Exponentiate<T>)`,
- `T(BitAnd<T>)`, `T(BitOr<T>)`, `T(BitXor<T>)`, `T(ShiftLeft<T>)`, `T(ShiftRight<T>)`, and `T(BitNot)`,
- `T(Negate)`, for signed integer types only.

They promise `pure`, and `total` on the inputs where their requirements hold.

For each target-available real or complex type `T`, `T(Add<T>)`, `T(Subtract<T>)`, `T(Multiply<T>)`, `T(Divide<T>)`,
`T(Exponentiate<T>)`, and `T(Negate)` follow the
[real](../expressions/unary-and-binary-expressions.md#real-exponentiation) and
[complex](../expressions/unary-and-binary-expressions.md#complex-arithmetic) arithmetic rules. They have no
requirements and promise `pure` and `total`.

### Conversion

For each pair of target-available integer types `S` and `T`, `S(CheckedConvertTo<T>)` has the `Error` type
`ConversionError`. Its `convert_checked` returns the source value as a `T` when `T` can represent it, and
`ConversionError.OutOfRange` otherwise. It promises `pure` and `total`.

```bray
let value: i32 = 300;
let narrowed: Result<u8, ConversionError> = std.convert<u8>(value);
```

`narrowed` is `Error(ConversionError.OutOfRange)`.

### Type forms

Each implementation for a type form exists when its parts have the implementation that it uses. Its `compare` returns
`Ordering?` and promises a value when every part meets `TotalOrder`, as a `when(...)` group guarded by those
refinements would state. The type form then meets `TotalOrder` too. The implementation is `const` when the
implementations of its parts are, and it promises `pure` or `total` when they do.

The parts are compared from left to right, and the comparison stops at the first pair that decides the result. For
`Comparable`, a pair decides when its `compare` returns anything other than `Equal`. A pair that returns no value makes
the whole `compare` return no value.

Both operands have the same type, so a literal or a plain value on the right adapts to the type of the left operand.
Adapting a plain value wraps it into the nullable type, which needs the value itself. A comparison doesn't consume its
operands, so it wraps a copy, and a plain value adapts only when its type [can be copied](../types/copy-contracts.md).

- **Nullable types.** `T?(Equatable<T?>)` exists when `T: Equatable<T>`. Two absent values are equal, two present values
  are equal when their contents are, and an absent value is unequal to a present one. `T?(Comparable<T?>)` puts an
  absent value before every present value and compares two present values by their contents.
- **Tuples.** `(T1, T2, ..., Tn)(Equatable<(T1, T2, ..., Tn)>)` exists when each `Ti: Equatable<Ti>`. Two tuples are
  equal when every pair of elements is equal. `Comparable` compares the elements by position.
- **Arrays.** `[T; N](Equatable<[T; N]>)` and `[T; N](Comparable<[T; N]>)` compare the elements by position.
- **Slices.** `[T](Equatable<[T]>)` holds when both slices have the same length and every pair of elements is equal.
  `[T](Comparable<[T]>)` compares the elements by position. When one slice is a prefix of the other, the shorter slice
  comes first.
- **Owned indirection.** `box[S] T(Equatable<box[S] T>)` and `box[S] T(Comparable<box[S] T>)` compare the contents,
  which they reach through `Storage<T>.borrow`. Boxes with different storage policies have different types, so
  `left.* == right.*` compares their contents.
- **Borrows.** `&T(Equatable<&T>)`, `&mut T(Equatable<&mut T>)`, and the matching `Comparable` implementations compare
  the values that the borrows reach, not their addresses.

Trait views and callable types have no built-in `Equatable` or `Comparable` implementation.

```bray
let pair = (1, "one");
let is_equal = pair == (1, "one");
let first: u32? = none;
let ordered = first < 7;
```

`is_equal` is `true`. `ordered` is `true`, because an absent value comes before a present one.

## Navigation

- [Language index](../index.md)
- [Built-in and standard library index](../built-ins-and-standard-library.md)
- Previous: [Built-in surface](built-in-surface.md)
- Next: [Standard-library declarations](standard-library-declarations.md)
