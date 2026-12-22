# Contracts and Trust

**Specification:** [Contracts and trust](https://github.com/lejmer/bray/blob/develop/docs/language/contracts-and-trust.md)

## Contents

- [Contract clauses](#contract-clauses)
- [Conditional execution guarantees](#conditional-execution-guarantees)
- [Predicates and predicate expressions](#predicates-and-predicate-expressions)
- [Static constraints](#static-constraints)
- [Contract reasoning](#contract-reasoning)
- [Trusted implementation and caller contracts](#trusted-implementation-and-caller-contracts)
- [Trust boundaries and witness values](#trust-boundaries-and-witness-values)
- [Obligation propagation](#obligation-propagation)
- [Choose the contract mechanism](#choose-the-contract-mechanism)

## Contract clauses

**Core model:** `requires(...)` states conditions needed before execution, `ensures(...)` states guarantees after normal completion, `with(...)` constrains generic declarations at compile time, and `uses(...)` lists the exact trusted implementation capabilities exercised by a trusted body.

The examples assume referenced support types, traits, and built-in declarations are in scope. Their bodies are intentionally small so the contract surface remains visible.

```bray
trusted module contract_example;

predicate range_fits(offset: usize, count: usize, length: usize) = offset + count <= length;

const func remaining(pos length: usize, offset: usize) -> usize
    requires(offset <= length)
    ensures(result + offset == length)
{
    return length - offset;
}

func reserve(pos length: usize, capacity: usize, requested: usize) -> usize
    requires(length <= capacity, requested <= capacity - length)
    ensures(result == length + requested, result <= capacity)
{
    assert(length <= capacity);
    assert(requested <= capacity - length, "reservation exceeds capacity");

    return length + requested;
}
```

Each clause accepts a comma-separated list of predicate expressions. Put every wrapped entry on its own line with a trailing comma. A short single-entry clause can remain inline.

The compiler proves ordinary requirements from the available conditions and rejects a call when it can't. Only an entry written as `assert(...)` is checked at runtime where the proof is missing, and a failed check panics. Postconditions become available after normal completion, including `Result.Error`, and remain available while every value, storage identity, capability, and version they mention remains valid.

`result` is the compiler-introduced postcondition binding for a declaration's normal completion value. Use it only in `ensures(...)` on a declaration that produces a value.

Contract integer arithmetic uses exact mathematical semantics. The `offset + count` relation in `range_fits` therefore cannot wrap like a machine-sized runtime operation. Generated runtime checks preserve the same meaning through checked arithmetic or an equivalent rewrite.

See [contract clauses](https://github.com/lejmer/bray/blob/develop/docs/language/contracts-and-trust/contract-clauses.md), [ordinary requirements and postconditions](https://github.com/lejmer/bray/blob/develop/docs/language/contracts-and-trust/preconditions-and-postconditions.md), and [contract arithmetic](https://github.com/lejmer/bray/blob/develop/docs/language/contracts-and-trust/contract-arithmetic.md).

## Conditional execution guarantees

The [constant eligibility contrast](https://github.com/lejmer/bray/blob/develop/docs/language/contracts-and-trust/execution-guarantees.md#constant-eligibility-example)
shows a pure, total function whose predicate call is rejected until it exposes `const`. The
[ordinary requirement contrast](https://github.com/lejmer/bray/blob/develop/docs/language/contracts-and-trust/preconditions-and-postconditions.md#ordinary-requirement-example)
shows a requirement that the caller has to establish and the rejection of a redundant trust boundary.

`executes(pure, total)` declares independent execution properties. `when(...)` guards guarantees by conditions at execution
entry. The ordinary body still produces the result.

```bray
func guarded_identity(pos value: bool) -> bool
    when(value)
    {
        executes(pure, total)
        ensures(result)
    }
{
    return value;
}
```

`pure` excludes observable runtime effects, including external mutation, allocation, synchronization and suspension. Confined local mutation needs proof through selected calls and cleanup. A local reference does not make its referent local. `total` proves normal
termination on valid inputs, including every returned `Result.Error`. It does not prove resource cleanup complete.
Use checked postconditions for that state. Async guarantees apply when the body begins, with postconditions available
after normal completion. Callers need valid entry evidence for guarded guarantees. Relevant later mutation invalidates
affected completion facts.

See [conditional execution guarantees](https://github.com/lejmer/bray/blob/develop/docs/language/contracts-and-trust/execution-guarantees.md)
and [finalization](https://github.com/lejmer/bray/blob/develop/docs/language/lifecycle/finalization.md).

## Predicates and predicate expressions

A predicate names a pure contract-level relation. An ordinary predicate has one predicate-expression body. A trusted predicate declares an opaque relation in a trusted module and ends with a semicolon.

```bray
predicate nonempty(length: usize) = length > 0;

predicate has_space(length: usize, capacity: usize) = remaining(capacity, offset = length) > 0;

predicate every_index_fits(indices: &[usize], length: usize) = all(
    {
        each index in indices
        {
            yield index < length;
        }
    }
);

predicate any_flag(flags: &[bool]) = any(flags);

trusted predicate readable_byte(pointer: DataPointer<u8>);

trait RawRegion
{
    trusted predicate readable(value: &Self, offset: usize);
}
```

Predicate parameters have names and types without callable ownership modifiers or defaults. Predicate declarations can be module-level, type-associated, trait requirements or defaults, and trait implementation fulfillments.

Predicate expressions are pure, deterministic, total, terminating, and observational. They can use literals, parameters, constants, observable fields and structural values, exact arithmetic, Boolean operators, comparisons, conditional expressions, predicate calls, const callable calls such as `all(...)` and `any(...)`, and generator expressions over finite sources. `result` is additionally available in a postcondition predicate context.

A callable declaration or lambda invoked from a predicate expression must expose `const`, including calls through values, aliases, selected implementations and compiled interfaces. Its selected contract, arguments, requirements, body operations and result must all be valid in predicate-expression context. Ordinary runtime callers of const functions do not themselves need `const`.

Keep predicate bodies to one predicate expression. Stateful operations, ownership transfer, allocation, I/O, async execution, trusted capability use, and other effects belong in ordinary execution rather than contract evaluation.

See [predicate declarations](https://github.com/lejmer/bray/blob/develop/docs/language/declarations/predicate-declarations.md), [predicates and predicate expressions](https://github.com/lejmer/bray/blob/develop/docs/language/contracts-and-trust/predicates-and-predicate-expressions.md), and [predicate-expression callable calls](https://github.com/lejmer/bray/blob/develop/docs/language/contracts-and-trust/predicate-expression-callable-calls.md).

## Static constraints

A `with(...)` clause contains compile-time predicate expressions over declared generic parameters, trait applications, type-valued members, constant arguments, and other static values.

```bray
func first_byte<I>(pos iter: I) -> u8?
    with(I: Iterable, I(Iterable).Element == u8)
{
    return none;
}

struct NonemptyBuffer<T, const N: usize>
    with(T: Copyable, N > 0)
{
    values: [T; N];
}
```

The first constraint establishes the exact `Iterable` application before the second constraint refers to its selected `Element`. Type equality relates already available types. Trait satisfaction selects the implementation surface that makes a qualified type-valued member meaningful.

Static constraints are available while checking the constrained declaration's signature, contract clauses, and body. They govern compile-time validity, while runtime conditions come from ordinary value predicates and requirements.

See [static constraints](https://github.com/lejmer/bray/blob/develop/docs/language/contracts-and-trust/static-constraints.md).

## Contract reasoning

Conditions become available from requirements, guarantees, constructors, lifecycle contracts, branches, successful matches and guards, assertions, trusted witnesses, and trusted declarations. A requirement is satisfied when the matching condition is available on every control-flow path reaching the operation.

```bray
func checked_offset(pos length: usize, offset: usize) -> usize
    requires(offset <= length)
    ensures(result <= length)
{
    if offset == length
    {
        return length;
    }

    assert(offset < length, "offset must identify an element");

    return offset;
}
```

A successful `assert(condition)` or `assert(condition, message)` establishes its ordinary condition on the normal continuation. The message is evaluated only when the condition fails.

An available condition remains usable while the values and state it describes remain valid and unchanged in relevant ways. Mutation, movement, consumption, destruction, finalization, reinitialization, borrow expiry, allocation expiry, capability loss, or epoch change can invalidate it. Conditions over independent copied immutable scalars can remain available after the original storage changes.

See [contract reasoning](https://github.com/lejmer/bray/blob/develop/docs/language/contracts-and-trust/contract-reasoning.md) and [assertion expressions](https://github.com/lejmer/bray/blob/develop/docs/language/expressions/assertion-expressions.md).

## Trusted implementation and caller contracts

Trusted implementation capabilities and trusted caller obligations are independent. A trusted declaration lists implementation authority in `uses(...)`. Trusted predicate requirements in `requires(...)` describe conditions its caller must establish or expose in its own contract.

```bray
using core.memory;

struct ReadableByte
{
    pointer: DataPointer<u8>;
}

trusted func initialize_byte(pos pointer: DataPointer<u8>, pos value: u8)
    requires(
        trusted core.memory.valid_write<u8>(pointer = pointer, count = 1),
        trusted core.memory.aligned_for<u8>(pointer = pointer),
    )
    ensures(trusted core.memory.initialized_as<u8>(pointer = pointer))
    uses(raw_memory, unchecked_init)
{
    trusted core.memory.write<u8>(pointer, value);
}

trusted func assume_readable_byte(pos pointer: DataPointer<u8>) -> ReadableByte
    requires(
        trusted readable_byte(pointer),
        trusted core.memory.valid_read<u8>(pointer = pointer, count = 1),
        trusted core.memory.aligned_for<u8>(pointer = pointer),
        trusted core.memory.initialized_as<u8>(pointer = pointer),
    )
    ensures(
        result.pointer == pointer,
        trusted readable_byte(result.pointer),
        trusted core.memory.valid_read<u8>(pointer = result.pointer, count = 1),
        trusted core.memory.aligned_for<u8>(pointer = result.pointer),
        trusted core.memory.initialized_as<u8>(pointer = result.pointer),
    )
{
    return ReadableByte
    {
        pointer = pointer,
    };
}

trusted func read_byte(pos readable: &ReadableByte) -> u8
    requires(
        trusted core.memory.valid_read<u8>(pointer = readable.pointer, count = 1),
        trusted core.memory.aligned_for<u8>(pointer = readable.pointer),
        trusted core.memory.initialized_as<u8>(pointer = readable.pointer),
    )
    uses(raw_memory)
{
    return trusted core.memory.read<u8>(readable.pointer);
}
```

`initialize_byte` and `read_byte` use the exact implementation capabilities needed by their raw operations. Their trusted requirements remain caller-facing. `assume_readable_byte` uses no trusted implementation capability, but its trusted requirements and guarantees make the returned ordinary value a witness. The live witness can establish `read_byte`'s caller obligations. The call still needs `trusted` in front of it, because `read_byte` has trusted requirements.

A trusted implementation can instead expose a fully ordinary API by checking or establishing every low-level invariant internally. In that case callers see ordinary requirements and errors rather than trusted obligations.

See [trusted implementation capabilities](https://github.com/lejmer/bray/blob/develop/docs/language/contracts-and-trust/trusted-implementation-capabilities.md) and [trusted caller obligations](https://github.com/lejmer/bray/blob/develop/docs/language/contracts-and-trust/trusted-caller-obligations.md).

## Trust boundaries and witness values

`trusted expression` places an explicit trust boundary around exactly one operand. It shows where a body relies on something that ordinary reasoning can't check. Every operation that uses a capability from `uses(...)` and every call with trusted caller obligations must be inside one, also when the obligations are proven. A boundary without such an operation is rejected as redundant. Otherwise it preserves the operand's type, value category, ownership, control flow, effects, and finalization behavior.

```bray
using core.memory;

trusted func read_pair(pos first: DataPointer<u8>, pos second: DataPointer<u8>) -> u16
    requires(
        trusted core.memory.valid_read<u8>(pointer = first, count = 1),
        trusted core.memory.aligned_for<u8>(pointer = first),
        trusted core.memory.initialized_as<u8>(pointer = first),
        trusted core.memory.valid_read<u8>(pointer = second, count = 1),
        trusted core.memory.aligned_for<u8>(pointer = second),
        trusted core.memory.initialized_as<u8>(pointer = second),
    )
    uses(raw_memory)
{
    return trusted
    {
        let low: u8 = core.memory.read<u8>(first);
        let high: u8 = core.memory.read<u8>(second);

        yield high as u16 * 256 + low as u16;
    };
}
```

`initialize_byte` above uses a single-expression boundary. `read_pair` uses a block operand, so both raw reads fall within one visible boundary. A lambda body inside the operand states its own boundaries, and ending a value implicitly needs none. A trust boundary proves nothing. The surrounding declaration must still establish the obligations or expose them in its contract. Runtime validation remains explicit through ordinary checks or trusted API contracts, and implementation authority remains declaration-owned through `uses(...)`.

A witness value is an ordinary value whose live contract carries trusted guarantees. Its guarantees move with the value and remain available only while the value and every dependency named by those guarantees remain valid. Mutation, movement from the old path, destruction, finalization, replacement, partial separation, borrow expiry, or dependency invalidation removes affected guarantees.

See [trust boundaries](https://github.com/lejmer/bray/blob/develop/docs/language/contracts-and-trust/trust-boundaries.md), [trust boundary expressions](https://github.com/lejmer/bray/blob/develop/docs/language/expressions/trust-boundary-expressions.md), and [trusted witness values](https://github.com/lejmer/bray/blob/develop/docs/language/contracts-and-trust/trusted-witness-values.md).

## Obligation propagation

A declaration that uses a trusted obligation must discharge it internally or preserve it in its public contract. The same rule applies through wrappers, callable values, generic parameters, dynamic dispatch, constructors, lifecycle declarations, exports, and internal declarations.

```bray
using core.memory;

callable ByteReader = trusted func(pos pointer: DataPointer<u8>) -> u8
    requires(
        trusted core.memory.valid_read<u8>(pointer = pointer, count = 1),
        trusted core.memory.aligned_for<u8>(pointer = pointer),
        trusted core.memory.initialized_as<u8>(pointer = pointer),
    )
    uses(raw_memory);

trusted func read_wrapper(pos pointer: DataPointer<u8>) -> u8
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

The named callable contract preserves the `trusted` modifier and caller obligations. Body capabilities do not have to match during callable conversion. `read_wrapper` exposes every trusted condition needed by the operation in its body, so callers see the obligation instead of losing it behind the wrapper.

Constructors, finalizers, destructors, `enter`, and `exit` declarations use the same `requires(...)`, `ensures(...)`, and `uses(...)` split. Foreign declarations state every pointer, initialization, ownership, aliasing, threading, synchronization, callback, resource, error, and panic condition visible to Bray callers.

See [obligation propagation](https://github.com/lejmer/bray/blob/develop/docs/language/contracts-and-trust/obligation-propagation.md) and [lifecycle and foreign boundaries](https://github.com/lejmer/bray/blob/develop/docs/language/contracts-and-trust/lifecycle-and-foreign-boundaries.md).

## Choose the contract mechanism

| Intent                                         | Mechanism                          |
|------------------------------------------------|------------------------------------|
| Require a checkable value condition            | `requires(...)`                    |
| Publish a normal-completion guarantee          | `ensures(...)`                     |
| Restrict a generic declaration                 | `with(...)`                        |
| Name a reusable contract relation              | `predicate name(...) = expression` |
| Name an opaque trusted relation                | `trusted predicate name(...);`     |
| Declare trusted body authority                 | `uses(...)`                        |
| Expose a compiler-unprovable caller condition  | `requires(trusted predicate(...))` |
| Show where a body uses a trusted operation     | `trusted expression`               |
| Check and retain an ordinary runtime condition | `assert(condition[, message])`     |
| Carry trusted guarantees with a value          | A value-returning `ensures(...)`   |

**Remember:** Requirements belong to callers, guarantees belong to successful completion, static constraints belong to generic checking, and capabilities belong to trusted implementations. A boundary shows where trusted operations happen, while the surrounding declaration must prove or expose their obligations.
