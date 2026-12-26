# Build and verify runtime artifacts

Build a runtime bundle when preparing a toolchain installation or changing runtime packaging. Provision [LLVM](llvm.md)
first, and follow the [artifact storage rules](build-artifacts.md) when sharing build outputs.

## Build a bundle

```text
cargo xtask runtime-artifact build --output <directory> [--target <triple>] [--inspect <artifact>]...
```

The target defaults to the compiler host. The command creates a target-specific directory beneath the output root and
transactionally replaces an existing catalog for that target. To install the host runtime beside the compiler tools that
`cargo xtask` builds, run:

```text
cargo xtask runtime-artifact build --output target/tooling/lib/bray/runtime
```

The bundle records its source, dependency, compiler, target, and packaging inputs. Repeated builds authenticate
the metadata and every component archive, then reuse a current runtime without rebuilding it.

## Inspect generated runtime code

`--inspect <artifact>` retains backend inspection files for every code generation unit of the Bray runtime products. It
accepts the artifacts that `bray build --inspect` accepts and can be repeated. An inspected build always rebuilds the
runtime, because the files come from code generation. Each product keeps its files in the release product directory of
the runtime workspace, such as `runtime/build/x86-64-linux/release/bray_runtime_bootstrap`. That is the directory that
`bray build --release` uses for the product, and the files are named as in a
[project build](../tools/bray.md#inspect-generated-code).
For example, this keeps the IR of the bootstrap before and after the LLVM pipeline:

```text
cargo xtask runtime-artifact build --output target/tooling/lib/bray/runtime --inspect unoptimized-backend-ir --inspect backend-ir
```

`smoke-test` accepts the same option after `--output`.

## Verify packaging and native linking

```text
cargo xtask runtime-artifact smoke-test
```

This builds the host runtime, checks deterministic partitioning and exact component symbol boundaries, and exercises
the runtime entries and ordinary emitted products. Synchronous executable cases cover direct entry, output, panic, returned
errors, product and thread statics, numeric arithmetic at all four IEEE widths, and cleanup with allocation denied through process shutdown. Development and release
cases exercise source and native standard-library reuse.

Asynchronous executable cases cover the main lane, workers, cleanup that waits, a panicked and a cancelled entry, and a
foreign call back into Bray. Three programs also run once for each of their allocations and refuse that allocation, and
once more for each to refuse all later ones too. They cover the entry and its tasks, the records that hold panic reports,
and thread-local statics on every kind of thread. Every run must report the failure, end with exit status 1 and release
everything that it had acquired.

The synchronous product audit checks the ordinary emitter's selected runtime units and their inclusion reasons against
authenticated native units from the Bray implementation artifacts, then checks the actual linker map. An opaque
archive fails even when its member and symbol names look like Bray units. Hosted products have a `.runtime-units`
selection receipt and maps have a `.runtime-members` receipt listing retained Bray units. Product build time, process
launch time and executable bytes are observations. The direct product must remain smaller than the hosted synchronous control.

The release build of the `examples/hello_world` source may be at most 5% larger than its Rust peer from the
[performance corpus](performance.md#run-in-ci). The smoke test builds that peer with the pinned `rustc`, prints both
sizes and fails when the Bray executable exceeds the bound. CI runs this check on every pull request.

### Test threaded code

The smoke test builds every Bray program in `xtask/fixtures/runtime-products/` in development and release modes and runs
it. To add a program, put its source into one of the two directories there. A program in `synchronous` must not need the
part of the runtime that runs tasks. Put every other one into `execution`. A program must exit with 0 and write nothing,
unless a file with the same name and the extension `json` says otherwise:

```json
{
    "exit": 1,
    "stdout": "static cleanup\n",
    "stderr": ["cleanup failed: error ..."]
}
```

Each entry of `stderr` is one line. An entry that ends in `...` only says how the line starts. A program that names one
of the C libraries of the smoke test in a `@link` directive gets that library.

The smoke test also runs a Bray program whose threads take turns. A controller lets one thread run at a time and can
switch to another one before every atomic operation and wait. A seed decides every switch, so a program gives the same
result for a seed every time. The program, the standard library and the runtime all run under the controller.

The test runs 200 seeds and reports the first one that fails. Set `BRAY_THREAD_SEED` to that number to repeat the run
with the retained executable. Add cases to `xtask/fixtures/native-execution/thread-schedules.bray` instead of writing
tests that depend on timing. The controller does not simulate memory reordering.

### Test the runtime in Bray

The last step of the smoke test runs the tests in `runtime/bootstrap/tests`. They are an ordinary Bray test product that
reaches the internals of the bootstrap package, such as the scheduler. To run only those tests, use the toolchain that
`cargo xtask composition` [assembles](testing.md#native-composition-tests):

```text
target/tooling/bray --workspace runtime --toolchain-root target/composition/toolchain test --package bray_runtime_bootstrap --product tests --target x86-64-linux
```

The test host has no test product of its own, because every test product already contains it. The
[outcome tests](standard-library.md) of the standard library check it from outside. They compare the reported outcomes
and captured output, and send damaged messages to a test process.

## Understand component packaging

The catalog separates the bootstrap, the observation support and the test host. All three are written in Bray, and only
test products select the test host. Ordinary synchronous products select Bray host, entry, reporting and cleanup
units through normal native demand resolution. Common host shutdown releases report and host storage. Products with
execution demand, including nonempty test hosts, explicitly retire their selected execution services before common
host shutdown.

Generic cancellation observation and cleanup shielding use the scoped entry provider. An ordinary synchronous entry has
no selected execution provider. Async and test providers retain and restore their control callbacks with the existing
exact-thread entry scope. Selected-precision real and complex arithmetic uses the Bray numeric runtime
implementation and shares the synchronous provenance audit. Native thread operations that retain task-event or
atomic-wait services also retain their execution requirements. An ordinary synchronous entry does not remove reachable
service demand.

Native archives with a complete export inventory are selected lazily by the common native resolver. Unknown opaque
inputs, including compiler archives containing unsupported bitcode, retain their conservative mandatory behavior.
Precise strong definitions take precedence over redundant archives. Weak definitions remain exact when representable,
while an archive can still supply a stronger definition. LLVM spin-loop intrinsics preserve precise summaries on the
six supported targets without relaxing the treatment of arbitrary inline assembly or unknown linker directives.

On Linux and Windows, a link reads the selected runtime objects from one archive that Bray packs for that link, because
linkers read many small files slowly. The members keep the file names of the runtime artifact, so a linker map still
identifies each unit. Apple linkers read the separate object files.

Metadata assigns every runtime role and capability to exactly one component per product category, records exact
component dependencies, and names any platform-service roles explicitly overridden by a selected component. When
investigating unexpected runtime size, inspect the [selected runtime artifacts in compiler
profiles](profiling.md#selected-runtime-artifacts).

Return to [repository tasks](xtask.md) to choose another workflow.
