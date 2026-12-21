# Coding conventions

These rules apply across the Bray codebase unless a narrower rule is stated.

For crate layout, crate ownership, and workspace structure, see the crate responsibility documentation.

## Core principles

- Prefer clarity and maintainability over cleverness.
- Keep behavior easy to reason about at the contract boundary and in the owning crate or module.
- Follow the style and architectural conventions already present near the code you are editing.
- Prefer explicit structure over implicit behavior.
- Do not add abstractions, helpers, dependencies, or configuration points speculatively.
- When changing behavior, update the relevant tests, fixtures, examples, and docs in the same change.

## Compiler architecture

- Keep compiler phases separated by responsibility.
- Do not mix parsing, binding, checking, lowering, code generation, emission, and linking logic in the same module
  unless there is a narrow local reason.
- Syntax-level crates must not perform semantic validation.
- Parser code should produce syntax trees and syntax diagnostics only.
- Binder code should resolve names and semantic references, but should not perform full type, ownership, aliasing, or
  effect validation.
- Checker code owns type checking, ownership checking, borrow checking, alias checking, mutation authority,
  initialization tracking, move/drop legality, and effect/capability validation.
- Lowering code makes checked semantics explicit before IR/codegen.
- Codegen should not own CLI policy, package policy, output path policy, or linking policy.
- Emitter code owns artifact policy, serialization coordination, publication, and typed link-plan construction. Linker
  code owns
  final native linker and archiver invocation.
- Keep source-correlated semantic information available long enough to produce good diagnostics.
- Prefer structured compiler data over strings, flags, and ad hoc side channels.

## Crate ownership

- Every substantial concept should have one owning crate.
- Before adding a type, helper, module, or dependency, decide which crate owns the concept.
- Do not place code in `bray-base` just because multiple crates need it.
- `bray-base` is for small foundational helpers with no better owning crate.
- Prefer specific owner crates over broad shared crates.
- If a crate boundary becomes artificial or obstructs clear design, refactor the boundary rather than working around it.
- If a subsystem grows into a stable substantial concept, consider splitting it into its own crate.

## Public contracts

- Treat public APIs as deliberate contracts.
- Default visibility to `pub(crate)`.
- Only make items `pub` when they are part of a deliberate cross-crate API.
- Avoid changing public APIs unintentionally.
- Document public APIs with `///` doc comments.
- Include minimal examples in public docs when they clarify the contract.
- If a breaking public API change is intentional, update in-repo call sites, tests, examples, and docs in the same
  change.
- Boundary APIs should use typed inputs and typed outputs, not loosely structured strings or maps.
- If more than one optional override is needed, prefer a typed configuration or contract object instead of constructor
  proliferation.
- Avoid passthrough wrappers unless they add boundary value such as validation, policy injection, type conversion, error
  mapping, or telemetry.

## Do not repeat yourself

- Before adding a helper, function, type, or module, search for equivalent or near-equivalent behavior.
- If equivalent behavior exists, reuse it or move it to one shared implementation in the appropriate owning crate or
  module.
- If similar behavior exists, extend the existing implementation when that keeps the design clearer.
- If no equivalent helper exists but the behavior is reusable beyond the immediate local context, place it where future
  callers can find it.
- Keep behavior local only when it is tightly coupled to one function or module.
- Do not repeat chunks of code without a real reason.

## General code quality

- Use unsafe code only where Rust calls native code, exports a native symbol or reads memory that native code lends.
  Give each use a narrow `#[expect(unsafe_code, reason = "...")]` that says why the boundary needs it, check everything
  the unsafe code relies on before it runs, and offer a safe interface to the rest of the crate.
- Keep invariants represented in types where practical.
- Prefer impossible states being unrepresentable over comments explaining possible invalid states.
- Avoid hidden behavior, hidden dependencies, and hidden policy decisions.
- Keep core logic operating on validated, well-typed structures.
- Validate external inputs at boundaries.
- `fetch_update` will be deprecated from Rust 1.99.0: use `try_update` instead.

## Modules and files

- Keep modules focused.
- Prefer adding a focused module over growing an already large module. The [style
  command](#automated-structural-checks) limits the size of modules and functions.
- Do not create a single-function module just to stay below the limit. Put the function in an existing owning module,
  or split around a cohesive responsibility that will remain meaningful as the code evolves. A larger cohesive module
  is preferable to a set of one-function files.
- A module that holds one function and the private helpers that only it uses is still a single-function module. When a
  module grows past the limit, split it into submodules along its own responsibilities, rather than moving
  one function out of it.
- Prefer adding helpers over growing large functions.
- When a module is split into child namespaces, keep the parent module as a thin module root containing only
  submodule declarations, reexports, crate-local wiring, and minimal documentation.
- A directory that only groups source files within the same logical namespace does not require an empty root file.
  Bray split contributions keep their explicit module declarations in each implementation file.
- Store split implementation in aptly named files under a same-named subdirectory, using the modern layout: `foo.rs`
  plus `foo/bar.rs`, `foo/baz.rs`, etc., not `foo/mod.rs`.
- Files inside a module subdirectory should be named for the local concept they contain, not for the full module path.
  The directory already provides the parent context.

## Ownership and borrowing

- Prefer borrowing over owning when ownership is not needed.
- Accept `&str` instead of `String` when ownership is not needed.
- Accept slices such as `&[T]` instead of `Vec<T>` when ownership is not needed.
- Avoid unnecessary clones.
- Do not use `.clone()` just to make the borrow checker happy. Restructure the code first.
- Any `.clone()` added in compiler core code must be on a small Copy-like type or have a comment explaining why cloning
  is the best tradeoff.
- If cloning is needed to decouple a lifetime or avoid holding a lock, say so in a short comment.
- Prefer iterators over indexing.
- Validate externally supplied indices at their owning boundary. For internal indices, establish bounds by construction
  or assert the invariant with useful debugging context.
- Keep ownership transfer explicit at API boundaries.
- Do not hide expensive ownership movement behind helper names that sound like cheap observation.

## Types and values

- Use `Option<T>` for absence.
- Use `Result<T, E>` for fallible behavior.
- Do not use sentinel values for absence or failure.
- Avoid unchecked conversions and casts unless they are validated and justified.
- Prefer newtypes for IDs, indexes, symbols, node IDs, file IDs, and other distinct compiler concepts.
- Do not use raw integers or strings for semantically distinct IDs when a newtype would prevent mistakes.
- Keep serialized and external contracts explicit and typed.
- Use typed configuration or contract objects when behavior has multiple options.

## Compiler diagnostics and user-facing text

See [Compiler diagnostics](diagnostics.md) for the structured producer, rendering, suggestion, and readiness contracts.

- Use diagnostic codes, severities, spans, labels, notes, suggestions, related locations, message IDs, and typed message
  arguments.
- User-facing text must be rendered through the locale-aware `bray-messages` infrastructure.
- Message text follows the prose rules for comments and documentation. It must not use a semicolon, an em dash, an
  emoji or another symbol that a keyboard does not type. The `user_messages_follow_the_prose_rules` test in
  `bray-messages` checks every English message.
- Prefer precise terms such as normalized, stable, shared, or authoritative. Use "canonical" only
  when it names a defined uniqueness or normalization property.
- CLI and LSP output must use localized messages.
- Diagnostic data must be designed so multiple locales can be added without changing compiler logic.
- Do not construct user-facing prose inside parser, binder, checker, lowering, codegen, emitter, or linker logic.
- Do not pre-render diagnostic arguments into any one language before passing them to message rendering.
- Pass typed arguments such as symbols, types, declaration kinds, operator kinds, spans, counts, and source snippets to
  the renderer. Names, snippets, and external reports use the [typed text](diagnostics.md#typed-text) types.
- Let localization handle argument ordering, plural forms, list formatting, quotation style, and grammar-specific
  phrasing.
- Do not emit vague diagnostics when the compiler has enough structure to be precise.
- Diagnostics should explain the cause, point at the relevant source locations, and prefer actionable suggestions when
  the suggestion is mechanically reliable.
- Snapshot tests for diagnostics should validate diagnostic structure and rendered output where appropriate.

## Errors and panics

- Validate user source and external inputs at their owning boundaries. Model legitimate input and operational failures
  explicitly, using typed errors and structured diagnostics where appropriate.
- Treat impossible internal states and violated compiler phase contracts as compiler bugs. Use `assert!`, `assert_eq!`,
  contextual `expect()`, or `panic!` to expose them. These are appropriate in production compiler paths.
- Prefer an explanatory assertion or `expect()` message over a bare `unwrap()`. Include the violated contract and useful
  identities or values. These messages are developer debugging context and do not require `bray-messages`.
- Once a phase establishes a contract, downstream phases should rely on it. Do not repeatedly validate unchanged
  internal facts or transport impossible-state failures through recoverable error enums and user diagnostics.
- Represent invariants by construction or existing types where practical. Do not introduce speculative wrappers or
  validation layers solely to avoid assertions.
- Test phase contracts and regressions. Keep expensive whole-structure verification in tests or explicit verification
  modes where practical. Use assertions when checking invariants of newly constructed state.
- A source program that exposes a violated internal contract has found a compiler bug. Preserve the assertion or panic
  and its debugging context instead of disguising it as a source error or adding a fallback to keep compilation running.
- Any top-level compiler-bug reporting must preserve the original failure context and available backtrace. It must not
  reclassify an invariant failure as a user error. At Bray's current development stage, crashes are useful bug catchers.

## Control flow

- Prefer `match` over deep `if` or `else` ladders when branching on enums, options, or results.
- Use early returns such as `return Err(...)` to keep the happy path left-aligned.
- Keep functions small enough that control flow remains obvious.
- Prefer explicit error handling over implicit fallthrough.
- Avoid boolean parameter combinations that create unclear control flow. Prefer enums or typed configuration objects.

## Serialization and persisted data

- Use `serde` derives where sensible.
- Avoid hand-rolled parsers unless they are truly necessary.
- Validate external input at serialization boundaries.
- Keep serialized contracts explicit and typed.
- Keep compiler logic separate from loosely typed payload handling.
- Introduce a serialized format, schema, protocol, cache, corpus, or ABI at version 1.
- Increment a version only when an earlier version remains a supported compatibility contract.
- Regenerate in-repository artifacts and disposable local caches in place when compatibility is not required.
- Treat every supported persisted format as a compatibility contract.

## Concurrency

- Do not introduce shared mutability casually.
- Prefer message passing, immutable sharing, or ownership transfer.
- If sharing is required, use synchronization deliberately.
- Minimize lock scope.
- Do not hold locks across await points.
- Pass state to the code that needs it. If a global is truly needed, prefer immutable data or one-time initialization.
- Keep concurrent compiler work deterministic unless nondeterminism is explicitly part of the contract.

## Logging and telemetry

- Use structured logging where possible.
- Do not use `println!` in production paths.
- Log at boundaries and high-level operations.
- Avoid noisy per-element logs in hot loops.
- If hot-loop detail is useful, guard it behind a verbosity setting that defaults to off.
- Do not localize logs intended for debugging or machine processing unless they are user-facing.
- Do not put user-facing CLI or LSP text in logs as a substitute for proper messages.

## Dependencies

- Add dependencies deliberately.
- Avoid just-in-case crates.
- Prefer widely used crates with good maintenance signals.
- Keep feature flags minimal.
- Do not add dependencies for trivial helpers.
- Avoid dependencies that force broad transitive feature sets unless the tradeoff is justified.
- Keep compiler crates dependency-light where possible, especially foundational crates.

## Tests

- Prefer fast unit tests near the code they validate.
- Keep unit tests in inline `#[cfg(test)]` modules alongside the implementation.
- Use integration tests for cross-crate compiler behavior.
- Put `bray-compilation` scenarios that use only its public API in its integration test targets, and keep tests that
  need private compiler hooks in its unit tests. See [Compiler test targets](testing.md#compiler-test-targets).
- Use compile-pass tests for programs that should compile.
- Use run-pass tests for programs that should compile and execute.
- Use compile-fail/UI tests for invalid programs and diagnostics.
- Test diagnostic codes, spans, labels, notes, and suggestions, not only whether compilation failed.
- Use snapshot tests when output shape matters.
- Use `assert_eq!()` on entire objects instead of checking fields one by one when that is practical.
- Add regression tests for bug fixes.
- Update contract tests when intentional language behavior changes.
- Do not add regression tests for intentional feature changes as if the old behavior were still the contract.
- Keep fixtures small and focused.
- Keep every file a test writes inside the repository. Create test directories with
  `bray_testing::temporary_directory()`, which places them under `target/test-tmp`. Crates that cannot depend on
  `bray-testing` create them in the same directory with `tempfile::tempdir_in`. Never write test files, fixtures, or
  built executables to the system temporary directory, such as through `std::env::temp_dir()` or
  `tempfile::tempdir()`. Antivirus heuristics flag executables there, and output under `target` shares one
  build-folder exclusion.
- Format inline source fixtures as readable source code. Use multiline raw strings with normal indentation and
  statement layout for complete declarations or programs. Keep compact single-line strings only for short fragments
  or tests whose subject is the exact source spelling or layout.
- Prefer one test per semantic idea unless combining cases makes the contract clearer.

## Naming

### Source filenames

Production source follows its language's normal filename conventions. Rust modules use `snake_case.rs`, and Bray source
uses the [Bray source style guide](bray-style-guide.md#source-files-and-modules).

Scenario-oriented compiled source under `xtask/fixtures` uses `kebab-case` regardless of language. This includes Bray,
C, C++, Rust, assembly, LLVM IR, and supporting headers. Use lowercase ASCII words or numbers separated by single
hyphens, such as `async-tasks.bray`, `static-storage-host.c`, `static-storage-host.h`, or `runtime-smoke.rs`.
Module and declaration names continue to follow their language's identifier rules.

Keep structural entry filenames such as `main.bray`, `main.rs`, `lib.rs`, and `build.rs` unchanged. Token and
parser-input corpora retain their corpus-specific naming rules. Generated `build` and `target` directories are output
rather than scenario fixtures.

Both `cargo xtask style` and `cargo xtask style check` reject compiled fixture filename violations. Include any new
compiled fixture language in the style check when introducing it.

### Identifiers

- Use clear, descriptive names.
- Avoid cryptic abbreviations and shorthands outside genuinely local or mathematical contexts.
- Use names such as `index`, `symbol`, `source`, `span`, `node`, `place`, and `diagnostic`.
- Short names are acceptable in tight local scopes when the meaning is obvious.
- Short math-oriented names are acceptable when expressing a mathematical formula directly.
- Name types after the concept they represent, not after the implementation detail that currently stores them.
- Name modules for the local concept they contain. Do not repeat the full parent path in the filename.
- Use `fact` for two things only: a result of the demand-driven query system, and something that is provable at a point
  of a program, as the [language specification](../language/conventions.md#validity-execution-and-implementation) defines
  it.
- Name other modules, types, methods, variables, tests, and documentation after their semantic meaning, such as
  properties, analyses, records, contracts, or plans. Lazy evaluation alone does not make a value a fact.
- Do not replace an imprecise `fact` name with another vague suffix such as `data` or `info`.

## C source formatting

- Wrap long conditions with one condition per line.
- Wrap long argument and parameter lists with one item per line.
- Start wrapped conditions and lists after the opening delimiter, leaving its line free of items.
- Put the closing delimiter of a wrapped construct on its own line. Apply the same layout to multiline initializers.

```c
if (
    first_condition ||
    second_condition
)
    return status;

register_callback(
    target,
    &(Callback) {
        context,
        wake
    }
);
```

## Comments and structure

- Comments should explain intent, structure, non-obvious constraints, invariants, or what the code does not clearly
  state.
- Comments must not restate code mechanically.
- Use comments sparingly.

### Semantic paragraph structure

- Treat blank lines as paragraph boundaries between statements with different semantic purposes.
- Use one blank line between logical phases such as setup, validation, transformation, I/O, and publication or return.
- Start a new paragraph whenever the statement purpose changes, including transitions from deriving or assigning values
  to actions and transitions back to further derivation after actions.
- Separate consecutive guard clauses when each enforces a different invariant.
- Separate dependent construction layers when each introduces a distinct semantic level, such as package, module, and
  declaration identities.
- Keep homogeneous declarations or assertions together when they form one conceptual group. Separate groups that
  construct different cases or verify different properties.
- Do not add blank lines between near-identical statements that form one conceptual group.
- Do not compress unrelated statements together just to minimize vertical space.

`cargo xtask style` formats Rust source with rustfmt, applies the blank-line fixes below and then runs every structural
check. Use `cargo xtask style check` to run the same checks without changing files. Warnings fail neither command. CI
adds `--deny-warnings` to the check so that warnings fail it too. Rustfmt follows the checked-in `rustfmt.toml` and
covers the root and `fuzz` workspaces. It reaches only files that a crate target declares through `mod`, so standalone
fixtures, sources loaded with `include!` or `include_str!`, and generated files marked `#[rustfmt::skip]` keep their own
layout. Do not run `cargo fmt` by hand.

### Mechanically enforced blank-line rules

- Add a blank line between a group of single-line `let` statements and adjacent non-`let` statements.
  Keep any blank lines already between single-line `let` statements.
- Isolate `let ... else` guard clauses from both the setup before them and the work after them, even when the guard
  directly validates the preceding value.
- Do not add blank lines inside argument lists, parameter lists, struct literals, enum variants, or match cases.
- Use one blank line as a separator. Do not add multiple consecutive blank lines for decoration.
- Separate each multiline statement or expression from adjacent statements with blank lines.
  This includes multiline `let` statements and assertions.
- In blocks, always put a blank line above any comment unless the comment is the absolute first thing in that block.
- Tuple and bracket destructuring `let` expressions (`let (a, b) = ...` and `let [a, b] = ...`) should be separated with
  blank lines.
- Separate every returned expression from preceding statements or expressions in the same block. This applies both to
  explicit `return value;` expressions and to implicit tail expressions. When a comment documents the returned
  expression, place the boundary above the comment so the comment stays attached to the expression.

### Automated structural checks

A check-only rule runs in both modes, but the command reports the problem instead of trying to rewrite the source. Error
diagnostics fail the command, while warning diagnostics do not.

A `Cargo.toml` must explain features in a comment directly above them: the features that it enables on a dependency from
outside the repository, and the features that a crate of the repository declares. Enabling a feature of a repository
crate needs no comment, because that crate explains it.

The following structural rules apply to Rust source:

- A production module over 800 physical source lines produces a warning at its 801st production line. Test-only items
  and dedicated test sources do not count.
- A production function over 250 physical source lines produces an error. Tests, dedicated test sources, and helpers
  inside test-only modules do not count.
- `lib.rs` and a module file paired with a same-named directory must be thin roots. They may contain documentation and
  attributes, external module declarations, and visible reexports, but no implementation, declarations, private imports,
  or inline modules.
- The legacy `mod.rs` layout is an error.
- A submodule filename that repeats its parent module name, such as `foo/foo_parser.rs`, produces a warning. Name it
  `foo/parser.rs`. The directory already supplies the parent context.
- A module file named after its sibling, such as `foo_bar.rs` beside `foo.rs` or `foo/`, produces a warning. Move it to
  `foo/bar.rs`. Files that Cargo compiles on their own, such as integration tests, are not modules.
- A `#[cfg(test)]` module in its own file is an error unless it has more than 1,000 lines, counting its submodules.
  Modules without tests, such as shared test helpers, do not count.
- A production `static` whose value can change after it is initialized is an error. That includes `static mut`, statics
  inside `thread_local!`, and every type that contains a lock, a cell, an atomic value or a value with lazy
  initialization. The rule reads the type as it is written, so it does not see through a type alias or a struct of ours.
- An item, field, variant or parameter that other modules can use must not contain the abbreviations `diag`, `idx`,
  `src` or `sym` as a word of its name.
- The word `fact` in the name of an item, field or variant is an error outside the crates that prove facts or run the
  query system.
- Unsafe code, including unsafe attributes, is an error outside the crates that border native code: `bray-codegen-llvm`,
  `bray-platform-abi`, `bray-platform-abi-support`, `bray-platform-abi-temporal`, `bray-runtime` and
  `bray-runtime-adapter`. The native test programs under `xtask/fixtures` can also contain it. This rule has no
  exemptions.
- Wildcard imports and reexports are errors regardless of visibility.
- Comment prose must not use a semicolon, an em dash, an emoji or another symbol that a keyboard does not type.
  Mathematical operators and arrows, such as `×`, `≤` and `→`, are allowed. Code in backticks, including fenced
  examples, is not prose. The [documentation tests](testing.md#documentation-tests) apply the same rules to Markdown.
- A production conversion into a configured broad failure must retain the bound leaf cause and known context in a typed
  payload. A broad failure without a payload is reported wherever it is constructed. One with a payload is reported
  when it replaces a failure at a place that the `discarded-failure-cause` rule finds, such as a `map_err` closure, an
  `Err` arm, a let-else, or a `From` implementation, and does not use the bound error. Configure a broad category by
  placing `// rust-style: broad-failure` immediately before its enum variant. The marker follows the failure type, so
  the check does not rely on a fixed crate, type, or variant name.
- Production code must not discard a failure whose cause it could keep. The `discarded-failure-cause` rule finds the
  places where a result's failure is dropped: a `map_err`, `unwrap_or_else`, or `map_or_else` closure that ignores its
  error parameter, an `Err(_)` arm or a wildcard arm that stands for `Err`, `.ok()`, `let Ok(..) = .. else`,
  `if let Ok(..) = ..` with or without `else`, `if let Err(_) = ..`, `while let Ok(..) = ..`, `.is_err()` and
  `.is_ok()`, value fallbacks such as `unwrap_or`, `.flatten()` and `.filter_map(Result::ok)` over results, and a
  `From` implementation that ignores its argument. The handler passes when it uses the bound error, when its pattern
  names the case it handles, such as `Err(TryLockError::WouldBlock)` or `|Cancelled|`, when one of its top-level
  statements is `panic!`, `unreachable!`, `assert!`, `todo!`, `unimplemented!`, `resume_unwind`, or `abort`, or when an
  arm guard limits it to a thread that unwinds. A lock, condition-variable, or join failure may also map to a declared
  poisoning contract, recognized by a name that contains `poison`. Carry the cause in the produced failure, or panic
  with context when the failure means a compiler bug.
- The rule reports every result by default. It leaves alone a result whose failure carries nothing beyond the fact that
  it failed: integer conversions such as `u32::try_from` and `try_into`, `checked_*` arithmetic, `binary_search`,
  atomic `compare_exchange` and `fetch_update`, `strip_prefix`, `try_reserve`, `try_borrow`, `Arc::try_unwrap`,
  `Layout` construction, `available_parallelism`, and channel `send` and `recv`. A closure that names such a failure
  type, as in `|_: TryFromIntError|` or `|_: ()|`, also passes. Use that form when a generic conversion hides the
  source. An adapter such as `.ok()`, `.is_ok()`, `.is_err()`, a value fallback, `if let Ok` without `else`,
  `while let Ok`, `.flatten()`, or `.filter_map(Result::ok)` over a result that the rule cannot classify is reported
  only when its replacement reports a failure with `Err`. Converting to `Option` or `bool` for a caller that only asks
  whether the operation succeeded keeps the result's meaning.
- The `discarded-failure-cause` rule does not check sources under a `fixtures/` directory. Fixtures are inputs to tests
  and benchmarks, and their failures never reach a user.
- The `discarded-failure-cause` rule decides from syntax alone, so it has gaps. It classifies a result by the name of
  the call that produced it, so a result held in a variable or returned by an unfamiliar method counts as
  unclassified. It does not see a helper function that ignores its argument, or a bound error that is used only to be
  dropped. It also leaves `let _ = fallible();` alone, because that form is mostly best-effort cleanup such as removing a
  temporary file.

Where a rule is genuinely unreasonable for a specific source location, use a narrow source exemption with a nonempty
reason:

```rust
// rust-style: allow(module-too-large, reason = "locale argument catalog is intentionally a flat list")
```

File-level exemptions must appear before the first item and apply only to `module-too-large`, `legacy-mod-rs`,
`repeated-module-prefix`, or `sibling-module-prefix`. Item-level exemptions must appear immediately before the affected
item and apply only to `function-too-large`, `global-mutable-state`, `non-thin-lib-root`, `non-thin-module-root`,
`public-abbreviation`, `reserved-word`, `separate-test-module`, or `wildcard-import`. An exemption before
`thread_local!` covers all of its statics. Unknown rules, malformed directives, empty reasons, and invalid placement are
errors. A `context-erasing-failure-conversion` exemption must appear immediately before the affected expression and may
be used only when no exact leaf cause or context can be represented. A `discarded-failure-cause` exemption appears
immediately before the affected expression, `let` statement, or match arm and needs a reason specific to that site.
Broad-failure markers with extra syntax or invalid placement are errors. An exemption that does not suppress a
diagnostic produces a warning.

Do not use an exemption merely to avoid a reasonable cleanup. A wildcard exemption is appropriate only when naming the
symbols explicitly is unreasonable to maintain, such as a machine-generated file or an API whose names are defined by
macros. A module-size exemption is appropriate for a genuinely flat catalog or similar list whose cohesion would be
harmed by an arbitrary split.

## Documentation

- Keep documentation phrased as the current project shape, not as a migration note.
- Link to the owning reference or convention page instead of duplicating long rules across documents.
- Document public APIs with `///` doc comments.
- Describe public APIs in terms of their purpose, observable behavior, caller obligations, and
  relevant failure conditions.
- Do not expose internal storage, caching, construction, publication, or phase-coordination
  mechanics in public API documentation unless they materially affect callers.
- Document invariants that callers, implementers, or future compiler phases must preserve.
- Update design documents when the intended design changes. Follow [the design guidance](../design/AGENTS.md).
- Do not document speculative future behavior as if it already exists.

## Making changes

- Prefer modifying the existing abstraction over adding a parallel one.
- Do not preserve backward compatibility unless explicitly requested.
- Prefer one coherent breaking change over compatibility clutter, unless explicitly requested to avoid breaking changes.
- Delete obsolete code paths in the same change.
- Do not add broad fallbacks unless the invariant is genuinely optional.
- Fail loudly on impossible states.
- Do not special-case current input data. Identify the general invariant first.
- Do not introduce a new abstraction merely because code could be shared. Introduce one when it clarifies a real concept
  or prevents a real duplication problem.
- Keep user-visible progress and failure information useful. Commands should not appear to hang silently during
  meaningful work.
- After changing behavior, run the relevant formatting, compile, and test commands.

## Review checklist

Before finishing a change:

- Verify crate placement and ownership.
- Verify public APIs were not changed unintentionally.
- Verify public APIs have appropriate `///` docs.
- Verify visibility is no broader than needed.
- Verify new unsafe code belongs to a native boundary and checks what it relies on.
- Verify equivalent behavior was not duplicated.
- Verify hardcoded user-facing English text was not introduced.
- Verify diagnostics use structured message IDs and typed arguments.
- Verify error handling uses explicit error types and boundary error conversion.
- Verify impossible internal states use contextual assertions or panics, and legitimate failures retain typed errors.
- Verify clones are necessary and documented when required by policy.
- Verify conversions and casts are validated and justified.
- Verify concurrency code does not introduce accidental shared mutable state or hold locks too long.
- Verify logging does not use `println!` in production paths.
- Verify serialization uses structured contracts rather than ad hoc parsing.
- Verify docs and inline comments were updated where behavior changed.
- Verify tests were added or updated for behavior changes.
- Run formatting, compile, and test commands.
- Verify code compiles.
- Verify tests succeed.
- Do a final formatting pass to catch issues such as missing blank lines.
