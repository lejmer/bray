# Numeric runtime

This guide explains how the Bray runtime computes powers and complex products and quotients. Read it before changing
`runtime/bootstrap/src/numeric`. The [runtime artifact guide](runtime-artifacts.md) documents the build commands and
packaging checks.

The `RealPower`, `ComplexMultiply`, `ComplexDivide` and `ComplexPower` runtime roles use the Bray bootstrap
implementation. The role catalog remains the authority for ownership, symbols and native signatures. The compiler's
constant evaluator retains `bray-numeric`. Produced programs select the Bray implementation through ordinary native
artifact demand.

The native boundary passes a real component as two `u64` words, low word first, and a complex value as two such records.
Their C layouts are 16 and 32 bytes with alignment 8. The entry's opaque authority covers initialized operands, a
supported IEEE width and an exclusive output destination. Typed projections grant access only to these records.

## Arithmetic and storage

All arithmetic operates on integer words. It preserves IEEE binary16, binary32, binary64 and binary128 without a host
floating-point conversion. The shared encoder implements nearest-even rounding, gradual underflow, signed zero,
overflow and canonical positive quiet NaNs.

Finite complex multiplication forms exact four-word products. Signed accumulation retains complete products whenever
cancellation is possible. A sticky low bit preserves the rounding direction of a much smaller term. Division uses this
fixed storage only when both numerators and the divisor remain exact. Wider exponent gaps use owned integer storage,
and the exact division remainder reaches final IEEE encoding without an intermediate floating-point rounding.

Owned integers keep sixteen words inline and use initialized `List<u64>` storage for larger precisions. Small products
use schoolbook multiplication. Sufficiently large balanced products use difference-form Karatsuba with one recursive
workspace. Normalized division reuses a word reciprocal and bounded quotient corrections. Integer square root refines
a half-precision root with one full-width Newton step and at most one correction, so its work grows geometrically.

Power operations preserve the language's exceptional-value and principal-branch rules. Integer powers, square roots
and exact axes avoid unnecessary transcendental constants. Guarded arithmetic reuses initialized mantissas in series
loops. Ordinary precisions reduce logarithm and arctangent arguments to nearby sixteenths using immutable binary
constants. Larger logarithms and constants use arithmetic-geometric means, and large exponentials use Newton
refinement with increasing precision. Sine and cosine share argument reduction and reconstruction. Reduction retains
an exact product and refines pi when cancellation would otherwise lose a small remainder.

The sixteen-word constant floors retain at least sixty additional bits beyond their largest lookup precision. The optional
[constant certifier](../../tools/numeric-constants.cpp) uses directed MPFR intervals at 2,048-bit precision. It requires
MPFR/GMP development headers and libraries and is independent of the compiler and produced programs. Each output row
names the constant and prints its integer floor in hexadecimal. The Bray tables store that integer in low-word-first
order. The pi table uses scale 1,022, and the logarithm and arctangent tables use scale 1,024.

## Boundary coverage

The runtime smoke test calls the four actual native exports from C and compares them with the compiler's numerical
oracle. It covers every binary16 encoding, exceptional values, cancellation, subnormal midpoint decisions, general
powers and large-exponent phase reduction. Its workload is a fixed set of arithmetic cases, rather than a wall-clock
budget. Six-target checks verify the native record layouts, signatures and Bray function bodies.

An ordinary executable separately exercises the native profiles' enabled language widths through operators, including agreement
with constant expressions. Source and native standard-library reuse pass through the normal emitter's synchronous
runtime audit. That audit retains native-unit inclusion reasons and authenticates the actual linker-map members against
the Bray implementation artifacts. Numeric demand does not introduce execution-service demand.

See [runtime artifact verification](runtime-artifacts.md#verify-packaging-and-native-linking) for the containing workflow.
