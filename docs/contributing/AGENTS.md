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
open verbatim paths. When a command line is too long for Windows, the wrapper calls `rustc` without `sccache`, which
can't start such a command. A worktree's first build of a given source state still compiles every crate that no other worktree
has compiled. Point `BRAY_LLVM_PREFIX` and `LLVM_SYS_231_PREFIX` at one prepared LLVM installation so that new worktrees
do not provision their own.

On Windows the runtime adapter's native build needs a checkout root of at most 90 characters. Its `blake3` dependency
assembles objects with `ml64`, which rejects object paths longer than 256 characters. The rest of the path is the
nested build layout `target\native\bray-runtime-adapter\object\cargo\<target>\release\build\blake3\<hash>\out\<hash>-<source>.o`.

### Edit-and-test loops

With this configuration, every crate you edit except `bray-compilation` rebuilds from scratch after each change. For an
edit-and-test loop, run Cargo with incremental compilation turned back on:

```text
CARGO_INCREMENTAL=1 SCCACHE_ALLOW_INCREMENTAL=1 cargo test --package bray-checker
```

`sccache` stops the build when `CARGO_INCREMENTAL` is set and `SCCACHE_ALLOW_INCREMENTAL` is not. With the value `1`
it still caches the parts of the build that are not incremental, such as registry crates. Leave both variables off for
one-off full builds, so that those still fill the shared cache.

Incremental caches grow large. When the loop is done, delete the worktree's `target/cargo/*/incremental` directories.

### Stuck builds

A build that shows no `rustc` and no test executable for minutes while an `sccache` client waits usually has a stuck
checkout server, not a Cargo lock. The server can accept a compile request and never answer it, even while it still
answers `sccache --show-stats`. Stop the server and rerun the build:

```text
SCCACHE_SERVER_PORT=<port> sccache --stop-server
```

A stuck server can return from `--stop-server` at once, print its stats and keep running with the request still hung.
Afterwards check whether a process still listens on the port. If one does, end that process, then rerun the build.

The wrapper derives the port from the checkout root, as `tools/worktree-cache/src/main.rs` shows, and passes it to
`sccache` as `SCCACHE_SERVER_PORT`. Checkout servers listen on ports 42000 to 49999. The default server on port 4226
serves registry crates. To find the port, list the TCP connections with `netstat -ano` on Windows or `ss -tnp` on
Linux. The waiting `sccache` client holds a connection to the server, and its remote port is the server's port.
`netstat -ano` and `ss -ltnp` show the process ID of the server that listens on that port.
