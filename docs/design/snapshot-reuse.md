# Snapshot reuse design

A source edit creates a new immutable compilation snapshot. The work after the edit should depend on what the edit
changed, not on the size of the product. This document describes the identities and dependencies that make this
possible. [Compiler architecture](compiler-architecture.md#snapshots-and-reuse) places it among the other design rules.

## What an edit changes

Most edits change one body and leave every declaration as it was. Such an edit changes three things: the text of one
source, the positions of everything behind the edit, and the meaning of one body. Only the last one is relevant to
semantic results.

Reuse therefore rests on two rules:

- A semantic result never contains a text offset or a source version.
- A semantic result depends on the pieces of syntax that it read, not on the source that contains them.

## Surface and bodies

The syntax of a source unit divides into one surface and a sequence of bodies. A body is the block of a callable or the
defining expression of a constant, a static or a predicate. The surface is everything else, including signatures, type
expressions, default values and contract clauses.

Bodies do not nest. A lambda, or a declaration inside a block, belongs to the body around it. The number of bodies in a
source therefore changes only when its surface changes.

The surface and each body are the inputs of semantic work. An edit in one body changes the content of that body alone.
Comments and spaces between declarations belong to no input. Inside a signature or a body they count, because a message
can quote the text there.

An input with a syntax error never moves to the next snapshot, because the error names a place in the text.

Consumers of the surface receive a tree in which every body is hollow. A hollow body keeps its kind and its extent but
has no children. A consumer cannot read a body by accident, so the recorded dependencies are complete by construction
and not by review.

## Positions

A stable position names a region of a source and an offset in that region. Regions alternate between parts of the
surface and bodies in source order. The offset counts the tokens and the token text before the position and skips trivia.

A stable position is a pure function of the source text. It does not depend on earlier snapshots, so a fresh load and an
updated snapshot agree on every anchor. Stable positions have the same order as text positions, so containment and source
order remain direct comparisons.

Syntax anchors, bound units, local scopes and semantic diagnostics hold stable positions only. An edit in one body leaves
every anchor outside that body equal. The end of a body has its own position, so an anchor that contains a whole
body also stays equal.

Each source snapshot owns the table that maps stable positions to text. Rendering, language tooling, debug information
and syntax lookup are the consumers of that table. The two kinds of position have different types, so a consumer cannot
use one where it needs the other.

## Unit identity

A bound unit is identified by its owner, its kind and its anchor. Compact unit numbers are local to a chain of snapshots.
A revised snapshot inherits the numbers of the units that still exist and gives new numbers to new ones. A number is
never given to a second unit in the same chain.

Numeric symbol and declaration identities are valid as long as the surface of every source and the imported interfaces
stay the same. A change to a surface starts a new identity namespace. Results whose keys use such numbers do not cross
that boundary. Imported symbols have a range of numbers of their own, which depends on the imported interfaces alone.

## Invalidation

Creating a snapshot parses the changed sources and compares the content of their surfaces and bodies with the previous
snapshot. Parsing is cheap compared with the semantic work that this comparison saves.

A changed input invalidates the results that read it and everything that depends on them. All other results move to the
new snapshot and share their storage. A result that reads positions, such as syntax lookup by offset, depends on the
source text and does not survive an edit of that source.

Imported interfaces are inputs of their own. A decoded interface depends on no source of the product and survives every
source edit. So do the imported symbols and their decoded semantics, because their numbers do not depend on the source
symbols. This matters for a small product, where the imported packages are much larger than the product itself.

A result that covers the whole product must not become the only way to a narrow answer. A lookup of one declaration's body
unit depends on the surface. The inventory of all units also depends on bodies, because a lambda can have contract
clauses. These are separate results.

Correct reuse takes priority over more reuse. A result without a complete dependency record is recomputed.

## Retention

A snapshot holds the results that were valid when it was created and those that it computed. Results that an edit
invalidates are dropped with the last snapshot that uses them. The new snapshot keeps no reference to the previous one.
Unit numbers of units that no longer exist are dropped in the same step.

The semantic value store grows by interning and is shared along a chain, so values stay in it after the results that
created them are dropped. A chain therefore ends when its updates have dropped many times more results than it holds. The
next snapshot starts without reused results. The work of the edits before it is much larger than the work of this fresh
start. Memory is bounded by the size of the product, not by the number of edits.

## Evidence

Reuse is an optimization, so it must not be observable in results. A test applies sequences of edits, including
changed declarations, renames and deletions, and compares the diagnostics of each updated snapshot with a fresh load of
the same sources. Tests for shared storage state which results survive an edit. A measured replay of edits against the
standard library guards the latency.

## Related documents

- [Compiler architecture](compiler-architecture.md)
- [Declaration discovery](declaration-discovery.md)
- [Symbols](symbols.md)
- [Binder](binder.md)
- [Compiler diagnostics](compiler-diagnostics.md)
