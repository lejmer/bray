# Checker ownership facts

Status: proposal for [BRA-746](https://linear.app/bray-lang/issue/BRA-746). No code follows it until the owner accepts
it. The sections on evidence, migration and estimates support the decision. Once the store exists, only the
domain and join sections stay.

## Why this note exists

The checker proves ownership, borrowing, cleanup and execution guarantees with two forward analyses. They run on the
shared fixed-point solver in `crates/bray-checker/src/analysis/fixed_point.rs`. Together with dependency and async
analysis they hold about 99k production lines. Facts meet at control-flow joins through roughly 80 hand-written join
and merge functions. No document says which facts exist, what each one means or how it joins. The code doesn't say
either. A search of the flow modules finds no statement of a lattice or a convergence argument. Termination rests on a
hard bound of 16 times blocks times operations and edges, in `analysis/guarantee/flow/replay.rs:385`.

This area also leads the fix rate. Since July 2026, 179 fix commits on these paths have "preserve", "retain" or "keep"
in the subject. Most of them make one fact survive one kind of join or transition. This note describes the domain as it
is, proposes one fact store with a join that follows from the fact types, and lays out a migration.

## The domain today

### Two analyses and one outcome container

Storage flow is `StorageFlowDomain` in `analysis/storage_flow/model/domain.rs:408`. It decides initialization, moves,
loans, mutation authority and cleanup obligations. Guarantee flow is `ExecutionFlowDomain` in
`analysis/guarantee/flow/replay.rs:312`. It decides trusted predicates, postconditions and execution properties such as
`pure` and `total`.

They are not independent. `StorageFlowState` embeds a whole guarantee state in its `execution` field
(`analysis/storage_flow/model/state.rs:20`), seeds it at entry (`storage_flow/check/analysis/core.rs:82`) and joins it
with the guarantee join (`model/state.rs:564`). The guarantee check then solves `ExecutionFlowDomain` again on its own,
once per obligation, with different excluded edges and entry assumptions (`analysis/guarantee/check.rs:69-95`).

Both states sit inside `FlowOutcomes` (`analysis/outcomes.rs:333`). It keeps up to eight path alternatives per cleanup
position and joins them into one state once there are more. Cleanup positions never join each other. This container is
the checker's path sensitivity, and the proposal keeps it.

### Storage flow facts

`StorageFlowState` is in `analysis/storage_flow/model/state.rs:18-44`. Its join is `merge` at `model/state.rs:546`.

| Fact | Meaning | Key | Join today |
| -- | -- | -- | -- |
| `live` | The storage's lifetime is open | root | union |
| `initialized` | The whole root holds a value | root | intersection |
| `fully_moved` | Every path that created the root moved its value away | root | custom rule over both sides' `live` sets |
| `moved` | The place may have been moved, with each move's origin | `StoragePath` | union |
| `definitely_absent` | The place holds no value, because it moved or has no payload | `StoragePath` | intersection, `Moved` meets `NoPayload` as `NoPayload` |
| `active_borrows`, `definitely_active_borrows` | Loans that may be live, and loans live on every path | borrow ID | union, intersection |
| `written_inputs` | Committed writes into entry referents | dependency subject | keep the narrower subject when one contains the other |
| `refinements` | Refinement propositions that hold | refinement index | intersection |
| `memory.values` | Address alternatives, loan and owned backing of each value | `StorageTarget` | pointwise lattice join in `bray-bound-tree/src/storage/value.rs:762` |
| `memory.contents` | Exposed, escaped and borrowed flags, per-type initialization and pending cleanup | `StorageTarget` | flags OR, initialization intersected, obligations unioned |
| `memory.borrows` | Each loan's reached address and its ancestor loans | borrow ID | address joined, ancestors intersected, one-sided loans forgotten |
| `result_dependencies` | Dependency requirements a value may carry | site, local or source | union, in `dependency/result/state.rs:67` |
| `reports` | Report dependencies and a pending flag | report boundary | union and OR |

Most of these joins are already ordinary lattice joins: union for "may" facts, intersection for "must" facts. The
irregular ones are `fully_moved`, which reads `live` from both sides before `live` is joined, and `memory.merge`, which
reads `definitely_absent` from both sides before that is joined. Cross-field coupling like this is where ordering bugs
hide.

### Guarantee facts

`ExecutionState` is in `analysis/guarantee/state.rs:14-33`. Its join is `join_states` at
`analysis/guarantee/flow/merge.rs:115`.

| Fact | Meaning | Key | Join today |
| -- | -- | -- | -- |
| `current` | The symbolic current value and availability of each storage root | `ExecutionPlace` root | see below |
| `assumptions` | Ordinary facts known true or false | condition term | intersection, plus a disjunction of the differences outside loop headers |
| `trusted_assumptions` | Facts established by trusted evidence | condition term | intersection |
| `witnesses` | Trusted clauses carried by a complete owner, with their storage dependencies | owner term | union, in `execution_guarantees/witness.rs:326` |
| `allocation_owners` | Which owner an allocation belongs to | condition term | keep if equal, else unknown (`guarantee/state.rs:718`) |
| `owned_results` | Ownership layout of a value | value term | keep if equal, else a guarded choice of both layouts |
| `expressions`, `pending_results` | Value of each evaluated or not yet published expression | expression | keep if equal, else unknown (`merge.rs:1123`) |
| `entries` | Evidence captured at each admitted call entry, about 20 fields | call site | field-by-field special case in `execution_guarantees/evidence.rs:644` |
| `completion_dependencies` | Callee postconditions still to check | target and clause | union |

The value language is `ExecutionCondition` (`execution_guarantees/condition/model.rs:41-154`). It is one term tree with
about 30 node kinds. They mix five concerns:

- identity: `Input`, `Expression`, `Result`, `Joined`, `PostState`
- structure: `Constructed`, `Projection`, `Tagged`, `Discriminant`, `Present`
- role: `Observation` with an owned, reference or scalar kind, `Borrowed`, `Descriptor`, `ScalarValue`
- time: `PostState`, `InitializedSnapshot`
- logic: `Operation`, `Predicate`, `Trusted`, `Call`, `Entry`, `ValueAlias`

A stored aggregate is one tree. `Constructed(base, fields)` lists the changed children, and unlisted children inherit
`base`.

### How the guarantee join works

The guarantee join is where the fixes land. For each root that differs between predecessors, `join_observations`
(`merge.rs:203`) does the following.

1. It keeps the value if both sides are equal. Otherwise `common_components` (`execution_guarantees/snapshot.rs:6`)
   walks both trees together. Where they disagree it invents `Joined(site, place)` (`merge.rs:772`), a fresh identity
   for that place at that block. With no join site the result is `Unknown`.
2. It joins availability. Different availabilities become a guard, often a new `InitializedSnapshot` term
   (`merge.rs:657-679`).
3. It builds two substitution maps, one per predecessor, from old values and owners to the joined ones
   (`result_replacements`, `merge.rs:927`). Conflicting proposals collapse to `Unknown`.
4. It renames every assumption, trusted assumption, witness, allocation owner, owned layout and deferred frame of each
   predecessor through its map (`guarantee/state.rs:1097-1191`).
5. It proposes new facts over the joined values and keeps those it can prove in both predecessors (`merge.rs:834`,
   `flow/witnesses.rs:20` and `:630`).
6. It intersects the renamed fact sets.

Step 1 is the weak point. The tree mixes identity, tags, contents and role, so the join must find out by pattern
matching which parts of a changed value did not change. A part the matcher misses gets a new identity or becomes
`Unknown`. Every fact that named the old part then fails to rename in step 4 and disappears in step 6. The result is
sound but imprecise, and the imprecision surfaces as a false rejection in some user program. The usual fix teaches
`common_components` or the replacement maps one more shape. Examples:

- 55be268a7 keeps a union tag when only the payload changed, by adding `common_retained_discriminant`.
- 271bbd6df shields an unchanged child from its parent's new snapshot in `insert_snapshot`.
- b09a08ddd and 4b1d973ea stop an unchanged nested field from being renamed along with its changed container.

The same structural walk is also the main cost. lejmer/bray#729 and lejmer/bray#743 made joins faster by skipping
rewrites of subterms that cannot contain a changed input. They added root bit sets to every node, a persistent treap
and debug cross-checks. That work makes the rename cheaper. It doesn't remove the need to rename.

### Six ways to name a place

There is no single place type. The same storage has these names:

- `StorageIdentityId`, a root slot
- `StoragePath`, a root plus 13 projection kinds (`bray-bound-tree/src/storage/path.rs:8`)
- `StorageAccessId`, an access occurrence that maps to a path
- `StorageTarget`, a referent such as an entry input, returned storage or an allocation
- `ExecutionPlace`, a guarantee root plus constant projections (`execution_guarantees/place.rs:50`)
- an owner term, the `ExecutionCondition` that `owner_identity` returns

The translation between them loses information. `ExecutionPlace::projection_kind` (`place.rs:357`) maps only 5 of the
13 storage projections and cuts the path at the first other one. Witnesses and owned layouts are keyed by owner terms
rather than places. Every rename therefore has to keep the place view and the term view in step.

Several facts are also held twice. Storage flow's `initialized`, `moved` and `definitely_absent` describe the same thing
as guarantee availability. Both states record entry borrows, the cleanup position, the admitted-failure snapshot and
descriptor retirements. Storage flow's owned backing and the guarantee's `owned_results` both describe ownership.

## Proposal: one fact store

### Places

A place is a `StoragePath` with all 13 projection kinds. Its root becomes either a storage slot or a referent, so that
the guarantee roots `Argument`, `Reference`, `Pointee` and `Storage` all become ordinary places. `ExecutionPlace` and
its lossy projection mapping go away.

Expressions that are not stored, such as operands and pending results, keep a small side map keyed by expression. They
use the same value-identity fact described below.

### Facts per place

Each place has one fact record. Every field is a small lattice with its own join, and a field never reads another
field during the join.

| Field | Lattice | Join | Replaces |
| -- | -- | -- | -- |
| initialization | `Initialized`, `Absent(reason)`, `Maybe` with move origins | least upper bound | `live`, `initialized`, `fully_moved`, `moved`, `definitely_absent`, guarantee availability |
| value identity | known identity, or one fresh identity per join site and place | equal stays, different becomes `Joined(site, place)` | `Joined`, `PostState` and identity nodes inside stored trees |
| tag | known variant or presence, or unknown | equal stays, else unknown | `Tagged`, `Discriminant`, `Present` inside stored trees |
| loans | may-live set and must-live set of loans, each loan with its reached place | union and intersection | `active_borrows`, `definitely_active_borrows`, `memory.borrows`, both entry-borrow sets |
| role | owned, reference or scalar observation, with the owning place | equal stays, else unknown | `Observation` kinds, `owned_results`, owned backing |
| address | the existing `AddressKnowledge` lattice and target set | existing join in `value.rs` | `memory.values` addresses |
| cleanup | pending obligations, exposed and escaped flags | union and OR | `memory.contents` obligations |
| dependencies | possible dependency requirements | union | `result_dependencies` per value |

A child place's contents are not stored in its parent. They are the child's own record. The map is sparse: a missing
child derives its record from the nearest stored ancestor, the same rule `Constructed` encodes today. The join visits
the keys that differ between predecessors and compares each against the other side's derived record.

### Relational facts

Assumptions, trusted assumptions, witnesses, completion dependencies and call evidence relate several places. They stay
sets of terms, with one change: a term names places and value identities, not whole value trees. A witness is keyed by
its carrier's place.

Their join keeps its current meaning. "Must" sets intersect and obligation sets union. Before intersecting, each
predecessor renames only the identities that changed at this join. Unchanged children keep their identities in the
place store, so facts about them need no rename. The step that proves new facts in both predecessors stays as one
generic function over relational facts. It no longer has a version per fact kind.

### The join

```rust
trait Fact: Clone + Eq {
    /// Joins `incoming` into `self` and reports whether `self` changed.
    fn join(&mut self, incoming: &Self, site: Option<ExecutionJoinSite>) -> bool;
}
```

Each field type implements `Fact`. The place record joins field by field, and the place map joins key by key. These
three are the only joins for place facts. Adding a fact means adding a field and its lattice. It doesn't add a case to
any other join.

### Why the join stays sound

Read each fact as the set of program states it allows. A join is sound when its result allows every state that either
predecessor allows. Every field lattice above already exists in the code with a sound join, mostly as union,
intersection or "equal stays, else unknown". A record of independent fields that joins each field soundly is sound as a
whole. So the pointwise join is sound for place facts.

Precision is the other half, because lost precision shows up as false rejections. For one field of one place, the
pointwise join returns the least upper bound in that field's lattice. Today's tree join must also return an upper bound
for that field, or it would already be unsound, so it can only match the pointwise result or be less precise. It is
less precise exactly where pattern matching misses an unchanged part. Those misses are what the "preserve" fixes patch.

Two things are not pointwise.

- Correlations between places, such as "if this flag is set then that payload is present". Today they come from path
  alternatives in `FlowOutcomes` and from facts proved in both predecessors. The proposal keeps both mechanisms
  unchanged.
- Integer ranges. `common_components` emits interval bounds when two literals meet (`snapshot.rs:184-221`). They stay
  relational facts, produced by the generic proving step.

So the proposal claims no precision loss for place facts, and equal precision for relational facts as long as the
proving step offers the same candidates. That last condition is the main risk.

### Convergence

Each place's identity field takes one of three forms: bottom, a known identity, or the fresh identity for that join
site and place. The fresh identity is the same in every iteration, so the field changes at most twice. The other fields
are finite sets or flat lattices over a set of places, loans and obligations that the storage plan fixes for the unit.
Relational "must" sets only shrink at loop headers, and obligation sets grow within a finite universe. That gives a
convergence argument per field. The existing bound stays as an assertion.

## Can storage flow and guarantees share the store?

Yes. Storage flow already carries the guarantee state, joins it at the same blocks and splits it into the same outcome
lanes. They describe the same places under different names and hold several facts twice. With one store:

- storage flow's legality checks for moves, loans, mutation authority and cleanup read the initialization, loan, role
  and cleanup fields
- guarantee proofs read the identity, tag and role fields and the relational facts
- the duplicated cleanup position, admitted failure, entry borrows and retirements exist once

The per-obligation replay in `analysis/guarantee/check.rs` solves the same domain with different excluded edges and
entry assumptions. With one store, it is the same domain solved under a different edge mask. Whether it can read the
storage flow result directly is an open question below.

### What `compilation/execution_guarantees` becomes

The audit called this layer likely redundant. Reading it doesn't support that. It has 6.3k production lines, not 13k.
The rest is tests. It contains no control-flow join. It has four jobs:

- query glue, such as `query.rs`, `anonymous.rs`, `defaults.rs` and `predicate.rs`
- interprocedural certification over callee obligations, in `proof.rs:26` and `unwind.rs:94`
- trait conformance through implication, in `conformance.rs:24`
- conversion to and from the portable package form, in `export.rs` and `imported.rs`

None of these duplicates the flow analyses. The store changes this layer in two places. Guards that it re-proves from
checker evidence (`condition.rs:582-607`, `completion.rs:409-456`, `imported.rs:155-209`) read evidence keyed by place
instead of term trees. Its portable conversion shrinks once stored values are no longer term trees, which overlaps with
the generic semantic value work in [BRA-745](https://linear.app/bray-lang/issue/BRA-745). Expect it to shrink by about
1k lines, not to disappear.

## Migration

Each step moves one fact kind, deletes its old fields and old join in the same pull request, and keeps these checks
green:

- the checker unit tests, which hold the regression tests that each "preserve" fix added
- `cargo test -p bray-compilation --test semantics`
- the export tests under `bray-compilation/src/compilation/export`
- the native execution fixtures under `xtask/fixtures/native-execution/`
- the performance corpus, so that each step reports its checking time

During a step, debug builds compute the new field next to the old one. At every join they assert that the new result is
an upper bound of both predecessors and at least as precise as the old result. A failing assertion names the fact and
the join site. This catches a precision or soundness difference on real code before the old path is deleted.

1. **Place type.** Replace `ExecutionPlace` with `StoragePath` over slot or referent roots, and add the `Fact` trait and
   the sparse place map. This removes `projection_kind` and the storage-to-execution place translation.
2. **Initialization.** Move `live`, `initialized`, `fully_moved`, `moved`, `definitely_absent` and guarantee
   availability into one field. This removes the `fully_moved` and `definitely_absent` coupling in the storage join and
   the availability guard terms.
3. **Loans.** Move both active-borrow sets, `memory.borrows` and both entry-borrow sets.
4. **Tags.** Store tag and presence per place, outside value trees. This removes `common_retained_discriminant`,
   `common_known_discriminant` and the tag cases in `common_components`.
5. **Value identity.** Stored values become per-place identities with child records. This is the largest step. It
   removes `common_components`, `result_replacements`, `current_content_identities`, `joined_snapshot_proposals` and the
   rename passes. Split it by value kind if one pull request gets too large: scalars, then aggregates, then references.
6. **Ownership role.** Move `owned_results`, `allocation_owners`, owned backing and observation kinds.
7. **Relational facts.** Key witnesses by carrier place, rename only changed identities, and replace the separate
   join-proving functions with the generic step.
8. **Cleanup and dependencies.** Move `memory.contents` obligations, `result_dependencies` and reports. Then remove the
   duplicate cleanup position, admitted-failure snapshot and retirements.
9. **One state.** Fold the remaining guarantee state into the storage flow state, and point the compilation layer's
   guard proofs at the new evidence keys.

Steps 2 to 4 are small and independent of each other. Step 5 depends on 1 and 4. Steps 6 and 7 depend on 5.

## Evidence: fixes the new join makes unnecessary

The sample covers every fix commit since 2026-07-28 that changes production code under `analysis/guarantee`,
`analysis/storage_flow`, `execution_guarantees`, `dependency`, `asynchronous` or `compilation/execution_guarantees` and
has "preserve", "retain" or "keep" in its subject. There are 179. 162 of them landed in November 2026.

- 55 change join code or join-rename code. The new join targets this group.
- 111 change transfer functions: calls, effects, ownership transfers and framing. The single place type removes the
  translation step that some of them fix. The store doesn't fix transfer functions in general.
- 13 preserve diagnostic context. The store doesn't affect them.

The classification comes from subjects and from whether the diff touches join, merge or replacement code. The table
lists commits read in full or in part.

| Commit | Subject | What the store changes |
| -- | -- | -- |
| 55be268a7 | retain physical tags through ownership joins | Tag is its own field. A payload change can't remove it |
| 55563448b | retain known tags through conditional cleanup joins | Same as above, on a cleanup join |
| 9b830b040 | retain discriminants independently through cleanup | Same, in the preservation masks |
| 6072258f2 | preserve produced variant facts across nested joins | Variant facts key on the tag field of a place |
| 8c9aaa6c8 | preserve nullable snapshots through nested joins | A child keeps its record. No ancestor search in `current_content_identities` |
| 4e0a9d803 | preserve nested nullable witness snapshots | Witness keyed by place, unchanged child keeps identity |
| 271bbd6df | preserve projected owners through conditional joins | Unchanged child keeps its record. `insert_snapshot` special cases go away |
| b09a08ddd | preserve unchanged nested data through reference joins | Pointwise join leaves unchanged fields alone |
| 4b1d973ea | preserve unchanged nested claims across protocol joins | Same, for owned components |
| 70b47f700 | share joined contents and retain unchanged observations | Owner is the role field. No `common_current_owner` |
| d7a49ccc1 | preserve nested producers through composed ownership joins | Same, for owners moved into fields |
| 4797b40f5 | preserve contents snapshots in ownership joins | Owned layout joins per place |
| b3e62a304 | preserve immutable data aliases across ownership joins | Alias facts name places, so no rename |
| 25461b509 | preserve guarded claims across mixed joins | Generic proving step over relational facts |
| 300f7fe25 | retain joined snapshots during witness collection | Witness collection reads place identities, not term owners |
| 5de7c3632 | keep witness proofs independent of function size | No term walk with a work budget at joins |
| 80a9fd0b6 | distinguish retained owners from current contents | Identity and contents are separate fields |
| 250ba0bd7 | retain reference value identity while observing current targets | Same, for references |
| 92115c739 | retain loan contexts through observation and merging | Loans are a field, joined by set |
| bb6367393 | preserve current owner identities at checked transitions | Owner identity is per place, stable across joins |
| de0cd1208 | preserve witness ownership through control flow | Witness carriers keyed by place |
| 1d91468e2 | preserve complete ownership alternatives across returns | Owned layouts join per place. Choice terms are not needed |
| 6f049ab76 | preserve deferred completion through owning joins | Deferred frames rename only changed identities |
| 277f582f6 | preserve async invocation and service ownership contexts | Same, for async invocation state |
| e22e7e78b | preserve complete ownership through aggregate returns | Aggregate children are records, not tree fields |
| 36c4f8aaf | preserve scoped cleanup ownership across composed operations | Cleanup obligations and ownership are separate fields |
| 991cb633d | preserve cleanup during value replacement | Cleanup obligations survive identity changes |

Some commits with similar subjects are out of scope. 0901f7234 and 6a53c5f79 fix storage effects of calls and
mutations. ce93891c0 fixes call summaries. 0cd10b196 fixes a transfer on caught outcomes. d2b4de21f keeps diagnostic
context. The store doesn't make these unnecessary.

Of the three performance pull requests the audit named, lejmer/bray#729 and lejmer/bray#743 speed up the rename that
step 5 deletes. lejmer/bray#763 is different. Its cost came from cleanup lanes that never join, and the store keeps
that lane structure.

## Estimate

Code the migration deletes outright:

- guarantee joins and witness joins in `flow/merge.rs`, `flow/joins.rs` and `flow/witnesses.rs`, about 1.7k lines
- `common_components`, the substitution rewriter and the rename passes, about 1.5k
- term machinery for stored values in `execution_guarantees/condition`: retention, observations, tags, stored values,
  and the root bits and memo tables added for join speed, about 2.5k to 3k
- `ExecutionPlace` and its translation, about 0.5k
- storage flow joins and their couplings, about 0.5k

That is about 7k lines. Duplicate state, preservation masks in `flow/preservation.rs` and `flow/invalidation.rs`, the
call-evidence and output special cases and the compilation guard proofs add an estimated 3k to 6k. The new store,
fields and generic proving step cost about 1.5k to 2k.

The net estimate is 8k to 12k fewer production lines. The audit estimated 20k to 30k with low confidence. The lower
figure follows from what the code holds. Most of the 99k lines are transfer functions, proofs, diagnostics and
interprocedural certification. The store simplifies them but doesn't replace them. The larger gain is fewer kinds of
bugs: the 55 join fixes above become one generic join with a stated argument.

## Risks

- **Relational precision.** The proving step at joins picks candidate facts from term shapes today. If the generic step
  misses a candidate, a program that checks today is rejected. The debug cross-check catches this per fact kind.
- **Arrays and dynamic projections.** `Element`, `AnyElement` and `SliceRange` places summarize many elements.
  Per-element records could grow with array length, the same failure as lejmer/bray#763. Summarized places must keep one
  record.
- **Step 5 size.** Value identity touches most of `analysis/guarantee/flow`. It may need several pull requests behind
  the cross-check.
- **Portable forms.** Package interfaces carry guarantee terms. Changing stored values must not change the portable
  format revision, so the export conversion maps place facts back to the existing portable terms until BRA-745 lands.
- **Parallel work.** [BRA-744](https://linear.app/bray-lang/issue/BRA-744) changes cleanup-part walkers in the same
  modules, and BRA-745 changes the semantic value types. Steps 4 and later should start after both merge.

## Open questions

- Can the per-obligation guarantee replay read the storage flow result under an edge mask, instead of solving again?
  That would remove one of the two fixed points.
- Should `Guarded` availability stay a relational fact, or become a path alternative in `FlowOutcomes`?
- Does the role field need the owning place, or is the observation kind enough once identities are per place?
- Should the side map for expression values share the identity lattice, or can operand values stay as they are?
- Which roots in `ExecutionInput`, such as `Constant`, `Static` and `FrameInput`, are places, and which are values?
