# Compiled package interfaces

Separate compilation publishes semantic information independently of source syntax and executable implementation.
Consumers reconstruct ordinary imported symbols and demand the records they need without installing dependency source or
repeating definition-site binding.

## Artifact and component boundaries

A `.brayi` interface describes one checked library product's ordinary declaration graph, relationships, contracts, and
required declaration-owned templates. A separate `.brayimpl` bundle carries executable templates needed for downstream
generic specialization or constant evaluation. Interface-only queries do not load those bodies.

| Owner                          | Responsibility                                                                     |
|--------------------------------|------------------------------------------------------------------------------------|
| `bray-symbols`                 | Stable external identity, imported identity inputs, and normalized semantic values |
| Semantic representation crates | Meaning of checked templates and their inputs                                      |
| `bray-package-interface`       | Durable encoding, bounded validation, lazy decoding, and artifact inspection       |
| `bray-compilation`             | Query coordination, imported maps, and completed export bundles                    |
| `bray-emitter`                 | Product staging and publication                                                    |

Symbols have no dependency on the codec. The codec consumes completed immutable semantic data without invoking binder or
checker workflows. Interfaces are not native link inputs, and test catalogs remain separate artifacts owned by the test
protocol.

## Stable identity and imported symbols

Source and imported declarations use the same kind-specific symbol APIs with explicit origin backing. Loading creates a
complete deterministic identity skeleton before arbitrary semantic completion. Lazy requests cannot add ordinary symbol
IDs according to request order.

Structured external keys follow semantic ownership and declaration category. They survive source movement and local ID
reassignment without reducing identity to a rendered path or signature hash. Artifact-local IDs provide compact
references only within the exact issuing interface. Dependency references preserve the defining external key and
selected dependency identity.

Imported modules represent logical merged modules, not source contributions. Their identities retain declared module
paths and ancestry. Package-relative spelling belongs to name lookup. Re-exports project lookup edges to the original
declaration rather than cloning it. Synthesized identities required by public contracts belong in the skeleton
without becoming ordinary lookup candidates.

## Declaration graph

The declaration graph retains public and internal accessibility on declarations, modules, and re-export edges. Both
remain ordinary declarations. Owning name analysis applies lexical acknowledgement and the declaration's owner and
module caps equally to source and imported identities. An exporting module's acknowledgement is not a consumer grant.

The graph includes the relationships needed for lookup, overloads, implementations, coherence, and contract use.

Export construction requests the reachable semantic records, then freezes an error-free bundle. That narrow query does
not waive the complete product check required for final emission. Recovery values and unresolved public dependencies
cannot become a successful importable artifact.

Compiler-owned runtime role bindings stay in trusted product metadata. A public wrapper exports its ordinary declared contract,
not its binary role identity. The interface records the answers consumers need without distributing dependency source
syntax or checker-local flow state.

## Semantic records and checked templates

Types, constants, open terms, constraints, callable contracts, and dependencies use durable typed representations.
Decode interns equivalent values in the consumer's semantic store rather than preserving producer-local numeric IDs.
Recursive relationships are graphs with validated references.

Each semantic value type is defined once. The compiler uses it with its own identities, and an interface uses it with
artifact-local ones. One shared traversal interns, substitutes, compares, encodes, and decodes every type, so a new
variant does not change those stages.

Callable records carry declarations and their contracts: `requires`, `ensures`, `borrows`, `writes`, `uses` and
`executes`, and the body of a `const` function. They carry nothing inferred from other bodies. A consumer checks its
calls against these declarations alone, so a change inside a provider's body reaches consumers only through its
declaration.

Declaration-owned templates preserve checked behavior and explicit contextual inputs for defaults, predicates,
constraints, and constant definitions. Definition states remain explicit so absence of a body cannot imply trust.
Consumers substitute and evaluate or lower these templates without definition-site lookup, overload resolution, or
replayed source diagnostics.

Execution guarantees are declared promises. The provider certifies them when it checks its own bodies, and consumers
rely on the declaration alone, including for termination and foreign provenance. Async records similarly preserve the distinction between
invocation and deferred execution, along with portable frame and runtime requirements. Libraries describe requirements
without selecting a runtime implementation.

## Executable bodies

Implementation bundles bind their independently addressable payloads to the exact public interface, dependencies,
semantic revision, and template schema. They contain checked source-independent templates, not syntax, machine code, or
mutable compiler arenas. Private implementation entities stay behind implementation references in symbol APIs.

Specialization identity includes the declaration, substitutions, selected witnesses, relevant target and runtime inputs,
schema, and dependency hashes. Optional target-specific pre-specialized MIR must validate against that complete
identity. The same dependency model supports lazy constant-callable bodies without requiring source in the consumer.

## Format and validation

Explicit wire tags and bounded length-delimited records define the format independently of Rust layout. Section and
record directories make narrow reads possible. Structural validation establishes safe framing and graph identity before
publication, while requested semantic records decode only their transitive record closure.

Interface sections are stored uncompressed, because almost every compilation reads all of them. Implementation payloads
can be compressed. That compression is deterministic and bounded, and doesn't change the decoded semantic identity.
Unknown required semantics are rejected. Optional non-semantic data has an explicit discard-or-preserve policy for tools
that rewrite artifacts, rather than an unknown field silently affecting compilation.

The semantic content hash commits to every consumer-relevant record and support dependency. The interface artifact hash
identifies the exact stored bytes, including provenance. It covers the header and the directory, and the directory holds
the content hash of each section. Consumers authenticate a section when they first request it. Packed implementation
metadata commits to the framing and to each payload's encoded checksum and decoded content identity. Consumers validate
bounded metadata before reading and authenticating only demanded templates, native indexes and physical units. Object
and bitcode representations share this contract and remain independently demandable.

Resource limits follow the loading strategy. Eager package interfaces retain a complete-file byte ceiling. Packed
implementations bound directory storage, retained metadata, individual payloads and demanded decoding allocations,
without a default ceiling on the sum of payload bytes stored on disk. Callers may impose a separate implementation
file-size ceiling when distribution policy requires one. Large packed files retain the same framing and authentication
checks as small files.

Unread payload bytes are not verified by metadata validation. Publication and explicit acquisition verification
stream the complete payload inventory. Distribution may also require a full-file digest. A full-file digest request
always verifies all stored bytes, while an independently supplied metadata commitment permits selective access after
acquisition. These hashes detect corruption and support reuse. Package and distribution policy owns authenticity and
trust in the selected input.

One open storage handle supplies a consumer's metadata and payloads. Replacing a writable path establishes a new input
snapshot, while in-place changes to unread bytes must pass their committed checks before use. Validated immutable
payloads and indexes are shared through the common package loader for ordinary libraries, the standard library and
compiler providers. Paths and timestamps do not establish immutable identity.

External artifacts are untrusted input. The reader validates counts, offsets, nesting, allocation bounds, references,
identities, and compatibility before using them. Rejected input retains the most specific field, region, and cause for
structured diagnostics. Source provenance can improve navigation but is never needed for correctness or rebinding.

## Target compatibility and reuse

Records retain exact typed target dependencies with their semantic owner. A dependency is either a target property with
its value or a type's layout: its size, alignment and any trailing storage. A callable's records keep the dependencies
of every constant that its checked results and contract read, including those of the callables it calls. They also keep
the pointer width when a proof in the body can use the size limit, because the limit depends on the pointer width.
Layouts that are the same on every target are not recorded. An aggregate compatibility summary can reject a mismatch
early without replacing record-level evidence. Irrelevant target differences need not invalidate portable semantics,
while equal target names cannot excuse incompatible properties.

A consumer compares each dependency with its own target. An implementation whose dependencies differ doesn't apply. A
callable whose dependencies differ is rejected with an error, because its results and contract may only hold on the
provider's target.

Loaded immutable bytes can be shared by artifact identity. Decoded semantic records can be shared by content identity
and precise dependencies, including across provenance-only changes. Compilation-local symbol maps remain with their
snapshot and are remapped when reused. Paths and timestamps are discovery hints rather than semantic identity.

## Parallel construction and lazy publication

Independent export fragments use structural identities and private buffers under the compilation worker budget. Stable
assembly assigns artifact-wide IDs and resolves shared semantic values before freezing the bundle. Worker completion
order cannot determine references or bytes.

Imported queries coordinate through the ordinary compilation dependency graph. Decode locks do not span arbitrary
semantic queries. Equal concurrent requests share immutable results, and failed or cancelled work publishes no partial
record, loaded interface, or artifact. The emitter commits completed artifacts through its normal product transaction.

## Related documents

- [Package semantics](../language/modules-and-packages.md)
- [Symbols](symbols.md)
- [Binder](binder.md)
- [Async runtime](async-runtime.md)
- [Emission](emitter.md)
