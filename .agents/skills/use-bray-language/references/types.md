# Types

**Specification:** [Types](https://github.com/lejmer/bray/blob/develop/docs/language/types.md)

## Contents

- [Type categories and forms](#type-categories-and-forms)
- [Named types, generics, and copying](#named-types-generics-and-copying)
- [Traits](#traits)
- [Implementations and member selection](#implementations-and-member-selection)
- [Language-integration contracts](#language-integration-contracts)
- [Operator contracts](#operator-contracts)
- [Choose the type form by intent](#choose-the-type-form-by-intent)

## Type categories and forms

**Core model:** A type is the complete semantic contract for a value or access path, including valid operations, representation, initialization, ownership, borrowing, mutation, destruction, finalization, capabilities, effects, and public compatibility.

The following independent fragments assume referenced support declarations and built-in types are in scope. Empty bodies intentionally keep the focus on the accepted type surfaces.

### Scalar and built-in named types

```bray
module type_example;

func scalar_types(
    signed: (i8, i16, i32, i64, i128),
    unsigned: (u8, u16, u32, u64, u128),
    machine: (isize, usize),
    real: (r32, r64),
    complex: (c64, c128),
    flag: bool,
    character: char,
    text: string,
    done: unit,
    range: Range<i32>,
    pointer: DataPointer<u8>,
    result: Result<Value, Error>,
    run_result: RunResult<Value>,
    future: Future<Value>,
    task: Task<Value>,
) {}

func stop() -> never
{
    panic("stop");
}
```

Scalars with values are copyable and have no partial state. `never` has no values. `string` is a protected named value type. `Range<T>` is a protected named copyable value type for target-available integer `T` and carries language-defined iteration. `DataPointer<T>`, result unions, futures, and tasks each follow their built-in contracts.

The target-available scalar forms [`r16`, `r128`, `c32`, and `c256`](https://github.com/lejmer/bray/blob/develop/docs/language/built-ins-and-standard-library/conformance-catalog.md#target-available-built-in-entries) enter the usable surface when their matching `target.scalar.*` properties hold.

### Core type forms and composition

```bray
func type_forms(
    grouped: (Value),
    singleton: (Value,),
    tuple: (Value, string, usize),
    array: [Value; 4],
    shared: &Value,
    exclusive: &mut Value,
    nested: &&mut Value,
    optional: Value?,
    boxed: box Value,
    heap_boxed: box[Heap] Value,
    arena_boxed: box[ArenaStorage] Value,
    shared_view: &view Sink,
    exclusive_view: &mut view Sink,
    owned_view: box[Heap] view Sink,
    shared_slice: &[u8],
    exclusive_slice: &mut [u8],
    owned_slice: box[Heap] [u8],
    callback: func(pos value: i32) -> i32,
    compile_time: const func(pos value: i32) -> i32,
    asynchronous: async func(pos request: Request) -> Response,
    foreign: @abi(c) func(pos context: DataPointer<u8>, pos value: i32) -> i32,
) {}

trusted func trusted_callable_type(
    callback: trusted func(pos pointer: DataPointer<u8>) -> u8
        uses(raw_memory),
)
    uses(raw_memory) {}

func composed_types(
    optional_box: (box[Heap] Value)?,
    boxed_optional: box[Heap] (Value?),
    borrowed_box: &mut box[Heap] Value,
    boxed_nodes: [box[Heap] Node; 4],
) {}
```

Grouping parentheses do not create a type. A one-element tuple requires its trailing comma. The default `box T` is identical to `box[Heap] T`, while another storage policy changes type identity. Unsized slices and trait views must appear behind a borrow or owned indirection.

Fixed arrays and slice access paths have built-in `length() -> usize` and `is_empty() -> bool` methods. A fixed array returns its compile-time extent. A slice returns the runtime extent carried by its indirection.
`bytes<N>` is identical to `[u8; N]`. Local `let` bindings can write `bytes` when a byte string, element-list array,
integer-count repeated array, or already typed byte array supplies the extent. Other repeated counts need `bytes<N>`.
A byte string has that fixed array type, including `bytes<0>` for `b""`. Indexing yields `u8`, and `&value[..]`
borrows a byte slice. `char` is one Unicode scalar, excluding surrogates.

## Named types, generics, and copying

### Products, fields, and generic identity

```bray
@copy
struct Point
{
    x: r64;
    y: r64;
}

@copy
struct FixedBuffer<T, const N: usize>
    with(T: Copyable)
{
    values: [T; N];
    internal mut cursor: usize = 0;
}

struct Counter
{
    mut value: i64;
}

internal struct FILE;

@layout(stable, size = 40, align = 8)
struct NativeMutex;

@layout(c)
struct Packet
{
    length: usize;
    payload: [u8; ..];
}

func update_counter(pos mut counter: Counter)
{
    counter.value += 1;
}
```

A product field is immutable after initialization unless its declaration uses `mut`. Binding mutation authority and field mutability are separate. A bodyless struct is incomplete by default, while explicit `size` and `align` provide opaque storage. A final `[T; ..]` field gives a `@layout(c)` product flexible trailing storage. Type and const arguments are explicit, ordered, invariant parts of generic type identity. A `with(...)` clause constrains declared parameters and never introduces them.

### Closed unions, payloads, and recursive ownership

```bray
using std.ffi.c;

@copy
union Response<T>
    with(T: Copyable)
{
    Accepted(pos value: T);
    Retry(pos value: T, mut attempts: usize = 1);
    Rejected;
}

union List<T>
{
    Node(pos value: T, next: box Self);
    Empty;
}

@layout(c, tag = none)
union NativeValue
{
    Integer(value: std.ffi.c.Int);
    Floating(value: r32);
    Pointer(value: DataPointer<u8>);
}
```

A union has one active variant from a closed declared set. `@layout(c, tag = none)` stores overlapping payloads while active-variant knowledge comes from construction, flow, or a trusted fact. Payload fields are named, with `pos` granting positional construction and matching. A recursive stored ownership path must cross `box`, because borrows are non-owning and tuples, arrays, nullable forms, payloads, and generic applications remain inline.

For `T?`, use `value.is_present()` or `value.is_absent()` when only the state Boolean is needed. Use postfix `?` to propagate absence, and use a nullable match only when the payload must be bound or the states need distinct control flow. State queries borrow, evaluate the receiver once, and work for non-copyable `T`.

### Copy contracts and lifecycle boundaries

`@copy` requests compiler-derived copying for a product or union representation. Every represented part of a concrete copyable instantiation must itself be copyable. Source code never implements `Copyable`, and copy behavior never runs user code or performs fallible or resource-duplicating work. A type with `@copy` cannot declare `finalize`, `destruct`, `enter`, or `exit` lifecycle behavior.

[Named types retain declaration identity](https://github.com/lejmer/bray/blob/develop/docs/language/types/type-identity.md) even when their representations match. Structural forms derive identity from their form, subject types, and compile-time arguments. Named types, fields, traits, and inherent members are public by default.

Use a named `struct` or `union` for module-level type identity. Use `type Name;` for a trait-selected type output and `type Name = Value;` for the associated binding in an implementation.

## Traits

### Trait inputs and every member category

```bray
trait Collection<Item, const LIMIT: usize>
    with(Item: Copyable)
{
    const CATEGORY: u8;
    const MAXIMUM: usize = LIMIT;

    type Cursor;

    predicate valid(value: &Self);

    predicate empty(value: &Self) = !valid(value);

    func count() -> usize;

    func is_empty() -> bool
    {
        return self.count() == 0;
    }

    mut func push(pos item: Item);

    consume func into_cursor() -> Cursor;

    consume mut func normalize() -> Self;

    static func create() -> Self;
}

trait Managed<Lease>
{
    finalize() -> Result<unit, CleanupError>;

    destruct();

    enter() -> Result<Lease, EnterError>;

    exit(scoped: Lease) -> unit;
}
```

Trait parameters are application inputs. Constant-valued and type-valued members are implementation-selected outputs. Type-valued members are usable only through their defined associated-type surfaces. Callable and constant members may be required or defaulted, predicate members may be required or trait-defined, and lifecycle requirements use `finalize`, `destruct`, or paired `enter` and `exit` declarations.

### Trait views and static constraints

```bray
func first<I>(pos mut iterator: I) -> I(Iterator).Element?
    with(I: Iterator)
{
    return iterator.next();
}

func same_element<A, B>(left: A, right: B)
    with(A: Iterator, B: Iterator, A(Iterator).Element == B(Iterator).Element) {}

func write_generic<S>(pos sink: S, pos message: string)
    with(S: Sink)
{
    sink.write(message);
}

func write_dynamic(pos sink: &view Sink, pos message: string)
{
    sink.write(message);
}

func selected_capacity() -> usize
{
    return PacketBuffer(HasCapacity).CAPACITY;
}

predicate selected_valid(value: &PacketBuffer) = PacketBuffer(BufferContract).valid(value);
```

Traits are compile-time behavioral contracts, not storable value types. Generic constraints retain the concrete type. A `view TraitApplication` hides it and dispatches through one implementation witness. Qualified members use `Subject(Trait).Member`, with grouped subjects such as `(&T)(Iterable).Element` for borrow implementations.

### Trait refinements

```bray
trait PureShape = Shape
{
    func area() -> r64
        executes(pure, total);
}

func total_area<S>(pos shapes: &[S]) -> r64
    with(S: PureShape)
    executes(pure, total)
{
    let mut sum: r64 = 0.0;
    let mut index: usize = 0;

    while index < shapes.length()
    {
        sum += shapes[index].area();
        index += 1;
    }

    return sum;
}

impl Limit<I, E>(Iterator)
    with(I: Iterator, I(Iterator).Element == E)
{
    type Element = E;

    mut func next() -> E?
        borrows(&mut self)
        when(I: IndependentIterator)
        {
            borrows(self)
        }
    {
        if self.remaining == 0
        {
            return none;
        }

        self.remaining -= 1;

        return self.source.next();
    }
}
```

A [refinement](https://github.com/lejmer/bray/blob/develop/docs/language/types/traits.md#trait-refinements) restates members of one trait with stronger contracts. Nothing implements it. A type meets it when its implementation's own member declarations promise at least as much, so state the strong contract on the member itself: `-> Ordering` for a total `compare`, and `borrows(self)` on a `next` whose elements depend only on what the cursor holds. Ask for a refinement in `with(...)`, and pass it on from parts with a `when(...)` guard. Use the built-in `TotalOrder<T>` for sorting and ordered keys, `IndependentIterator` to keep elements while a cursor advances, and `CountedIterator` when a cursor must always know how many elements are left.

## Implementations and member selection

### Inherent, unnamed, named, generic, and borrow subjects

```bray
impl Sequence<T>
    with(T: Copyable)
{
    type Cursor = SequenceCursor<T>;

    func count() -> usize
    {
        return self.length;
    }

    static func empty() -> Self
    {
        return Sequence
        {
            length = 0
        };
    }
}

impl Point(Equatable<Point>)
{
    func equals(pos other: &Point) -> bool
    {
        return self.x == other.x && self.y == other.y;
    }
}

impl BorrowedSequenceCursorIterator = BorrowedSequenceCursor<T>(Iterator)
{
    type Element = &T;

    mut func next() -> Element?
    {
        return none;
    }
}

impl BorrowedSequenceIterable = &Sequence<T>(Iterable)
{
    type Element = &T;
    type Cursor = BorrowedSequenceCursor<T>;

    consume func iterate() -> Cursor
    {
        return BorrowedSequenceCursor<T>.from(self);
    }
}

impl MutableSequenceIterable = &mut Sequence<T>(Iterable)
{
    type Element = &mut T;
    type Cursor = MutableSequenceCursor<T>;

    consume func iterate() -> Cursor
    {
        return MutableSequenceCursor<T>.from(self);
    }
}

func accept_cursor(cursor: Sequence<u8>.Cursor) {}
```

An inherent implementation can be declared only by the named type's owning package. Trait implementations can target a named type, an inferred generic subject, `&T`, or `&mut T`. Generic implementation parameters are inferred from the subject and trait application, never from `with(...)` alone.

### Exact trait applications and implementation overload families

```bray
internal trait Reader<Mode>
{
    type Element;

    mut func read_next() -> Element?;
}

impl BufferBytesReader = Buffer(Reader<Bytes>)
{
    type Element = u8;

    mut func read_next() -> Element?
    {
        return none;
    }
}

impl BufferLinesReader = Buffer(Reader<Lines>)
{
    type Element = Line;

    mut func read_next() -> Element?
    {
        return none;
    }
}

internal overload Buffer(Reader) =
{
    BufferBytesReader,
    BufferLinesReader,
}

impl SharedBufferBytesReader = &Buffer(Reader<Bytes>)
{
    type Element = u8;

    mut func read_next() -> Element?
    {
        return none;
    }
}

impl SharedBufferLinesReader = &Buffer(Reader<Lines>)
{
    type Element = Line;

    mut func read_next() -> Element?
    {
        return none;
    }
}

overload (&Buffer)(Reader) =
{
    SharedBufferBytesReader,
    SharedBufferLinesReader,
}

func read_byte(pos mut buffer: Buffer) -> u8?
{
    return buffer(Reader<Bytes>).read_next();
}
```

Trait satisfaction requires an explicit participating implementation for the exact `(ImplementingSubject, TraitApplication)` key. Multiple applications of one generic trait for a subject require named implementations and an explicit implementation overload family, and a borrow subject groups its prefix as in `(&Buffer)`. Every overload declaration with the same subject and trait extends one family, in any module or package, and built-in implementations are already members, so `overload u16(CheckedConvertTo) = { PortConversion }` adds a source arm next to the built-in integer conversions. Overlapping keys are rejected, and Bray never ranks one implementation as more specific. Expected types, result types, ownership availability, and apparently narrower constraints never select an implementation, conversion, operator, or overload arm.

## Language-integration contracts

Built-in traits connect ordinary implementations to selected language forms:

| Surface           | Exact contract                                                                                                                                                                                                                                                                                              |
|-------------------|-------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------|
| Owned indirection | [`Storage<T>`](https://github.com/lejmer/bray/blob/develop/docs/language/types/type-forms.md#owned-indirection-type-form) supplies creation, shared and mutable projection, destruction, and release for `box[S] T`. Pass storage construction arguments after the contained value in `box[S](value, ...)`. |
| Iteration         | [`Iterable`](https://github.com/lejmer/bray/blob/develop/docs/language/types/implementations.md#iteration-traits) selects `Element` and `Cursor`, and that cursor satisfies `Iterator` with the same `Element`. `iterate` consumes the selected source access into the cursor.                              |
| Element indexing  | [`ElementIndex<Selector>` and `MutableElementIndex<Selector>`](https://github.com/lejmer/bray/blob/develop/docs/language/expressions/index-access-expressions.md) select shared or mutable element projection and their associated `Output`.                                                                |
| Slice indexing    | [`SliceIndex<Bound>` and `MutableSliceIndex<Bound>`](https://github.com/lejmer/bray/blob/develop/docs/language/expressions/index-access-expressions.md) select shared or mutable range projection and their associated `Output`.                                                                            |

Indexing selects an exact contract from the subject type, requested access capability, selector shape, and selector expression types, then takes the reached type from the selected `Output`.

## Operator contracts

```bray
impl Vec2Add = Vec2(Add<Vec2>)
{
    type Output = Vec2;

    func add(pos rhs: &Vec2) -> Output
    {
        return Vec2
        {
            x = self.x + rhs.x,
            y = self.y + rhs.y,
        };
    }
}
```

Overloadable tokens use a closed built-in trait set whose shared-receiver operations preserve both operands. `==` calls `Equatable<Rhs>.equals`, `!=` uses its Boolean inverse, and `<`, `<=`, `>`, and `>=` derive from `Comparable<Rhs>.compare` and its `Ordering` result. The built-in methods `reverse` and `then` of `Ordering` exchange the operands of a comparison and add a comparison that decides ties, such as `left_name.compare(&right_name).then(left_age.compare(&right_age))`.

## Choose the type form by intent

| Intent                                | Bray type surface                                                                                                                                          | Decisive rule                                                                                                                |
|---------------------------------------|------------------------------------------------------------------------------------------------------------------------------------------------------------|------------------------------------------------------------------------------------------------------------------------------|
| Store named fields                    | [`struct`](https://github.com/lejmer/bray/blob/develop/docs/language/types/product-types.md)                                                               | Fields form one primary representation and are immutable after initialization unless declared `mut`.                         |
| Represent closed alternatives         | [`union`](https://github.com/lejmer/bray/blob/develop/docs/language/types/union-types.md)                                                                  | Exactly one declared variant is active, and only its payload is initialized.                                                 |
| Parameterize type identity            | [Type and `const` generics](https://github.com/lejmer/bray/blob/develop/docs/language/types/generic-types.md)                                              | Arguments are explicit, ordered, invariant, and checked against declared `with(...)` constraints.                            |
| Borrow storage without ownership      | [`&T` or `&mut T`](https://github.com/lejmer/bray/blob/develop/docs/language/types/type-forms.md#borrow-type-forms)                                        | Each borrow layer carries its own lifetime, capability, aliasing, and mutation contract.                                     |
| Represent optional presence           | [`T?`](https://github.com/lejmer/bray/blob/develop/docs/language/types/type-forms.md#nullable-type-form)                                                   | Use state queries for Boolean tests, `?` for propagation, and patterns only when binding or branching by state.              |
| Own separately stored data            | [`box T` or `box[S] T`](https://github.com/lejmer/bray/blob/develop/docs/language/types/type-forms.md#owned-indirection-type-form)                         | The storage policy owns allocation and projection behavior, and `box` is the recursive ownership boundary.                   |
| Hide a concrete implementation        | [`view TraitApplication`](https://github.com/lejmer/bray/blob/develop/docs/language/types/type-forms.md#trait-view-type-form) behind `&`, `&mut`, or `box` | A view is unsized and exposes only one exact trait surface through its witness.                                              |
| Store a fixed homogeneous sequence    | [`[T; N]`](https://github.com/lejmer/bray/blob/develop/docs/language/types/type-forms.md#fixed-size-array-type-form)                                       | Positive compile-time length is part of the type and each element retains independent initialization state.                  |
| Access a runtime-length sequence      | [`[T]`](https://github.com/lejmer/bray/blob/develop/docs/language/types/type-forms.md#slice-type-form) behind `&`, `&mut`, or `box`                        | A slice is unsized, contiguous, and never resizable by itself.                                                               |
| Combine ordered heterogeneous values  | [`(T1, T2)`](https://github.com/lejmer/bray/blob/develop/docs/language/types/type-forms.md#tuple-type-form)                                                | Arity and element order define identity, while `(T,)` is distinct from grouped `(T)`.                                        |
| Store callable behavior               | [`func(...) -> R`](https://github.com/lejmer/bray/blob/develop/docs/language/types/type-forms.md#callable-type-form)                                       | Names, `pos`, modes, ABI, effects, requirements, and result behavior all belong to callable identity.                        |
| Define reusable behavior              | [`trait` plus `impl`](https://github.com/lejmer/bray/blob/develop/docs/language/types/traits.md)                                                           | Matching member names do not imply satisfaction. One participating exact implementation is required.                         |
| Request implicit value copying        | [`@copy`](https://github.com/lejmer/bray/blob/develop/docs/language/types/copy-contracts.md)                                                               | Copying is compiler-derived, infallible, and available only when the concrete representation has no conflicting obligations. |
| Attach whole-value lifecycle behavior | [`construct`, `finalize`, `destruct`, `enter`, or `exit`](https://github.com/lejmer/bray/blob/develop/docs/language/types/lifecycle-declarations.md)       | Lifecycle declarations belong to the named type surface and interact with every represented value obligation.                |

**Remember:** Named types preserve identity, generic arguments are explicit and invariant, structural forms carry their own ownership and storage rules, traits require explicit implementations, views require an indirection boundary, and operators exist only through their exact built-in contracts.
