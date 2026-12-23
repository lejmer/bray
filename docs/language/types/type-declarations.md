# Type declarations

Syntax follows the [type declarations grammar](../syntax-grammar.md#type-declarations).

A **type declaration** introduces a named type.

Product types are declared with `struct`.

Union types are declared with `union`.

```bray
struct Point
{
    x: r64;
    y: r64;
}

union Shape
{
    Circle(center: Point, radius: r64);
    Rectangle(min: Point, max: Point);
    Empty;
}
```

A bodyless struct declares a named type with no forgeable fields.

```bray
struct File;

@layout(stable, size = 40, align = 8)
struct NativeMutex;
```

Without an explicit size and alignment, the type is incomplete and cannot exist by value. With a valid opaque layout, it
can occupy storage while remaining structurally inaccessible. Bodyless structs have no implicit constructor and cannot
be structurally constructed or matched.

A type declaration defines the type's primary semantic surface.

A type declaration can contain representation members, lifecycle declarations, constructors, and other type-owned
declarations according to the rules for that type category.

The complete type-associated surface combines those direct members with members from inherent implementations owned by
the type's semantic owner. Aggregation preserves each member's original declaration identity and follows the conflict,
applicability, visibility, and ordering rules defined by
[Implementations](implementations.md#type-associated-member-aggregation).

A type declaration can be `public` or `internal`.

`public` is the default visibility.

```bray
public struct Point
{
    x: r64;
    y: r64;
}

internal struct ParserState
{
    position: usize;
}
```

A public type is part of the public API surface of its module or package.

An internal type is accessible within its defining package. Access from a consuming package requires explicit
internal-use acknowledgement under [visibility and reachability](../declarations/visibility-and-reachability.md).

## Type requirements

A `requires(...)` clause on a `struct` or `union` lists conditions that are true of every value of the type.

```bray
struct Range
    requires(self.start <= self.end)
{
    mut start: u32;
    mut end: u32;
}
```

The conditions can be ordinary or trusted. They are about the value, which they name with `self`, or about every context
that the value can exist in, such as `main_thread_execution()`.

Code that uses a whole value can rely on its type's requirements. The type's own finalizer and destructor can also rely
on them.

Code that creates a value, or changes something that a requirement depends on, must prove the requirements before the
whole value is used again. A whole value is used when it is moved, copied, borrowed, passed, returned, stored or
replaced, and when its finalizer or destructor runs. A value that the code doesn't use again must still meet them when
the body completes normally. A declaration that receives a value by `&mut` must also prove them before it completes.

A panic or a cancellation can end a body early. A value that the body changes through a borrow, such as a `&mut`
parameter or the value behind a lock guard, must therefore meet its requirements at every point where that can happen,
because other code can still use it. A value that the body owns must meet them there when its finalizer or destructor
runs. Otherwise nothing uses it again after the panic or the cancellation.

Between those points, the requirements can be false:

```bray
func clear(pos range: &mut Range)
{
    range.end = 0;
    range.start = 0;
}
```

This function is rejected. The addition can panic while `range.start` is greater than `range.end`:

```bray
func move_to(pos range: &mut Range, start: u32, length: u32)
{
    range.start = start;
    range.end = start + length;
}
```

It is accepted when it computes the sum before it changes `range`.

A finalizer must leave the requirements true. A destructor doesn't have to.

What the type's own finalizer and destructor require must follow from the type's requirements. A value can therefore end
wherever it exists.

[Contract reasoning](../contracts-and-trust/contract-reasoning.md) defines how the requirements are proven. They can't
contain a [contract assertion](../contracts-and-trust/preconditions-and-postconditions.md#asserted-conditions).

A type declaration can't have an `ensures(...)` or `when(...)` clause.

## Types that contain themselves

A type can't contain itself through storage that it ends, that others can reach too, and that can change behind a shared
borrow. A value could then end up inside its own content, and nothing would end it. The
[table of basic types](../targets-layout-abi-and-raw-memory/memory-field-types.md#what-the-basic-types-contain) says
which storage that is.

```bray
struct Message
{
    inbox: std.channel.Receiver<Message>; // error
    reply: std.channel.Sender<Message>;   // valid, because a sender doesn't own the messages
}
```

## Navigation

- [Language index](../index.md)
- [Types index](../types.md)
- Previous: [Scalar Types](scalar-types.md)
- Next: [Generic types](generic-types.md)
