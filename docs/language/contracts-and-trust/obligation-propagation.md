# Obligation propagation

Any trusted obligation used inside a callable or lifecycle declaration must be discharged before the declaration exits
or appear in that declaration's public contract.

This prevents trusted obligations from being hidden by wrappers. The following examples are independent declarations
in a trusted module. Both bodies have the capability needed for their raw read.

```bray
using core.memory;

trusted func bad(pos pointer: DataPointer<u8>) -> u8
    uses(raw_memory)
{
    return trusted core.memory.read<u8>(pointer);
}
```

This is rejected because the wrapper accepts a trusted obligation inside its body but does not expose that obligation to
its caller.

This is valid because the obligation is exposed:

```bray
using core.memory;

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

A wrapper is also valid when it proves or establishes the required conditions before calling the trusted operation.

A body that ends a trusted condition from its own `requires(...)`, such as by moving the value out of the memory, must
state in `ensures(...)` that the condition doesn't hold afterwards. The same goes for a trait member whose
implementation ends the condition, and for a callable type that such a callable is converted to.

```bray
using core.memory;

trusted func take<T>(pos pointer: DataPointer<T>) -> T
    requires(
        trusted core.memory.valid_read<T>(pointer = pointer, count = 1),
        trusted core.memory.aligned_for<T>(pointer = pointer),
        trusted core.memory.initialized_as<T>(pointer = pointer),
    )
    ensures(!trusted core.memory.initialized_as<T>(pointer = pointer))
    uses(raw_memory)
{
    return trusted core.memory.read<T>(pointer);
}
```

A condition about a value that the body takes over needs no such statement, because no caller has the value afterwards.

Trusted obligations must propagate through:

- wrappers,
- callable values,
- generic parameters,
- dynamic dispatch,
- constructors,
- destructors,
- finalizers,
- scope enter and exit declarations,
- named callable contracts,
- exports,
- re-exports,
- internal declarations.

A callable with trusted caller obligations cannot be used where an ordinary callable is expected.

```bray
let f: func(pos buffer: &Buffer, index: usize) -> u8 = get_unchecked;
```

This is rejected when `get_unchecked` has trusted caller obligations.

The callable type must preserve the trusted obligation.

A trust boundary inside a callable or lifecycle declaration does not hide the obligation from that declaration's
callers.

## Navigation

- [Language index](../index.md)
- [Contracts and trust index](../contracts-and-trust.md)
- Previous: [Trust boundaries](trust-boundaries.md)
- Next: [Lifecycle and foreign boundaries](lifecycle-and-foreign-boundaries.md)
