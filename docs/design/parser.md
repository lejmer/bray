# Parser design

The parser turns the [source grammar](../language/syntax-grammar.md) into lossless syntax. `bray-parser` owns parsing
and syntax recovery. `bray-syntax` owns the immutable syntax representation and its typed views. Name resolution and
semantic validation belong to later phases.

## Grammar-shaped parsing

Bray uses handwritten recursive descent for grammar structure and precedence climbing for expressions. Grammar roots
have private `parse_` methods named after their nonterminals, such as `parse_source_unit_module_declaration`. Distinct
expression roots retain distinct entry points even when they share an expression engine.

Shared grammar shapes use shared list, delimiter, recovery, and lookahead machinery. Grammar methods select the relevant
context and boundaries. This keeps the production visible without repeating infrastructure in every parser method.
Associativity and precedence are explicit properties of the expression engine.

Parser decisions depend only on syntax. Ambiguity is resolved through lookahead or speculative cursor forks, without
querying names, types, targets, or package semantics.

## Token access

Lexer operations use the `scan_*` prefix, complementing `parse_*` for parsing operations.

The lexer reads a source once into an immutable token list, which ends with the end of the source. A parser cursor is a
position in that list. Looking ahead only reads the list, so it needs no mutable access.

The lexical grammar depends on the syntax in a few places, such as a tuple index after a dot or a closing `>` in a type.
There the parser takes a part of a token, and the cursor reads the text after it again until a token of the list starts.

Speculation isolates parser position, diagnostics, recovery, and builder state until a branch is selected. Cursors share
the token list, so speculation reads no source text again except inside such a token.

## Lossless syntax

Parser builders publish immutable green syntax in source order. Typed syntax views expose concrete grammar shapes and
recovery state without exposing green storage internals.

Present tokens retain their spelling and trivia. Skipped input remains in explicit recovery nodes, and missing syntax
has zero-width tokens. These representations let editors, formatters, and later compiler phases work with incomplete
source while preserving exact reconstruction.

Concrete grammar nodes belong together in the syntax representation. Reusable node traits, list storage, builders, and
definition macros belong in shared syntax infrastructure. Macros can remove typed-node boilerplate while grammar
decisions remain in handwritten parser methods.

## Recovery and bounded work

Recovery helpers are grammar-neutral. Each grammar entry point supplies the boundaries at which normal parsing can
resume. Shared list machinery preserves items, separators, missing tokens, and skipped input through the same lossless
representation.

Recovery always makes progress or returns to its caller. A common nesting budget bounds recursion across expression,
type, and pattern parsing, including speculative paths. Exhaustion follows ordinary structured recovery rather than
relying on the host stack.

A chain such as `a + b + c` also makes the tree deeper, although the parser reads it in a loop. A second limit bounds how
deep a tree goes, so later phases can follow it recursively. They run on threads whose stack has room for that depth.

A `<` in an expression can begin type arguments or be a comparison. The parser reads ahead to decide, and it remembers
the decision for each one. It decides the last one in a statement first, so reading ahead never has to decide again.

## Diagnostics and ownership

Parsing owns syntax diagnostics and incorporates demanded lexical diagnostics into its result. Compilation collects
those immutable results lazily and merges them deterministically. Diagnostic records carry typed arguments and source
locations, with rendering in `bray-messages`.

The parser borrows source snapshots, tokens, and syntax data where their ownership allows it. Mutable cursor and builder
state stays local to a parse. Published syntax and diagnostics can be shared across independent consumers.

## Related documents

- [Compiler architecture](compiler-architecture.md)
- [Declaration discovery](declaration-discovery.md)
- [Source formatter](formatter.md)
- [Parser contribution guidance](../contributing/testing.md#parser-coverage)
