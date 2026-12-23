# Path expressions

Syntax follows the [paths grammar](../syntax-grammar.md#paths).

A **path expression** is an expression formed by connecting path components with `.`.

```bray
math.sin
point.x
pkg.api.Type
Shape.Circle
pair.0
```

Bray uses `.` for package paths, module paths, type paths, associated declarations, variant access, field access, tuple
element projection, method access, static function access, and nested access. The `.*` selector names the
[target](#target-paths) of an indirection.

The meaning of each path expression follows from the resolved left-hand entity and the selected right-hand component.

The left-hand side of `.` can resolve to:

- a package,
- a module,
- a type,
- a trait or trait application,
- a union type,
- a value,
- an access path,
- a box or other type-form value,
- another path-capable compile-time entity.

The result of a path expression can be:

- another path-capable entity,
- a field access path,
- a tuple element access path,
- a target access path,
- a callable declaration,
- a callable value,
- a union variant constructor,
- a product-static or thread-local static access path,
- a no-payload union variant value,
- a static function,
- a method candidate,
- a type-level entity,
- a module entity,
- a package entity,
- another compile-time entity.

---

## Package and module paths

A package or module path selects a module path component or declaration from the preceding package or module's ordinary
name surface.

```bray
pkg.api.Type
pkg.api.function
math.sin
```

Package and module paths are compile-time paths.

Packages and modules are path lookup providers and declaration containers. They are not separate lookup namespaces in
which a name can coexist with an otherwise conflicting ordinary name.

They do not execute code.

They do not initialize modules.

Selecting a static declaration through a package or module path demands the closed static instance and produces its
access path. A re-exported path preserves the declaration and instance identity rather than creating another storage
location.

They do not introduce unqualified names.

A named path into another logical module requires a matching `using` declaration. This applies within the current
package and across package boundaries. Sharing a dotted parent path does not make a module available. A fully qualified
path identifies the target but does not declare the dependency.

References within the same logical module need no self-import. Dependency coverage follows the namespace path written
at the reference, including a re-exported path. Selecting a value's members does not itself name its provider module.
See [Using declarations](../modules-and-packages/using-declarations.md).

```bray
using geometry.shapes;

func area(circle: geometry.shapes.Circle) -> r64
{
    ...
}
```

`using` declares that a module, package path, or declaration path is intentionally used by the current module.

`using` participates in dependency checking, visibility checking, and internal-use acknowledgement.

`using` does not introduce unqualified names.

`using` does not execute code.

`using` does not extend overload sets, conversions, operators, or behavioral contracts except through explicitly
referenced paths.

---

## Internal path access

A path that reaches an internal declaration from a consuming package requires acknowledgement under
[visibility and reachability](../declarations/visibility-and-reachability.md).

Call-site acknowledgement uses `internal`.

```bray
using some.api;

let x = internal some.api.helper();
```

Module-level acknowledgement uses `using internal`.

```bray
using internal some.api.helper;
```

`using internal` acknowledges use of specific internal modules, declarations, or declaration paths.

`using internal` applies to specific modules, declarations, or declaration paths rather than entire packages.

Acknowledgement is lexical.

Acknowledgement does not propagate through re-exports.

Re-exporting an internal declaration requires its own explicit acknowledgement and produces an internal export unless
exposed through a public wrapper.

The [module and package rules](../modules-and-packages.md) define export and internal re-export behavior.

A public API exposes internal declarations only through an explicit public wrapper that removes the internal declaration
from the public signature.

---

## Type paths

A path whose left-hand side is a type selects a type-associated declaration.

```bray
Point.origin
Buffer.from_bytes
Shape.Circle
ParseResult<i32>.EndOfInput
```

Type-associated declarations include constants, type-valued members, predicates, static functions, named constructors,
union variants, and other declarations associated with the type by type declarations, implementations, or behavioral
contracts.

A static function path can be called.

```bray
Point.origin()
```

A union payload variant path can be used as a variant construction expression.

```bray
Shape.Circle(center = origin, radius = 1.0)
```

A no-payload union variant path produces the corresponding union value.

```bray
ParseResult<i32>.EndOfInput
```

No-payload union variant construction uses no parentheses.

A type path can be used in compile-time contexts without producing a runtime value.

---

## Expected-type variant references

A leading-dot variant path refers to a variant of the expected union type.

```bray
.Circle(center = origin, radius = 1.0)
.Empty
```

A leading-dot variant path is valid when the expression context provides a known expected union type and that union
contains the named variant.

A leading-dot payload variant path participates in union variant construction.

A leading-dot no-payload variant path produces the no-payload variant value.

An unqualified name can also refer to a variant of the expected union type.

```bray
let circle: Shape = Circle(center = origin, radius = 1.0);
let empty: Shape = Empty;
```

Ordinary lexical value and callable lookup takes precedence over contextual unqualified variant lookup. Contextual
lookup is attempted only when ordinary lookup finds no declaration and the expression has a known concrete expected
union type.

Contextual lookup does not add variants to lexical scope, search visible unions, infer a union from a variant name, or
use the expected type to select overload or implementation candidates.

If the expected union type is absent, the full union path is required.

```bray
Shape.Circle(center = origin, radius = 1.0)
Shape.Empty
```

Expected-type propagation can make contextual unqualified variant references available inside `box(...)` construction
expressions.

```bray
let node: box List<i32> = box(Empty);
```

Here the expected type `box List<i32>` gives `box(...)` an inner expected type `List<i32>`, and `Empty` resolves as a
variant of `List<i32>`.

---

## Field paths

A path whose left-hand side is a value or access path can select a field.

```bray
point.x
point.y
```

A field path produces an access path to the selected field when the subject expression provides an access
path with the authority required by the selected operation under
[storage and access paths](../ownership-and-borrowing/storage-and-access-paths.md).

Field access observes, borrows, mutably borrows, moves, copies, consumes, or assigns through the selected field
according to the operation context.

Observation of a field requires observe capability.

Mutable access to a field requires mutation authority over the reached storage and a field contract that permits
mutation.

Fields are immutable by default.

A field declared `mut` can be mutated through a mutable access path permitted by
[storage and access paths](../ownership-and-borrowing/storage-and-access-paths.md).

A mutable binding grants mutation authority over the binding's access path. Field mutability still controls mutation of
the reached field.

Field paths can be chained.

```bray
rectangle.min.x
```

Each component in the chain is checked in order.

The result of each component becomes the left-hand side for the next component.

Field access through a union payload requires active-variant refinement proving that the selected payload exists.

A payload field can be accessed by name only when a single variant of the union declares a field with that name. If
several variants declare it, the name is ambiguous, even when the active variant is known. Use a
[union variant pattern](../patterns/union-variant-patterns.md) to access such a field.

Field access through a borrow or a box selects a field of its target, as [implicit
projection](#implicit-projection) describes.

---

## Tuple element paths

A path whose left-hand side is a tuple value or tuple access path can select a tuple element by position.

```bray
pair.0
pair.1
```

The right-hand component is a decimal element position.

The element position is checked statically.

The selected position must be within the tuple arity.

A tuple element path produces an access path to the selected element when the subject expression provides an
access path with the authority required by the selected operation under
[storage and access paths](../ownership-and-borrowing/storage-and-access-paths.md).

Tuple element projection observes, borrows, mutably borrows, moves, copies, consumes, or assigns through the selected
element according to the operation context.

Observation of a tuple element requires observe capability.

Mutable access to a tuple element requires mutation authority over the reached storage.

Tuple element paths can be chained with other path components.

```bray
entry.0.name
entry.1.0
```

Tuples do not support bracket indexing or slicing.

```bray
pair[0]     // invalid
pair[0..1]  // invalid
```

Arrays and slices use bracket indexing and slicing. Tuples use dot-number projection.

---

## Target paths

A **target path** `p.*` names the target of the indirection that `p` holds. `.*` is a member selector, like a field name
or a tuple element position. It is valid wherever an access path is valid: in an expression, an assignment destination,
the operand of a borrow expression, an entry of a `borrows(...)` or `writes(...)` clause, and a predicate argument.

```bray
func reset(pos slot: &mut Counter)
{
    slot.* = { value = 0, };
}
```

The assignment replaces the whole `Counter` that `slot` borrows. `slot = ...` would instead assign the parameter
binding, which is immutable.

`.*` applies to these types:

- For `&T` and `&mut T`, `p.*` names the borrowed value. Its authority comes from the borrow, so it is shared for `&T`
  and mutable for `&mut T`.
- For `box[S] T`, `p.*` names the stored value. Access to it goes through the policy's `Storage<T>.borrow` and
  `Storage<T>.borrow_mut`, whose contracts the language defines, so it needs no trust.
- For `DataPointer<T>`, `p.*` names a [raw place](#raw-places).

When the target is unsized, such as `[T]` or `view Trait`, `p.*` names that place. It can be borrowed, indexed, sliced
or used as a method receiver, as in `p.*[i]` and `&p.*[a..b]`, but it is never a by-value operand.

No other type is an indirection, and programs can't define `.*` for their own types. `.*` on `Guarded<T>`, `Atomic<T>`,
`T?` or a callable value is rejected. `OwnedPointer<T>`, `SharedPointer<T>` and `SharedOwner<T>` are ordinary structs,
so the target of one is `p.address.*`.

Each `.*` follows one indirection. For `pp: &&Counter`, `pp.*` names the inner borrow and `pp.*.*` names the `Counter`.
`.*` combines with the other postfix forms. `opt?.*` names the target of the present value of `opt`, and `try x.*` is
`try (x.*)`. `.*` directly followed by `*` is rejected, so `x.* ** 2` raises the target to the power 2 and `x.**2` is
an error.

A target path follows the rules of the storage it names:

- Moving out of the target of a borrow is rejected. Copying a copyable target is allowed.
- Moving out of the target of a box is a [partial move](../ownership-and-borrowing/partial-moves.md) of the box. An
  assignment can't put a value back into the target or into a part that moved out of it. A new box can replace the old
  one.
- Assigning a whole value to `p.*` disposes the old target, as
  [replacement](../lifecycle/partial-values-and-replacement.md) describes.
- `&c.*` and `&mut c.*` [reborrow](../ownership-and-borrowing/reborrowing-and-borrow-values.md) the target of `c`. For
  `c: &mut T`, `&c.*` is the explicit shared reborrow that an [implementation for
  `&T`](../types/implementations.md#trait-implementation-subjects) needs.
- A target path has the root of `p`, so it depends on that root. Ending a borrow never ends its target.
- `match c.* { ... }` matches the borrowed value of `c`. Patterns have no `.*` form.

### Implicit projection

Field access, indexing, slicing and method calls on a borrow or a box select on its target. For `counter: &mut Counter`,
`counter.value` and `counter.*.value` name the same field, and `items[0]` on `items: box[Heap] [u8]` names an element of
the stored slice.

Raw pointers have no implicit projection. An access through a raw pointer always shows `.*` or `[i]`.

### Raw places

For `p: DataPointer<T>`, `p.*`, `p[i]` and `p[a..b]` are trusted places with the root of `p`. `p.*` names the `T` at
the address, `p[i]` names the `T` at element offset `i`, and `p[a..b]` names the `[T]` range from element `a` up to,
but not including, element `b`. Raw pointers still have no arithmetic syntax and no implicit field access.

A use of a raw place is a raw memory access. It needs the `raw_memory` capability, like the built-in operations, and
these [trusted caller obligations](../contracts-and-trust/trusted-caller-obligations.md), stated with the [raw memory
predicates](../targets-layout-abi-and-raw-memory/raw-memory-predicates-and-capabilities.md) for the pointer to the
element that the place starts at:

- Observing `p.*` or `p[i]`, by copy or move, needs the requirements of
  [`read`](../targets-layout-abi-and-raw-memory/raw-memory-access-and-copying.md).
- Assigning to `p.*` or `p[i]` needs `valid_write`, `aligned_for` and `initialized_as`, and disposes the old value.
  Initializing uninitialized storage still uses `write`.
- A field of a raw place, such as `p.*.f`, needs the same as the whole target when it is observed, assigned or
  borrowed.
- A shared borrow of `p.*` or `p[i]` needs `valid_read`, `aligned_for`, `initialized_as`, `shared_alias_valid`,
  `epoch_current`, `synchronized_access`, `movement_stable` and `finalization_pending`, each with the count 1. A mutable
  borrow needs `valid_write` and `exclusive_alias_valid` in place of `valid_read` and `shared_alias_valid`. Borrowing
  also needs the `unchecked_alias` capability.
- A borrow of `p[a..b]` needs `a <= b` and the same conditions for the pointer to element `a`, with the count `b - a`
  in place of 1, and `initialized_range_as` in place of `initialized_as`.

A borrow of a raw place depends on the root of `p`. A trusted declaration can also return such a borrow, or a value
that holds one. Its result then depends on what the declaration says its result can depend on, as [result
dependencies](../ownership-and-borrowing/dependency-contracts.md#result-dependencies) describe, and the declaration
vouches that the target lives that long.

For `values: DataPointer<u32>`:

```bray
let first: u32 = trusted values[0];
trusted values.* = first + 1;
```

Naming a raw place in a `borrows(...)` or `writes(...)` entry or as a predicate argument accesses nothing and needs no
trust.

---

## Method paths and method calls

A path whose left-hand side is a value or access path can select a method candidate.

```bray
buffer.length
buffer.clear
point.distance_to
```

A method call expression calls the selected method candidate.

```bray
buffer.length()
buffer.clear()
point.distance_to(p)
```

The method receiver is supplied by the left-hand expression.

Method resolution is defined in [Method call expressions](method-call-expressions.md).

The method receiver can be qualified by an exact trait application to select a trait implementation before method
lookup.

```bray
buffer(Reader<Bytes>).read_next()
```

This is a trait-qualified receiver expression.

It is not a runtime call, cast, conversion, or wrapper construction.

The parenthesized name must resolve to a trait application. When it resolves to a value, the expression is an ordinary
call followed by member access, as in `projected(reference).value`. The distinction follows ordinary name lookup rules.

A method path used without a call does not implicitly produce a callable value that captures the receiver.

```bray
let f = buffer.clear; // invalid
```

Use a lambda with an explicit receiver parameter to create a callable value that calls a method when invoked.

```bray
let clear_buffer = lambda (pos target: &mut Buffer)
{
    target.clear();
};
```

---

## Static paths and static calls

A path whose left-hand side is a type, trait application, module, or package can select a static function.

```bray
Point.origin
Buffer.from_bytes
math.sin
```

A static function path can be called.

```bray
Point.origin()
Buffer.from_bytes(bytes)
math.sin(angle)
```

A static function call has no `self` receiver.

Static functions declared in trait or implementation contexts use `static func`.

```bray
static func origin() -> Point
{
    return Point { x = 0.0, y = 0.0, };
}
```

---

## Path expressions and call syntax

A path expression can be the callee of a call expression.

```bray
math.sin(angle)
Point.origin()
Shape.Circle(center = origin, radius = 1.0)
```

[Argument binding](arguments.md) defines named and positional call arguments.

```bray
add(left = 1, right = 2)
print("hello")
fit(data_frame, max_iterations = 10)
```

Callable-like construction forms use named arguments where field or parameter identity matters.

Struct construction fields use names.

Union variant payload fields use names unless the selected payload field permits positional construction.

Named constructors and static functions use the call surface defined by their parameter declarations.

Tuple expressions and array expressions are structural expressions and use positional element syntax because their
element positions are their structure.

---

## Path expressions and assignment

A path expression that produces an assignable access path can be the destination of assignment.

```bray
point.x = 1.0;
counter.value += 1;
```

Assignment through a path requires mutation authority over the destination access path.

Assignment through a field path requires the reached field to permit mutation.

Assignment through an active union payload field requires active-variant refinement.

Assignment to a target path requires mutation authority over the target, such as a `&mut` borrow or a box reached
through a mutable access path.

On normal completion, assignment returns `unit`.

Assignment invalidates conditions that depend on the previous value or mutated storage.

---

## Path expressions and ownership

A path expression that produces an access path participates in ownership checking.

Observing a path expression preserves ownership.

Borrowing a path expression creates a borrow of the reached storage.

Mutably borrowing a path expression requires mutation authority and [borrow
compatibility](../ownership-and-borrowing/borrow-rules.md).

Moving from a path expression moves the reached value when the reached value is owned and the type is not copied
instead.

Copying from a path expression requires the reached type to satisfy the copy contract.

Consuming through a path expression requires ownership of the reached value.

Moving a field or payload through a path expression can partially move the containing value.

A partially moved containing value cannot be used as a complete value until reinitialized or consumed by a rule that
accounts for its state.

---

## Path expressions and contract reasoning

A path expression can use and refine conditions at that program point.

Examples:

- active union variant conditions enable payload field access,
- borrow conditions determine whether a path can be borrowed or mutably borrowed,
- initialization conditions determine whether a path can be used,
- trusted guarantees can permit trusted operations reached through paths,
- visibility and internal-use conditions determine access to internal declarations.

A path expression can make guarantees unavailable when it is used to move, consume, assign, mutably borrow, destroy,
finalize, or otherwise change reached storage.

A path expression that only observes stable storage preserves conditions that remain true under observation.

---

## Path resolution failures

A path expression is rejected when resolution fails.

Resolution fails when:

- the path names another module without a matching `using` declaration,
- a path component does not exist on the resolved left-hand entity,
- the component exists but is not visible,
- the component is internal and lacks required acknowledgement,
- the component is ambiguous,
- the selected operation requires capabilities that are unavailable,
- the selected operation requires conditions that are absent,
- the selected operation is not valid for the left-hand entity kind,
- the path would expose an internal declaration through a public API without an explicit public wrapper.

Path resolution errors are reported during binding and checking.

## Navigation

- [Language index](../index.md)
- [Expressions index](../expressions.md)
- Previous: [Name expressions](name-expressions.md)
- Next: [Index access expressions](index-access-expressions.md)
