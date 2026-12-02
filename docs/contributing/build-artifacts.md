# Build artifacts across checkouts

Run the shared [developer Cargo commands](xtask.md#build-tools-in-the-incremental-tooling-profile) from the root of the Bray checkout you intend to change. This retains the
workspace's common tool selection and dependency features. Focused Cargo package commands and retained task executables
also support member directories. Retained executables select the workspace containing the current directory, even when
the executable comes from a shared Cargo target directory.

## Choose artifact storage

Cargo keeps intermediate artifacts and compiled dependencies in each checkout's `target/cargo`. A checkout's first build
compiles its own dependencies. Returning to that checkout reuses them without cleaning or forcing a rebuild. Cargo's
download cache and an explicitly shared LLVM installation remain shared.

`CARGO_TARGET_DIR` and `--target-dir` select final artifact destinations, including the separate native ThinLTO target.
Shared destinations contain the most recently selected checkout's outputs. Serialize builds and consumption of those
outputs, or use separate final target directories for concurrent work. Do not share `CARGO_BUILD_BUILD_DIR` between
checkouts, because that disables intermediate isolation.

This separation prevents Cargo's relative-path and timestamp checks from reusing another checkout's source artifacts.
See [Cargo's build directory setting](https://doc.rust-lang.org/cargo/reference/config.html#buildbuild-dir) and the
[upstream source-identity issue](https://github.com/rust-lang/cargo/issues/12516).

## Share compilation between worktrees

Each new worktree otherwise compiles the whole workspace from scratch. `bray-worktree-cache` lets worktrees reuse each
other's compiled crates through [sccache](https://github.com/mozilla/sccache). `sccache` matches a compilation by its
absolute paths unless its server strips a base directory, and a server reads that directory once at startup. The wrapper
therefore runs one server per checkout, with the checkout root as its base directory and a port derived from that root.
All servers share one cache directory.

Install both tools once:

```text
cargo install sccache --locked
cargo install --path tools/worktree-cache --locked
```

Then enable the wrapper in a Cargo configuration file in the directory that holds your worktrees, so it applies to every
worktree there and not to the main checkout:

```toml
[build]
rustc-wrapper = "bray-worktree-cache"

[profile.dev]
incremental = false

[profile.dev.package.bray-compilation]
incremental = true

[profile.test]
incremental = false

[profile.test.package.bray-compilation]
incremental = true
```

`sccache` does not cache incremental compilation, so this configuration turns it off in worktrees. It cannot cache test
executables or proc-macros either. The `bray-compilation` test executable dominates a test build, so that crate keeps
incremental rebuilds. On MSVC the wrapper links proc-macros reproducibly, because their dependents hash the linked
library. On Windows it gives cacheable library builds a verbatim `\\?\` output directory, because `sccache` restores
cached outputs with calls that otherwise reject paths of 260 characters or more, and nested build directories such as
the runtime adapters' reach that length. Linked crate types keep plain paths, because the MSVC linker does not reliably
open verbatim paths. A worktree's first build of a given source state still compiles every crate that no other worktree has
compiled. Point `BRAY_LLVM_PREFIX` and `LLVM_SYS_231_PREFIX` at one prepared LLVM installation so that new worktrees do
not provision their own.

On Windows the runtime adapter's native build needs a checkout root of at most 90 characters. Its `blake3` dependency
assembles objects with `ml64`, which rejects object paths longer than 256 characters. The rest of the path is the
nested build layout `target\native\bray-runtime-adapter\object\cargo\<target>\release\build\blake3\<hash>\out\<hash>-<source>.o`.

## Build toolchain bundles

Use the focused guides for [LLVM provisioning](llvm.md), [runtime artifacts](runtime-artifacts.md), and [standard-library bundles](standard-library.md#build-a-bundle).
The runtime and standard-library guides include the installed paths expected beside the compiler tools that `cargo xtask` builds.

Long workflows print phase starts, completions, and repeated-work counts to standard error. Child compiler progress
remains visible while machine-readable command output stays on standard output.

Return to [repository tasks](xtask.md) to choose another workflow.
