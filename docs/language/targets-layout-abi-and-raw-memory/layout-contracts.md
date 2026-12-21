# Layout contracts

A **layout contract** specifies a type's physical representation. Default layout is implementation-defined and is not
public ABI. Without `@layout(...)`, field and variant declaration order remain semantic, while physical field offsets,
tag representation, padding, size, alignment, and representation choices are implementation-defined. These choices can
differ across targets, implementations, and implementation versions, but they always preserve Bray semantics.

Source code can depend on physical layout only when an explicit layout contract is declared.

Layout directives use `@layout(...)`.

```bray
@layout(mode, option = value, ...)
```

The first argument is the layout mode.

Remaining arguments are named layout options.

Only one `@layout(...)` directive can apply to a primary representation declaration.

`@layout(...)` attaches to primary representation declarations, not to arbitrary type expressions or implementation
blocks.

For user-declared types, the primary representation declarations that accept `@layout(...)` are `struct` and `union`.

The layout modes are:

- `stable`,
- `c`,
- `transparent`.

`stable` declares a Bray-defined physical layout for the target layout profile.

`c` declares target C ABI-compatible physical layout.

`transparent` declares that a product type has the same physical layout and ABI as its single storage field.

The layout options are:

- `align = N`,
- `pack = N`,
- `size = N`,
- `tag = IntegerType` or `tag = none`.

`align = N` raises the aggregate alignment to at least `N`.

`N` must be a compile-time integer constant and a power of two.

`align` is valid for `stable` and `c` layout.

For `c` layout, the requested alignment must be representable by the target C ABI.

`pack = N` caps field and payload alignment at `N`.

`N` must be a compile-time integer constant and a power of two.

`pack` is valid only for `stable` layout.

`pack` is valid only when the laid-out representation is plain storage.

Plain storage means every represented field and payload is recursively plain storage and the representation has no
destructor, finalizer, scoped lifecycle declaration, ownership obligation, resource obligation, finalization obligation,
borrow field, `box`, trait-view field, callable field, task field, or protected representation.

Packed fields and packed payload components can be loaded and stored by value according to the packed layout contract.

A packed field or payload component can be borrowed as `&T` or `&mut T` only when `align_of<T>()` divides both of
these:

- the alignment of the nearest enclosing value on the access path that isn't reached through a packed field or payload
  component,
- the sum of the offsets along the path from that value to the component, as [product layout](product-layout.md) and
  [union layout](union-layout.md) give them for the `stable` layout.

Layout differs between targets, so such a borrow can be valid on one target and rejected on another.

`size = N` supplies the exact byte size of a bodyless opaque struct. It is valid only with `stable` or `c` layout on a
bodyless struct and requires an explicit `align = A` that satisfies the alignment rules above. The size must be
representable by the selected target and must be a multiple of the effective alignment.

`tag = IntegerType` sets the physical tag type of a union.

`tag` is valid only for union layout.

The tag type must be an integer scalar type.

`tag = none` selects an unrepresented semantic discriminant and overlapping payload storage. It is valid only for `c`
unions that satisfy the tagless-union rules. It preserves semantic active variants while requiring an independent
active-variant fact before semantic payload access.

Layout directives do not change ownership, initialization, destruction, finalization, field access, variant access,
method resolution, trait satisfaction, or contract semantics.

Padding bytes are not semantic values.

Padding bytes are not guaranteed initialized unless represented by explicit fields.

Reading, writing, or reinterpreting padding or representation bytes requires a trusted operation with the appropriate
trusted capability.

Changing a public type's explicit layout contract is a public API and ABI change.

## Size limit

No object, allocation or slice is larger than the largest `isize` value of the selected target, in bytes or in elements.
A type whose size or array length is larger is rejected for that target. So every position within one object,
allocation or slice has an element offset and a byte offset that fit `isize`.

Trusted code that creates an allocation, a slice or a raw memory range is responsible for keeping it within this limit.

## Navigation

- [Language index](../index.md)
- [Targets, layout, ABI, and raw memory index](../targets-layout-abi-and-raw-memory.md)
- Previous: [Target constraints and gates](target-constraints-and-gates.md)
- Next: [Product layout](product-layout.md)
