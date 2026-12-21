# Testing

Follow the [unit-test placement rules](coding-conventions.md#tests). Use integration tests for repository contracts that
cross module or crate boundaries. Place `bray-compilation` scenarios by the [compiler test target](#compiler-test-targets)
rules.

See [Repository tasks](xtask.md) for common commands and specialized workflows.

Use [Compiler profiling](profiling.md) to diagnose compiler performance and compare compilation runs.

## Documentation tests

Run the lightweight documentation check without the checker, code generation, or LLVM bindings:

```text
cargo test -p xtask --test documentation
```

The prose check reads every Markdown file that Git tracks. Prose must not use a semicolon, an em dash, an emoji or
another symbol that a keyboard does not type. Mathematical operators and arrows are allowed. Fenced code blocks and
inline code spans are not prose. Rust comments follow the same rules through the [style
check](coding-conventions.md#automated-structural-checks).

The specification checks require the entry point `docs/language/index.md`. Every link in the specification must stay
inside the repository, and every linked or backticked repository path must be tracked by Git. The prose must not name
an implementation, such as `brayc`, HIR, MIR, LLVM, rustc or a workspace crate.

The use-bray-language reference checks require specification links to use absolute
`https://github.com/lejmer/bray/blob/develop/docs/language/` URLs, and each reference to end with a `**Remember:**`
line. Every `bray` code block must parse and already be formatted. A block without a source module declaration is
checked after one.

[The reference coverage fixture](../../xtask/tests/documentation/fixtures/reference-coverage.md) maps every syntax
grammar nonterminal to the reference whose domain covers it and to an excerpt of one of that reference's examples. The
check requires one row per nonterminal in grammar order and finds each excerpt in a `bray` example of its reference,
ignoring differences in whitespace. A form whose only use is rejected has a `rejected` row, and its excerpt must come from
a block whose first line is a `// Rejected:` comment. An ordinary row never matches such a block. Update the fixture with changes to the syntax grammar or to the examples it quotes.

The suite lives in `xtask/tests/documentation/`. Add Rust tests and modules there as new documentation checks are needed.
The `xtask` package depends only on the target model, parser, declaration and formatter crates, so documentation CI does
not build the rest of the compiler.

## CI paths

Non-draft pull requests select CI from their changed paths:

| Changed paths | Compiler tests | Documentation tests |
| --- | --- | --- |
| Only `docs/**` | Skip | Run |
| Only `.agents/**` or Markdown files in the repository root | Skip | Run |
| Markdown files elsewhere | Run | Run |
| Any other path | Run | Skip |
| `docs/**` and any other path | Run | Run |

The `Pull request format` workflow runs on every pull request event, including description and label edits. It runs
`cargo xtask pull-request check` on the event payload.

The compiler tests include the `tool-tests` job, which runs the documentation tests too. Deleted paths participate in
the same selection, so deleting the specification still runs and fails the documentation check. Scheduled and manually
dispatched compiler test runs keep their full coverage.

## Local and CI verification

Pull request CI runs the tests of every workspace package, clippy over every workspace package, the readiness audits,
the runtime artifact smoke test, the standard library test suites and the native execution readiness checks on
`ubuntu-24.04` and `windows-2025`. Of the compiler tests it runs the fast and native tiers. The smoke test
also checks the [release hello world size](runtime-artifacts.md#verify-packaging-and-native-linking). The [performance
corpus](performance.md#run-in-ci) runs only in the nightly and manual workflow. No CI job runs on macOS, so name macOS
targets as uncovered when a change affects them. Code under a macOS-only `cfg` is therefore not linted either.

The `Compiler tests` workflow runs the same jobs on each runner image through the reusable `Native host checks`
workflow:

| Job                      | Work                                                                                        |
|--------------------------|---------------------------------------------------------------------------------------------|
| `build`                  | Builds `xtask-compiler`, `brayc` and `bray`, then the host standard library and runtime bundles and the Rust host bootstrap |
| `compilation-tests`      | Builds and runs the [compiler tests](#compiler-test-tiers) of `bray-compilation`            |
| `compiler-crate-tests`   | Builds and runs the compiler tests of every other compiler package, runs the examples in documentation comments, then runs clippy over the workspace except the runtime crates |
| `runtime-tests`          | Builds and runs the `bray-runtime` and `bray-runtime-adapter` tests against the bootstrap from `build`, and runs clippy over both crates |
| `runtime-artifact-smoke` | Runs the readiness audits and the runtime artifact smoke test                               |
| `standard-library-api`   | Runs the standard library API and outcome tests                                             |
| `native-execution`       | Runs the standard library Unicode, provider and interoperability audits, then native readiness |
| `performance-corpus`     | Runs the performance corpus, nightly and manual runs only                                   |

The `Compiler tests` workflow also runs two jobs of its own on each image. `style` runs the [style
check](coding-conventions.md). `tool-tests` runs the tests of `xtask`, including the [documentation
tests](#documentation-tests), and of the packages under `tools/`. Neither needs LLVM or the compiler build. `style` installs
only the clang-format release of the pinned LLVM version.

`compilation-tests` and `compiler-crate-tests` compile what they need themselves and start at once. Every other job
starts when `build` on the same image finishes, and they run in parallel.

The last four jobs in the table install the `xtask-compiler`, compiler tools and bundles of `build` instead of compiling
the Rust workspace. They run `xtask-compiler` directly from the same path with the same environment as `build`, so the
bundles' input identities match and the tasks reuse the bundles. They set `BRAY_PREBUILT_COMPILER_TOOLS`, which makes
tasks use the `brayc` and `bray` beside `xtask-compiler` instead of building them with Cargo.

`runtime-tests` still compiles the Rust runtime crate and its tests. It enables the `prebuilt-bootstrap` feature of
`bray-runtime` instead of the default `bundled-bootstrap` feature, so its build script links the bootstrap from `build`
rather than compiling the compiler as a build dependency and building the bootstrap again. Every `bray-runtime-adapter`
test needs its `test-host` feature, which links the runtime, so the job runs them with the same bootstrap. Both crates
are linted there for the same reason. Linting `bray-runtime-adapter` with `test-host` also lints `bray-runtime` with its
`test-output` feature.

Clippy runs with `-D warnings`, so any clippy finding or compiler warning fails the job. Lint levels come from the
workspace `[workspace.lints]` table, and lint configuration from `clippy.toml`. A plain workspace run unifies the
features of every other package, so it lints all of their code. On each image it lints the code for that host, so
`cfg(windows)` code is linted on `windows-2025` and `cfg(unix)` code on `ubuntu-24.04`.

A plain `cargo test --workspace` builds `bray-runtime` with its default `bundled-bootstrap` feature, whose build script
builds the compiler and the bootstrap again. Only nightly and manual runs test and lint the runtime that way.

The input identities also cover the system C and C++ tools of the runner image. While GitHub rolls out a new image
version, `build` and a later job can run on different versions. That job then rebuilds the bundles it needs. The
checks are the same, the job just takes a few minutes longer.

Locally, run the formatter and style commands and the focused tests of the code you changed. Rely on CI for the full
suites and for both platforms. Run a full suite or the smoke test locally when you need its result to debug a failure,
or when CI cannot run the affected check. A change that only edits syntax without changing meaning needs only its
formatting and focused parse or check coverage.

## Compiler test tiers

The compiler tests are the tests of every compiler package. That is every workspace package except the runtime crates,
which `runtime-tests` runs against the prebuilt bootstrap, and the task runner and tool packages, which `tool-tests`
runs. `cargo xtask test compiler` builds the selected packages in one Cargo invocation, so they share one feature set
and each crate compiles once. `--packages compilation` selects only `bray-compilation`, and `--packages others` selects
every other compiler package. CI runs the two in separate jobs, because building the tests takes most of their time.
Together they select the same tests as the default `--packages all`. A tier that holds no tests of the selected
packages, such as `proof` for `--packages others`, reports an empty selection and succeeds. An empty selection from a
tier that holds tests, because of a filter or the shard count, fails. The default selection is the fast behavior tier.
Its reference execution target is **120 seconds** on a development host with four available CPU workers and the pinned
LLVM toolchain. Wall time is reported rather than used as a portable pass/fail threshold. Compilation is measured
separately. The workspace uses an optimized compiler test profile and retains Cargo's incremental cache for local
rebuilds. The profile turns off the thin local LTO that Rust otherwise runs in optimized profiles, because that pass
dominates each incremental rebuild of `bray-compilation`. The `tooling` profile keeps it, because the compiler tools
build the runtime and standard-library bundles more slowly without it. The task harness remains unoptimized in the test
profile.

Run the measured suite with stable Cargo and Rust's standard test harness:

```text
cargo xtask test compiler
```

No additional test runner is required. `cargo test -p bray-compilation` runs the fast tests of one package through
Cargo's ordinary harness. It resolves the features of that package alone, so it can build crates differently from the
shared build of `cargo xtask test compiler`, which is the one CI tests. Focused Cargo filters continue to work. The command records preparation and execution
separately and returns failure for incomplete coverage or failed tests. A generous command timeout contains hangs.
The default is 30 minutes and can be changed with `--timeout-seconds`, so slower or busy machines do not fail a speed
threshold. Exceeding the reference target is recorded in the report and printed without failing the suite.

Expensive tests carry an explicit `#[ignore = "tier:..."]` reason. They remain executable coverage:

| Tier         | Coverage                                                                            | Reference execution target per shard |
|--------------|-------------------------------------------------------------------------------------|--------------------------------------|
| `fast`       | Small semantic, query, lowering, and orchestration checks                           | 120 seconds                          |
| `native`     | LLVM generation, native emission, linking, and execution integration                | 300 seconds                          |
| `proof`      | Production bootstrap and synchronization proofs, dense ownership and storage stress | 600 seconds                          |
| `exhaustive` | Full native target matrices                                                         | 600 seconds                          |

```text
cargo xtask test compiler --tier native
cargo xtask test compiler --tier proof
cargo xtask test compiler --tier exhaustive
cargo xtask test compiler --tier all
cargo xtask test compiler --tier proof --shard 2/4
```

The `all` tier has a 600 second reference target. To run every tier of one package directly with Cargo, use
`cargo test -p bray-compilation -- --include-ignored`. Use `--ignored` to run only the explicit slow tiers. A focused
ignored test also needs `--ignored` or `--include-ignored`.

Shards divide the sorted `(binary, test name)` inventory by ordinal modulo the shard count. A binary is named by its
package and Cargo target, such as `brayc/command_routing`, so equal names in different packages stay distinct. Each
test binary runs from its package directory, as under `cargo test`. The shard union covers the
selected tier exactly once. Pull requests selected by [CI paths](#ci-paths) run fast and native coverage. Proof and
exhaustive coverage runs nightly on `develop` and on manual workflow dispatch, with four deterministic shards per tier. To check
those tiers before merging a relevant change, run the documented commands locally or dispatch the full workflow for
that branch once the workflow exists on the default branch. Do not remove a test or shrink its stress inputs to meet
the reference target. Put substantial native, proof, stress, or target-matrix work in its owning tier and keep a focused
behavior test in `fast` where appropriate. New ignored tests must carry one of these tier tags or discovery fails.

The routine PR path avoids repeating full production proofs and cross-target matrices for every update. CI uses the
`ci` Cargo profile, which retains test optimization and disables debug information. The runner is built with
`cargo build --profile ci -p xtask --bin xtask`. The `xtask` package keeps the checker, code generation, and LLVM
bindings out of the runner's dependencies. CI passes `--profile ci` to its test command, so every tier reuses the
test binaries that the first tier builds. Local commands retain the normal test profile and debug information. The `build` job builds
`xtask-compiler`, `brayc` and `bray` in the `ci` profile, as described in [compiler tools follow the task
profile](xtask.md#compiler-tools-follow-the-task-profile).

Compiled third-party dependencies and prepared LLVM toolchains are cached, including after test failures. Only runs on
`develop`, which are the nightly and manual runs, save caches. Pull requests only restore them, so pull request entries
cannot evict the shared entries from the repository's cache budget. Workspace crates are not cached because a fresh
checkout makes Cargo rebuild them anyway. Prepared LLVM toolchains are validated when restored. See [LLVM
provisioning](llvm.md) for the cache identity and reuse contract. Report upload requires a successful runner build and
still runs when tests fail.
Superseded PR runs are cancelled. Nightly and manual full runs use a separate concurrency group. Each report records the
build of the test binaries as preparation time, separate from test execution.

Reports remain under `target/compiler-tests/<tier>/<index>-of-<count>/`, respecting `CARGO_TARGET_DIR`. They include the
complete selection, raw log, JUnit report, and a JSON timing report with the slowest cases first. The timing report
names the selected package set. CI retains these artifacts on success and failure, as `compilation-test-reports-<image>`
and `compiler-crate-test-reports-<image>`. Each shard splits its tests into argument batches. A batch holds tests of one
test executable whose names fit on one command line. Up to four batches run concurrently, and workers take the next
available batch. Each batch runs as many tests at a time as its equal share of the available CPUs. On a four-CPU host
the fast tier runs one test at a time in each batch, while the smaller `proof` tier fits in one batch that runs four
tests at a time. Test durations are the gaps between observed completions in a batch, including harness and process
startup overhead for the first test. When a batch runs several tests at a time, a gap can include work of other tests.
Durations are useful for identifying expensive cases, rather than precise microbenchmarks. Compiler worker-count and
parallel-demand tests still exercise their own requested worker budgets.

Production host, synchronization, and standard-library fixtures share parsed and discovered source snapshots per target.
Identical host requests also share completed bound and proof results. Changed probes fork immutable snapshots through
the compiler's normal dependency invalidation. They retain separate diagnostics and cannot alter the baseline. Cache
initialization uses a separate one-time cell per target and does not hold the inventory lock during compilation. Tests
that inspect cold-query behavior, cancellation, or worker scheduling continue to construct fresh compilations.
Regression checks use deterministic work: concurrent and repeated probe requests construct exactly one production
fixture per target, and repeated production symbol, checking, and lowering demands perform zero additional query
evaluations. These checks are independent of CPU speed and system load.

For compiler phase timings and query reuse counters, see [Compiler profiling](profiling.md).

A reference run on 2026-10-29 with a four-CPU Linux quota completed 1,911 fast tests in 57.89 seconds. All 277 slow
tests passed in the four-shard CI arrangement in a further 8 minutes 44 seconds, covering all 2,188 compiled tests
without missing or duplicated identities. This is about ten minutes for complete execution across the tiers. A single
`--tier all` run completed the same 2,188 tests in 8 minutes 8 seconds. The first optimized test-profile build took
7 minutes 7 seconds with dependencies already available. Build time is reported separately from the timing targets and
operational timeout.

## Compiler test targets

`bray-compilation` tests live in two kinds of Cargo targets:

- The library's unit tests cover private modules and behavior that needs private scheduler, cache, or
  query-observation hooks.
- Integration test targets under `crates/bray-compilation/tests/` drive compiler behavior only through the public API.
  They link the normal compiler library, so an edit to one of their tests rebuilds only that target. The `semantics`
  target covers semantic query behavior, such as typing, patterns, storage flow, and published semantic facts.

Put a new public-API scenario in the integration target that matches its behavior. Shared public-API fixtures live in
`crates/bray-compilation/tests/support/fixtures.rs`. The library's test support includes the same file, so unit tests and
integration targets build compilations the same way. Keep the number of targets small. Each target is a separate binary
that links the compiler library and builds its own fixtures, such as the production standard library.

The integration targets make Cargo build the normal compiler library next to the unit-test library. An edit to
production compiler code therefore rebuilds both when you build every target of the package. A focused command rebuilds
only the variant it needs. `--lib` builds the unit-test library, and `--test <target>` builds the normal library and that
target.

Run one target, one scenario, or only the library's unit tests with Cargo:

```text
cargo test -p bray-compilation --test semantics
cargo test -p bray-compilation --test semantics -- array_repetition
cargo test -p bray-compilation --lib
```

`cargo xtask test compiler` discovers every test binary of every compiler package, so `--tier`, `--shard`, and
`--filter` select from the integration targets and the unit tests of all of them together.

## Test a changed Rust crate

Use nextest to run the tests for the crate you changed:

```text
cargo nextest run -p <crate>
```

> `cargo test` must also remain supported, as required by the repository rules.

Use `cargo test --workspace` to include every workspace package. Plain `cargo test` at the checkout root selects the
workspace's default developer tool packages.

## Testing Bray programs

Use `bray test` to compile and run tests written in Bray. This workflow matters when developing the compiler because it
exercises the complete path from Bray source to a runnable test executable. The command builds every selected Bray test
target, records its executable and catalog as one retained generation, and runs the selected entries:

```text
bray test [selection options]
```

Use the same selection with `--no-build` when the Bray test targets have already been built. This reruns them without
compilation, emission, or linking:

```text
bray test --no-build [selection options]
```

A no-build rerun succeeds only when every selected test target has a current retained generation whose source, project,
compiler, toolchain, standard-library, runtime, and protocol identities still match. A mismatch identifies the stale
identity category and requires a normal `bray test` invocation to publish a matching generation. JSON reports identify
the retained generations and state whether compilation, emission, or linking occurred during the command. Like build
reports, they carry the build diagnostics, such as warnings, in a `diagnostics` array. Text output prints them on
standard error.

## Native composition tests

Run the small native corpus before broad standard-library conformance:

```text
cargo xtask composition
cargo xtask composition --case cleanup
cargo xtask composition --case cleanup --no-build
```

The cases cover synchronous calls, a compiled standard-library call, async runtime-role selection, box replacement and
scope cleanup, selected-entry filtering, typed error reporting, and compiler requests larger than the Windows command
line limit. Each case uses the production package, compiler, linker, native test host, catalog, and JSON report paths.
The synchronous case also checks rejection of changed compiler, toolchain, standard-library, runtime, input, protocol,
host, and catalog identities. Identity probes restore the retained product before returning.

A normal run prepares cached runtime and standard-library bundles, builds each selected product, and verifies an
unchanged no-build rerun. `--no-build` skips compiler-tool and bundle builds and uses the ordinary retained-product
checks. It fails when the selected product has not been built or an input has changed.

Products and JSON reports remain under the Cargo target directory's `composition` directory. Use `--output <directory>`
to select another persistent location, and pass the same location on reruns. Failures include the failed command's
structured diagnostics and the available compiler, toolchain, runtime, standard-library, host, catalog, and generation
identities. The first invocation can build compiler tools and bundles. Later invocations reuse their existing caches.

The suite requires a supported native host with [LLVM](llvm.md) and a native linker configured.

## Standard-library test completeness

Run the native API plans and outcome checks with:

```text
cargo xtask standard-library test --part api --part outcomes
```

The audit derives expected tests from the original product sources, module availability for the selected native target,
and declared `@test` functions. It checks the published catalog from the copied test workspace against those independent
facts before accepting reports. New source files and tests automatically join the full sequential and parallel plans.
The audit prints target exclusions and checks exact identities, source anchors, execution metadata, and catalog digests.

Focused plans declare their intended identities beside their execution oracles. Update those local expectations when
deliberately widening a plan. Outcome plans must cover every applicable outcome test exactly once, so a new case also
needs an execution oracle. There is no global expected-test count to update.

The suite requires a supported native host with LLVM and a native linker configured. Source-inventory unit tests cover
all supported target profiles, while execution checks run on the current host.

## Readiness audits

Repository-wide readiness audits are development checks rather than ordinary behavioral tests. Run every audit
explicitly with:

```text
cargo xtask readiness
```

For example, run one structural audit or the separate native execution fixtures:

```text
cargo xtask readiness semantic
cargo xtask readiness native-execution
```

The default readiness command excludes native execution. Pass `parser`, `semantic`, `diagnostics`, `dependencies`,
`lowering`, `memory`, `codegen`, `emission`, `linker`, or `target-parity` to run one structural audit. The command parses
the Rust workspace once and shares that corpus across every selected audit. Pass `native-execution` to compile Bray fixtures
twice, inspect their native objects, and execute the linked products. Ordinary Rust test runs do not run these
comparatively expensive repository-wide and toolchain checks. Compiler CI runs the structural audits on Linux and
Windows for every pull request that changes code or the grammar.

Coverage fixtures under `xtask/fixtures/readiness/` name production code with source anchors of the form
`{ "path": ..., "item": ... }`. The path is a workspace-relative Rust file, and the item is a function, type, trait,
constant, static, or macro defined in that file, or `Owner::name` for an associated item of an `impl Owner` or
`trait Owner` or for a variant of `enum Owner`. The audit resolves the item from the parsed syntax tree, so formatting
changes do not break an anchor, and text in comments, strings, or `cfg(test)` code does not satisfy one. Move the anchor
with the item when the item moves to another file. Test anchors name an executable `#[test]` function.

A row that covers one enum variant adds `"handles": "Enum::Variant"` and names the item that does the work for it. The
item's own patterns or expressions must contain a path that ends in those two segments. Paths inside `matches!` and
inside other macros whose arguments parse as expressions count. A `use ... as` alias in the same file counts as the name
it imports, so the fixture always names the enum itself. A wildcard arm, `Self::Variant`, or a variant imported by its
own name does not name the variant.

The dependency audit checks the production dependency boundaries that `BOUNDARIES` in
`xtask/compiler/src/readiness/dependencies/boundaries.rs` derives from phase and package responsibilities. It inspects
Cargo's normal and build declarations across all targets using package identities, including renamed and inherited
dependencies. Development-only fixtures are excluded from production boundaries.

The target parity audit compares what the standard library and the runtime declare on every supported target. It looks
at the parts of a module that a `@target` directive selects. A declaration that other modules can use has to exist on
every target, and a declaration that several targets have needs the same signature on each of them. Bodies, `uses`
clauses, initial values, and the ABI and linking directives may differ. When a declaration has to differ, add it to
`DIFFERENCES` in `xtask/compiler/src/readiness/target_parity.rs` with the reason. The audit also rejects an entry there
that no longer differs.

The native execution fixtures live under `xtask/fixtures/native-execution/`. The startup fixture verifies deterministic
objects and executables, the expected ELF structure and direct-call relocation, and a successful process exit. The ABI
fixture exports a Bray function under an exact C-compatible symbol. A checked-in target-native host calls that symbol
and exits with the returned value so the audit observes behavior across the native call boundary.

Keep these fixtures independent of standard-library I/O so the compiler-to-process boundary can be validated before a
target standard library is available.

The determinism check runs `bray test` on the multi-unit package in `xtask/fixtures/native-determinism/` through Tack
with one, two, and four compiler workers and test jobs, twice each from a clean output directory. Its unused imports
produce warnings in several units. The check requires identical test reports, including their build diagnostics, and
identical emitted files apart from measured durations and the storage index's use times, so diagnostics, artifacts, and
test output cannot depend on thread scheduling.

## Semantic coverage fixture

`xtask/fixtures/readiness/semantic-coverage.json` is the machine-checked pre-lowering semantic coverage inventory. It is
a fixture, not design documentation. Its rule-family entries name production owners, structured-diagnostic source tests,
valid source tests, imported or compiler-known boundary tests, and published query results. Its cross-cutting entries
cover target and product variation, lazy demand, scheduling, recovery, cancellation, bounded work, and deterministic
diagnostics.

Update the fixture when a semantic rule family or its owning query changes. Every source-test anchor must identify an
executable test in `bray-binder` or `bray-compilation`. Boundary-test anchors may identify focused tests in other
compiler crates. The semantic readiness audit rejects missing rows, placeholders, stale code anchors, and non-executable
test anchors.

## Lowering coverage fixture

`xtask/fixtures/readiness/lowering-coverage.json` is the machine-checked lowering boundary inventory. It maps every
bound-expression variant, structured-expression kind, pattern form, bound-unit root, and required semantic input to its
production lowering owner and an executable test. Cross-cutting rows cover MIR validation, lazy publication,
worker-count determinism, and recovery.

Update the fixture whenever one of those closed enums or its lowering owner changes. The lowering readiness audit
rejects missing, duplicate, placeholder, stale production, and non-executable test anchors.

Changes to the checker-publication boundary need focused tests in `bray-lowering` for input identity, target and unit
kind contracts, duplicate lookup indexes, direct sharing, unreachable exits, and no-cleanup exits. Add cross-crate tests
in `bray-compilation` when the behavior depends on real checker output, such as nested exits, propagation, cancellation,
task operations, or retained suspension dependencies. These tests establish that lowering consumes one complete
published input and does not recreate semantic decisions locally.

Generated-helper tests belong at the completed MIR boundary because helper identity depends on final MIR operation
shape. Test exhaustive operation-to-helper derivation in `bray-ir` and exact helper and runtime-symbol mapping coverage
in `bray-codegen`.

## Diagnostic coverage

Every `DiagnosticKind` must have an executable test that passes the actual produced bag and the exact expected kind to
`assert_goal_state_diagnostic_kind` or `assert_goal_state_diagnostic_outcome` at its production or conversion boundary. Every distinct kind from a producer path
needs its own exact assertion. `cargo xtask readiness diagnostics` rejects kinds without that evidence. Generic bag-wide
assertions, catalog tests, and fabricated `Diagnostic::new` values do not satisfy the producer-coverage requirement.

`DiagnosticKind::ALL` is generated from the same declaration that defines the enum. Use it for whole-catalog invariants
rather than maintaining a separate diagnostic list. The `bray-messages` renderer tests must render the complete
inventory so every locale catalog branch is exercised.

## Code generation coverage fixture

`xtask/fixtures/readiness/codegen-coverage.json` is the machine-checked code generation boundary inventory. It maps
every MIR unit kind, operation kind, terminator kind, runtime ABI role, and backend artifact kind to the production code
that translates, serializes, or deliberately rejects it. Cross-cutting rows identify executable tests for backend
capability failures, exact target and runtime mappings, cancellation, lazy publication, narrow artifact requests, and
deterministic serial and parallel demand.

Update the fixture whenever one of those closed enums or its backend handling changes. The code generation readiness
audit rejects missing, duplicate, placeholder, stale production, and non-executable test anchors. It also keeps
backend-specific text out of the `bray-codegen` sources.

## Emission coverage fixture

`xtask/fixtures/readiness/emission-coverage.json` is the machine-checked artifact-emission contract inventory. It maps
immutable planning, deterministic contribution merging, output validation and publication failures, cancellation
boundaries, bounded work, runtime compatibility, executable-host artifacts, and structured shutdown to production owners
and executable tests. The emission readiness audit rejects missing, reordered, placeholder, stale production, and
non-executable test anchors.

## Linker coverage fixture

`xtask/fixtures/readiness/linker-coverage.json` is the machine-checked native-linking contract inventory. It maps plan
validation, driver selection, deterministic invocation, product, output, failure, cancellation, and executable-host
contracts to their production owners and executable tests. The linker readiness audit rejects missing, duplicate,
placeholder, stale production, and non-executable test anchors. It also keeps source-semantic
interpretations out of the linker sources.

## Lexer and parser robustness

`assert_lexer_parser_robustness` in `bray-testing` checks the invariants that lexing and parsing keep for any source
text. Lexing ends in one EOF token and its tokens cover the source without gaps. Source-unit parsing keeps every lexer
token and the lexer diagnostics. Compilation-unit parsing reconstructs every source and keeps the source-unit
diagnostics. Enable the `parser-robustness` feature of `bray-testing` to use it.

Two consumers run these checks:

- The `lexer_conformance` tests of `bray-parser` run them on fixed and generated sources and replay every curated seed
  in `fuzz/corpus/lexer_parser` in path order. They run with `cargo test` on stable Rust. A seed must be a `.bray` file
  that the source loader accepts as UTF-8. Any other entry fails the test with its path.
- The `lexer_parser` fuzz target runs them on random inputs. Fuzzing is a bounded local run on nightly Rust and is not
  part of `cargo test`. See [Fuzzing](../../fuzz/README.md).

To add a seed, add a `.bray` file to the corpus directory. No list or count changes. When fuzzing finds a failure,
minimize the input, fix the bug and keep the reproducer as a seed or as a focused regression test.

## Parser coverage

[The parser coverage fixture](../../crates/bray-parser/tests/fixtures/parser-coverage.md) maps grammar nonterminals to parser and executable test anchors. Update it with
changes to the grammar or those anchors. Check it with `cargo xtask readiness parser`, which also runs as part of
default readiness and reuses its parsed Rust corpus. Backticked function anchors resolve within the parser crate. Cargo
target roots and declared Rust modules establish source inclusion and logical owners, including literal `#[path]` module
names. Test anchors must identify actual `#[test]` functions, and ambiguous names need their module path. Parser
annotations such as dispatch, shared helpers, precedence and token sets accompany real function anchors. Missing
production functions and stale, ambiguous or helper-only test references fail with their coverage row and anchor.
