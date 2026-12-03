# Semantic checker design

`bray-checker` owns semantic rule algorithms and analysis state. It consumes resolved bound structure and typed semantic
inputs, then returns immutable results for compilation to publish. The language documents define the rules being
checked.

## Services and naming

A focused rule check decides one semantic question from explicit inputs. A flow domain owns a coherent state, transfer
and merge operations, convergence, recovery, diagnostics, and durable results over a semantic unit.

Rule-enforcement methods use `check_*`. Operations that compute, select, infer, evaluate, or merge use names describing
that responsibility. The prefix distinguishes policy enforcement from other work inside the checker.

Services consume validated read-only unit views and narrow semantic contexts. They use typed symbol contracts across
source, imported, and compiler-known origins. Source anchors provide diagnostic correlation without exposing arbitrary
syntax traversal to checker policy.

The checker does not mutate bound nodes or publish another checked tree. Durable result types belong to the lower
representation that owns their meaning. Solver state and algorithms remain checker-owned.

## Demand and semantic cooperation

Typed accessors request expression types, selected operations, storage plans, body behavior, or another particular
result. Correlated results can share an owning stage when they require the same traversal or fixed point. Requesting one
stage does not imply a universal checker schedule.

Type inference and semantic selection cooperate in one task-local fixed point. Candidate results can supply type
evidence and expected contexts can constrain operands. Intermediate rounds do not publish final diagnostics or partially
resolved semantic values.

Source type-expression templates join this cooperation when embedded constants need typing or selection. Checked
occurrences become stable open terms, and their containing types or signatures are resolved without forcing unrelated
declarations.

Candidate discovery retains identities and evidence without claiming applicability. Selection commits after the relevant
constraints are stable. Post-selection ownership, behavior, and ABI checks validate that operation rather than using
their failures to choose another candidate.

## Domain relationships

The main dependency relationships are:

```text
selected target and declaration availability
                    |
bound structure and symbol semantics
                    |
        types and semantic selection
                    |
    patterns, representation and target validity
                    |
          storage/access planning
                    |
    shared control flow and reachability
               /             \
         refinement        liveness
               \             /
             composite storage flow
                    |
         dependency-contract propagation
                    |
      effects, contracts and boundary validation
```

This diagram describes dependencies where needed, not a mandatory pass list for every request. Independent domains can
run concurrently. Mutually dependent semantics belong in one explicit fixed point instead of forming circular requests
between supposedly complete results.

Constant, predicate, and declaration-owned expression analysis reuse ordinary selected semantics. They do not recreate
name resolution, type selection, or control-flow models.

## Types, selection and patterns

The type domain owns compatibility, inference, literal adaptation, and stable result types. Expected types constrain
expressions but do not replace independent type evidence. Generic definitions retain symbolic context, with concrete
requests checking substitution-dependent properties on demand.

The selection domain consumes typed candidate sets and compiler-known role bindings. Its durable results retain exact
targets, substitutions, argument mappings, conversions, and witnesses. Candidate evidence remains distinct from a
checked selection.

Pattern analysis establishes compatibility, bindings, coverage, required operations, and refinement seeds. Storage and
refinement domains determine whether those operations and facts remain valid at the relevant program point.

## Constants, representation and proof

Constant validity and concrete evaluation are separate operations. A checked generic definition can remain open.
Concrete evaluation consumes selected semantic operations and exact dependencies, with deterministic work limits and
target-aware numerical representations.

The evaluator uses the language's selected integer and floating-point semantics rather than host arithmetic.
Materialized values enter the semantic store, while evaluation intermediates remain local.

Declared representation analysis describes source-level type structure, copying and lifecycle properties. Physical
offsets, sizes, and ABI layout are separate target-dependent results. Public checked representation information can
cross package interfaces without rechecking dependency source.

Proof retains typed subjects, dependencies, and trusted provenance. Proven, disproven, unknown, and recovered outcomes
remain distinct. A Boolean answer alone cannot carry the evidence needed by later contract and boundary checks.

## Target availability and validity

Preselection availability determines which declarations can participate for the selected target. Its foundational
context depends on target properties rather than ordinary source selection, avoiding a cycle.

Post-selection validity checks the chosen representation, layout requirement, or callable ABI. It consumes the same
validated target profile and compiler-known view used throughout compilation. It can reject the selected operation
without reopening selection.

Results retain exact target dependencies for diagnostics, package interfaces, and incremental invalidation.

## Shared control flow

Flow-sensitive domains share one immutable checker-private graph per semantic unit. It establishes a common evaluation
order, branch structure, and typed exits. Forward and backward analyses use the same operations and edges.

Reachability provides control completion and the reachable mask. Refinement is a forward must-analysis that retains
propositions valid on every incoming path and invalidates them when their dependencies change. Liveness is a backward
may-analysis of subjects needed by later operations.

Only consumer-required projections become durable results. Full point states, graph IDs, work lists, and traversal
indexes remain private.

## Storage planning and flow

An immutable storage plan records origins and evaluated access paths from checked types, patterns, and selections.
Planning identifies the operations to analyze without deciding their flow legality.

Initialization, movement, borrowing, overlap, mutation authority, and lifecycle obligations share one composite forward
domain. These concerns are mutually dependent, so independent passes would duplicate state or validate against stale
results.

The domain consumes refinement and liveness and owns flow-sensitive run and cleanup obligations as well as ordinary
storage state. Other domains observe its finalized decisions instead of maintaining another obligation state.

Merges conservatively preserve requirements and exact partial-state identity. Access IDs are occurrence identities, so
their inequality is not a proof of disjoint storage.

Storage analysis publishes complete possible-origin bounds separately from exact reference identity. Effect consumers
use the bounds, while identity and authority consumers require the corresponding proof. Joins combine possible origins
and retain an exact identity only when all normal outcomes agree. Recursive summaries preserve that distinction and
never publish a partial origin set as a complete bound. Substitution and package interfaces preserve these established
results for downstream consumers.

Function summaries retain outcome-specific effects as one shared contract. Its transitions determine storage
preservation at normal return. Each transition binds its identities once and shares them across the outcomes that
refer to it. Source, imported and deferred calls preserve this relationship through substitution and publication.
Cleanup and failure handling consume the selected outcome's effects, while normal-result transport remains guarded
by normal completion.

Storage observations retain their classified kind and borrow context through effect resolution. Physical preservation
precedes projection into shared views, so aliases use the same established storage facts. Ownership guarantees and
non-owning access bounds retain their distinct classifications when completion publishes them. Consumers use that
classification instead of reconstructing it from paths. Checked projections retain their complete identity through
publication and forwarding. Predicate contracts select their carrier using the checked subject type, retaining a complete
child owner rather than promoting it to an enclosing aggregate. Completion borrows the checked storage context to identify
current input owners. A newly returned loan retains its own value identity and dependency lifetime.
Completion and transfer checks share that carrier selection. Invocation inputs bound observations without becoming the
owners of child or result guarantees, and access through a loan does not give it ownership of the reached aggregate.

The same indexed observation context governs contents writes,
referent effects, and opaque cleanup. Invocation effects retain classified entry and result observations separately from
unchanged current storage, so an ownership transfer does not restore an old value into its replaced source. Tags retain
only presence or variant observations, while inline values retain their complete contents. Reachable mutable state
remains a separate observation.

A returned loan carries its completion promises for its own lifetime, including observations of reached children.
Call completion forms that loan before publishing its promises. Joins retain a common loan owner independently of
changes to its reached contents.
Checked consuming transitions publish complete child snapshots with their existing identity, contents and ownership
lineage, rather than leaving them represented as partial accesses through their former container.
A contents update changes the observed snapshot without replacing a still-live owner's identity.
The current-value context keeps a value's identity separate from its contents. A reference retains its own identity
and access capability, while its borrowed contents observe the target without owning that storage. A scalar storage context identifies borrowed storage independently
of its copied data. Neither context represents an owned backing projection. Joins combine
a refreshed snapshot with an unchanged value through their contents while retaining their common owner. Ownership transitions
carry the existing value into its destination, including values extracted through raw storage. Published storage targets
retain the identity needed to interpret those moves.

Reference refresh forwards the existing loan context with its current reached contents. A changed snapshot remains the
same loan, including across merges, and never owns the storage it observes. Replacing the reference itself retires its
old context. Checked consuming operations extract current contents separately from the loan's lifetime and permissions.
Predicate arguments observe the owned referent and its current contents, independently of the loan that supplies
access. Aliases of one referent agree, while equal data at different storage does not identify their subjects. Const
calls compute from data independently of the storage context.

Live trusted evidence belongs to its complete carrier and required dependencies in the composite flow state. Effect
framing preserves established observations, while cleanup retains evidence only through surviving complete owners.
Neither operation creates authority from an unchanged field. Entry values identify ownership transferred by a call,
while current borrowed observations describe its completion state. Storage ownership and permission to access a resource
remain separate because a resource protocol can revoke permission without destroying the value that holds its address.

Deferred call entries retain immutable input identities separately from knowledge about their values. Refinement adds
proof facts without replacing captured inputs. Joins can lose component knowledge while retaining a common complete
carrier or loan. Resolved storage effects keep their access type and reached region through preservation decisions,
using the same classifications for active loans and stored views.

## Ownership facts

Storage flow checks moves, loans and cleanup. Execution-guarantee checks prove contracts. Both need to know what each
piece of storage holds, so they share one store of ownership facts. At every point in a body, the store says what is
known there.

A place is a storage root and a path to one of its components, such as `request.headers`. The root can be a local, a
parameter or the storage that a reference reaches. Different places can overlap, because two references can reach the
same storage. A write therefore updates every place that it can reach.

### Facts about one place

Most facts about a place are sets of possibilities:

| Fact | What the set contains |
| -- | -- |
| Initialization | States the place can be in, such as holding a value or moved |
| Tag | Union variants, or presence states of a nullable value |
| Loans | States of the loans that reach the place |
| Owner | Owners that the value can have |
| Address | Storage that a reference or pointer can reach |
| Cleanup | Cleanup that the place can still need |
| Dependencies | Storage and capabilities that the value can depend on |

The checker relies on a property only when every possibility has it. For example, a place is initialized when "holding
a value" is its only possible state.

Each place also has a value identity. It names the value that the place holds, without describing the contents. Two
places with the same identity hold the same value.

Components have their own facts, and the containing place does not repeat them. Changing a union's payload leaves its
tag alone, and changing one field leaves the facts about its siblings alone.

### Facts that relate values

Some facts involve several values, such as `index < count` or trusted evidence about a pointer and its length. These
facts name value identities instead of places. They stay valid when a value moves to another place, and they stop
applying to a place when it receives a new value.

### Joining paths

Where control-flow paths meet, the store joins their facts:

- A set of possibilities becomes the union of the sets from each path.
- Places that share a value on every path still share an identity afterwards. Places that differ on any path get
  separate identities.
- A fact that relates values stays only if it holds on every path, after both sides use the joined identities.
- An obligation, such as a postcondition that still needs a check, stays if any path has it.

A new kind of fact chooses one of these forms. It does not add its own join rule.

The join is sound because its result covers every path. It never removes a possibility that some path allows, and it
never keeps a certain fact that some path lacks. Connections between facts can get lost, such as "the payload is present
when the flag is set". To keep them, the checker tracks a limited number of path outcomes separately before it joins
them.

Loops need one more rule. The identity of a value at a loop header belongs to the current iteration. Facts about the
previous iteration's value follow the places that still hold it, and otherwise end.

The analysis reaches a fixed point because the sets only grow within finite bounds. At a loop header, groups of places
that share an identity only split, and a fact that the join dropped does not return.

## Dependencies, behavior and async plans

Dependency analysis infers the requirements carried by values and accesses from established storage, capability,
refinement, and witness results. Portable templates use formal subjects, while bound contracts refer to unit-local
subjects. Aggregate guards and transfer requirements remain explicit.

Memory value bindings capture evaluated addresses together with their carried dependencies. Conservative address bounds
remain separate from evaluated addresses, so attaching generic dependency information cannot create or replace an
address identity. Nullable empty alternatives remain explicit through joins and portable publication. Invalidation,
retirement and deferred relocation update both parts of the binding at the same boundary.
Inactive payloads contribute no value to a join. Their absence remains distinct from a live reference with a null address.
Private production retains invocation captures until an outcome completes. Ordered cleanup changes the current private
value, and normal publication uses the surviving result.

Effects and contract validation consume selected operations and finalized flow results to establish the body summary and
its relation to the declaration's surface. They do not rerun lifecycle state transfer.

Async analysis separates invocation semantics from deferred execution and publishes frame, suspension, affinity, and
cleanup information. Machine layout remains downstream. Cleanup plans preserve partial storage state and separate
cancellation broadcast from lifecycle resolution. [Async runtime](async-runtime.md) and [cleanup
storage](cleanup-storage-and-reports.md) describe those cross-component choices.

## Fixed points and bounded work

Shared worklist machinery owns scheduling. Each domain owns its state meaning, direction, boundaries, merge, convergence
argument, and durable projection.

Merges are deterministic and monotone. Finite domains converge by height, and richer domains require an explicit
widening or bound. A broken convergence invariant is distinct from language-defined resource exhaustion.

Result-affecting limits belong to the immutable semantic request and its dependencies. They use deterministic work
measures rather than elapsed time or available memory. Scheduling limits and cache retention remain performance policy.

## Recovery and publication

Each domain has a conservative recovery result that preserves useful context without establishing an unsupported proof.
Unknown, disproven, recovered, unavailable, cancelled, and failed prerequisite queries are not interchangeable.

The checker relies on established bound and checked phase contracts. Violated internal invariants fail at their owning
producer with the relevant identities and values. They are not transported as checker outcomes or source diagnostics.

Diagnostics remain source-correlated and owned by the deciding operation. Independent errors survive recovery, while
cascades of the same root cause are suppressed. Compilation merges diagnostic ownership deterministically.

Cancellation discards task-local state and publishes nothing. Successful publication validates unit identity and freezes
the result with its diagnostics. Lowering consumes explicit completed results rather than evidence that a pass happened
to run.

## Related documents

- [Compiler architecture](compiler-architecture.md)
- [Binder and bound tree](binder.md)
- [Symbols](symbols.md)
- [Lowering](lowering.md)
- [Compiler diagnostics](compiler-diagnostics.md)
