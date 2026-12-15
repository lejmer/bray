# Built-In Declarations

**Specification:** [Built-in declarations and standard-library recognition](https://github.com/lejmer/bray/blob/develop/docs/language/built-ins-and-standard-library.md)

## Contents

- [Identity and ambient availability](#identity-and-ambient-availability)
- [Built-in behavior](#built-in-behavior)
- [Protected representation](#protected-representation)
- [Built-in traits and operations](#built-in-traits-and-operations)
- [Recognized standard-library declarations](#recognized-standard-library-declarations)
- [Target-conditional availability](#target-conditional-availability)
- [Choose the declaration category](#choose-the-declaration-category)

## Identity and ambient availability

**Core model:** Built-in declarations have closed language-defined identities and contracts. Names supplied directly in the ambient scope need no `using` when target-available. References into named built-in modules such as `core.memory`, `core.atomic` and `core.target` require a matching `using`. Recognized standard-library declarations remain ordinary visible package declarations whose stable identities bring their specified contracts into effect.

Built-in identities are supplied independently of package dependencies. A `using` for a named built-in module declares the source namespace dependency. They cannot be redeclared in the same declaration scope, shadowed by package declarations, re-exported, or inferred from matching source spelling. No built-in declaration belongs to the reserved `std` package namespace.

```bray
const ENABLED: bool = true;
const DISABLED: bool = false;
const NO_PORT: u16? = none;

func complete() -> unit
{
    return unit;
}

func transfer_pointer<T>(pos pointer: DataPointer<T>) -> DataPointer<T>
{
    return consume pointer;
}

func retain_range(pos range: Range<i32>) -> Range<i32>
{
    return range;
}

func transfer_future<T>(pos pending: Future<T>) -> Future<T>
{
    return consume pending;
}

async func finish_task<T>(pos task: Task<T>) -> RunResult<T>
{
    return await task.join();
}

func blocking_operation()
    requires(blocking_execution())
{
    perform_blocking_work();
}
```

The ambient surface includes scalar and structural type forms, `string`, integer ranges, raw pointers, result and conversion types, async and run-boundary types, execution predicates, built-in traits, special values, and the `target` property path. Each entity still follows its owning type, expression, contract, memory, or target rules.

Use the closed [conformance catalog](https://github.com/lejmer/bray/blob/develop/docs/language/built-ins-and-standard-library/conformance-catalog.md) when exact membership is needed.

See [built-in declarations](https://github.com/lejmer/bray/blob/develop/docs/language/built-ins-and-standard-library/built-in-declarations.md) and the [built-in surface](https://github.com/lejmer/bray/blob/develop/docs/language/built-ins-and-standard-library/built-in-surface.md).

## Built-in behavior

Built-in behavior is the behavior of a built-in callable or implementation. The specification defines it, and no Bray source supplies it. The declaration's public surface remains ordinary and includes generic parameters, parameter names and modifiers, defaults, result type, contracts, capabilities, effects, const eligibility, availability, and overload participation.

A bodyless built-in declaration in the specification describes the language contract rather than syntax that a package may write. User and standard-library packages cannot add, replace, overload, or implement built-in declarations.

Calls use normal argument, generic, ownership, effect, trust, contract, overload, and evaluation-order rules. A conforming implementation may realize the operation through a runtime call, a platform API, or any other mechanism, but that choice cannot change observable Bray semantics.

The inherent `Future<T>.start()`, `Task<T>.join()`, and `Task<T>.cancel()` members and selected declarations under built-in core paths are examples. Source code uses their exposed contracts exactly like other visible declarations and never names their implementation bodies.

See [built-in behavior](https://github.com/lejmer/bray/blob/develop/docs/language/built-ins-and-standard-library/built-in-behavior.md).

## Protected representation

Protected representation keeps language-owned invariants out of source-visible storage. It does not make a type unusable. When its public contract permits, source can name, move, borrow, pass, return, and store the value, and can match only through explicitly exposed patterns.

`Range<T>`, `Future<T>`, `Task<T>`, `PanicReport`, raw pointers, and selected support types use protected representation where their owning rules require it. Their public contracts supply their source operations while the language owns their representation invariants.

The pointer, future, and task operations in the first example use only public contracts. A source struct literal cannot construct those representations, field access cannot inspect them, and a same-shaped source type cannot substitute for them. Copying is available only when the type's owning language rule defines a copy contract.

See [protected representation](https://github.com/lejmer/bray/blob/develop/docs/language/built-ins-and-standard-library/protected-representation.md).

## Built-in traits and operations

An ordinary package can implement a built-in trait when the trait permits it. The implementation remains an ordinary implementation declaration and participates only through normal visibility, coherence, overload-family, import, ownership, contract, and target rules.

```bray
struct Ticket
{
    id: u64;
}

impl TicketEquatable = Ticket(Equatable<Ticket>)
{
    func equals(pos other: &Ticket) -> bool
    {
        return self.id == other.id;
    }
}

func same_ticket(pos left: Ticket, pos right: Ticket) -> bool
{
    return left == right;
}
```

The `==` operator selects the exact built-in `Equatable<Ticket>` trait and its exact `equals` member identity. A different trait or member with the same spelling does not participate. The overloadable operator surface and its trait mappings form a closed built-in set.

A package dependency does not silently activate implementations of built-in traits. External implementations participate only when the implementation coherence rules make them available in the current domain.

See [built-in trait implementations](https://github.com/lejmer/bray/blob/develop/docs/language/built-ins-and-standard-library/built-in-trait-implementations.md) and the [trait conversion and operator contracts](https://github.com/lejmer/bray/blob/develop/docs/language/types/traits.md).

## Recognized standard-library declarations

A recognized standard-library declaration is ordinary `std` source with a stable declaration identity that the language recognizes. It remains subject to the package input that the package and build layer selects, ordinary path resolution, `using`, visibility, overload participation, implementation coherence, and public compatibility.

```bray
module text_summary;

using std.string;

func summarize(pos value: &string) -> (usize, bool)
{
    let scalar_count: usize = value.length();
    let empty: bool = value.is_empty();

    return (scalar_count, empty);
}
```

These calls reach recognized behavior only because the selected inherent implementation and its members have the exact standard-library identities. A user method named `length`, an implementation in another package, or a different visible declaration with the same spelling and signature remains ordinary code.

Recognition can provide specified checking, const eligibility, or contract behavior without making a declaration ambient. Current recognized families include numeric conversion policy, string operations, callback state, and the standard-library memory, layout, allocation, uninitialized-storage, and anchored-borrow surfaces listed by the conformance catalog. Safe atomic wrappers, channels, operating-system threads, child processes, task combinators, synchronization owners, run checkpoints, and runtime-selection types remain ordinary standard-library declarations rather than recognized names.

Internal string and character primitives and internal `std.runtime` allocation, owned-text, and character declarations are recognized by identity. Their public methods are ordinary Bray bodies over those primitives and keep the contracts of the owning visible declarations.

A bodyless standard-library declaration shown in the specification describes the required surface. It is not special declaration syntax for a standard-library package.

See [standard-library declarations](https://github.com/lejmer/bray/blob/develop/docs/language/built-ins-and-standard-library/standard-library-declarations.md), [standard-library recognition](https://github.com/lejmer/bray/blob/develop/docs/language/built-ins-and-standard-library/standard-library-recognition.md), and [recognized standard-library operations](https://github.com/lejmer/bray/blob/develop/docs/language/built-ins-and-standard-library/recognized-standard-library-operations.md).

## Target-conditional availability

Target availability is evaluated before ordinary source checking. Built-in and recognized standard-library declarations that are unavailable for the selected target are absent from that product's usable surface, so a use of one is rejected.

```bray
module target_summary
{
    const POINTER_BYTES: usize = target.pointer.BYTES;

    const NATIVE_SYSTEM: string = target.identity.SYSTEM;
}

@target(target.atomic.U64)
module target_counter
{
    const U64_ATOMICS_AVAILABLE: bool = true;
}

@target(!target.atomic.U64)
module target_counter
{
    const U64_ATOMICS_AVAILABLE: bool = false;
}
```

`target` is an ambient built-in path, not part of `std`. The `@target(...)` operand is an ordinary compile-time boolean expression over target properties, literals, and permitted built-in operations. It cannot call user code or inspect declarations from the source graph being selected.

A disabled module contribution is not used by that product, so it can pair a target-specific implementation with a negated fallback. Gating changes contribution selection only. It does not change module identity, declaration visibility, path resolution, trusted status, or runtime behavior.

Public signatures, contracts, layouts, constants, implementations, overloads, and availability that depend on target properties record those dependencies in compiled interface metadata.

See [target-conditional declarations](https://github.com/lejmer/bray/blob/develop/docs/language/built-ins-and-standard-library/target-conditional-declarations.md) and [target profiles and properties](https://github.com/lejmer/bray/blob/develop/docs/language/targets-layout-abi-and-raw-memory/target-profiles-and-properties.md).

## Choose the declaration category

| Category                                  | How source gains access                              | What the language fixes                                          |
| ----------------------------------------- | ---------------------------------------------------- | ---------------------------------------------------------------- |
| Built-in declaration                      | Ambient name or matching module `using`              | Exact language identity and contract                             |
| Built-in behavior                         | Ordinary built-in scope and `using` rules            | Exact contract, with behavior the specification defines          |
| Protected-representation declaration      | Its ordinary built-in public surface                 | Exact public contract plus private representation                |
| Built-in trait implementation             | Ordinary coherence and implementation rules          | Exact trait and member identities, not implementation spelling   |
| Recognized standard-library declaration   | Ordinary `std` package, path, and visibility rules   | Exact stable declaration identity and specified behavior         |
| Ordinary source declaration               | Ordinary scope, path, import, and visibility rules   | Only its checked source contract                                 |

**Remember:** Built-in means exact language identity, not special spelling. Built-in behavior comes from the specification while source uses only its ordinary declaration surface. Protected representation hides invariant-bearing storage, not the public type. Recognized `std` declarations remain ordinary visible package declarations, and target availability is established before source uses them.
