# Fuzzing

This directory owns Bray fuzz harnesses, corpora, minimized reproducers, and fuzz-tool configuration.

Fuzzing is separate from ordinary unit and integration tests. Normal compiler tests belong in crate test modules, `tests/`, or
focused fixtures. Fuzzing can produce large corpora, generated artifacts, and tool-specific state, so that material stays out of
the tracked corpus.

Fuzz targets should focus on compiler robustness:

- lexing,
- parsing,
- syntax recovery,
- lossless source reconstruction,
- diagnostic production,
- binder entry points.

Invalid fuzz input should produce diagnostics or recovery data, not compiler panics.

## Targets

- `lexer_parser`: loads the input bytes as a source file and runs the shared
  [lexer and parser robustness checks](../docs/contributing/testing.md#lexer-and-parser-robustness). Bytes that the source loader
  rejects as invalid UTF-8 never reach the lexer, so the target ignores them.

## Replay and exploration

The tracked corpus in `corpus/lexer_parser` holds small curated seeds. The ordinary `bray-parser` tests replay every seed through
the same checks on stable Rust, so the seeds run in CI without fuzzing tools. Each seed is a `.bray` file. Add or remove a file
to change what replays.

Randomized exploration is a bounded local run with cargo-fuzz. It needs nightly Rust because cargo-fuzz enables sanitizer
instrumentation with nightly-only compiler flags. Stable Rust only type-checks the targets:

```text
cargo check --manifest-path fuzz/Cargo.toml
```

From the repository root, run the target for a bounded time. Give a scratch directory first so new inputs go there and the
tracked corpus stays curated:

```text
cargo +nightly fuzz run lexer_parser target/fuzz-corpus/lexer_parser fuzz/corpus/lexer_parser -- -max_total_time=60
```

When a run finds a failure, minimize the input with `cargo +nightly fuzz tmin lexer_parser <artifact>`. Fix the bug, then keep the
minimized input as a `.bray` seed or as a focused regression test in the ordinary test suite.
