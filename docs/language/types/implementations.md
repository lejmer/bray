# Implementations

Syntax follows the [implementation declarations grammar](../syntax-grammar.md#implementation-declarations).

An **implementation** declares behavior for a type. An inherent implementation adds behavior associated with the type,
while a trait implementation fulfills a trait application. Both forms use `impl`.

An inherent implementation is written as `impl Type`. It does not add fields to the type's primary representation.

```bray
impl Point
{
    func distance_to(pos other: &Self) -> r64
    {
        ...
    }

    static func origin() -> Point
    {
        ...
    }
}
```

A trait implementation can be unnamed or named. An unnamed trait implementation is written as
`impl ImplementingSubject(TraitApplication)`.

```bray
impl Point(Equatable<Point>)
{
    func equals(pos other: &Self) -> bool
    {
        ...
    }
}
```

A named trait implementation is written as `impl ImplementationName = ImplementingSubject(TraitApplication)`.

```bray
impl PointEquatable = Point(Equatable<Point>)
{
    func equals(pos other: &Self) -> bool
    {
        ...
    }
}
```

`ImplementationName` is the implementation identity. It is not a type, a type alias, or a wrapper around the
implementing subject. The implementing subject before the parentheses determines `Self`, the receiver type, and the
storage being implemented for. The trait application inside the parentheses determines the contract being fulfilled.

For a generic trait application:

```bray
impl Point(Comparable<Point>)
{
    func compare(pos rhs: &Point) -> Ordering
    {
        ...
    }
}
```

For a generic implementing subject:

```bray
impl BufferEquatable = Buffer<T>(Equatable<Buffer<T>>)
{
    func equals(pos other: &Self) -> bool
    {
        ...
    }
}
```

A trait implementation makes the implementing subject satisfy the specified trait application.

Trait satisfaction is explicit.

An implementing subject satisfies a trait application through an accepted participating implementation declaration for
that exact subject and trait application.

Matching member names and signatures alone gives no trait satisfaction.

## Inherent implementation ownership

A source type's defining package owns its inherent implementation surface.

Only that package can declare an inherent implementation for the type. The implementation can appear in any module
included in the selected source graph for the package product.

A built-in type is owned by the language. Source and standard-library packages cannot add inherent implementations to a
built-in type unless an owning language rule explicitly assigns that authority.

Trait implementations remain the extension mechanism for behavior declared outside the semantic owner of a type.

Every enabled inherent implementation from the owning package's selected source graph contributes automatically to the
associated type. A `using` declaration or export does not activate or deactivate an inherent implementation.

## Trait implementation subjects

An implementation subject is the entity being implemented for.

Inherent implementations require a named type subject.

Trait implementation subjects can be:

- a named type subject,
- a generic named type subject,
- an inferred implementation parameter used as a type subject,
- a type-form subject.

A type-form subject is any [type form](type-forms.md): a borrow, a nullable type, a tuple, an array, a slice, an owned
indirection, a trait view, or a callable type. Its parts can be named types or inferred implementation parameters.

These are distinct exact implementation subjects:

```bray
impl VecReadIterable = &Vec<T>(Iterable)
{
    type Element = &T;
    type Cursor = VecReadCursor<T>;

    consume func iterate() -> Cursor
    {
        ...
    }
}

impl VecWriteIterable = &mut Vec<T>(Iterable)
{
    type Element = &mut T;
    type Cursor = VecWriteCursor<T>;

    consume func iterate() -> Cursor
    {
        ...
    }
}

impl VecMoveIterable = Vec<T>(Iterable)
{
    type Element = T;
    type Cursor = VecMoveCursor<T>;

    consume func iterate() -> Cursor
    {
        ...
    }
}
```

`Vec<T>`, `&Vec<T>`, and `&mut Vec<T>` are three different implementing subjects.

An implementation for `&T` does not make `T` satisfy the same trait application.

An implementation for `&mut T` does not make `&T` satisfy the same trait application.

A value of type `&mut T` can reach an implementation for `&T` only when ordinary expression rules create an explicit
shared reborrow, such as `&c.*` for `c: &mut T`, and method resolution is then performed on the shared-borrow type.

For a trait implementation with a type-form subject, `Self` is the whole type form.

Inside `impl VecReadIterable = &Vec<T>(Iterable)`, `Self` is `&Vec<T>`.

Inside `impl VecWriteIterable = &mut Vec<T>(Iterable)`, `Self` is `&mut Vec<T>`.

Values returned by callable members can carry borrow dependencies from a borrow implementation subject according to
ordinary dependency-contract rules.

Such values cannot outlive or extend the borrow represented by the implementation subject.

## Implementation members

An implementation body contains member definitions.

In an inherent implementation, member definitions become declarations associated with the implementing type.

In a trait implementation, member definitions fulfill members of the implemented trait application.

```bray
impl Point(Equatable<Point>)
{
    func equals(pos other: &Self) -> bool
    {
        ...
    }
}
```

A trait implementation must provide every required callable trait member that has no default body.

A trait implementation must provide every required constant-valued member.

A trait implementation must bind every required type-valued member.

A trait implementation must provide every required predicate member.

A trait implementation must satisfy every lifecycle requirement.

A trait implementation can provide a callable member or constant-valued member that has default behavior in the trait.

When a trait implementation provides a callable member or constant-valued member with default behavior, the
implementation member is used for that implementation.

When a trait implementation omits a callable member or constant-valued member with default behavior, the trait's default
behavior is used for that implementation.

An inherent implementation can bind a type-valued member for its implementation subject.

```bray
impl Buffer<T>
{
    type Cursor = BufferCursor<T>;
}
```

An inherent type-valued member binding introduces a type-associated member of the implementation subject.

The selected type can depend on `Self`, inferred implementation parameters, and static constraints established by the
implementation.

The selected type cannot depend on a runtime value, control-flow path, local inference choice, caller preference, or use
site.

An inherent type-valued member is reached through ordinary type-associated lookup.

```bray
Buffer<u8>.Cursor
```

An inherent type-valued member binding is not a module-level type alias.

An inherent type-valued member binding participates in the type-associated aggregation and conflict rules defined below.

A trait implementation callable member must match the fulfilled trait member's name, receiver mode, parameter names,
parameter types, result type, execution mode, contract obligations, and caller-visible effects after type-valued member
bindings have been applied. Where the trait member's result type is `T?`, the implementation member can declare `T`, as
[trait contracts](traits.md#trait-contracts) describes.

A trait implementation constant-valued member must match a constant-valued member declared by the implemented trait.

A trait implementation constant-valued member must use the same declared type as the fulfilled trait member after
type-valued member bindings have been applied.

A trait implementation constant-valued member initializer must be a constant expression valid in the implementation
context.

A trait implementation cannot provide the same constant-valued member more than once.

A trait implementation cannot provide extra constant-valued members that are not declared by the trait.

A trait implementation type-valued member binding must match a type-valued member declared by the implemented trait.

A trait implementation type-valued member binding must select a concrete type that is valid in the implementation
context.

A trait implementation cannot bind the same type-valued member more than once.

A trait implementation cannot provide extra type-valued member bindings that are not declared by the trait.

A type-valued member binding cannot depend on its own selected type, directly or through other type-valued member
bindings. Inside a trait implementation, the member name refers to that implementation's binding, so a binding cannot
select a same-named outer type through the unqualified name.

```bray
struct Cursor {}

impl Buffer(Iterable)
{
    type Cursor = Cursor; // invalid: `Cursor` names this binding
}
```

A trait implementation predicate member must match a predicate member declared by the implemented trait.

A trait implementation predicate member body must be a predicate expression valid in the implementation context.

A trait implementation cannot provide the same predicate member more than once.

A trait implementation cannot provide extra predicate members that are not declared by the trait.

A trait implementation lifecycle declaration can fulfill only an `enter` or `exit` requirement declared by the
implemented trait.

A trait implementation lifecycle declaration must satisfy the lifecycle signature and contract clauses of the
requirement it fulfills after type-valued member bindings have been applied.

A trait implementation cannot provide `finalize` or `destruct` as trait implementation members.

A trait implementation cannot provide lifecycle declarations that do not fulfill lifecycle requirements declared by the
trait.

A trait implementation cannot provide constructor declarations.

A trait implementation cannot provide callable overload declarations.

An inherent member's effective reachability is governed by its implementation subject type, declaring module, and member
visibility.

Individual trait implementation members cannot use `public` or `internal` modifiers.

Implementation members in a trait implementation are fulfillments of a trait contract, not independent visibility
surfaces.

## Type-associated member aggregation

A named type has one type-associated surface for each selected package product and target.

That surface contains:

- representation and behavior members declared directly in the type body,
- members from every enabled inherent implementation owned by the type,
- callable overload families declared in either location,
- the type's lifecycle declarations,
- the inherent implementation declarations that contributed those members.

Trait implementation members are not part of this surface. They remain fulfillments of an exact trait application and
participate through trait implementation and method-resolution rules.

Union payload fields remain in the scope of their variant payload. They do not become union-wide associated members.

### Member identity and ownership

Aggregation does not create replacement declarations.

A member declared directly in a type body remains declared by that type. A member declared in an inherent implementation
remains declared by that implementation. Both are associated with the same type definition and participate in lookup
through that type.

Declaration identity, source location, effective visibility, implementation constraints, and declaring implementation
remain part of public API compatibility.

### Associated name conflicts

Direct type members and inherent implementation members share the type's ordinary lookup namespace.

The same ordinary name cannot be introduced by:

- a direct member and an inherent member,
- members from different inherent implementations,
- members of different semantic categories,
- members with different visibility,
- members guarded by different generic constraints.

A direct declaration does not take precedence over an inherent declaration. Source order, module order, visibility, and
apparently more-specific constraints do not choose a winner.

Different constrained inherent implementations cannot introduce the same associated name, whatever their constraints
are. Such declarations would make ordinary lookup an implicit form of constraint-based overloading.

Callable alternatives must use separately named callables and an explicit callable overload family. The overload family
occupies its shared ordinary name once.

A conflict is rejected, and it involves every conflicting declaration. Lookup does not select the first declaration.

### Generic applicability

Members are aggregated at the named type-definition level. A generic inherent member is a declaration template
associated with that definition.

For a constructed type, member applicability substitutes the type arguments, matches the inherent implementation
subject, and proves the implementation's static constraints.

If those constraints are not proven, the member is not applicable to that constructed type. In generic code, the
surrounding static constraints must establish the member's implementation constraints before the member can be used.

An inapplicable declaration still reserves its ordinary name in the type-definition surface. Another constrained
implementation cannot reuse that name as an alternative.

Name lookup distinguishes an absent member from an inaccessible member, a member of the wrong semantic category, a
member whose constraints are not satisfied, a malformed member, and a conflicting member set.

### Lifecycle slots

The primary constructor, finalizer, destructor, scope enter declaration, and scope exit declaration occupy typed
lifecycle slots rather than ordinary names.

At most one declaration template can occupy each lifecycle slot across the type body and all inherent implementations.
Generic constraints do not create alternative declarations for the same slot.

A named constructor occupies an ordinary name and follows the ordinary associated-name conflict rules.

### Visibility and deterministic order

The type-associated member surface retains both accessible and inaccessible members. Effective reachability is capped by
the implementation subject type, the member's declaring module, and the member's own visibility.

An inherent implementation does not create another visibility boundary. It also does not make a member reachable when
its type, declaring module, or member visibility prevents access.

The deterministic enumeration order is:

1. direct type members in source order,
2. inherent implementations in stable declaration order,
3. members within each inherent implementation in source order.

This order is deterministic. It is not semantic lookup precedence.

## `Self` and `self`

`Self` is the implementing subject in trait and implementation contexts.

Inside:

```bray
trait Cloneable
{
    func clone() -> Self;
}
```

`Self` means the subject that implements `Cloneable`.

Inside:

```bray
impl Point(Cloneable)
{
    func clone() -> Self
    {
        ...
    }
}
```

`Self` means `Point`.

`self` is the current receiver inside an instance method body.

```bray
impl Point
{
    func distance_to(pos other: &Self) -> r64
    {
        ...
    }
}
```

The receiver is supplied by method-call syntax.

```bray
point.distance_to(other)
```

`self` is available only inside instance method bodies.

The binding name `self` is reserved for the implicit receiver.

Static function bodies use `Self` for the implementing subject and receive ordinary parameters through their parameter
list.

## Generic traits

A trait can have generic parameters.

Trait generic parameter lists use the same type-parameter and const-parameter syntax as other generic declarations.

```bray
trait Equatable<Other>
{
    func equals(pos other: &Other) -> bool;
}
```

A trait implementation supplies a concrete trait application.

```bray
impl Point(Equatable<Point>)
{
    func equals(pos other: &Point) -> bool
    {
        ...
    }
}
```

A generic implementation can satisfy a parameterized set of trait applications.

```bray
impl BufferEquatable = Buffer<T>(Equatable<Buffer<T>>)
    with(T: Equatable<T>)
{
    func equals(pos other: &Buffer<T>) -> bool
    {
        ...
    }
}
```

Generic implementation parameters are inferred from the implementing subject and trait application.

```bray
impl BufferEquatable = Buffer<T>(Equatable<Buffer<T>>)
```

An otherwise unresolved generic name that appears in the implementing subject or trait application becomes an
implementation parameter.

If a name resolves to an existing type, constant, or other visible declaration, it is not inferred as an implementation
parameter.

The implementation name is written without a generic parameter list.

The implementing subject, trait application, `with(...)` clause, and implementation body can use inferred implementation
parameters.

The `with(...)` clause can constrain inferred implementation parameters.

The `with(...)` clause cannot introduce implementation parameters by itself.

Every inferred implementation parameter must appear in the implementing subject or trait application.

An inferred implementation parameter can appear inside a type-form subject.

```bray
impl VecReadIterable = &Vec<T>(Iterable)
```

Here `T` is inferred from the `&Vec<T>` implementation subject.

This is rejected:

```bray
impl BadCloneBuffer = Buffer<i32>(Cloneable)
    with(T: Cloneable)
{
    ...
}
```

`T` appears only in the `with(...)` clause, so it is not an implementation parameter.

A generic implementation represents a parameterized set of exact trait implementations.

For each valid substitution of the implementation parameters, the implementation produces one exact coherence key:

```text
(SubstitutedImplementingSubject, SubstitutedTraitApplication)
```

A substitution is valid only when it satisfies the implementation's `with(...)` clause and makes the implementing
subject and trait application well formed.

Showing that a substitution satisfies the `with(...)` clause can't need the same implementation again for generic
arguments that contain the earlier ones, with at least one strictly larger. A use of the implementation that needs this
is rejected.

```bray
impl Wrap<T>(Show) with(Wrap<Wrap<T>>: Show) {}
```

Showing that `Wrap<i32>` implements `Show` needs this implementation for `T` as `i32`, then again for `T` as
`Wrap<i32>`, which contains `i32`, so a use that needs `Wrap<i32>: Show` is rejected.

The implementation body is checked once under the implementation's static constraints.

The body can use only operations, type-valued members, constants, effects, capabilities, and conditions established by
the implementation's `with(...)` clause and surrounding declaration context.

Generic implementation overlap is rejected.

Two implementation declarations overlap when some valid substitutions can produce the same exact coherence key.

Two participating generic implementations that aren't [disjoint](#generic-implementation-disjointness) are rejected
as overlapping.

Bray does not use specialization ranking between generic implementations.

An implementation is not selected because one implementation's constraints look more specific than another's.

If multiple participating generic implementations could produce the same exact coherence key, the program is invalid.

Trait generic parameters are inputs to the trait application.

Trait type-valued members are outputs of the selected trait implementation.

A generic trait uses generic parameters when the caller or constraint site chooses the type relationship.

A generic trait uses type-valued members when the implementation uniquely determines the related type.

For example, `ConvertTo<Target>` uses the target type as an input:

```bray
trait ConvertTo<Target>
{
    consume func convert() -> Target;
}
```

## Iteration traits

Bray iteration is defined by three built-in traits:

- `Iterable`, the source-to-cursor contract,
- `Iterator`, the cursor-advance contract,
- `FiniteIterator`, the promise that a cursor runs out.

`Iterator` is the cursor contract:

```bray
trait Iterator
{
    type Element;

    mut func next() -> Element?
        borrows(&mut self);
}
```

`Element` is the type produced by each successful step. `next` advances the cursor, returning an element or `none` on
natural exhaustion. Once a cursor returns `none`, every later call to `next` on that cursor must return `none`. The
cursor can mutate its own state while advancing.

An element can borrow the cursor, as the `borrows(&mut self)` clause states. It is then valid until the cursor is used again,
and the cursor has to outlive it. A cursor can therefore lend mutable access to one element after another, without
proving that it never returns the same element twice:

```bray
struct WriteCursor<T>
{
    internal mut values: &mut [T];
    internal mut index: usize = 0;
}

impl WriteCursor<T>(Iterator)
{
    type Element = &mut T;

    mut func next() -> (&mut T)?
    {
        let index = self.index;

        if index == self.values.length()
        {
            return none;
        }

        self.index += 1;

        return &mut self.values[index];
    }
}
```

An implementation whose elements don't depend on the cursor states that with its own clause, as
[result dependencies](../ownership-and-borrowing/dependency-contracts.md#result-dependencies) describes. Its elements
can be kept while the cursor advances, and after the cursor ends:

```bray
struct ReadCursor<T>
{
    internal values: &[T];
    internal mut index: usize = 0;
}

impl ReadCursor<T>(Iterator)
{
    type Element = &T;

    mut func next() -> (&T)?
        borrows(self.values)
    {
        let index = self.index;

        if index == self.values.length()
        {
            return none;
        }

        self.index += 1;

        return &self.values[index];
    }
}
```

An element borrows the slice that the cursor holds, not the cursor, as `borrows(self.values)` states. An element whose
type has no place for a borrow never depends on the cursor, and its implementation needs no clause.

`IndependentIterator` is the built-in [refinement](traits.md#trait-refinements) for cursors whose elements don't depend
on the cursor:

```bray
trait IndependentIterator = Iterator
{
    mut func next() -> Element?
        borrows(self);
}
```

`self` stands for what the cursor holds, so an element can depend on that, but not on the cursor. `ReadCursor<T>`
meets it, and `WriteCursor<T>` doesn't. A generic declaration that keeps elements while it advances a cursor states it:

```bray
func last<I>(pos cursor: &mut I) -> I(Iterator).Element?
    with(I: IndependentIterator, disposable<I(Iterator).Element>())
{
    let mut last: I(Iterator).Element? = none;

    while let ?element = cursor.next()
    {
        last = element;
    }

    return last;
}
```

Without it, a generic declaration can keep an element while it advances the cursor only when the element type has no
place for a borrow.

A cursor that wraps another cursor passes the refinement on. Its elements can borrow it, unless the wrapped cursor
meets `IndependentIterator`:

```bray
struct Limit<I, E>
{
    internal mut source: I;
    internal mut remaining: usize;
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

`Limit<ReadCursor<T>, &T>` meets `IndependentIterator`, and `Limit<WriteCursor<T>, &mut T>` doesn't.

`Iterable` is the source contract:

```bray
trait Iterable
{
    type Element;
    type Cursor;

    consume func iterate() -> Cursor;
}
```

`Element` is the type produced by iteration.

`Cursor` is the cursor type returned by `iterate`.

An `Iterable` implementation is valid only when its selected `Cursor` type satisfies `Iterator` and the cursor element
type matches the iterable element type:

```text
Cursor: Iterator
Cursor(Iterator).Element == Element
```

This language-defined validity rule is checked with the trait implementation.

`iterate` consumes the implementation subject into the cursor. For an owned subject, it consumes the source value. For
a borrow subject such as `&T` or `&mut T`, it consumes the borrow value rather than the borrowed storage. The cursor can
carry that borrow's dependency contract, but cannot outlive or extend the source access it depends on.

`Iterable` and `Iterator` define element production without requiring separate cardinality, boundedness, or finiteness
members.

Cardinality, boundedness, finiteness, iteration order, and element-borrowing conditions are established by the selected
implementation contracts, source type conditions, cursor contracts, and built-in declarations.

An expression form that requires one of those conditions is rejected when the condition is not established in the
checking context.

For example:

```bray
impl VecReadIterable = &Vec<T>(Iterable)
{
    type Element = &T;
    type Cursor = VecReadCursor<T>;

    consume func iterate() -> Cursor
    {
        ...
    }
}

impl VecWriteIterable = &mut Vec<T>(Iterable)
{
    type Element = &mut T;
    type Cursor = VecWriteCursor<T>;

    consume func iterate() -> Cursor
    {
        ...
    }
}

impl VecMoveIterable = Vec<T>(Iterable)
{
    type Element = T;
    type Cursor = VecMoveCursor<T>;

    consume func iterate() -> Cursor
    {
        ...
    }
}
```

These three implementations satisfy different exact implementing subjects.

The `for` and `each` expression forms use `Iterable` and `Iterator` through their expression-specific iteration source
rules.

### Finite iteration

`FiniteIterator` is a built-in trait. A cursor type that implements it promises that every cursor of that type returns
`none` after finitely many calls to `next`:

```bray
trait FiniteIterator
{
    const func remaining() -> usize?
    {
        return none;
    }
}
```

`remaining()` returns how many more elements `next` returns, or `none` when the iterator doesn't know. The default
implementation returns `none`. A number must be exact.
[Contract reasoning](../contracts-and-trust/contract-reasoning.md#required-evidence-and-proof-limits) must establish for
`next`:

- when `remaining()` is zero, `next` returns `none`,
- when `remaining()` is above zero, `next` returns an element, and `remaining()` is then one lower.

An implementation of `FiniteIterator` is valid only when the same type implements `Iterator`, and when
[termination verification](../contracts-and-trust/execution-guarantees.md#total-execution) finds a measure that
decreases on every call to `next` that returns an element. The measure can be built from the cursor's own fields. It
can also be the value of `remaining()`, when `remaining()` returns a value before each such call. A cursor whose
progress is hard to see in its fields can state its measure by implementing `remaining()`. Range cursors, and cursors
over arrays and slices, implement the trait in the standard library like any other cursor, with no special case.

```bray
impl CountdownFinite = Countdown(FiniteIterator)
{
}
```

If `Countdown.next` returns an element only after decreasing its unsigned field `left`, this implementation is valid
with the default `remaining()`.

`CountedIterator` is the built-in [refinement](traits.md#trait-refinements) for iterators that always know how many
elements are left:

```bray
trait CountedIterator = FiniteIterator
{
    const func remaining() -> usize;
}
```

An iterator that always knows the number declares that `remaining` returns `usize`, and then its type meets
`CountedIterator`:

```bray
impl CountdownFinite = Countdown(FiniteIterator)
{
    const func remaining() -> usize
    {
        return self.left;
    }
}
```

The cursors over arrays and slices meet `CountedIterator`. A range meets it when its bounds have the type `i8`, `i16`,
`i32`, `u8`, `u16`, `u32`, `isize` or `usize`. A range with bounds of another type can have more elements than `usize` can
hold. Its `remaining()` returns `none` when the number doesn't fit, and the exact number otherwise.

A `for` loop over a cursor that implements `FiniteIterator` terminates. A loop over other cursors can still execute
normally, but it can't take part in `total` execution.

### Boolean folds

`all` and `any` are built-in const functions that reduce a finite sequence of `bool` values to one `bool`:

```bray
const func all<S>(pos values: S) -> bool
    with(
        S: Iterable,
        S(Iterable).Element == bool,
        S(Iterable).Cursor: FiniteIterator,
    );

const func any<S>(pos values: S) -> bool
    with(
        S: Iterable,
        S(Iterable).Element == bool,
        S(Iterable).Cursor: FiniteIterator,
    );
```

`all` returns `true` when every element is `true`, and `true` for an empty sequence. `any` returns `true` when at least
one element is `true`, and `false` for an empty sequence. Both stop advancing the cursor once the result is known: `all`
after the first `false` element, `any` after the first `true` element.

They are ordinary calls. The argument is passed like any other argument, so `all(&flags)` iterates a borrowed array
and leaves it in place, and `all(flags)` passes `flags` by value. A generator expression can be the argument:

```bray
let every_valid = all(
    {
        each item in items
        {
            yield item.is_valid();
        }
    }
);
```

Each function calls the selected `iterate` and `next`. Like any generic const function, a call to it is valid in
constant and predicate contexts only when those selected callables are `const`. A cursor's `next` changes the cursor,
which the call owns, so a `const mut func next` qualifies under the
[const rules](../callables/const-functions.md).

## Trait implementation overload families

Multiple applications of the same generic trait for the same implementing subject are an implementation overload family.

Implementation overload families are explicit.

Different trait applications do not automatically form an implementation overload family.

When an implementing subject needs multiple applications of the same generic trait, each application is declared as a
named implementation, and an overload declaration groups those implementation names under the shared subject and trait
surface.

```bray
trait Reader<Mode>
{
    type Element;

    mut func read_next() -> Element?;
}

impl BufferBytesReader = Buffer(Reader<Bytes>)
{
    type Element = u8;

    mut func read_next() -> Element?
    {
        ...
    }
}

impl BufferLinesReader = Buffer(Reader<Lines>)
{
    type Element = Line;

    mut func read_next() -> Element?
    {
        ...
    }
}

overload Buffer(Reader) =
{
    BufferBytesReader,
    BufferLinesReader,
}
```

The overload declaration has this form:

```bray
overload SubjectType(TraitName) =
{
    ImplementationName,
}

overload (&SubjectType)(TraitName) =
{
    ImplementationName,
}

overload (&mut SubjectType)(TraitName) =
{
    ImplementationName,
}
```

`SubjectType` is the shared named type subject.

For a generic named type subject, the overload header names the shared subject type declaration.

For a type-form subject, the overload header names the exact shared type-form subject.

A type-form subject is grouped in an overload header, as in `(&Buffer)` or `(Buffer?)`.

`TraitName` is the trait declaration whose applications are being grouped.

`ImplementationName` names a previously declared named trait implementation.

One implementation overload family exists for each implementing subject and trait declaration. Every participating
overload declaration with that subject and trait adds its arms to the family, so a family can be extended in several
modules and packages. An arm that the family already lists can't be listed again.

[Built-in implementations](../built-ins-and-standard-library/built-in-trait-implementations.md) belong to the family of
their subject and trait. A source implementation for the same subject and trait joins that family through an overload
declaration that lists only the source implementation:

```bray
impl PortConversion = u16(CheckedConvertTo<Port>)
{
    type Error = ConversionError;

    consume func convert_checked() -> Result<Port, ConversionError>
    {
        ...
    }
}

overload u16(CheckedConvertTo) =
{
    PortConversion,
}
```

The built-in `u16(CheckedConvertTo<T>)` implementations for integer types `T` stay in the family next to
`PortConversion`.

Each listed implementation must implement the same implementing subject and an application of the named trait
declaration.

The overload declaration does not implement the trait.

It maps existing implementation identities to a shared subject and trait surface.

The overload name is the shared surface.

Each overload arm keeps its own implementation name.

Unnamed trait implementations cannot be listed in an implementation overload family.

An implementation overload family can list generic implementation declarations.

The family lists implementation declaration names.

It does not list instantiated implementation arms.

```bray
impl BufferValuesReader = Buffer<T>(Reader<Values>)
{
    type Element = T;

    mut func read_next() -> Element?
    {
        ...
    }
}

impl BufferIndexesReader = Buffer<T>(Reader<Indexes>)
{
    type Element = usize;

    mut func read_next() -> Element?
    {
        ...
    }
}

overload Buffer(Reader) =
{
    BufferValuesReader,
    BufferIndexesReader,
}
```

For generic implementation arms, overlap checking is performed on the exact coherence keys produced by valid
substitutions of each arm.

Every possible exact coherence key produced by one arm must be disjoint from every possible exact coherence key produced
by every other arm in the same implementation overload family, as
[generic implementation disjointness](#generic-implementation-disjointness) decides.

This is rejected:

```bray
impl BufferCloneItemsReader = Buffer<T>(Reader<Items>)
    with(T: Cloneable)
{
    ...
}

impl BufferCopyItemsReader = Buffer<T>(Reader<Items>)
    with(T: Copyable)
{
    ...
}

overload Buffer(Reader) =
{
    BufferCloneItemsReader,
    BufferCopyItemsReader,
}
```

A type can satisfy both `Cloneable` and `Copyable`, so both arms can produce the same exact coherence key:

```text
(Buffer<T>, Reader<Items>)
```

The overload family is invalid.

Bray does not use specialization ranking between implementation overload arms.

An implementation arm is not selected because its constraints look more specific than another arm's constraints.

Generic trait arguments are part of the exact trait application.

Therefore, these are different implementation keys and can coexist when grouped:

```bray
impl BufferBytesReader = Buffer(Reader<Bytes>)
impl BufferLinesReader = Buffer(Reader<Lines>)
```

The same exact implementation key cannot appear more than once:

```bray
impl BufferBytesReader = Buffer(Reader<Bytes>)
impl BufferOtherBytesReader = Buffer(Reader<Bytes>) // invalid
```

If more than one participating implementation for the same implementing subject and generic trait declaration exists in
a coherence domain, every source implementation among them must be named and listed by an implementation overload
declaration for that subject and trait. Built-in implementations are members of the family without being listed.

A concrete non-overloaded trait implementation can use the unnamed `impl ImplementingSubject(TraitApplication)` form.

A generic trait implementation is a named implementation declaration with inferred generic parameters.

Inferred implementation parameters are type parameters or const parameters that appear in the implementing subject or
trait application.

The `with(...)` clause can constrain inferred implementation parameters, but it cannot introduce them.

Method resolution through an implementation overload family follows overload resolution principles.

Receiver mode, [receiver matching](../expressions/method-call-expressions.md#receiver-matching), member name, and
explicitly supplied method arguments can select an overload arm.

The arm's static constraints and target availability also participate in applicability.

Result type, expected type, and type-valued member outputs do not select an overload arm.

Caller ownership availability, borrow availability, mutation authority, dependency contracts, effects, capabilities,
trusted obligations, requirements, and postconditions are checked after one arm is selected. They do not make resolution
fall back to another arm.

If no arm matches, the call is rejected.

If more than one arm matches, the call is rejected as ambiguous.

An exact trait application can be selected explicitly with a trait-qualified receiver expression:

```bray
buffer(Reader<Bytes>).read_next()
```

This selects the `Reader<Bytes>` implementation for the receiver before method lookup.

Trait-qualified receiver expression rules are defined in
[Path expressions](../expressions/path-expressions.md#method-paths-and-method-calls).

## Trait use in constraints

Traits participate in generic constraints.

Generic constraints are written with a `with(...)` clause.

A `with(...)` clause is a static predicate-expression context.

Its entries are comma-separated static predicate expressions.

Static predicate expression rules belong to the contract and trust rules.

A static predicate expression can require that an implementing subject satisfy a trait application, or meet a
[trait refinement](traits.md#trait-refinements):

```bray
func max<T>(left: T, right: T) -> T
    with(T: TotalOrder<T>)
{
    ...
}
```

The left side of a trait satisfaction constraint is an implementing subject.

It can be a named type subject, a generic parameter used as a type subject, or a type-form subject.

```bray
with(&T: Iterable)
with(&mut T: Iterable)
```

The trait application in a trait satisfaction constraint must be exact.

```bray
with(T: Comparable<T>)
```

If the trait declaration is generic, the constraint must supply the generic arguments required by that trait
application.

If the trait declaration is not generic, the trait name alone is the exact trait application.

```bray
with(I: Iterator)
```

When a qualified member reference uses a subject that begins with a prefix type form, the subject is grouped:

```bray
(&T)(Iterable).Element
(&mut T)(Iterable).Cursor
```

Static predicate expressions can also state type equality.

```bray
func first_token<I>(mut iter: I) -> Token?
    with(
        I: Iterator,
        I(Iterator).Element == Token,
    )
{
    return iter.next();
}
```

Type equality can relate type-valued members from different constrained types:

```bray
func zip_same<A, B>(left: A, right: B)
    with(
        A: Iterator,
        B: Iterator,
        A(Iterator).Element == B(Iterator).Element,
    )
{
    ...
}
```

Constraint conditions are unordered.

The type-valued member equality can appear before or after the trait satisfaction constraint that makes the qualified
reference valid.

The same constraint set must establish the exact trait application for the type-valued member reference to be accepted.

This is rejected:

```bray
func first_token<I>(iter: I) -> Token?
    with(
        I(Iterator).Element == Token,
    )
{
    ...
}
```

The equality mentions `I(Iterator).Element`, but the constraint set does not establish `I: Iterator`.

Type equality does not introduce a type alias.

Type equality does not select a trait implementation.

Type equality does not choose an arm from an implementation overload family.

Result type and expected type do not infer missing trait satisfaction constraints.

A generic body can use only operations, type-valued members, constants, effects, capabilities, and conditions
established by its static constraints and by surrounding declaration context.

## Trait method resolution

A method call can resolve to an inherent method or a trait method.

```bray
value.method(argument)
```

Method resolution uses:

- receiver type,
- receiver capability,
- inherent implementations,
- participating trait implementations,
- visible declarations,
- constraints,
- overload rules.

The selected method must match the receiver mode and argument binding supplied by the call.

The selected method must satisfy type checking, ownership checking, borrowing checking, capability checking, effect
checking, and contract checking.

A method call resolves to exactly one callable.

Ambiguous method calls are rejected.

When method resolution sees an implementation overload family, resolution uses the same overload principles as callable
overloads.

The receiver mode, [receiver matching](../expressions/method-call-expressions.md#receiver-matching), member name, and
explicitly supplied method arguments may select one arm.

Result type, expected type, and type-valued member outputs do not select an arm.

A trait-qualified receiver expression can select an exact trait application before member lookup.

A use of a trait member must determine an argument for every parameter of the selected implementation. The receiver type
determines the parameters that appear in the implementing subject. Only a trait application determines the others, such
as the one that a trait-qualified receiver or a constraint names. The arguments and the result of a call determine none
of them. A use that leaves a parameter undetermined is rejected.

```bray
trait Limited<const LIMIT: i32>
{
    func limit() -> i32;
}

impl Line(Limited<N>)
{
    func limit() -> i32
    {
        return N;
    }
}

line.limit()             // rejected: nothing determines N
line(Limited<3>).limit() // N is 3
```

Inside an implementation, a member that is selected on `Self` belongs to the trait application that the implementation
fulfills.

Trait implementations for type-form subjects participate in method resolution only when the receiver expression has
that exact receiver type.

Method resolution does not create a shared borrow or mutable borrow solely to search for a type-form implementation.

```bray
values.iterate()        // checks implementations for Vec<T>
(&values).iterate()     // checks implementations for &Vec<T>
(&mut values).iterate() // checks implementations for &mut Vec<T>
```

Expression forms that define their own access mode can create the relevant borrow before method resolution according to
that expression form's rules.

Method-call expression rules are defined in [Method call expressions](../expressions/method-call-expressions.md).

## Static function resolution

A static function call can resolve to an inherent static function or trait static function.

```bray
Point.origin()
```

The path before the static function name determines the type, trait application, module, or package context used for
resolution.

A static function call has no receiver.

Static function arguments follow the callable's parameter call surface.

Static function call expression rules are defined in
[Static function call expressions](../expressions/static-function-call-expressions.md).

## Trait coherence

For a given coherence domain, the exact coherence key for a trait implementation is:

```text
(ImplementingSubject, TraitApplication)
```

Any package can declare a trait implementation for any reachable implementing subject and trait application.

An implementation participates in a coherence domain only when the implementation is declared in that domain or
explicitly made visible in it.

A package dependency makes implementation declarations reachable for explicit visibility.

A package dependency does not silently make dependency implementations participate in the dependent coherence domain.

Transitive dependency implementations do not participate unless using declarations or re-exports explicitly make them
visible according to module and implementation coherence rules.

[Built-in implementations](../built-ins-and-standard-library/built-in-trait-implementations.md) participate in every
coherence domain without a `using` declaration.

A generic type of a dependency keeps the implementations that the dependency selected for its trait constraints. They
don't have to participate in the dependent coherence domain, as
[generic argument matching](generic-types.md#generic-argument-matching-and-variance) states.

For each exact coherence key, Bray requires at most one participating implementation in a coherence domain. A source
implementation therefore can't have the exact coherence key of a built-in implementation.

Path qualification can name an implementation declaration.

Path qualification does not bypass coherence checking or activate an implementation for implicit trait satisfaction.

Generic arguments are part of the trait application.

Therefore these implementations have different exact coherence keys:

```bray
impl BufferBytesReader = Buffer(Reader<Bytes>)
impl BufferLinesReader = Buffer(Reader<Lines>)
```

These implementations have the same exact coherence key and are rejected:

```bray
impl BufferBytesReader = Buffer(Reader<Bytes>)
impl BufferOtherBytesReader = Buffer(Reader<Bytes>)
```

The implementing subject is also part of the exact coherence key.

Therefore these implementations have different exact coherence keys:

```bray
impl VecReadIterable = &Vec<T>(Iterable)
impl VecWriteIterable = &mut Vec<T>(Iterable)
impl VecMoveIterable = Vec<T>(Iterable)
```

These implementations have the same exact coherence key and are rejected:

```bray
impl VecReadIterable = &Vec<T>(Iterable)
impl VecOtherReadIterable = &Vec<T>(Iterable)
```

An implementation overload family groups multiple exact coherence keys that share an implementing subject and trait
declaration.

It does not allow duplicate exact coherence keys.

For generic implementations, the set of exact coherence keys produced by all valid substitutions must be disjoint from
every other participating implementation in the same coherence domain.

Overlapping generic implementations are rejected.

This keeps method resolution, generic checking, and public API compatibility deterministic.

### Generic implementation disjointness

Two generic implementations are disjoint only in these cases:

- Their heads don't unify. The head of an implementation is its implementing subject and trait application. An open
  term, such as a generic parameter, an open const expression or a type-valued member of an open type, unifies with any
  term. Closed const arguments unify only when their values are exactly equal.
- After unification, a `with(...)` entry of one implementation has no open parameters left and doesn't hold in the
  coherence domain. A trait entry doesn't hold when no participating implementation satisfies it.

Other `with(...)` entries don't make implementations disjoint, even when they can't all hold together. That is why the
`Cloneable` and `Copyable` arms in the [overload family example](#trait-implementation-overload-families) overlap.

```bray
trait Marked
{
}

impl BytesMarked = Bytes(Marked)
{
}

impl MarkedReader = Buffer<T>(Reader<Lines>)
    with(T: Marked)
{
}

impl LinesReader = Buffer<Lines>(Reader<Lines>)
{
}
```

`MarkedReader` and `LinesReader` are disjoint. Unification sets `T` to `Lines`, and no participating implementation
gives `Lines(Marked)`. An implementation `Buffer<Bytes>(Reader<Lines>)` would overlap `MarkedReader`, because `Bytes`
implements `Marked`.

Adding an implementation in another coherence domain can make two existing implementations overlap there, because it
can satisfy a `with(...)` entry that nothing satisfied before. That domain reports the overlap.

## Trait views and dynamic dispatch

Traits are behavioral contracts.

Traits are not value types.

Using a trait name as a stored type is rejected.

```bray
struct Logger
{
    sinks: [Sink; 4]; // invalid
}
```

Open heterogeneous storage through a trait uses a trait view behind an explicit storage or access type form.

```bray
struct Logger
{
    sinks: [box[Heap] view Sink; 4];
}
```

Dynamic dispatch in Bray is dispatch through a trait view.

It uses the implementation witness carried by the view.

It does not perform structural method lookup at runtime.

It does not search for methods by name at runtime.

It does not expose the hidden concrete type.

Generic constraints and trait views are separate forms of polymorphism.

A generic constraint keeps the concrete type known to the generic instantiation.

```bray
func write_all<S>(pos sink: S, pos message: string)
    with(S: Sink)
{
    sink.write(message);
}
```

A trait view hides the concrete type and dispatches through the selected implementation witness.

```bray
func write_one(pos sink: &view Sink, pos message: string)
{
    sink.write(message);
}
```

The trait-view type form, view-surface rules, receiver restrictions, and ownership behavior are defined by the
trait-view type form.

## Inherent implementation API compatibility

The reachable type-associated surface is part of a named type's API.

Adding, removing, or changing a public or otherwise reachable inherent member can be an API change.

Changing an inherent member's name, semantic category, generic applicability, effective reachability, callable surface,
selected type or value, lifecycle slot, contract, or behavior can be an API change.

Moving a member between the type body and an inherent implementation changes declaration identity, and with it the
compiled interface, even when its callable or value surface remains otherwise equivalent.

## Trait API compatibility

A public trait is part of the public API.

Adding a required member to a public trait is a public API change.

Removing a member from a public trait is a public API change.

Changing a member name is a public API change.

Changing a member receiver mode is a public API change.

Changing parameter names or `pos` permissions is a public API change because they change the callable call surface.

Changing parameter types is a public API change.

Changing a result type is a public API change.

Adding a required type-valued member to a public trait is a public API change.

Removing a type-valued member from a public trait is a public API change.

Changing a type-valued member name is a public API change.

Changing a reachable trait implementation's selected type-valued member binding can be a public API change.

Adding a required constant-valued member to a public trait is a public API change.

Removing a constant-valued member from a public trait is a public API change.

Changing a constant-valued member name, declared type, default value, or selected implementation value can be a public
API change.

Adding a required predicate member to a public trait is a public API change.

Removing a predicate member from a public trait is a public API change.

Changing a predicate member name, parameters, body, trusted state, or selected implementation predicate can be a public
API change.

Adding a lifecycle requirement to a public trait is a public API change.

Removing a lifecycle requirement from a public trait is a public API change.

Changing a lifecycle requirement kind, signature, execution mode, result shape, contract clauses, or required
scoped-capability type can be a public API change.

Changing member contract clauses can be a public API change when requirements, guarantees, effects, capabilities,
trusted obligations, or caller-visible behavior change.

Changing a default member body can be a public API change when observable behavior changes for implementations that use
the default.

Changing trait visibility is a public API change.

Changing trait implementation reachability can be a public API change when it affects method resolution or generic
satisfaction.

Changing implementation overload family membership can be a public API change when it affects trait satisfaction, method
resolution, type-valued member selection, predicate member selection, lifecycle requirement satisfaction, or generic
satisfaction.

## Navigation

- [Language index](../index.md)
- [Types index](../types.md)
- Previous: [Traits](traits.md)
- Next: [Summary](summary.md)
