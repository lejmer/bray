# Dependency contracts

Bray does not have source-level lifetime parameters or source-level lifetime annotations.

Lifetime and capability dependency contracts are semantic conditions. Inside a body, the operations that produce a
value determine its dependency contract. Across a call, the callee's declaration determines it, as
[result dependencies](#result-dependencies) describes.

A dependency contract records the non-local requirements that must remain true for a value, access path, callable value,
trait view, async computation, task handle, or stored field to remain valid.

A dependency contract can include:

- storage that must remain alive,
- storage that must remain initialized,
- borrow capability that must remain active,
- mutation authority that must remain exclusive,
- scoped capability that must remain live,
- finalization or destruction obligations that must remain attached to the value,
- conditions whose validity depends on the same storage, capability, or ownership state.

The non-lexical storage roots include exact product instances and exact native-thread attachments. A product-static
borrow records the product and static instance that must remain available. A thread-local static borrow also records the
attachment on which the storage exists and can be used.

A structured thread owner can retain a creating-run borrow until the child terminates. The retained dependency prevents
conflicting source access and prevents the owner from outliving the reached storage. A detached or otherwise unscoped
independent run has no such owner and therefore cannot carry that borrow.

Source code doesn't write the dependency contract of each value. A declaration states the dependency contract of its
calls through its parameter modes and types, its result type, and its `borrows(...)` and `writes(...)` clauses. A
caller relies on that declaration and never on the callee's body. Changing a body therefore cannot change which calls
are accepted.

A generic body can move a value of a type parameter to another run only when its declaration states that the type is
[transferable](../contracts-and-trust/static-constraints.md#type-conditions).

This rule applies to user code and standard-library code equally. A trusted private runtime operation that creates a
thread or publishes synchronized storage obtains the same boundary from the selected product ABI's machine-readable
semantic contract. The private binding is associated with a closed binary ABI role during the trusted
product-and-standard-library build. Its source name or package receives no special recognition. Ordinary wrappers are
checked against that contract, and the substrate implementation is trusted. Public wrappers expose only their own
declared contracts, not the private role.

Each expression that produces a value or access path also produces a dependency contract.

Owned values carry the dependency contracts of their initialized subvalues.

Borrow values carry the reached storage, borrow capability, and invalidation requirements of the borrow.

Nullable values carry the dependency contract of their contained value only while present.

Product, union, tuple, array, and box values carry the dependency contracts of the parts they currently own or borrow.

Callable values carry the dependency contract of the callable declaration or lambda expression that produced them.

Lambda expressions do not capture enclosing local state.

A trait view carries the dependency contract of the access or storage form that contains the view, plus the requirements
of the implementation witness needed for the selected trait application.

A `Future<T>` carries the dependency contract of its retained computation state. A `Task<T>` preserves that contract
across the independent run boundary and adds the task-resolution obligation represented by the handle. Their value
contracts also preserve the deferred execution contract and guaranteed normal-completion postcondition template.
[Flow-state merging](../expressions/expression-results.md#flow-state-merge) retains only guarantees common to every
reachable producer.

A borrow lent to a synchronous call ends at its normal return unless the [result](#result-dependencies) or the
[storage](#stored-dependencies) that the call can change keeps it. This rule applies equally to calls through callable
values. A call through a callable value relies on the callable type's contract, even when the producer of the value is
statically known.

Moving a value moves its dependency contract with the value.

Product-rooted dependencies can escape a callable and cross package or dynamic-library boundaries only when the
destination retains the provider product. Exact-thread-rooted dependencies can escape a callable only into an owner that
remains on that attachment. They pin a retained task while live.

An extern static reference and a dynamically resolved symbol carry the exact provider dependency on their raw pointer
result. A thread-local extern static additionally carries the exact native-thread attachment. Converting a raw code
pointer into a callable or anchoring a raw data pointer into a borrow preserves those roots on the resulting value.

A provider product cannot close or unload while a live external transitive dependency can reach its storage, entries,
callbacks, callable values, or code. A dependency owned by a static in the active teardown set instead orders consumer
cleanup before provider cleanup and is released when the consumer is destroyed. A native-thread attachment cannot detach
while a live dependency outside its scheduled thread-local static cleanup can reach its storage.

Static dependency templates, including generic selected-witness and target-dependent terms, are recorded in compiled
interfaces. Closed templates contribute lifecycle graph edges for product and thread cleanup.

Destroying, finalizing, cancelling, joining, assigning `none`, or otherwise resolving a value resolves or invalidates
the dependency contract carried by that value according to the operation's contract.

## Result dependencies

A call's result depends on the call's inputs only as the callee's declaration states.

A call **lends** a borrow through each parameter and receiver that its declaration takes by shared or mutable borrow.
Any other borrow in an input was already inside that input. It can be part of an owned argument, or it can be stored in
the storage that a lent borrow reaches.

The result can depend on a lent borrow only when its declared type has a place for a borrow. A borrow type is such a
place, and so is a raw pointer. A type has a place when one of its parts does. A type that
[ends what it contains](../targets-layout-abi-and-raw-memory/memory-field-types.md#what-the-basic-types-contain) has a
place only when that content has one, because nobody lends memory that a value owns. A type parameter, a type-valued
trait member, and `Self` in a trait have none, whatever type a call selects for them, unless the declaration's
`with(...)` clause equates them to a type that has one.

The result can depend on every borrow that was already inside the inputs when its declared type has a place for a
borrow. When it has none, the result can depend on the borrows within input values whose declared type is a type
parameter, a type-valued trait member, or `Self` in a trait, because it can hold such a value or a copy of it. It can
depend on the other borrows that were already inside the inputs only when the inputs can reach a callable value whose
result type can contain a borrow. A call through that value can make a new borrow from any borrow that it gets.

```bray
func take<T>(pos slot: &mut Slot<T>) -> T
{
    ...
}

func get<T>(pos slot: &Slot<T>) -> &T
{
    ...
}
```

The result of `take` doesn't keep `slot` borrowed, also when `T` is a borrow type. That borrow was already inside the
slot, so the result still depends on the storage that it reaches. The result of `get` keeps `slot` borrowed.

```bray
struct Copier<T>
{
    values: &std.collection.List<T>;
    mut index: usize = 0;
}

struct Reader<T>
{
    record: &Record;
    read: func(pos record: &Record) -> T;
}

func next_copy<T>(pos copier: &mut Copier<T>) -> T?
    with(T: Copyable)
{
    ...
}

func read<T>(pos reader: &Reader<T>) -> T
{
    ...
}
```

The result of `next_copy` depends on the borrows within the copied `T` value, but not on `values`. It can outlive the
list, also when `T` is a borrow type. The result of `read` can depend on `record`, because `read` can make a borrow from
it.

A `borrows(...)` clause lists what the result can depend on. The result depends on nothing else, neither on lent
borrows nor on borrows that were already inside the inputs. The clause replaces the rules above, so it can also allow a
dependency that they don't. `borrows()` states that the result depends on no input.

Each entry is read like an expression evaluated when the call starts. Its root is a parameter, `self`, a static, or
`external`. The result can depend on what the entry's value depends on, as the same expression would in a body:

- A parameter that is a borrow, such as `item`, has the lent borrow as its value.
- `self` names the receiver, as in a method body. It stands for the borrows that the receiver holds. `&self` and
  `&mut self` keep the receiver borrowed.
- A borrow expression, such as `&item.name` or `&mut item.name`, is a borrow of that part. The result keeps the borrow
  through which it reaches the part, of the kind written, and reaches only that part.
- Any other path has the value stored there. The result can depend on the borrows that this value holds, but not on the
  borrows through which the path reaches it. `slot.*` stands for the borrows held in the slot, not for the borrow of the
  slot. `reader.record` stands for the borrow stored in `reader.record`, not for `reader`.
- An owned parameter or a part of one, such as `window.address`, stands for the dependencies that its value carries. A
  raw pointer carries the dependencies of what it addresses.

A dependency on a borrow covers the borrows held in the storage that it reaches, because that storage keeps them while
the borrow is kept.

```bray
func take_item(pos slot: &mut Slot<&Item>) -> &Item
    borrows(slot.*)
{
    ...
}

struct Window
{
    address: DataPointer<u8>;
    length: usize;
}

func start(pos window: Window, pos fallback: DataPointer<u8>) -> DataPointer<u8>
    borrows(window.address)
{
    ...
}
```

The result of `take_item` can be the borrow held in the slot, and it doesn't keep `slot` borrowed. Without the clause,
it would keep `slot` borrowed, because its type has a place for a borrow. The result of `start` can address what
`window.address` addresses, but not what `fallback` addresses.

An implementation of a trait member has the result dependencies of the trait's declaration. Its own `borrows(...)`
clause can narrow them, and so can the rules above when they are read with the implementation's types in place of
`Self` and of the trait's type-valued members. The result depends only on what both readings allow.

The declaration behind a callable value can know the type that a type parameter stands for. The result of a call through
a callable value can therefore depend on every borrow in its inputs when its type can contain a borrow, unless the
callable type has a `borrows(...)` clause.

The result dependencies of an async callable describe its completion value. The `Future<T>` that the call creates
depends on every input.

A result can depend on product-static storage without naming it when nothing can change that storage through the result.
Otherwise a `borrows(...)` entry names the static or the part of it. A result can't depend on thread-local static
storage.

Code can change storage outside the program through a borrow in a result only when a `borrows(...)` entry names
`external`. This isn't about raw pointers. A foreign declaration without a `borrows(...)` clause has this entry in
addition to the rules above.

The kind of each dependency follows from the parameter's mode, or from the borrow that an entry writes. A dependency
through a borrow requires the reached storage to stay alive and the borrow to stay active. An owned value moved into the
call carries its own dependency contract to the result.

```bray
func pick(pos left: &Item, right: &Item, use_left: bool) -> &Item
    borrows(left, right)
    when(use_left)
    {
        borrows(left)
    }
{
    if use_left
    {
        return left;
    }

    return right;
}
```

A `borrows(...)` clause is an upper limit. Every applicable clause holds, including clauses in `when(...)` groups whose
guards hold at entry. The result depends only on what every applicable clause allows. In the example, a caller that
passes `use_left = true` can change `right` while it keeps the result.

The body is checked against its declaration on every normal completion. A result that depends on a borrow that the
declaration doesn't allow is rejected.

## Stored dependencies

A call can store a borrow in storage that it can change, which is its
[write set](../callables/effects-and-capabilities.md#write-sets).

The call can store a borrow that was already inside its inputs in all of that storage. It can store a lent borrow only
where the declared type of the storage has a place for a borrow of that type.

```bray
func add(pos list: &mut std.collection.List<&Item>, pos item: &Item)
{
    ...
}
```

After the call, `list` depends on `item`.

A call can't store a borrow in storage that the same borrow reaches.

```bray
struct Node
{
    mut value: u32;
    mut link: (&u32)?;
}

struct Holder
{
    node: &mut Node;
}

func tie(pos holder: Holder)
{
    holder.node.link = &holder.node.value; // invalid
}
```

A call can't store a borrow of static storage in storage of its inputs when something can change the static storage
through it. It can return such a borrow instead, because a `borrows(...)` entry then names the static.

A borrow of a local variable, or one from an input, can't be stored in storage outside the program. A borrow through
which code can change that storage can't be stored in an input.

The declaration behind a callable value can know the type that a type parameter stands for. A call through a callable
value can therefore store every borrow in its inputs in any part of its write set whose type can contain a borrow.

The body is checked against its declaration. A lent borrow that the body stores where the declaration has no place for
it is rejected.

### Hidden borrows

Generic code can't see the borrows inside a value whose type is a type parameter, `Self` in a trait or a type-valued
member. A declaration that writes the type of an input with one of these hides those borrows.

An implementation of a trait member can't store a borrow that was already inside its inputs in storage that it reaches
through a borrow that the member's declaration hides. It can move or copy a borrow within the storage behind one hidden
borrow.

```bray
trait Combine
{
    consume func combine(pos other: Self);
}

impl &mut Node(Combine)
{
    consume func combine(pos other: Self)
    {
        self.link = &other.value; // invalid
    }
}
```

A callable value has the same limit. When a callable type writes the type of an input with a type parameter, a callable
can become a value of that type only if its own declaration rules out such a store.

A call of a generic declaration therefore stores nothing behind a borrow that a type parameter hides.

## Values that borrow from each other

Two owners in one body can hold borrows of each other. That is an error when they end and the end of either one runs a
finalizer or a destructor. Only borrows that the body itself makes count.

## Navigation

- [Language index](../index.md)
- [Ownership and borrowing index](../ownership-and-borrowing.md)
- Previous: [Reborrowing and borrow values](reborrowing-and-borrow-values.md)
- Next: [Partial moves](partial-moves.md)
