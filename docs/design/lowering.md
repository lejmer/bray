# Lowering and MIR design

`bray-lowering` translates source-shaped bound HIR, its types and its selections into execution-shaped MIR. `bray-ir`
owns MIR representation, builders, traversal, and validation. Lowering constructs every MIR body and performs every
rewrite of an existing body, with one exception described under [construction authority](#construction-authority).

## A change of representation

MIR makes control flow, evaluation order, values, addressable storage, calls, cleanup, and exceptional exits explicit.
It exists because execution has a different structure from source, rather than because another phase needs another tree.

A MIR unit is an immutable execution graph with typed identities and explicit external references. Blocks contain
ordered operations and one terminator defining their successor edges. Values and block parameters represent computed
results, while storage represents addressable state whose lifetime or ABI role matters.

Source branches, loops, matching, short-circuiting, and propagation become graph structure. Backends do not receive
high-level nodes that still require source interpretation.

## Reuse and execution identity

MIR reuses semantic types, constants, concrete callable and implementation identities, ABI decisions, compiler-known
roles, and target information when their meaning is unchanged.

Lowering introduces identities for execution-level blocks, operations, values, storage, frames, and continuations. A
temporary does not become a symbol, and a source expression does not automatically require addressable storage.

Backend machine types and instruction details stay behind the backend boundary. Prefixing an existing semantic type with
`Mir` is not a reason to duplicate it.

## Input and unchecked MIR

A source-backed lowering request borrows one bound unit with its types and selected operations, the selected target and
the compiler-known view. It takes no ownership, borrow, cleanup or async decision from the checker,
because the [flow checker](flow-checker.md) runs on the MIR that lowering builds.

Lowering must therefore accept programs that have ownership errors. It states what the source does and leaves the
judgement to the check. The MIR it produces makes every fact the check needs explicit:

- moves, copies and borrows of places, rather than values that hide where they came from
- storage live and dead markers for every local and temporary
- cleanup candidates at every scope exit, on normal, early and failure paths
- failure edges of calls and suspension points of async bodies
- source provenance, compiler temporaries marked apart from program storage, and trusted and capability marks

Unchecked MIR is a distinct type from checked MIR. Cleanup elaboration, async frame layout, realization rewrites and code
generation accept only checked MIR.

Compiler-generated hosts have a separate typed input because they have no source bound unit. Compile-time-only units
have an explicit classification and do not demand execution analyses.

Predicates, constraints and contract clauses never run, but they can hold calls with requirements. Lowering turns such a
condition into unchecked MIR so that the flow checker can verify those calls. That MIR is dropped after the check.

## Construction and naming

Transformation methods use `lower_*`. Helpers that append decided operations, validate, or inspect inputs use names for
those narrower tasks.

A task owns its mutable builder and temporary construction state. It translates the unit, validates the graph, and
publishes one immutable result. Private intermediate forms are discarded rather than becoming another cached
representation.

Merge values use one MIR-wide mechanism. Evaluation order and exits are explicit, including cleanup on early, abnormal,
and normal paths. Source provenance supports diagnostics and inspection without deferring semantic decisions to the
backend.

## Calls and cleanup

Calls retain the selected target, argument mapping, substitutions, defaults, conversions, ownership modes, and dispatch
contract. Lowering chooses an execution sequence for those established decisions without repeating selection or proof.

An operation that makes, advances or counts a cursor over an array or a slice stays a call until the flow checker has
run, so the check relies on what the operation declares. Afterwards, lowering replaces the call with the few operations
that it stands for. A `for` loop over a range or over borrowed elements needs no such calls, unless it fills an array.
Its rounds count a position, so the check sees which element each round has.

Lowering places cleanup candidates. After the flow checker has run, cleanup elaboration decides from its initialization
and move results which candidates run, under which guards and in which order.
[Cleanup storage and reports](cleanup-storage-and-reports.md) describes the shared realization used by elaboration and
specialization. The graph makes cleanup and report ownership explicit enough for MIR validation and code generation.

Runtime and helper requirements derive from typed MIR operations. Product formation selects compatible runtime artifacts
after merging reachable requirements.

## Async execution

Async lowering emits explicit suspension, continuation, cancellation, task, and completion operations. The flow checker
establishes what is live and initialized at each suspension point and which affinity the retained state requires.

A frame holds what outlives one run of the body between two suspensions: a value that a later run or a cleanup entry can
read before writing it, and storage whose address can outlive the run. An analysis of the concrete MIR finds these
storages. Everything else lives on the stack of the run that uses it. When the analysis cannot rule out a later use, the
storage stays in the frame.

Frame retention and initialization remain distinct. Specialization preserves the execution context at each operation,
including context needed by cleanup that introduces suspension. Typed runtime roles connect execution to the runtime
without source-name recognition.

[Async runtime](async-runtime.md) describes frame and task ownership across the semantic, lowering, and runtime
boundaries.

## Realization rewrites

Product realization specializes checked MIR templates into concrete instances. Their rewrites are lowering services:
simplification of scalar values and branches, bounded inlining of direct calls, elision of outgoing ownership that needs
no cleanup, the synchronous body of a unit whose cleanup continues in its callers, and frame execution requirements.

Compilation decides which rewrites a product needs and gathers their inputs. A service receives MIR and plain inputs, or
a context through which it demands specialization facts such as concrete types, constant terms, integer folding, callee
selection, and prepared callee bodies. Lowering defines each context and compilation implements it through its queries,
which keep caching and cancellation. Lowering stays independent of compilation, the checker, code generation, and
backends.

Simplification and inlining demand their inputs while they run. The inliner's work depends on its own rewrites. Each
splice exposes new call sites, and the remaining budget decides which callee bodies are needed. Gathering every input
up front would evaluate queries the rewrite never uses.

## Construction authority

`bray-ir` builders and body rewrites require a construction capability from `bray-mir-construction`. Only crates with a
normal dependency on that crate can obtain it in production code, and a readiness audit fixes that list. Lowering owns
it for every production body. `bray-package-interface` is the only other production owner, because its imported
executable decoder reassembles an already-lowered serialized body. That decoder is its only use there, and it makes no
lowering decisions. The shared `bray-testing` fixtures also own it, for tests in other crates. Tests take the crate as a
development dependency and construct MIR directly. Other phases inspect finished MIR and never edit it.

## Demand, validation and backend boundary

Compilation lowers only units whose body is checked, needed by a product, or named by an explicit MIR request. Type
checking and selection alone do not require lowering. Independent units can lower concurrently, while repeated requests share a completed result rather than a
mutable builder.

MIR validation enforces graph, identity, typing, storage, call, and cleanup invariants independently of a backend. It
checks the structure lowering promises, not the ownership rules that the flow checker decides. Invalid compiler-produced
MIR is a compiler failure, distinct from source diagnostics and cancellation.

Code generation consumes checked, validated MIR and resolved target-facing inputs. Backend legalization preserves those
decisions. A backend needing to inspect syntax, select an overload, or infer cleanup indicates a missing earlier
contract.

## Related documents

- [Binder and bound tree](binder.md)
- [Checker](checker.md)
- [Code generation](codegen.md)
- [Compiler architecture](compiler-architecture.md)
