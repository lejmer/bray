# Trusted witness values

A trusted witness value is an ordinary value whose live value contract carries one or more trusted predicate conditions.

Witness values are a semantic category of values, not a separate source construct.

There is no dedicated witness expression syntax.

Witness values are introduced by ordinary declaration mechanisms:

- trusted functions,
- trusted constructors,
- trusted lifecycle declarations,
- [built-in declarations](../built-ins-and-standard-library/built-in-declarations.md), - [recognized standard-library
declarations](../built-ins-and-standard-library/standard-library-recognition.md) whose language-defined contracts
establish trusted guarantees.

A declaration introduces a witness value when its successful result carries trusted guarantees in `ensures(...)` and
those conditions are tied to the returned value, its fields, its owned storage, its borrows, or its dependency contract.

```bray
using core.memory;

struct ReadableByte
{
    pointer: DataPointer<u8>;
}

trusted func assume_readable_byte(pos pointer: DataPointer<u8>) -> ReadableByte
    requires(
        trusted core.memory.valid_read<u8>(pointer = pointer, count = 1),
        trusted core.memory.aligned_for<u8>(pointer = pointer),
        trusted core.memory.initialized_as<u8>(pointer = pointer),
    )
    ensures(
        result.pointer == pointer,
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
```

The returned `ReadableByte` value is a witness value.

While the witness value is live and valid, its carried trusted guarantees are available at that program point.

Those conditions can satisfy matching trusted requirements.

Example: this body fragment occurs in a trusted declaration with `uses(raw_memory)`, in a module with
`using core.memory`. Its contract exposes the three trusted input requirements of `assume_readable_byte`.

```bray
let readable = trusted assume_readable_byte(pointer);

let byte = trusted core.memory.read<u8>(readable.pointer);
```

The trust boundary in the first statement covers a call with trusted requirements. The contract of the enclosing
declaration establishes them.

The one in the second statement covers a raw read. The trusted guarantees carried by `readable` establish what it
requires.

A trust boundary expression does not create a witness value by itself.

If a trust boundary operand returns a witness value, the lasting conditions come from the returned value's contract, not
from the trust boundary.

## Witness lifetime and movement

A witness value carries its trusted guarantees only while the value is fully initialized, live, and valid.

Moving a witness value transfers its trusted guarantees. The old access path no longer carries those conditions.

Returning a witness value returns its trusted guarantees as part of the result value's dependency contract.

Storing a witness value stores its trusted guarantees only when the destination can preserve every dependency required
by the value. Storage does not extend any allocation, borrow, scoped capability, resource, or lifetime that the witness
depends on.

Copying a witness value is rejected unless the value's copy contract explicitly states how the copied value preserves or
splits the trusted guarantees. Observing or copying its ordinary fields does not copy those guarantees, which remain
tied to the whole witness value and the dependencies named by its contract.

Partially moving a witness value is rejected when the move would separate trusted guarantees from the value or
dependency that carries them.

## Witness invalidation

The trusted guarantees carried by a witness value are invalidated when the witness value is moved from, consumed,
destroyed, finalized, assigned `none`, replaced, or otherwise stops being live.

The trusted guarantees are also invalidated when a value, storage identity, allocation, borrow, scoped capability,
resource, epoch, or version named by the carried conditions is invalidated.

Mutating a witness value, a referenced access path, or referenced storage invalidates every carried condition whose
truth can depend on the mutated state.

A trusted guarantee also ends when a later call establishes a condition that may contradict it.

Destroying or finalizing an owner invalidates witness conditions that depend on the owner's storage or resource state.

Leaving a `with` body invalidates witness conditions that depend on the scoped capability produced by that `with`
expression unless the selected `exit` contract transfers the obligation to another live value.

Cancellation, panic propagation, `return`, `yield`, `break`, `continue`, nullable propagation, result propagation, and
run-result propagation preserve witness conditions only along paths where the witness value and every dependency it
names remain live and valid.

## Witness use in contracts

A trusted requirement can be satisfied by a live witness value when the condition carried by the witness value matches
the required trusted predicate after ordinary path, field, equality, and dependency reasoning.

Guarantees carried by a witness value can satisfy matching trusted requirements at program points where the witness and
its dependencies remain valid.

Witness evidence discharges a matching trusted requirement. Discharging that requirement does not waive the storage
access and mutation-authority checks in [borrow rules](../ownership-and-borrowing/borrow-rules.md). The witness value's
ownership, initialization, destruction, and finalization remain governed by
[ownership states](../ownership-and-borrowing/ownership-states.md) and [lifecycle rules](../lifecycle.md). Uses must
still satisfy capability and effect requirements and the ordinary [visibility and internal-access
rules](../declarations/visibility-and-reachability.md).

A callable or lifecycle declaration that receives, returns, stores, or captures a witness value must preserve the
witness value's dependency contract.

A public API that exposes a witness value exposes the trusted guarantees and obligations carried by that value as part
of its public contract.

## External interference and lasting permission

A trusted producer must establish its guarantees at successful introduction. When a witness supplies lasting access
permission, the producer and the operations of its resource protocol must preserve that permission through every
permitted concurrent, foreign, callback or device action while its carrier and dependencies remain valid.

A snapshot of changing state is not a protected interval. A device status observation or revocable resource query cannot
justify an ordinary borrow unless the resource protocol prevents invalidation during that borrow. An API may instead
provide a fallible operation, retained permission or owned snapshot under its ordinary contract.

The trusted author is responsible for external protocol properties that ordinary checking cannot derive. Ordinary
checking covers complete-carrier provenance, exact resource relationships, ownership, dependency retention, borrowing
and lifecycle use. Release cannot retire permission while a dependent borrow remains active. Cancellation request alone
cannot retire a resource still used by another run or a device. Abnormal paths retain their cleanup obligations and do
not obtain normal-completion postconditions.

These rules concern actions permitted by the resource contract. A foreign implementation that violates its declared
retention or synchronization contract is incorrect trusted code, not an additional obligation on ordinary callers.

## Navigation

- [Language index](../index.md)
- [Contracts and trust index](../contracts-and-trust.md)
- Previous: [Contract reasoning](contract-reasoning.md)
- Next: [Trust boundaries](trust-boundaries.md)
