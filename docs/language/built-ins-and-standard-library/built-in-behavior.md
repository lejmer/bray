# Built-in behavior

**Built-in behavior** is the behavior of a built-in callable or implementation. This specification defines it, and no
Bray source supplies it.

Built-in declarations have ordinary declaration surfaces. Built-in behavior does not make a declaration ambient.
References into its named module follow the ordinary `using` dependency rules.

Their declaration surface consists of:

- owning declaration scope,
- name,
- generic parameters,
- parameter names,
- parameter modifiers,
- default values,
- result type,
- contracts,
- trusted obligations,
- trusted capabilities,
- effects,
- const eligibility,
- availability,
- overload-family membership.

When this specification writes a bodyless built-in declaration, the bodyless form describes the declaration surface and
contract.

It is not source syntax that packages can write.

There is no source-level `intrinsic` declaration modifier.

The set of built-in declarations is closed by this specification.

A compiler must not add, remove, rename, overload, shadow, replace, or change a compiler-provided declaration except
where an owning language rule defines an explicit target-conditional declaration.

User packages cannot declare built-in declarations.

Standard-library packages cannot declare built-in declarations.

Standard-library packages cannot replace built-in declarations.

Built-in declarations exist before source packages, imports, module declarations, overload declarations, and
implementation declarations are checked.

Their fully qualified names and declaration identities are reserved.

If source declares the same fully qualified ordinary name, the source declaration is rejected.

If source declares a textually similar name with a different fully qualified ordinary name or declaration identity, it
is an ordinary source declaration and does not gain built-in behavior.

The owning language rules define the observable semantics of each built-in declaration.

Those observable semantics include normal results, panic behavior, trusted guarantees and their validity, ownership
effects, borrowing effects, initialization effects, finalization effects, destruction effects, allocation effects,
aliasing effects, memory effects, and target-specific constraints.

A conforming compiler must implement the specified observable semantics for every supported target where the declaration
is available.

Changing those observable semantics is a compiler bug, not an implementation choice.

A behavior is not implementation-defined merely because the declaration is built-in.

Built-in behavior is portable unless the owning language rule explicitly marks a specific part of that behavior as
target-defined or implementation-defined and defines the allowed range.

An implementation can choose any strategy that preserves the specified observable Bray semantics. The chosen strategy
is not itself observable Bray semantics.

Permitted choices follow the
[specification conventions](../conventions.md#target-and-implementation-choices).

An implementation must not introduce extra user-visible preconditions, postconditions, panics, trusted
guarantees, invalidations, overloads, conversions, imports, visibility changes, or evaluation-order changes.

An implementation must not remove any specified precondition, postcondition, panic, trusted guarantee,
invalidation, ownership effect, borrowing effect, initialization effect, finalization effect, destruction effect,
allocation effect, aliasing effect, memory effect, or evaluation-order rule.

If a declaration's behavior depends on target properties, the owning language rules state the abstract rule and the
target profile provides the concrete property values needed by that rule.

Examples of target properties include pointer width, pointer alignment, scalar layout, address-space rules, allocation
alignment support, atomic operation support, and platform ABI constraints.

An always-available compiler-provided declaration must be implemented on every target that the compiler claims to
support.

A target-conditional built-in declaration is part of the language surface only for targets whose target properties
satisfy the declaration's availability rule.

Using a target-unavailable compiler-provided declaration is a compile-time error before code generation.

If the compiler cannot implement a required always-available compiler-provided declaration for the selected target, the
compiler must reject the target as unsupported before checking user source that depends on that target.

Calls to built-in declarations are checked like normal calls against the declaration surface.

Contracts, trusted obligations, trusted capabilities, effects, named and positional parameter rules, generic argument
rules, overload selection rules, evaluation-order rules, panic-catching rules, result propagation rules, and ownership
rules apply normally.

The body that supplies built-in behavior is not Bray source.

It is not type checked as a Bray body.

It cannot be referenced, imported, reflected over, overloaded, partially applied, replaced, wrapped by name resolution,
or selected by source-level implementation rules except through the declaration surface exposed by the language rules.

The standard library can use built-in declarations like any other visible declaration.

Standard-library wrappers over built-in declarations are ordinary standard-library declarations unless an owning
language rule explicitly makes the wrapper built-in.

Implementation-specific extensions must not appear in built-in declaration scopes.

Implementation-specific extensions must not change name resolution, overload resolution, type checking, ownership
checking, contract checking, trusted guarantee checking, or the observable behavior of conforming Bray source.

Implementation-specific extensions are reached through ordinary package or target configuration mechanisms outside the
built-in declaration set.

## Navigation

- [Language index](../index.md)
- [Built-in and standard library index](../built-ins-and-standard-library.md)
- Previous: [Built-in declarations](built-in-declarations.md)
- Next: [Protected representation](protected-representation.md)
