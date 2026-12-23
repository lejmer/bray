# Semantic checker design

`bray-checker` owns semantic rule algorithms and analysis state. It works in two places. The
[type checker](type-checker.md) and the constant and target checks decide about bound units. The
[flow checker](flow-checker.md) verifies the MIR that lowering builds from those results: ownership, borrows, contracts
and execution properties. Both return immutable results for compilation to publish. The language
documents define the rules being checked.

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
         lowering to unchecked MIR
                    |
         flow checker on MIR
                    |
 cleanup elaboration and async frame layout
                    |
     code generation from checked MIR
```

This diagram describes dependencies where needed, not a mandatory pass list for every request. Independent domains can
run concurrently. Mutually dependent semantics belong in one explicit fixed point instead of forming circular requests
between supposedly complete results.

Constant, predicate, and declaration-owned expression analysis reuse ordinary selected semantics. They do not recreate
name resolution, type selection, or control-flow models.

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

## Fixed points and bounded work

Shared worklist machinery owns scheduling. Each analysis owns its state meaning, direction, boundaries, merge,
convergence argument, and result.

Merges are deterministic and monotone. Finite domains converge by height. A broken convergence invariant is distinct
from language-defined resource exhaustion.

Result-affecting limits belong to the immutable semantic request and its dependencies, and the language states them.
They use deterministic work measures rather than elapsed time or available memory. Scheduling limits and cache retention
remain performance policy.

## Recovery and publication

Each domain has a conservative recovery result that preserves useful context without establishing an unsupported proof.
Unknown, disproven, recovered, unavailable, cancelled, and failed prerequisite queries are not interchangeable.

The checker relies on established bound and checked phase contracts. Violated internal invariants fail at their owning
producer with the relevant identities and values. They are not transported as checker outcomes or source diagnostics.

Diagnostics remain source-correlated and owned by the deciding operation. Independent errors survive recovery, while
cascades of the same root cause are suppressed. Compilation merges diagnostic ownership deterministically.

Cancellation discards task-local state and publishes nothing. Successful publication validates unit identity and freezes
the result with its diagnostics. Cleanup elaboration and code generation consume checked MIR rather than evidence that a
check happened to run.

## Related documents

- [Compiler architecture](compiler-architecture.md)
- [Type checker](type-checker.md)
- [Flow checker](flow-checker.md)
- [Binder and bound tree](binder.md)
- [Symbols](symbols.md)
- [Lowering](lowering.md)
- [Cleanup storage and panic reports](cleanup-storage-and-reports.md)
- [Compiler diagnostics](compiler-diagnostics.md)
