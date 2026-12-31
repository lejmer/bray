# Repository tasks

Run repository automation from the root of the Bray checkout you intend to work on with `cargo xtask`. Provision LLVM
with `cargo llvm`, which works before compiler crates can build. These are contributor tools, separate from Bray Tack's
user-facing commands.

## Format and check a change

| Task                                               | Command                                       |
|----------------------------------------------------|-----------------------------------------------|
| Apply formatting fixes and structural style checks | `cargo xtask style`                           |
| Check style without changing files                 | `cargo xtask style check`                     |
| Format maintained Bray sources                     | `cargo xtask format`                          |
| Check Bray formatting without changing files       | `cargo xtask format check`                    |
| Run structural readiness audits                    | `cargo xtask readiness`                       |
| Exercise native products                           | `cargo xtask composition`                     |
| Install Bray from the checkout                     | `cargo xtask install`                         |
| Set up VS Code with the language server            | `cargo xtask editor vscode install`           |
| Build the VS Code extension                        | `cargo xtask editor vscode build`             |
| Package the VS Code extension                      | `cargo xtask editor vscode package`           |
| Measure how fast the language server answers       | `cargo xtask language-server benchmark`       |
| Check a pull request event against the PR rules    | `cargo xtask pull-request check <event.json>` |

Run the mutating `cargo xtask style` once before you commit a Rust change, not after each edit. Style runs rustfmt on
the root and `fuzz` workspaces, applies the structural fixes, regenerates the editor TextMate grammar and formats Bray
source. Bray formatting covers the standard library, its tests, examples, runtime sources, and fixtures. It also checks
their names and files against the [Bray source style guide](bray-style-guide.md). A covered source with syntax errors
fails formatting. See [coding conventions](coding-conventions.md) for the enforced rules and
[testing](testing.md) for choosing coverage. Default readiness audits exclude native execution.

## Tasks with and without the compiler

Repository tasks live in two packages. The `xtask` package runs `style`, `format`, `test`, `editor`, `install`, and
`language-server`. Of the compiler crates, it uses only the target model, the parser, declaration discovery and the
formatter. It does not depend on the checker, code generation, or LLVM bindings, so these tasks start in seconds after
an edit to those crates. `language-server` builds and starts `bray-lsp` as a separate program.

The `xtask-compiler` package runs every task that links the compiler, such as `readiness`, `runtime-artifact`,
`standard-library`, and `performance`. `cargo xtask` hands these tasks to the `xtask-compiler` executable, which Cargo
builds in the same profile first. Both packages are default workspace members, so every shared Cargo command resolves
the same dependency features and reuses the same compiled libraries.

## Build tools in the incremental tooling profile

`cargo xtask` builds its executables, and the compiler tools that tasks need, in Cargo's `tooling` profile. The profile
inherits release settings, keeps optimization level 3 and 16 codegen units, and enables incremental compilation. Release
builds are not incremental, so a release build recompiles every changed crate and its dependents from scratch. Keep the
profile's cache for the checkout rather than cleaning between commands. See [artifact storage](build-artifacts.md) for
checkout isolation and shared final outputs.

Run the compiler and the CLI from the same profile with these aliases:

```text
cargo brayc-incremental --help
cargo bray-incremental --help
```

The workspace defaults select `bray`, `brayc`, `xtask`, and `xtask-compiler` together. The named-binary aliases retain
that selection, so compiler, CLI, style, format, and runtime preparation commands share dependency features. Cargo
compiles only the requested binary and its dependencies when running an alias. Nested compiler builds use the same
workspace defaults. The focused `cargo llvm` bootstrap remains independent so it can provision LLVM before compiler
tools build. Use `cargo build --workspace` to build every workspace package, including other binaries such as `brayfmt`
and `bray-lsp`.

Run these shared tool commands from the checkout root. Cargo selects the enclosing package when invoked inside a
member directory, which changes the feature set. Explicit `-p` selections are still useful for focused crate work, but
can produce another dependency variant. Use `cargo test --workspace` to run every workspace package, or
`cargo test -p <crate>` for focused Rust tests. Test-only and native runtime component features intentionally remain
separate from the developer tool graph.

Keep packages, features, and profiles consistent when comparing build times. The shared workflow removes feature-set
changes between tool commands. Actual source edits still rebuild their affected crates and consumers.

The profile changes how the Rust tools are built. It does not change the optimization selected for Bray programs by a
task or by `brayc`. Run `cargo run --release --bin xtask -- <task>` when a task needs release tools. Tasks that need
compiler executables follow the [task profile](#compiler-tools-follow-the-task-profile).

Cargo places the compiler executable in `<target-dir>/tooling/brayc` (`brayc.exe` on Windows), where `<target-dir>`
defaults to the checkout's `target` directory. When invoking that compiler directly, select compatible standard-library
inputs with `--standard-library-root <bundle-root>` and native runtime inputs with `--runtime-artifact <metadata>`.
Building the compiler under a different Cargo profile does not copy [toolchain bundles](#build-required-artifacts) beside it.

### Build measurements

These measurements come from a 24-thread Windows machine. After one edit to `bray-checker`, building `xtask`,
`xtask-compiler`, `brayc`, and `bray` recompiled the same eight crates in both profiles. The build took 262 seconds in
`release` and 41 seconds in `tooling`.

The compiler from each profile then built the same bundles. A host standard-library build took about 35 seconds with
either compiler. A host runtime build took about 121 seconds with the `release` compiler and 129 seconds with the
`tooling` compiler. The `tooling` compiler is about 7% slower on that workload, which is much less than the rebuild time
it saves after a compiler edit.

## Install Bray from the checkout

```text
cargo xtask install [--root <directory>]
```

The command prepares LLVM, builds the tools, the runtime and the standard library, and installs them together. Run it
again after you pull changes, so that these parts always match.

| Installed files                                          | Place below the root        |
|----------------------------------------------------------|-----------------------------|
| `bray`, `brayc`, `brayfmt`, and `bray-lsp`               | `bin`                       |
| `LLVM-C.dll`, only on Windows                            | `bin`                       |
| The [runtime](runtime-artifacts.md) for the host         | `lib/bray/runtime`          |
| The [standard library](standard-library.md) for the host | `lib/bray/standard-library` |

The default root is the one that `cargo install` uses. That is `CARGO_INSTALL_ROOT`, `CARGO_HOME`, or `.cargo` in the
home directory. `rustup` puts the `bin` folder of that root on `PATH`. Add the folder yourself when you name another
root.

The installed compiler still runs the linker and other LLVM programs from the installation that it was built with, so
keep the checkout or the selected LLVM installation.

On Windows, close editors that use the installed Bray before you install it again. Windows can't replace a program that
is running.

The tools are built in the [profile of the task](#compiler-tools-follow-the-task-profile). Use
`cargo run --profile dist --bin xtask -- install` for a faster compiler that takes longer to build.

## Build the compiler for distribution

The `dist` profile builds the compiler as users get it. It inherits release settings, optimizes the whole program at
link time, uses one codegen unit and leaves out the code that unwinds a panic:

```text
cargo build --profile dist --bin brayc
```

On Linux x86-64, checking takes 8 to 24% less CPU time than with the `tooling` compiler, depending on the program, and
builds take 11 to 15% less. Every edit makes Cargo optimize the whole compiler again, which takes several minutes, so
use this profile to measure the compiler, not to develop it.

The language server contains a panic to one request, so it can't be built in `dist`. The `dist-server` profile has the
same settings, but unwinds a panic. To measure the language server as users get it, run
`cargo run --profile dist-server --bin xtask -- language-server benchmark`.

The `release` profile doesn't use these settings, because the runtime and platform archives that Bray programs link are
built in it too.

## Compiler tools follow the task profile

Tasks that run `brayc` or `bray`, such as `performance`, `composition`, native readiness, and native standard-library
tests, build them with the Cargo profile of the running `xtask-compiler` and run them from beside it. That executable
already links the compiler libraries, so the tools reuse that build instead of compiling the compiler a second time. In
the `dist` profile they share only the compiled crates. Cargo then optimizes each executable as a whole again, so
building the tools takes much longer than building `brayc` alone.

| Command                                   | Compiler tools        |
|-------------------------------------------|-----------------------|
| `cargo xtask`                             | `target/tooling`      |
| `cargo run --release --bin xtask --`      | `target/release`      |
| `cargo run --profile dist --bin xtask --` | `target/dist`         |
| `cargo run --profile ci --bin xtask --`   | `target/ci`           |

Set `BRAY_PREBUILT_COMPILER_TOOLS` when `brayc` and `bray` were already built beside the task executable in another
place, such as an earlier CI job. Tasks then use those tools without running Cargo, and fail if either is missing.

CI runs these tasks with the `ci` profile. That profile inherits the test profile, which turns off thin local LTO and
keeps debug assertions, so CI compiler timings are not release timings. The Rust profile of `brayc` does not change the
Bray code it emits, so executable sizes and the hello world size limit stay valid under any profile. Performance reports
record the compiler profile in their identity, and the gate refuses to compare reports with different profiles. Take a
performance baseline and its candidate with the same command.

## Build required artifacts

Provision [LLVM](llvm.md), then build the installed [runtime](runtime-artifacts.md) and
[standard-library bundles](standard-library.md#build-a-bundle) beside the compiler tools that `cargo xtask` builds:

```text
cargo llvm fetch
cargo xtask runtime-artifact build --output target/tooling/lib/bray/runtime
cargo xtask standard-library build --output target/tooling/lib/bray/standard-library
```

Read [artifact storage across checkouts](build-artifacts.md) before sharing Cargo output directories or running a
retained task executable from another checkout.

## Choose a specialized workflow

| I need to...                                                    | Guide                                                                     |
|-----------------------------------------------------------------|---------------------------------------------------------------------------|
| Run focused audits, native fixtures, or retained-product reruns | [Testing workflows](testing.md)                                           |
| Test or verify standard-library changes                         | [Standard-library checks](standard-library.md#run-focused-native-tests)   |
| Check runtime packaging and linking                             | [Runtime verification][runtime-checks]                                    |
| Update generated platform declarations or an SDK baseline       | [OS binding generation and probes](os-bindings.md)                        |
| Create or update a translation of the diagnostics               | [Translations](diagnostics.md#create-or-update-a-translation)             |
| Update Unicode character tables                                 | [Unicode table generation](standard-library.md#regenerate-unicode-tables) |
| Regenerate and validate compiler-known definitions              | [Compiler-known catalog](compiler-known-catalog.md)                       |
| Measure a change against a performance baseline                 | [Performance corpus](performance.md)                                      |
| Diagnose where compilation time goes                            | [Compiler profiling](profiling.md)                                        |

[runtime-checks]: runtime-artifacts.md#verify-packaging-and-native-linking

## Measure the language server

```text
cargo xtask language-server benchmark [--check] [--output <file.json>] [--samples <count>]
```

The benchmark builds `bray-lsp`, serves the standard library workspace and replays keystrokes in a small, a medium and
a large document. It edits only the text that the server holds in memory. It prints a table with the median and the
maximum of each measurement, and `--output` also writes them as JSON. The default is ten samples for each document.

With `--check` the command fails when the median time to the diagnostics of a document is above its limit. The limits
leave room for a slow machine, so a failure means that the compiler no longer reuses its results after an edit. CI runs
this check.

| Measurement     | Time from                                                                     | To                                               |
|-----------------|-------------------------------------------------------------------------------|--------------------------------------------------|
| Diagnostics     | A keystroke                                                                   | The diagnostics of the resulting text            |
| Completion      | A completion request right after a keystroke                                  | The list                                         |
| Semantic tokens | A request for a version of the document that the server has checked           | The tokens                                       |
| Repeated tokens | Another request for the same version                                          | The tokens                                       |
| Event-loop wait | The slowest of many messages between a keystroke and its diagnostics          | The answer                                       |

The server can answer the messages of the last row without any work, so they show how long it was too busy to read one.

The server and the benchmark share the machine, so close other programs that use it and compare only reports from the
same machine and profile. Run `cargo run --release --bin xtask -- language-server benchmark` to measure a release
build.

## Inspect a package interface

Render all sections as JSON, or select sections by the stable names in the unfiltered output:

```text
cargo xtask package-interface inspect <path>
cargo xtask package-interface inspect <path> --section <name> [--section <name>]...
```

Validate the complete interface and print its validated identity as JSON:

```text
cargo xtask package-interface validate <path>
```

## Compiler test tiers

The test runner lives in the `xtask` package, which does not depend on the checker, code generation, or LLVM bindings.
Build it alone with `cargo build -p xtask --bin xtask`. The `test compiler --profile <profile>` option selects the Cargo
profile used to prepare test binaries and defaults to `test`.

Run `cargo xtask test compiler` for the measured fast compiler suite. Select `--tier native`, `--tier proof`,
`--tier exhaustive`, or `--tier all` for broader coverage. Add `--shard index/count` for a deterministic portion of a
tier. Add `--packages compilation` or `--packages others` to build and run only the `bray-compilation` tests or only
the tests of the other compiler packages. See [Compiler test tiers](testing.md#compiler-test-tiers) for reference timing targets, portable work checks, configurable timeouts, reports,
and direct Cargo commands.

The lightweight Cargo integration target `documentation` checks language-specification presence. See
[Documentation tests](testing.md#documentation-tests).
