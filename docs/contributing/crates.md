# Crate Responsibilities

Use this page to find the crate that owns a concept. The design documents explain the intended relationships and guiding
choices. The [dependency readiness audit](testing.md#readiness-audits) enforces the allowed production dependencies
between these crates.

## `crates/`

Compiler libraries and installed Bray tools.

- `bray-base`
    - Small foundational types and helpers shared across otherwise unrelated compiler crates,
      including persistent ordered collections and private same-filesystem staging for atomic file publication.

- `bray-source`
    - Source identities, snapshots, text ranges, spans, and source-location utilities.

- `bray-diagnostics`
    - Locale-neutral diagnostics, typed diagnostic arguments, and diagnostic-bearing result infrastructure.

- `bray-messages`
    - Locale-aware rendering of structured compiler diagnostics and messages, including locale negotiation and the
      validation and export of message catalog bundles.

- `bray-syntax`
    - Tokens, immutable syntax trees, typed syntax nodes, and reusable syntax traversal APIs.

- `bray-parser`
    - Demand-driven lexical analysis and parsing from source text into syntax trees and syntax diagnostics.

- `bray-declarations`
    - Syntax-based declaration discovery and deterministic aggregation of declarations across source units.

- `bray-compiler-known`
    - The checked-in compiler-known catalog format, validation, generation, and immutable descriptors.

- `bray-symbols`
    - Program-wide semantic identities, symbol relationships, semantic values, and generic lazy symbol-query contracts.

- `bray-symbols-derive`
    - The derive macro that gives each `bray-symbols` semantic value one traversal over its IDs, shared by every
      conversion, encoding, and structural identity of that value.

- `bray-package-interface`
    - Deterministic encoding, bounded decoding, validation, and semantic access for compiled package interfaces.
    - Reassembly of imported executable MIR from its serialized form. The imported executable decoder is the only
      reason this crate owns the MIR construction capability and its only use there. It makes no lowering decisions.

- `bray-native-artifact`
    - Content-addressed native unit identities, target-specific symbol and retention summaries, deterministic index
      encoding, and payload authentication at import.

- `bray-project`
    - Bray workspace and package manifests, project-owned source discovery, and immutable deterministic package build
      graphs.

- `bray-profile`
    - Versioned compiler profile reports, descriptor catalogs, aggregate analysis, and report comparison.

- `bray-standard-library`
    - Standard library identities, source authority, bundle manifests, and artifact validation.

- `bray-binder`
    - Name resolution, semantic reference binding, local symbol construction, and immutable bound-unit construction.

- `bray-bound-tree`
    - The source-correlated high-level intermediate representation and durable typed semantic analyses.

- `bray-numeric`
    - Deterministic IEEE real powers and complex arithmetic for constant evaluation and native conformance test vectors.
      Native numeric execution is implemented in the Bray bootstrap runtime.

- `bray-checker`
    - Focused type, ownership, control-flow, effect, and related semantic checker services.
    - The check of each MIR body against its declaration. It reads MIR but never depends on lowering.

- `bray-lowering`
    - Transformation of bound units and their required semantic inputs into explicit backend-independent mid-level IR.
    - MIR construction for compiler-generated bodies, including executable hosts, lifecycle helpers, and
      compiler-provided callables.
    - Rewrites of concrete instance bodies during product realization, including simplification, inlining,
      outgoing ownership elision, synchronous bodies, and frame execution requirements.
    - The owner of the MIR construction capability for every production body. Other crates pass resolved inputs to
      a lowering service and receive finished MIR.

- `bray-ir`
    - Backend-independent mid-level IR, its validation, construction, and traversal APIs.
    - Builders and body rewrites that require the MIR construction capability.

- `bray-mir-construction`
    - The MIR construction capability token. `BOUNDARIES` in the readiness dependency audit lists the crates that may
      depend on it in production. Crates whose tests build MIR take it as a development dependency.

- `bray-target`
    - Target-machine identities and backend-neutral machine and output contracts.

- `bray-test-protocol`
    - Stable test identities, discovery metadata, selection filters, and runner protocol records shared across compiler
      and tooling.

- `bray-codegen`
    - Backend-independent code generation contracts, requests, artifact contributions, and backend orchestration.

- `bray-codegen-llvm`
    - LLVM-specific target realization, MIR translation, optimization, verification, and artifact serialization.

- `bray-emitter`
    - Artifact planning, serialization coordination, staging, publication, bookkeeping, and link-plan construction.

- `bray-formatter`
    - Deterministic Bray source formatting, comment and recovery preservation, and reusable check/write file operations.

- `bray-runtime-abi`
    - Dependency-free native symbol names, status values, fixed-layout records, handles, and callback signatures shared
      by generated code and linked runtime components.

- `bray-runtime-adapter`
    - Link-isolated native ABI adapters for host, foreign callback, scheduler, cancellation, event, and test-host
      runtime components. Each selected adapter publishes only the stable symbols for its semantic component and
      delegates its implementation to `bray-runtime`.

- `bray-runtime-model`
    - Dependency-light protected-frame, execution-lane, capability, identity, and ABI-version semantics shared by
      compiler contracts and runtime mechanisms.

- `bray-runtime-interface`
    - Compiler-facing runtime artifact metadata, product requirements, private execution and platform-service role
      contracts, compatibility validation, and executable-host integration.

- `bray-platform`
    - Safe typed ownership of native threads, waits, clocks, memory, processes, sockets, and other mechanisms used by
      compiler-host tooling and trusted runtime layers. Resource features let runtime archives compile only the
      mechanisms they own. Ordinary compiler-host consumers retain the complete default mechanism set.

- `bray-platform-abi`
    - Link integration that independently packages the temporal and dynamic-library providers for standard-library
      products. The temporal provider uses pinned third-party code.

- `bray-platform-abi-support`
    - Dependency-light native export declarations, raw-memory validation, and portable I/O error mapping shared by the
      temporal provider and runtime adapters.

- `bray-platform-abi-temporal`
    - Temporal platform ABI exports kept link-isolated from unrelated platform mechanisms and backed by the pinned
      third-party provider.

- `bray-runtime`
    - Target-independent protected-frame execution, task storage, scheduling, cancellation, observation, and
      executable-root services over `bray-platform` mechanisms. Its implementation symbols remain internal. Stable
      native symbols and test-runner protocol integration are present only in explicitly selected `bray-runtime-adapter`
      artifacts.

- `bray-linker`
    - Typed native link plans, linker and archiver adapters, invocation, and linked artifact results.

- `bray-compilation`
    - The demand-driven compilation context, query coordination, phase orchestration, profile collection, and top-level
      product emission.
    - Decide which lowering services to request and supply their resolved semantic inputs. Do not construct or rewrite
      MIR bodies in compilation queries.

- `bray-tooling`
    - Shared diagnostic presentation, message locale options, compiler inspection, source-request, and product-request
      tooling for command drivers.

- `bray-lsp`
    - The Bray language-server executable and incremental editor protocol handling over immutable compilation snapshots.

- `bray-driver`
    - Loose-file compiler command orchestration used by `brayc`.

- `bray`
    - Bray Tack project and workspace command orchestration across independently installed toolchain executables.

- `brayc`
    - The minimal Bray compiler executable entry point.

- `brayfmt`
    - The Bray formatter executable and its command boundary over `bray-formatter`.

- `bray-testing`
    - Shared test fixtures, builders, harnesses, and assertions used across compiler crates.

## `tools/`

Contributor-only development tools.

- `prose-style`
    - Dependency-free character rules for prose, shared by documentation, comment and message checks.

- `rust-style`
    - Project-independent Rust source-style enforcement used by `xtask`.

- `bray-llvm-toolchain`
    - Dependency-light provisioning and validation of the pinned LLVM development toolchain.

- `spec-grammar`
    - Reader for the EBNF grammars of the language specification, for tools and tests that derive something from
      them.

## `xtask/`

Repository automation.

- `xtask`
    - The `cargo xtask` entry point, Rust source style, Bray formatting, the compiler test runner, editor setup, and
      helpers shared by repository tasks.

- `xtask-compiler`
    - Repository tasks that link the compiler, including generated-source, message catalog, readiness, runtime,
      standard-library, performance, and conformance tasks. `cargo xtask` runs them through this package's executable.
