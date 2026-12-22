# Compiler diagnostics

Diagnostics are immutable compiler product data shared by command-line tools, editors, and automation. Their structure
preserves the cause and source relationships of a failure independently of its presentation. Language validity belongs
to the language specification. Rendering and invocation policy do not change it.

## Structured records

Compiler phases emit stable message identities and typed arguments. `bray-messages` owns user-facing text. Source
references, semantic identities, target properties, and failure categories retain their meaning until rendering rather
than becoming fragments of English inside compiler logic.

Text in a diagnostic comes from a typed origin. A name comes from the domain value that owns it, such as a symbol,
package, product, or target, and the domain type's own construction rules decide what a valid name is. A spelling that
never resolved to a domain value comes from a source range or from the boundary that brought the text in, such as the
command line or a decoded document. A report from an external tool comes from the tool's own error or report type. No
diagnostic text is built from a plain string, so the type system rather than a review rule keeps prose out of arguments.

A diagnostic carries its severity, primary origin, labels, related locations, notes, and suggested corrections.
Generated data preserves an origin chain so a report can explain the source or metadata decision that caused it. Absence
of a source location is explicit. Product and infrastructure failures need not invent one.

Stable diagnostic kinds identify conditions across wording changes. Individual record identities identify emissions.
Rendered codes are a tooling presentation of those kinds. These identities serve different purposes.

Suggestions carry edits and applicability separately from their explanatory messages. Tooling can validate and apply a
correction without interpreting localized prose. Producers own the evidence for a correction. Renderers preserve it.

## Diagnostic results

`bray-diagnostics` owns the shared value-plus-diagnostics result and persistent ordered diagnostic collections.
`bray-compilation` owns the query machinery around them. The neutral result contains no caching, phase scheduling, or
rendering policy. A phase-specific wrapper is justified only by an additional semantic invariant or relationship.

Invalid source may yield an error-aware semantic value with diagnostics. Cancellation and infrastructure failure are
outer query outcomes. They do not masquerade as recovered source values.

Each stage owns its local collection. Dependent results compose immutable references to prerequisite collections rather
than copying or republishing their records. Parallel tasks build independently, and the publication boundary assembles
required results in stable source-and-stage order. A failed or cancelled query publishes neither a partial value nor a
partial diagnostic collection.

The same collection graph supports focused queries and compilation-wide reporting. Structural deduplication accounts for
the complete diagnostic context, including related locations and corrections, rather than rendered wording or the
identity of an individual emission. Parallel completion order never determines the published order.

## Ownership and recovery

The phase with enough information to identify a violation owns its diagnostic. Later phases consume explicit recovery
data and suppress consequences that would merely repeat an earlier failure. Lowering and output phases report problems
in their own representations, targets, artifacts, or tools. Source-language decisions stay in semantic analysis.

Recovery preserves a useful distinction between valid data, missing source data, placeholders, and compiler invariant
violations. It retains enough context for further analysis without treating invalid source as ordinary valid input.
Invariant failures are not a source recovery mechanism.

## Localization and presentation

The message layer owns wording, argument order, plurals, lists, quotations, and locale-specific grammar. Translations
are distributed as one bundle identified by format and message-set revision. Each installed locale supplies every
registered message with its typed arguments. A bundle is validated as a whole before any of its translations is used.
Adding a locale changes catalog data, not compiler phases.

Rendering receives explicit ordered locale preferences using BCP 47 identities. Negotiation considers installed exact
and less-specific language identities. English is part of the tools rather than the bundle, so it is the deterministic
fallback even when no bundle is installed or the bundle is broken. Host locale is not an implicit compiler input.

A broken bundle is a distribution failure. Commands report it and stop, because the requested presentation is not
available. The language server warns its client and continues in English, because an editor session is worth more than
its language.

Command and editor adapters own filtering, warning promotion, output format, display limits, color, and locale
selection. Text, JSON, and editor output are projections of the same structured records, not separate diagnostic
implementations.

## Related documents

- [Compiler architecture](compiler-architecture.md)
- [Diagnostic contributor guidance](../contributing/diagnostics.md)
