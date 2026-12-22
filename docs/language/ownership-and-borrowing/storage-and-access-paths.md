# Storage and access paths

Storage is a location that can hold a value or part of a value.

An access path is a source-level route to storage or to a subpart of storage. The path **names** that storage. A
written path names the same storage in every context: an expression, an assignment destination, the operand of a borrow
expression, an entry of a `borrows(...)` or `writes(...)` clause, and a predicate argument.

Examples of access paths include:

- local bindings,
- product-static instances,
- thread-local static instances on the current exact native-thread attachment,
- field access paths,
- tuple element projections,
- array element projections,
- slice element projections and slice projections,
- active union payload access paths,
- [target paths](../expressions/path-expressions.md#target-paths), which name the target of an indirection with `.*`,
- borrow-derived projections.

```bray
point.x
rectangle.min.x
buffer[index]
buffer[1..4]
shape.radius
slot.*
```

For `counter: &mut Counter`, `counter` names the parameter binding, which holds a borrow, and `counter.*` names the
`Counter` that the borrow reaches.

Every access path has:

- a type,
- an initialization state,
- a capability state,
- an ownership or borrowing state,
- a dependency contract.

An access path can be observed only when observation capability is available.

An access path can be mutated only when mutation authority is available, the named declaration permits mutation, and
[borrow compatibility](borrow-rules.md) permits mutation and the
[ownership state](ownership-states.md) permits the selected operation.

An access path can be moved from only when ownership of the named value is available, the named value is initialized,
[borrow compatibility](borrow-rules.md) permits the move, and its [lifecycle obligations](../lifecycle/finalization.md)
can transfer with the value.

Access paths compose component by component. Each component is checked using the type, capability, initialization, and
ownership state produced by the preceding component.

A static access path has no source-owned movement or whole-storage mutation authority. It can be observed and
shared-borrowed while its dependency root remains available. Interior mutation can project capabilities only through an
operation whose contract establishes synchronization, atomicity, single assignment, or scoped exclusivity.

A product-static path is rooted in its owning product instance. A thread-local static path is rooted in both its owning
product and the current exact native-thread attachment. These roots participate in every projection from the path.

A target path `p.*` has the same root as `p`, so it depends on that root.

## Reachable storage

The storage **reachable** from a path `p` is the storage that `p` names, plus, for each borrow, box or raw pointer
stored there, the storage reachable from its target. The target of a raw pointer covers all storage that offsets from it
within its allocation can address. A path **reaches** the storage reachable from it. A value reaches the storage
reachable from the storage that holds it.

The **writable** part of the storage reachable from `p` is the reachable storage that doesn't lie behind a shared
borrow, plus all [open storage](../targets-layout-abi-and-raw-memory/memory-field-types.md#what-the-basic-types-contain)
that is reachable from `p`.

For `tree: &mut Tree`, where `Tree` has a `root: box Node` field, the storage reachable from `tree.root` is the field,
the `Node` that the box owns, and the storage reachable from that node. A shared borrow stored in the node adds what it
reaches, but not to the writable part.

## Disjoint storage

Two access paths are disjoint when the storage each one names doesn't overlap the storage reachable from the other.
Storage is known not to overlap other storage only through the reasons below. Otherwise, the access paths are treated as
potentially overlapping.

- distinct product fields, tuple elements and active union payload fields,
- distinct array elements and slice ranges, when
  [contract reasoning](../contracts-and-trust/contract-reasoning.md#required-evidence-and-proof-limits) establishes
  that their indexes differ, such as `i != j` for `x[i]` and `x[j]`, or `b1 <= a2` for `x[a1..b1]` and `x[a2..b2]`,
- a target path: the storage that `p.*` names doesn't overlap the storage that `p` names,
- an owning or exclusive indirection: the target of a box, or of an active `&mut` borrow, doesn't overlap any storage
  that isn't reached through that box or borrow,
- trusted evidence: only trusted evidence, such as [`sole_ownership` or
  `owned_allocation`](../targets-layout-abi-and-raw-memory/raw-memory-predicates-and-capabilities.md), shows that the
  target of a raw pointer doesn't overlap the storage that holds the pointer.

Whether borrowing, mutation, movement, initialization, destruction, or finalization of one access path affects another
depends on their disjointness. The same storage relationship governs condition refinement.

## Navigation

- [Language index](../index.md)
- [Ownership and borrowing index](../ownership-and-borrowing.md)
- Previous: [Overview](overview.md)
- Next: [Ownership states](ownership-states.md)
