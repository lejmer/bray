# Built-in declarations

A **built-in declaration** is a declaration whose identity and contract are defined by the language.

Built-in names supplied directly in the ambient scope are available in every module without `using`, subject to target
availability rules. This includes the specified scalar, type-form, predicate and capability names, and the ambient
`target` properties.

References into named built-in modules, such as `core.memory`, `core.atomic` and `core.target`, require a matching
`using` under the ordinary cross-module dependency rules. The ambient `target` path is distinct from `core.target`.

Language-defined identity identifies these declarations, while ordinary path resolution and overload selection determine
which declaration a source use selects. Their contracts govern type, ownership, borrowing, effect, and contract
checking. Implementations remain subject to [coherence](../types/implementations.md#trait-coherence), and a conforming
implementation must preserve the [specified observable behavior](conformance-catalog.md).

Built-in declarations occupy their specified declaration scopes before source declarations are checked. Ambient names
enter each module's ordinary lookup directly.

User code cannot declare another entity with the same ordinary name in the same declaration scope as a built-in
declaration.

Built-in identities are supplied by the language, independently of package dependencies. A `using` for a named built-in
module declares the source module's dependency on that namespace. It does not make the built-in declaration a
package-owned declaration.

Built-in identities are not re-exported, versioned, or shadowed by package declarations.

No built-in declaration is owned by the `std` package namespace. The `std` root is reserved for ordinary
standard-library packages, all of which remain subject to ordinary path and `using` rules.

When this specification gives a built-in declaration a semantic declaration, that declaration describes its language
contract.

It does not imply that user code can replace, redeclare, or emulate that declaration by spelling the same name.

Some built-in declarations have protected representation.

Built-in expression operation contracts have closed language-defined identities. These contracts identify the exact
trait, associated result type, fixed callable result type, and callable declarations used by overloadable operators,
plain conversion, custom indexing, and type-form construction. A source declaration with the same name or surface does
not acquire that role.

Operation selection uses these identities only when every declaration in the contract is available for the selected
target. It does not infer built-in behavior from names, paths, spellings, or declaration order.

## Navigation

- [Language index](../index.md)
- [Built-in and standard library index](../built-ins-and-standard-library.md)
- Previous: [Overview](overview.md)
- Next: [Built-in behavior](built-in-behavior.md)
