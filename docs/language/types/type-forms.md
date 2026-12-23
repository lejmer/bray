# Type forms

Syntax follows the [type expressions grammar](../syntax-grammar.md#type-expressions).

A **type form** is a language-defined construct in the core type grammar that produces a type from subject types,
compile-time arguments, or structural components.

The form determines how the produced type relates to its subjects. Borrow forms define access and lifetime
requirements. Owned indirection defines storage ownership and access to a subject value. Structural forms determine
how component values are represented, initialized, destroyed, and finalized. Callable forms preserve the contract needed
to invoke a callable value. Each form's rules below define its layout, capabilities, and operations.

Examples:

```bray
&T
&mut T
view TraitApplication
box T
box[Heap] T
T?
[T]
[T; N]
[T; ..]
(T1, T2)
func(left: T1, right: T2) -> R
```

## Type expressions

A **type expression** is syntax that denotes a type in a type context.

Type expressions do not read runtime storage, create runtime values, or perform runtime evaluation.

Type expressions are composed from:

- type names and qualified type paths,
- generic type applications,
- type-valued member references,
- prefix type forms,
- postfix type forms,
- structural type forms,
- type-form arguments,
- parenthesized type expressions.

Type-form arguments can include types, constants, and other compile-time entities when the type form permits them.

Trait applications can appear inside type expressions only where a type form or qualified type-valued member reference
permits them.

Type-valued members bound by inherent implementations are referenced through ordinary type-associated paths.

Examples:

```bray
Point
geometry.shapes.Circle
List<Point>
Buffer.Cursor
Buffer(Reader<Bytes>).Element
&mut Buffer
box[Heap] Node
Point?
[Point]
[Point; 4]
(Point, Point)
func(buffer: &Buffer, index: usize) -> u8
```

A parenthesized type expression groups a single type expression.

```bray
(box[Heap] Point)?
box[Heap] (Point?)
&mut (box[Heap] Node)
```

Grouping parentheses make type-form composition order explicit.

Grouping parentheses do not produce a new type.

A parenthesized single type expression without a comma is grouping.

```bray
(Point)
```

This denotes `Point`.

Tuple type forms use comma-separated element types.

A one-element tuple type uses a trailing comma.

```bray
(Point,)
```

The trailing comma distinguishes a one-element tuple type from grouping parentheses.

## Subject type

A **subject type** is the type that a type form is applied to.

In:

```bray
box[Heap] Point
```

`Point` is the subject type.

In:

```bray
Point?
```

`Point` is the subject type.

In:

```bray
&mut Buffer
```

`Buffer` is the subject type.

The `view` type form has a trait application subject rather than a subject type.

```bray
view Sink
```

`Sink` is the trait application subject.

Some type forms have one subject type.

Some structural type forms contain multiple subject types.

```bray
(T1, T2)
func(left: T1, right: T2) -> R
```

A type form defines how its subject type or subject types contribute to the produced type.

## Type-form arguments

A type form can accept compile-time arguments.

```bray
box[Heap] T
box[AllocatorStorage<MyAllocator>] T
[T; N]
```

Type-form arguments are part of the produced type.

For example:

```bray
box[Heap] Point
box[ArenaStorage] Point
```

are distinct types because the storage policy argument differs.

A type-form argument is checked in compile-time type-form argument context.

Type-form arguments can include types, constants, and other compile-time entities when the type form permits them.

Each type form defines its permitted argument kinds.

## Prefix type forms

A **prefix type form** appears before its subject type or subject entity.

```bray
&T
&mut T
view TraitApplication
box T
box[Heap] T
```

`&T` is the shared-borrow type form.

`&mut T` is the mutable-borrow type form.

`view TraitApplication` is the trait-view type form.

The `view` type form uses a trait application as its subject entity.

`box T` is the default-storage owned-indirection type form.

Its storage policy is the built-in `Heap` type, so `box T` and `box[Heap] T` have the same type identity.

`box[S] T` is the owned-indirection type form using storage policy type `S`.

A prefix type form can include compile-time arguments in square brackets.

```bray
box[Heap] List<i32>
box[AllocatorStorage<MyAllocator>] Node
```

Prefix type forms compose with other type forms according to the type grammar.

```bray
&mut box[Heap] Node
box[Heap] Point?
```

Each prefix type form contributes its own ownership, storage, borrowing, lifetime, layout, initialization, destruction,
finalization, and capability semantics.

## Postfix type forms

A **postfix type form** appears after its subject type.

```bray
T?
```

`T?` is the nullable type form.

It produces a type whose values and access paths have a nullable storage state.

The absence expression is `none`.

Postfix type forms compose with other type forms according to the type grammar.

```bray
Point?
box[Heap] Point?
```

Each postfix type form contributes its own value-state, ownership, initialization, destruction, finalization, and
pattern behavior.

## Structural type forms

A **structural type form** uses a larger syntactic structure to produce a type.

```bray
[T]
[T; N]
[T; ..]
(T1, T2)
func(left: T1, right: T2) -> R
```

`[T]` is the unsized slice type form.

`[T; N]` is the fixed-size array type form.

`[T; ..]` is the incomplete-extent array representation form.

`(T1, T2)` is the tuple type form.

`func(...) -> R` is the callable type form.

Structural type forms can contain one or more subject types and compile-time values.

The structure of the type form is part of the type identity.

## Type-form composition

Type forms compose recursively.

```bray
box[Heap] List<i32>
box[Heap] Point?
&mut box[Heap] Node
box[Heap] view Sink
box[Heap] [u8]
[box[Heap] Node; 4]
func(buffer: &Buffer, index: usize) -> u8
```

The meaning of a composed type is determined by applying each type form according to the type grammar and the semantic
contract of that form.

Composition order is determined by the type grammar and explicit grouping parentheses.

A composed type has one ownership, borrowing, initialization, destruction, finalization, capability, effect, and layout
contract produced by the composition of its type forms and subject types.

A composed type is rejected when it fails any requirement of its constituent type forms. Composition does not waive
a form's subject, storage, ownership, lifecycle, or layout restrictions.

## Borrow type forms

The shared-borrow type form is:

```bray
&T
```

The mutable-borrow type form is:

```bray
&mut T
```

A borrow type is a non-owning access path type.

A borrow value does not own the storage it reaches. For a path `r` of borrow type, `r` names the storage that holds the
borrow and `r.*` names the borrowed storage, as [target paths](../expressions/path-expressions.md#target-paths)
describe.

Borrow compatibility, creation, movement, copying, lifetime validity, reborrowing, and invalidation are defined in
[Borrow rules](../ownership-and-borrowing/borrow-rules.md),
[Reborrowing and borrow values](../ownership-and-borrowing/reborrowing-and-borrow-values.md), and
[Condition and borrow invalidation](../ownership-and-borrowing/contract-and-borrow-validity.md).

Nested borrow types are allowed.

```bray
&&T
&&mut T
&mut &T
&mut &mut T
```

Each borrow layer has its own capability.

Reachability and capability behavior for nested borrow values is defined in
[Reborrowing and borrow values](../ownership-and-borrowing/reborrowing-and-borrow-values.md).

## Lifetime and capability dependency contracts

Lifetime and capability dependency contracts are defined in
[Dependency contracts](../ownership-and-borrowing/dependency-contracts.md) and
[Scope exits and ownership boundaries](../ownership-and-borrowing/scope-exits-and-ownership-boundaries.md).

## Nullable type form

The nullable type form is:

```bray
T?
```

A nullable value or access path has a nullable storage state.

The nullable storage state is either present or absent.

When present, the nullable value contains or reaches a value of type `T`.

When absent, the nullable value contains or reaches no value or storage of type `T`.

The absent state is a valid initialized state.

A nullable value or access path is fully initialized when it is initialized to either present or absent state.

When present, the contained `T` value follows the ownership, borrowing, movement, copying, destruction, finalization,
and capability rules of `T`.

When absent, there is no contained `T` value to access, move, copy, borrow, destroy, or finalize.

`T?` is not a named container type.

It does not expose a user-visible variant container or construction wrapper.

Every nullable type provides these built-in constant members:

```bray
value.is_present()
value.is_absent()
```

Each member evaluates its receiver exactly once and returns whether its nullable storage state is present or absent.
The query does not access, move, copy, mutate, or expose a present `T` value. It is available for every `T`, including
non-copyable types, and its result does not depend on the nullable value's physical representation.

The absence expression is:

```bray
none
```

`none` has no standalone type.

`none` is accepted only when the expected type determines a concrete nullable type `T?`.

```bray
let mut count: i32? = none;
count = 10;
count = none;
```

A value of type `T` can initialize or assign the present state of an expected `T?`.

Assigning `none` changes the nullable storage state to absent. If the access path owns a present value, that value is
destroyed first. If it holds a borrow, the borrow ends first. The binding, field, parameter, or other declaration
remains declared. Only its nullable storage state changes.

Nullable-to-nullable conversion follows the recursive explicit convertibility rule when the contained source type is
explicitly convertible to the contained target type.

The absent state remains absent during nullable-to-nullable conversion.

A present value is converted recursively.

Nullable pattern rules are defined in [Nullable patterns](../patterns/nullable-patterns.md).

Nullable propagation expression rules are defined in
[Nullable and absence expressions](../expressions/nullable-and-absence-expressions.md).

## Owned-indirection type form

The owned-indirection type form is:

```bray
box T
box[S] T
```

`box T` uses the default storage policy.

`box[S] T` uses storage policy type `S`.

`T` is the contained subject type.

`S` is the storage policy type.

For sized `T`, the storage policy type must satisfy `Storage<T>`.

The storage policy is an ordinary type that satisfies the built-in `Storage<T>` trait for the stored type.

The `Storage<T>` trait is declared by the language substrate and interpreted by the `box` type form.

Implementing `Storage<T>` is ordinary trait implementation plus the trusted declarations required by the storage
operations.

Storage behavior is never inferred from matching member names.

The trait identity of `Storage<T>` and the contracts of its required members are language-defined.

The core storage contract is:

```bray
trait Storage<T>
{
    trusted static func create(pos value: T) -> Self
        uses(manual_alloc, raw_memory, unchecked_init);

    static func borrow(pos storage: &Self) -> &T
        executes(pure, total);

    static func borrow_mut(pos storage: &mut Self) -> &mut T
        executes(pure, total);

    trusted static func release(pos storage: Self)
        uses(manual_alloc);
}
```

`Storage<T>.create` creates storage for a fully initialized `T` and moves `value` into that storage.

`Storage<T>.borrow` projects a shared borrow of the stored `T`.

`Storage<T>.borrow_mut` projects a mutable borrow of the stored `T`.

Both projections execute [purely and totally](../contracts-and-trust/execution-guarantees.md) for valid storage. They
reach the already-initialized stored value and preserve its identity and ownership and capability dependencies. The
returned mutable borrow grants authority for later mutation under the ordinary borrowing rules.

Effectful acquisition, such as locking or mapping, belongs in ordinary operations or
[scoped use](../lifecycle/scoped-use.md). The acquired capability retains the dependencies needed for access throughout
the borrow and any cleanup that uses it.

The stored `T` is resolved and destroyed through its mutable projection before the storage object is released. This uses
the same lifecycle rules as inline ownership, including abandonment of inherited graceful cleanup.

`Storage<T>.release` releases the storage object after the stored value has been destroyed or otherwise removed
according to the storage contract. Its representation must remain valid without a live `T`, for example by retaining
`Uninit<T>`. Release must not read the retired target as initialized or repeat its cleanup.

`Storage<T>.create` requires `T` to be sized.

The `box[S] T` type form can store an unsized subject only when the type-form rule defines how to store a sized concrete
value behind that subject.

For `box[S] view TraitApplication`, box construction stores a sized concrete value `U` using `Storage<U>`, then forms
the view from the stored `U` and the selected `U(TraitApplication)` implementation witness.

For `box[S] [T]`, box construction uses contiguous owned storage behavior for element type `T` and a runtime element
count.

The storage policy allocates storage for the element count, initializes each element exactly once, projects slice
borrows, and releases the allocation. Initialized elements are resolved and destroyed before release.

```bray
let sink: box[Heap] view Sink = box[Heap](file_sink);
```

Here `file_sink` has a sized concrete type such as `FileSink`.

The storage policy must satisfy `Storage<FileSink>`.

The view type is `view Sink`.

The resulting box owns the stored `FileSink` and carries the implementation witness for `FileSink(Sink)`.

The default storage policy is `Heap`.

A storage policy can require construction arguments.

Those arguments are supplied to the box construction expression after the contained value argument.

```bray
let point: box[AllocatorStorage<MyAllocator>] Point =
    box[AllocatorStorage<MyAllocator>](
        { x = 1.0, y = 2.0, },
        storage = storage,
    );
```

Storage construction arguments are part of the storage policy's construction contract.

They are not part of the `Storage<T>` type application.

A `Storage<T>` implementation must preserve Bray ownership, borrowing, initialization, destruction, finalization,
capability, effect, and trusted-obligation rules.

Trusted storage members expose implementation power only inside their bodies.

Calling `box(...)`, borrowing through a box, and destroying a box remain ordinary operations when the selected storage
implementation satisfies its public contract.

For sized `T`, a `box[S] T` value owns separately stored `T`.

For `box[S] view TraitApplication`, the box owns the stored concrete value and exposes it through the trait-view
subject.

For `box[S] [T]`, the box owns the contiguous element storage and exposes it through the slice subject.

Moving a `box[S] T` moves ownership of the indirection value.

Destroying a `box[S] T` destroys the stored value and releases storage according to the storage policy.

For a path `b` of type `box[S] T`, `b.*` names the contained or viewed value, as [target
paths](../expressions/path-expressions.md#target-paths) describe. `&b` borrows the box and `&b.*` borrows the contained
or viewed value. A mutable borrow `&mut b.*` needs mutation authority over the box access path.

The outer representation of `box[S] T` has statically known finite size independent of `T`.

`box[S] T` can serve as an indirection boundary for recursive types.

Box construction is handled by box construction expressions.

```bray
let node: box List<i32> = box(Empty);
```

Box construction expression rules are defined in
[Box construction expressions](../expressions/box-construction-expressions.md).

## Trait-view type form

The trait-view type form is:

```bray
view TraitApplication
```

`TraitApplication` must be an exact trait application.

If the trait declaration is generic, the view type must supply the generic arguments required by the trait application.

```bray
view Sink
view Encoder<Json>
```

A trait view exposes a hidden concrete value through the callable and contract surface of one trait application.

The concrete implementing type is not part of the visible static type.

A trait view carries the implementation witness needed to dispatch calls through the selected trait implementation.

The implementation witness is part of the trait view's dependency contract.

The runtime representation of a trait view is implementation-defined.

It must preserve the view's ownership, borrowing, lifetime, destruction, finalization, capability, effect, and contract
semantics.

`view TraitApplication` is unsized.

It is not a storable value type by itself.

It must appear behind a type form that defines storage or access for an unsized subject.

The defined forms are:

```bray
&view TraitApplication
&mut view TraitApplication
box[S] view TraitApplication
```

This is rejected:

```bray
let sink: view Sink = file_sink;

struct Logger
{
    sink: view Sink;
}
```

This is valid:

```bray
struct Logger
{
    sinks: [box[Heap] view Sink; 4];
}
```

A trait view is not a dynamic type.

It does not permit runtime type tests, downcasting, field access on the hidden concrete type, or calls outside the
selected trait view surface.

The only behavior available through a view is behavior declared by the exact trait application and accepted by the
view-surface rules.

A concrete value can form a view only when its type satisfies the exact trait application through a participating
implementation.

If no participating implementation satisfies the exact trait application, view formation is rejected.

If more than one participating implementation could satisfy the exact trait application, view formation is rejected by
coherence rules before the view is formed.

Static functions in a trait are not part of a value view surface.

A callable trait member is part of a view surface only when its signature, contracts, effects, capabilities, and
obligations can be checked without naming the hidden concrete type.

A callable trait member that mentions `Self` outside the receiver is not part of a view surface.

A callable trait member with its own generic parameters is not part of a view surface.

A callable trait member that exposes an unfixed type-valued member is not part of a view surface.

A trait with type-valued members can still be used statically through generic constraints and exact trait applications.

When runtime dispatch must expose a related type through a view, that related type must be represented as an input to
the trait application rather than as a type-valued member output.

For example:

```bray
trait Stream<Item>
{
    mut func next() -> Item?;
}

let stream: &mut view Stream<Token> = &mut token_stream;
```

A shared borrowed view permits shared receiver methods.

A mutable borrowed view permits shared and mutable receiver methods.

An owned boxed view permits shared, mutable, and consuming receiver methods according to the box access path, ownership
state, and receiver mode.

Consuming a boxed view consumes the owning box value.

The hidden concrete value is destroyed and finalized according to the selected implementation, the concrete type, and
the storage policy.

## Fixed-size array type form

The fixed-size array type form is:

```bray
[T; N]
```

`T` is the element type, and `N` is the length. The array contains exactly `N` elements of type `T`, with `N` forming
part of its type identity. The length is a nonnegative compile-time constant expression of type `usize`. When it remains
symbolic, nonnegativity is checked for each concrete instantiation before the array type is used as a materializable
type.

`bytes<N>` spells the same type as `[u8; N]`. The two spellings have identical type identity, layout, ABI,
copy and move rules, and operations. A local `let` annotation may use bare `bytes` when its initializer supplies
the fixed extent through a byte string, an element-list array, a repeated array with an integer literal count,
or a value that already has a fixed byte-array type. A repeated-array count computed from another expression
requires an explicit extent. Other declarations use `bytes<N>` or `[u8; N]` so their type is explicit.

Every fixed-size array access path has built-in `length() -> usize` and `is_empty() -> bool` methods. `length()` returns
`N`, and `is_empty()` reports whether `N` is zero.

Each element has its own initialization state while the array is being initialized or after a partial move.

An array value is fully initialized when every element is initialized.

Array element access uses indexing syntax.

An array index must be a nonnegative integer index accepted by the array indexing contract.

For an array of length `N`, an element index is valid only when it is less than `N`.

Indexing a fixed-size array access path names the selected element access path.

Slicing a fixed-size array access path names contiguous substorage with slice type `[T]`.

Array construction is handled by array expressions and array generator expressions.

Moving a complete array moves every initialized element as part of the array value.

Copying an array requires the element type to satisfy the required copy contract.

Borrowing an array borrows the array storage. Element access and slice projection can derive narrower borrows from that
borrow when ordinary borrowing rules permit it.

Moving an element out of an owned array access path is a partial move that leaves the array partially initialized.
Array destruction processes only initialized elements, in reverse index order. The array retains its elements'
finalization obligations.

Array expression rules are defined in [Array expressions](../expressions/array-expressions.md) and
[Array generator expressions](../expressions/array-generator-expressions.md).

## Incomplete-extent array representation

The incomplete-extent array representation is:

```bray
[T; ..]
```

It describes a runtime-counted trailing sequence of `T` elements. It is available as the final stored field of a
`@layout(c)` product and contributes no standalone value form. The containing product's layout and access rules are
defined by
[Flexible trailing storage](../targets-layout-abi-and-raw-memory/product-layout.md#flexible-trailing-storage).

Array indexing and slicing expression rules are defined in
[Index access expressions](../expressions/index-access-expressions.md).

## Slice type form

The slice type form is:

```bray
[T]
```

`T` is the element type.

`[T]` is an unsized contiguous sequence type.

The slice length is runtime state carried by an indirection boundary.

A slice type cannot appear as a local value by itself, a by-value parameter type, a by-value result type, or a by-value
field type.

A slice type can appear behind an indirection boundary:

```bray
&[T]
&mut [T]
box[S] [T]
```

`&[T]` is a shared slice borrow.

`&mut [T]` is a mutable slice borrow.

`box[S] [T]` is owned contiguous slice storage using storage policy `S`.

Owned slice storage has a fixed length after construction.

Resizable buffers are library types built on top of storage primitives rather than a meaning of `[T]`.

A shared slice borrow permits observation of initialized elements.

A mutable slice borrow permits mutation of initialized elements according to ordinary exclusive-borrow rules.

Slice access paths have built-in `length() -> usize` and `is_empty() -> bool` methods. They observe the runtime length
carried by the slice indirection and do not inspect or move any element.

Borrowed slices do not own their elements.

Moving an element out through a borrowed slice is not allowed.

Moving `box[S] [T]` moves the owned contiguous storage, its runtime length, and its initialized elements as one owned
value.

Destroying `box[S] [T]` destroys initialized elements in reverse index order and then releases the underlying storage
through `S`.

For `b: box[S] [T]`, `&b.*` produces `&[T]` and `&mut b.*` produces `&mut [T]`, according to the access path
authority.

Indexing `box[S] [T]` projects through the owned indirection to the selected element.

Slicing `box[S] [T]` projects through the owned indirection to contiguous substorage.

Slice projection never copies elements.

Slice projection cannot change the length of the projected storage.

## Array and slice iteration

Bray provides exact implementations of the [iteration traits](implementations.md#iteration-traits) for arrays and
slices:

| Implementation            | `Element` | What an element depends on                                         |
|---------------------------|-----------|--------------------------------------------------------------------|
| `&[T; N](Iterable)`       | `&T`      | The iterated array. It can be kept while the cursor advances.      |
| `&[T](Iterable)`          | `&T`      | The iterated slice. It can be kept while the cursor advances.      |
| `&mut [T; N](Iterable)`   | `&mut T`  | The cursor. It is valid until the cursor is used again.            |
| `&mut [T](Iterable)`      | `&mut T`  | The cursor. It is valid until the cursor is used again.            |
| `[T; N](Iterable)`        | `T`       | Neither the array nor the cursor. The iteration owns it.           |

Each cursor produces the elements in ascending index order, every element once. It produces exactly as many as
`length()` returns for the source, and implements
[`FiniteIterator`](implementations.md#finite-iteration). Each cursor meets
[`CountedIterator`](implementations.md#finite-iteration), and `iterate` guarantees that `remaining()` of its result
equals `length()` of the source. The cursors that produce `&T` and `T` meet
[`IndependentIterator`](implementations.md#iteration-traits). The cursor types have no name of their own, and
`S(Iterable).Cursor` names the one of a subject `S`.

`iterate` executes `pure` and `total`, and `next` executes `confined` and `total`.

```bray
let mut counts = [1, 2, 3];

for count in counts
{
    inspect(count.*);
}

for count in mut counts
{
    count.* += 1;
}

for count in move counts
{
    take(count);
}
```

Consuming iteration moves the array into the cursor, which gives up one element at each step. The elements that the
iteration doesn't reach end with the cursor, in reverse index order.

[Iteration source resolution](../expressions/iteration-source-resolution.md) borrows an unmarked source. A source that
already is a borrow is therefore dereferenced, or moved into the iteration:

```bray
func sum(pos values: &[i32]) -> i32
{
    let mut total: i32 = 0;

    for value in values.*
    {
        total += value.*;
    }

    return total;
}
```

## Tuple type form

A tuple type form is:

```bray
(T1, T2)
```

A tuple type is a fixed-size ordered product type. Its arity is the number of element types, which are part of the tuple
type in order.

A one-element tuple type uses a trailing comma.

```bray
(T,)
```

The trailing comma distinguishes a one-element tuple type from grouping parentheses.

Each tuple element has its own type and initialization state. The tuple is fully initialized when every element is
initialized.

Tuple construction is handled by tuple expressions.

Moving a complete tuple moves every initialized element as part of the tuple value.

Copying a tuple requires every element type to satisfy the required copy contract.

Borrowing a tuple borrows the tuple storage. Tuple element projection can derive narrower borrows from that borrow when
ordinary borrowing rules permit it.

Moving an element out of an owned tuple access path is a partial move that leaves the tuple partially initialized.
Tuple destruction processes only initialized elements, in reverse element order. The tuple retains its elements'
finalization obligations.

Tuple expression rules are defined in [Tuple expressions](../expressions/tuple-expressions.md).

Tuple element projection uses dot-number syntax.

```bray
pair.0
pair.1
```

The projection number is a compile-time tuple element position.

The selected position must be within the tuple arity.

Tuple element projection names the selected element access path.

Tuples do not support bracket indexing or slicing.

## Callable type form

The callable type form is:

```bray
func(parameter: Type, ...) -> Result
```

A callable type describes the contract required to invoke a callable value. Its parameter names and `pos` permissions
determine argument binding, while parameter and result types constrain the supplied and returned values. Execution mode
and ABI determine how the call executes and crosses an ABI boundary.

The type also preserves the call's ownership and borrowing behavior, mutation authority, lifetime dependencies,
capability requirements, effects, trusted caller obligations, and finalization behavior. These are caller-visible
requirements under the [callable contract rules](../callables/callable-types-and-values.md).

```bray
func(left: i32, right: i32) -> i32
func(pos value: i32) -> i32
const func(pos value: i32) -> i32
async func(pos request: Request) -> Response
@abi(c) func(pos context: DataPointer<u8>, pos value: i32) -> i32
```

A callable returning `unit` can omit the result type.

Callable types preserve caller-visible obligations.

Const eligibility is a caller-visible callable contract.

A callable with trusted caller obligations requires a callable type that preserves those obligations.

Callable values and callable declarations are checked by [Callables](../callables.md).

Contract clauses attach after the callable type signature.

```bray
func(pos value: i32) -> i32
    requires(value >= 0)
```

Contract clauses on callable type forms use the same predicate-expression syntax as contract clauses on callable
declarations.

Const callable type forms use `const` before `func`.

```bray
const func(pos value: i32) -> i32
```

Async callable type forms use `async` before `func`.

```bray
async func(pos request: Request) -> Response
```

Trusted callable type forms preserve the `trusted` modifier and trusted caller obligations. Body capabilities in
`uses(...)` do not become caller obligations or have to match during
[callable conversion](../callables/callable-types-and-values.md#callable-contract-conversion).

```bray
trusted func(pos bytes: &mut [u8])
    uses(raw_memory)
```

ABI-qualified callable type forms use `@abi(...)` immediately before `func`.

```bray
@abi(c) func(pos context: DataPointer<u8>, pos value: i32) -> i32
```

Callable ABI is part of the callable type's visible contract.

A named callable contract declaration gives a reusable name to a callable type form. Named callable contract rules are
defined in [Callable types and values](../callables/callable-types-and-values.md).

```bray
callable Transform =
    func(pos value: i32) -> i32;
```

The callable name can be used in type positions that expect a callable type.

A named callable contract can be generic.

```bray
callable Mapper<T, U> =
    func(pos value: T) -> U;
```

A named callable contract can have `with(...)` constraints.

```bray
callable OrderedPredicate<T>
    with(T: Comparable<T>) =
    func(pos left: &T, pos right: &T) -> bool;
```

[Named callable contracts](../callables/callable-types-and-values.md#named-callable-contracts) defines naming,
satisfaction, and overloading restrictions for this type form.

Lambda expressions produce anonymous callable values. Lambda callable rules are defined in
[Lambda expressions and anonymous callables](../callables/lambda-expressions-and-anonymous-callables.md).

A lambda's callable type is described by its parameter names, parameter call-position permissions, parameter types,
result type, execution mode, callable ABI, contract clauses, and trusted obligations.

Lambdas are capture-free.

A lambda can be used where a callable type is expected when [callable contract
conversion](../callables/callable-types-and-values.md#callable-contract-conversion) allows it to have that type.

The call surface of a lambda is its visible callable contract.

## Type forms and construction

`box` is the sole type form that defines construction expression syntax.

```bray
box[S] T
box[S](value, ...)
```

A type form with construction behavior defines how a value of the produced type is constructed from runtime expressions
and compile-time arguments.

A type-form construction expression is language-defined.

A type-form construction expression can invoke ordinary declarations, trait behavior, lifecycle declarations, storage
behavior, trusted declarations, and contract clauses according to the type form's rules.

A type form with no construction behavior cannot be used as a construction expression through type-form syntax.

Type-form construction expression rules are defined in
[Type-form construction expressions](../expressions/type-form-construction-expressions.md).

## Type forms and recursive types

A stored field type must have known finite outer size.

A recursively reachable stored field is valid only when every recursive path back to the declaring type crosses an
owning indirection boundary.

An **owning indirection boundary** is a type form whose outer value has known finite size and owns storage for its
subject separately from the outer value.

The owning indirection boundary is `box[S] T`.

This includes `box[S] view TraitApplication`.

```bray
struct Node
{
    next: Self; // invalid
}

struct Node
{
    next: box[Heap] Self; // valid
}
```

Borrow types are finite access values.

Borrow types are non-owning and do not make a type own recursive structure.

```bray
struct View
{
    next: &Self; // valid finite representation, non-owning
}
```

Structural type forms do not break recursive stored ownership.

Products, union payloads, tuples, arrays, and nullable values keep their stored subjects inline for recursive sizing.

```bray
struct Node
{
    next: Self?; // invalid
}

struct Node
{
    children: [Self; 2]; // invalid
}

struct Node
{
    next: (box[Heap] Self)?; // valid
}
```

Generic type applications do not hide recursive storage.

After generic substitution, the resulting stored field type must satisfy the same recursive stored-field rules.

```bray
struct Wrap<T>
{
    value: T;
}

struct Node
{
    next: Wrap<Self>; // invalid
}
```

A type can't contain ever larger versions of itself. This also holds when the path crosses an owning indirection
boundary.

```bray
struct Node<T>
{
    next: (box Node<(T,)>)?; // invalid
}
```

## Type forms and layout

A type form contributes layout constraints to the produced type.

Some type forms have implementation-defined default layout, and some type forms can use any representation that
preserves their semantics.

General layout directives, layout modes, layout options, padding behavior, layout helpers, and public ABI rules are
defined in [Layout contracts](../targets-layout-abi-and-raw-memory/layout-contracts.md).

## Type-form eligibility

A type form is introduced by the language when the form has core semantic meaning.

A type form earns core status when ordinary named types and behavioral contracts cannot express the construct without
losing static facts about ownership, storage, borrowing, layout, lifetime behavior, callable behavior, initialization,
destruction, or finalization.

`box` is a type form because owned indirection affects recursive type sizing, ownership transfer, destruction, borrow
projection, and storage identity.

`?` is a type form because nullability is a core value-state shape used throughout the language.

`func(...) -> ...` is a type form because callable values carry parameter, result, ownership, effect, execution, and
contract semantics.

## Navigation

- [Language index](../index.md)
- [Types index](../types.md)
- Previous: [Union Types](union-types.md)
- Next: [Traits](traits.md)
