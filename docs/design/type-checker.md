# Type checker design

The type checker decides the types, selections and patterns of a bound unit, before lowering builds any MIR.

## Demand and semantic cooperation

Typed accessors request expression types, selected operations, a checked body, or another particular result. Correlated
results can share an owning stage when they require the same traversal or fixed point. Requesting one stage does not
imply a universal checker schedule.

Type inference and semantic selection cooperate in one task-local fixed point. Candidate results can supply type
evidence and expected contexts can constrain operands. Intermediate rounds do not publish final diagnostics or partially
resolved semantic values.

A variable gets its type from its initializer alone, never from its later uses. So each initializer reaches its own
fixed point first, after the ones whose variables it uses. The check of the whole unit then starts with the types and
operations found there. A long chain of variables doesn't need another round over the whole unit for each link.

Source type-expression templates join this cooperation when embedded constants need typing or selection. Checked
occurrences become stable open terms, and their containing types or signatures are resolved without forcing unrelated
declarations.

Candidate discovery retains identities and evidence without claiming applicability. Selection commits after the relevant
constraints are stable. Post-selection ownership, behavior, and ABI checks validate that operation rather than using
their failures to choose another candidate.

## Types, selection and patterns

The type domain owns compatibility, inference, literal adaptation, and stable result types. Expected types constrain
expressions but do not replace independent type evidence. Generic definitions retain symbolic context, with concrete
requests checking substitution-dependent properties on demand. A written type is checked against the `with` clauses of
each generic type it applies, where it is written or where the value is built. Arguments that are known decide a clause.
Otherwise the constraints in force at that place have to prove it, as they do for a call. Those include the clauses of
the types in the header of the surrounding implementation, because a value of such a type exists only where they hold.

The selection domain consumes typed candidate sets and compiler-known role bindings. Its durable results retain exact
targets, substitutions, argument mappings, conversions, and witnesses. Candidate evidence remains distinct from a
checked selection.

Pattern analysis establishes compatibility, bindings, coverage and required operations. The flow checker decides whether
those operations are valid at their point in the MIR.

Type conditions are their own kind of static constraint, not constant expressions. The binder recognizes a whole
`with` item that names a condition. One resolver answers whether a condition holds for a type by walking the type's
parts, with the conditions that the surrounding `with` clauses state as premises. A type that contains itself counts as
satisfying the condition while the resolver is still deciding it. Call sites, struct and union declarations, and trait
implementations ask the same resolver. Conditions never select an implementation.

The compiler-known memory field types are plain structs in the catalog, so layout, construction and the end of their
content follow the ordinary struct rules. Their fields say nothing about who owns the memory, so the resolver decides
their conditions from the type of their content instead. `guarded` lowers to the construction of the struct, and
`guarded_address` to the address of its internal field. A catalog type's requirements bind from its catalog
declaration with `self` as their input, as a source type's do. Each pointer type requires its trusted property of its
address, and `null` ensures all of them.

## Related documents

- [Checker](checker.md)
- [Flow checker](flow-checker.md)
- [Binder and bound tree](binder.md)
- [Symbols](symbols.md)
