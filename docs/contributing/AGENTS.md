# Contributor guidance for agents

These notes cover how agents work in many worktrees of the repository at once. The
[contributor guides](../../CONTRIBUTING.md) cover everything else.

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
