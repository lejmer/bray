# Array generator expressions

Syntax follows the [generator expressions grammar](../syntax-grammar.md#generator-expressions).

An **array generator expression** constructs a fixed-size array by iterating over a source and yielding array elements.

```bray
let xs: [i32; 4] =
[
    each i in 0..4
    {
        yield i * 2;
    }
];
```

An array generator expression is the bracketed array expression form whose top-level child is a generator iteration
expression.

The expression has the form:

```bray
[
    each <pattern> in <source>
    {
        ...
    }
]
```

Array generator source resolution follows [Iteration source resolution](iteration-source-resolution.md).

The pattern is checked against the source element type and must be irrefutable for that type. It can introduce one or
more bindings. Each iteration creates fresh bindings scoped to the iteration body, which are not visible in the source
expression. The bindings are destroyed or ended at the end of each iteration according to ownership, borrowing,
destruction, and finalization rules.

The iteration body is a block expression in yield-capable array-generator context. A `yield` supplies an element to the
nearest enclosing array generator region.

A fixed-size array generator must yield exactly one element per iteration and exactly `N` total elements, where `N` is
the resulting array length. That length may be zero when the source has zero iterations.

A range has a known count, which is `max(end - start, 0)`, as [range cardinality](range-expressions.md#cardinality)
defines. Any other source has a known count when its `Cursor` type meets
[`CountedIterator`](../types/implementations.md#finite-iteration). The count is what `remaining()` returns for the value
that `iterate` returns. The implementations for arrays and slices state it in the contract of `iterate`. It is what
`length()` returns, as [array and slice iteration](../types/type-forms.md#array-and-slice-iteration) defines.

Any other type can do the same:

```bray
impl SamplesIterable = &Samples(Iterable)
{
    type Element = &r64;
    type Cursor = SampleCursor;

    consume func iterate() -> SampleCursor
        ensures(result.remaining() == self.count)
    {
        ...
    }
}
```

After `assert(samples.count == 4)`, an array of length `4` can be built from `samples`.

The expression is valid only when [contract
reasoning](../contracts-and-trust/contract-reasoning.md#required-evidence-and-proof-limits) establishes that the
source's count is `N`. This holds for `0..4` in an array of length `4`, for `0..N` in an array of length `N`, and for a
runtime range `0..n` after `assert(n == N)`. It holds for every array of length `N`, and for a slice `values` after
`assert(values.length() == N)`. A source with no known count is rejected.

An array can therefore be built from the elements of another one:

```bray
let doubled: [i32; 4] =
[
    each value in values
    {
        yield value.* * 2;
    }
];
```

The yielded value is checked against the array element type.

Expected array element type can guide literal typing, variant shorthand, struct construction shorthand, box construction
shorthand, conversion checking, and nested expression checking inside yielded expressions.

A yielded value is moved into the array unless it is copied according to the element type's copy contract or another
explicit rule applies.

The array is fully initialized when every required element has been yielded and initialized.

If iteration exits before the array is fully initialized through `return`, `yield`, `break`, `continue`, `never`,
cancellation, panic, or another control-flow exit, initialized elements and live temporaries are handled by the
corresponding ownership, destruction, and finalization rules.

`continue` targets the nearest iteration region. `break` exits that region and must supply `unit`, because the generator
iteration expression inside an array generator completes as `unit`.

In a fixed-size array generator, every [reachable](expression-results.md#unreachable-points) path from the start of an
iteration body to its end, or to a `continue` that targets the generator's iteration, must pass exactly one `yield` to
the generator.

A reachable `break` that targets the iteration of a fixed-size array generator is rejected. A `break` could keep the
count right only after the last yield, where it changes nothing.

Nested yield-capable regions capture their own yields.

```bray
let matrix: [[i32; 2]; 2] =
[
    each row in 0..2
    {
        yield [
            each col in 0..2
            {
                yield row + col;
            }
        ];
    }
];
```

In the nested example, the inner `yield row + col;` supplies the inner array generator, while the outer `yield [...]`
supplies the outer array generator.

Nested array generator expressions are checked recursively.

The effects and capabilities required by the source expression, selected `Iterable` and `Iterator` operations, pattern
operation, iteration body, and yielded expressions are checked against the surrounding context.

Each evaluation of an array generator evaluates its source expression once before iteration, including its effects.
The iteration body's effects occur once per executed iteration.

Finalization obligations created in an iteration body must be completed, transferred, or moved into yielded values
before the iteration body exits.

Finalization obligations of yielded values become part of the resulting array.

Conditions established by the source expression, pattern, and iteration body are scoped according to the iteration
region.

Conditions tied to an iteration binding expire at the end of that iteration unless they are transferred into the yielded
value or another surviving storage location.

## Navigation

- [Language index](../index.md)
- [Expressions index](../expressions.md)
- Previous: [Iteration source resolution](iteration-source-resolution.md)
- Next: [General generator expressions](general-generator-expressions.md)
