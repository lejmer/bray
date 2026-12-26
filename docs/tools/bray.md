# Bray command reference

The `bray` command selects workspace products and orchestrates the installed toolchain. See [Bray Tack
design](../design/bray-tack.md) for component responsibilities.

## Workspace boundary

`bray --workspace <directory>` loads exactly `<directory>/bray-workspace.json`. The default directory is `.`. Bray Tack
does not search parent directories, inspect ambient package locations, or resolve missing dependencies.

## Commands

- `bray init [directory]` creates a minimal workspace and root executable package without invoking any toolchain
process. `--package <identity>` supplies the package identity explicitly. Otherwise, Bray Tack uses the directory name
when it is a valid package identity.
- `bray check` requests diagnostics for selected manifest products. Required dependency interfaces are produced through
`brayc` and retained in owned operation storage until that command finishes. Check does not publish product build
outputs.
- `bray build` traverses selected products and their declared dependency products in dependency order, then emits only
the artifact categories selected by each manifest.
- `bray run` selects exactly one executable product and target, builds it, and runs the published executable with the
trailing arguments.
- `bray test` builds selected test products, discovers entries from their published test catalogs, and runs their native
test hosts. Bray Tack owns cross-product filtering, resource budgets, scheduling, cancellation, and report aggregation.
Each generated host owns entry invocation, per-test capture, timeout delivery, and cleanup completion through the shared
[testing protocol](../design/testing.md). `bray test --no-build` requires a verified retained generation for every
selected test product and runs those generations without invoking compilation, emission, or linking.
One run takes one target of each test product. If a product has several targets, select one with `--target`.
- `bray storage` reports managed build storage, including retained products, active operations, shared content, and
optional caches.
- `bray clean` removes selected managed state. `--dry-run` reports the same selection without removing files.
- `bray fmt` resolves the selected formatter configuration and routes explicit files, standard input (`-`), or the
sorted root-package source graph to `brayfmt`.
- `bray inspect project` renders the immutable graph. Other inspection kinds select exactly one manifest product and
delegate to existing compiler query inspection.
- `bray lsp` runs `bray-lsp` for the selected workspace and target and forwards the protocol streams without
interpreting framed messages. The server checks each product with the same inputs as `bray check`, including the
toolchain's standard library. It reloads the project when a manifest or a source file changes on disk. The
[VS Code extension](vscode-extension.md) starts it for you.
- `bray vendor install <name> <git-repository>` explicitly clones one repository beneath `vendor/<name>` with recursive
submodule acquisition disabled.

Package, product, and target filters use `--package`, `--product`, and `--target`. Target names are workspace-local
manifest names rather than host inference.

## Message language

`--locale <tag>` shows diagnostics in an installed language. The tag follows BCP 47, such as `de` or `pt-BR`. Repeat the
option to list several languages in order of preference. Bray Tack forwards the choice to the compiler, the formatter,
and the language server:

```text
bray check --locale pt-BR --locale es
```

For each tag in order, Bray Tack uses the most specific installed match, so `pt-BR` can select an installed `pt`.
Diagnostics are in English when no requested language is installed or no `--locale` is given. The host locale and
environment variables such as `LANG` have no effect. JSON output identifies diagnostics by structured data and is the
same in every language.

Translations come from `share/bray/messages` in the selected [toolchain](#toolchain-artifacts). A command stops with an
error when a locale is requested and any part of the installed translations is broken. `bray lsp` also uses the locale
that the editor sends, after the locales given with `--locale`. It shows a warning and continues in English when the
translations are broken.

`brayc`, `brayfmt`, and `bray-lsp` accept the same `--locale` option together with `--message-catalogs <directory>`,
which names the directory of translations.

## Build configurations

Build, run, and test commands use the debug configuration by default. `--release` selects the release configuration. The
selected configuration applies to every product built by that command and is forwarded explicitly to `brayc` rather than
inferred from the compiler executable or host environment.

Debug builds use inexpensive optimization, emit source line tables, preserve otherwise unused linked content, and
request any debug companion required by the target. On macOS, linked debug products keep their symbol names but have no
line tables yet. Release builds use the production optimization pipeline, omit debug
information, and permit dead-code and section removal. Release programs and shared libraries also omit symbol names that
linking no longer needs. Both configurations preserve Bray language semantics.

Published product artifacts use one invariant directory beneath `output_root`:

```text
<output_root>/<workspace-target>/<debug|release>/<package>/<target-prefix><product><target-suffix>
```

For example, the native Windows debug executable for package `hello_world` and product `application` is always
`build/native/debug/hello_world/application.exe`. Automation can derive this path from the target output naming contract
without reading manifests, scanning directories, or discovering a generation identity. All compiler-private generations,
manifests, caches, and staging state remain beneath `<output_root>/.bray/`. Configuration separation prevents build,
run, and test commands from reusing or replacing artifacts from another configuration. Check and semantic inspection
remain configuration-independent.

## Inspect generated code

`bray build --inspect <artifact>` also retains backend inspection files for each selected product. Repeat the option to
retain several kinds:

- `unoptimized-backend-ir` is the LLVM IR as translated from Bray, before the LLVM pipeline runs,
- `backend-ir` is the LLVM IR after the LLVM pipeline,
- `backend-bitcode`, `assembly` and `relocatable-object` are the other backend outputs of each unit.

Inspection files share the product directory. A product with one code generation unit gets one file per kind, such as
`application.unoptimized.ll` and `application.ll`. A product with several units adds the unit ordinal, such as
`application.0.ll` and `application.1.ll`. Files of different kinds with the same ordinal come from the same unit. When
the link performs link-time optimization, `backend-ir` shows each unit before cross-unit optimization. Requesting
inspection files does not change the produced objects or executables.
The finished build lists each retained kind and its directory. Builds without `--inspect` do not produce or print these
files.

## Build results

Structured build results report every complete stable artifact path directly. Progress JSON also includes the full
stable product path as one field, while retaining the filename and directory fields used by terminal presentation. Run
and test hold the product's shared publication lock for the lifetime of native execution so a concurrent build cannot
expose a mixed companion set.

## Build storage

Bray applies retention automatically without project configuration. Each output root retains the current and previous
distinct generation of a product. Publishing identical content again does not replace the previous distinct generation.
Other history and abandoned staging become eligible for cleanup after their readers and writers release ownership.

Each reusable test generation records a complete build identity covering exact source inputs and project configuration,
the compiler executable, toolchain, standard library, runtime, catalog protocol, and runner protocol. A no-build test
command recomputes that identity, selects the current matching generation, validates its host and catalog, and pins the
generation through host shutdown. Missing or mismatched evidence fails the command without starting a replacement build.

Product entries expire after 30 days without publication or a retained read. Expiration removes both their retained
generations and stable public outputs. Distinct target and profile output directories retain their own product entries.
Optional ThinLTO caches expire after seven days without use and have a combined default budget of 2 GiB per output root.
Budget pressure evicts the least recently used eligible caches first. Cache eviction changes compilation cost without
changing semantic results or artifact identities.

Cleanup is incremental and resumes after interruption. Active builds can temporarily exceed cache budgets.

`bray storage` and `bray clean` accept `--product <package/product>`, `--target <workspace-name-or-identity>`,
`--build-profile <profile>`, `--toolchain-revision <revision>`, and `--kind products|caches|intermediates`. Omitting
filters selects all managed state under the workspace output root, including entries no longer present in the workspace
graph. A workspace target name also selects its CPU and the caches that every CPU of the identity shares. An identity
selects all CPUs. Normal build profiles are `debug` and `release`. Semantic check intermediates are independent of build
profile and LLVM revision.

Reports use each retained generation's recorded target, CPU, profile, and toolchain. Cleaning the selected current
product removes its complete publication group, including older generations. Selecting only an older generation removes
that history while preserving current outputs. Intermediates include abandoned product staging and completed operation
directories. Dry runs report the full group that an actual clean would remove. Active ownership always prevents removal,
including explicit clean, and appears as active work with an unknown byte count because a writer may still be changing
the files.

Text and JSON reports distinguish current public outputs, retained rerun files, retained history, active work, reusable
caches, and reclaimable state. `bytes` is the sum of logical file lengths. `shared_bytes` counts content already
encountered through another hard link earlier in deterministic report order. Subtract `shared_bytes` from `bytes` before
summing unique file content. These totals omit fixed root coordination metadata and do not estimate filesystem
allocation, compression, or sparse-file savings.

Products, active generations, and cache users hold OS ownership locks. Process termination releases those locks without
relying on process IDs or elapsed time. Cleanup touches only indexed Bray-owned directories and recorded public artifact
paths, rejects links and unexpected file types, and reports the affected path and specific failure. Interrupted
publication restores the committed public artifact set before another reader or publisher proceeds.

## Formatter configuration

Formatting uses the formatter defaults when the workspace does not select a formatter configuration. The optional
`formatter_configuration` path in `bray-workspace.json` selects one workspace-relative configuration file, and `bray fmt
--config <path>` can explicitly override that selection for one invocation. Relative configuration paths are resolved
against the workspace directory rather than the process working directory.

One `bray fmt` invocation applies one resolved configuration consistently to every selected source input, including
standard input. Bray Tack does not search parent directories, infer configuration from a source file's physical
location, or silently fall back to defaults when an explicitly selected configuration is invalid.

See [formatter configuration](formatter.md) for the JSON fields, rule names, and defaults.

## Workflow progress

Text-mode build workflows present the selected package product and configuration first, followed by one stable line for
every package that performs compiler work. A package line carries its package identity, workspace-relative path,
completed and total compiler invocations, and elapsed time. Interactive terminals update those lines in place through
coordinated spinners and progress bars. Redirected output emits only the final package summaries and therefore contains
no terminal control sequences or repeated transient states.

The default presentation treats checking, code generation, artifact production, and linking as one package-level
`Compiling` operation. `--verbose` exposes the exact compiler action requested for each package without changing the
underlying work. All visible vocabulary is rendered through `bray-messages`, while color and animation are presentation
concerns owned by Bray Tack.

```text
Building hello_world/application [debug]
   ✓ Compiled std               toolchain/standard-library      1/1 units  128 ms
   ✓ Compiled hello_world       examples/hello_world            1/1 units   94 ms
   ✓ Finished application.exe   build/native/debug/hello_world  2/2 units  247 ms
```

JSON output carries the same workflow records as structured data rather than terminal-rendered strings. Package
completion order remains deterministic even when compiler work becomes more parallel internally.

## Project initialization

Initialization creates `bray-workspace.json`, `bray-package.json`, and `src/main.bray` beneath the selected directory.
The root package uses project path `.`, source root `src`, output root `build`, workspace target name `native`, and an
executable product named `application`. The target identity is the current supported native target.

Every generated file has deterministic UTF-8 bytes and follows the project manifest schema. The command rejects an
invalid package identity, an unsupported host target, a non-directory workspace root, and any existing generated-file
path. It never replaces source or manifest contents and does not invoke Git, acquire dependencies, compile source, or
build toolchain artifacts.

## Tool integration

Tool discovery first honors the explicit `BRAYC`, `BRAYFMT`, or `BRAY_LSP` environment override, then checks for a
sibling executable beside `bray`, and finally delegates to the host executable search path.

## Toolchain artifacts

Commands that request compiler queries select one immutable toolchain root. An explicit `--toolchain-root <directory>`
takes precedence over `BRAY_TOOLCHAIN_ROOT`. Otherwise, an installed `bray` beneath `<toolchain>/bin` selects
`<toolchain>`. A development executable outside a `bin` directory selects its containing directory, so development
workflows should normally supply the explicit option or environment variable.

The installed artifact layout is:

```text
<toolchain>/
├─ bin/
├─ lib/
│  └─ bray/
│     ├─ standard-library/
│     └─ runtime/
│        └─ <target>/
│           ├─ bray-runtime.brayrt
│           └─ <runtime archive>
└─ share/
   └─ bray/
      └─ messages/
```

The standard-library directory is the bundle root containing its normalized manifest and target-selected package
interfaces, implementation payloads, and native artifacts. Each runtime directory contains metadata and the archive
named by that metadata. The optional messages directory holds
[translated diagnostics](../contributing/diagnostics.md#translations). Release assembly and development xtasks must
publish this layout. Normal Bray Tack commands only consume it and never compile toolchain source.

The selected artifacts must match the requested target and runtime contracts. Missing or incompatible inputs fail the
command.

## Dependency acquisition

Check, build, run, test, inspection, formatting, and language tooling never invoke Git or any network operation. Only
the explicit `vendor install` command invokes Git. It installs exactly the named repository and does not:

- update manifests,
- acquire dependencies named by the installed package,
- initialize submodules,
- solve versions,
- consult a registry,
- search ambient package locations,
- or publish packages.

The user remains responsible for declaring the installed package directory and exact dependency edge in project-owned
manifests.

## Target selection

Bray Tack selects targets only by workspace-local manifest name and passes the declared exact target identity and
[CPU](project-manifests.md#workspace-manifest) to the compiler. It does not infer a target from the host or substitute
another manifest target. When `brayc` is run directly, `--cpu` selects the CPU.

A command requiring compiler target properties proceeds only when the toolchain provides the declared target capability.
Otherwise it reports that target capability as unavailable without changing the project graph or falling back to ambient
configuration.
