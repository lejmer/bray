## What we're building

We're building a compiler for a brand-new programming language. It's an opinionated language that blends ideas from Rust, Go, Mojo and Odin, but even more opinionated.

## The state of the repo

Bray is currently a greenfield project. Therefore, do not preserve backwards-compatibility unless explicitly requested. Always go for clean, coherent design changes instead of compatibility layers, migration shims, deprecated aliases, or legacy fallbacks.

Keep discovered gaps in the active PR when they are necessary to satisfy the issue contract or leave the changed design coherent. Cross-module work alone does not justify a split. Incidental improvements and hypothetical future needs do not expand the contract.

Follow-up issues are exceptional. Create one only for a verified problem with material impact that requires genuinely independent work and cannot reasonably be resolved in the active scope. Search for an active owner first and consolidate by outcome. Do not create issues for optional cleanup, speculative risks, extra test coverage, or every review observation. Mention minor residual limitations in the handoff when useful. A fail-fast failure leaves later checks unverified: never claim they passed, and block handoff only when the missing evidence is required for the changed behavior.

## Bugs

Finding a bug is not about blame. Until the first release, fix every bug you find, regardless of who introduced it. Fix a bug found during a pull request in that pull request, as a separate commit. Only a very major fix, on the order of thousands of lines, gets its own pull request. For that, reuse the bug's active owner issue or create one, and fix it right after the active pull request merges. That work takes priority over other issues. After the first release, track bugs separately unless the active work introduced them.

## Platform parity

Platform parity is an acceptance criterion of every issue. A change must work on every supported target, and behavior may differ only where the specification defines a target difference. Target-specific source, such as `@target` modules and per-platform standard-library or runtime files, must keep the same contract as its siblings for other targets. CI verifies Linux and Windows. Locally, run focused checks for the change and leave full suites to CI, as [Testing](docs/contributing/testing.md#local-and-ci-verification) describes. Name every target that the evidence does not cover in the handoff.

## Simplicity and scope

Implement the smallest coherent design that satisfies the current requirements and known near-term consumers. Do not add abstraction layers, wrapper types, request/context/result types, validation surfaces, or APIs based only on speculative future needs. Forward-looking APIs are appropriate when a planned consumer and its required contract are already understood. Every new type must enforce a current or planned invariant, establish meaningful identity or ownership, or provide behavior that cannot be expressed clearly by an existing type or direct function.

Do not treat existing code as permanent. When touching an area, delete or flatten redundant layers, forwarding APIs, duplicated representations, and speculative infrastructure when a simpler implementation preserves immutability, demand-driven evaluation, safe parallelism, determinism, efficiency, correctness, reliability, and structured diagnostics. Make these simplifications as part of the relevant work instead of creating standalone cleanup issues.

Keep reviews bounded by the issue contract. Fix correctness defects, architectural violations, and mandatory convention failures, but move unrelated improvements to later work instead of repeatedly expanding or rewriting the current change.

## Design documentation

Before editing anything under `docs/design/`, read and follow [docs/design/AGENTS.md](docs/design/AGENTS.md).

## Writing issues, pull requests, and documentation

Write issue and PR descriptions and comments, and documentation, so they stand on their own and remain useful long term. Do not include chat history, short-lived task or environment details, local filesystem paths, or temporary build and artifact locations. Use stable repository references and canonical issue or PR links when needed. Use brief, simple language. Issues, review comments and other comments follow the same prose rules that the checks apply to documentation.

For pull requests, follow the title and description format in [Work on Bray Issues](.agents/skills/work-on-bray-issues/SKILL.md#write-pull-requests).

Before you create, update or merge a pull request whose branch is based on another unmerged branch, read [Stack pull requests](.agents/skills/stack-pull-requests/SKILL.md).

## Repository approvals

Before requesting approval to push or write through repository-hosting tools, verify the exact destination, repository visibility and ownership, and authenticated account using read-only commands. Include those verified results in the approval request.

Reuse verified evidence during the task unless the destination or authentication changes. If trust is unresolved, gather the missing evidence before requesting approval.

## Compiler invariants and failures

Treat compiler crashes from violated internal invariants as bug catchers. Validate user source and external inputs at their owning boundaries, and report legitimate input and operational failures through typed errors and structured diagnostics. Once a compiler phase has established a contract, downstream code should rely on it. Represent guarantees by construction where practical, and use assertions or contextual `expect()`/`panic!()` calls for impossible states.

Do not add or preserve recoverable internal-validation errors, user diagnostics, repeated validation passes, or fallback behavior merely to avoid a compiler crash. Tests should exercise phase contracts and catch regressions. An invariant failure must expose the compiler bug with useful debugging context, even when user source triggers it. Assertion and panic messages are developer debugging context and do not require the user-facing message protocol. See [Errors and panics](docs/contributing/coding-conventions.md#errors-and-panics).

## Structured messages

User-facing text is rendered only through `bray-messages`. Compiler logic emits message IDs and typed arguments, as [Compiler diagnostics](docs/contributing/diagnostics.md#typed-text) describes.

Every failure path must preserve the most specific known cause through error and diagnostic conversions. When a useful diagnostic needs context that the successful path does not otherwise require, carry enough identity to retrieve it and perform that lookup only while constructing the failure. Put complex or repeated diagnostic-context lookup in a helper. Reserve broad categories such as `InfrastructureFailure` for failures that remain genuinely broad after the available context has been examined.

## Coding conventions

If the task involves writing code, read and follow [coding-conventions.md](docs/contributing/coding-conventions.md).

Optimize for the maintainability of the whole system, not just completion of the current task.
1. Understand the existing design before extending it. Examine how the requested behavior fits the surrounding system. Look for existing mechanisms that can express it and for design problems that would otherwise force more special cases.
2. Prefer changes that reduce the number of things we must understand. Consider representations, concepts, conversions, policies and execution paths, not only duplicated lines. Sharing helpers is useful, but does not justify unnecessary machinery.
3. Replace mechanisms completely within the chosen scope. When introducing a better representation or approach, identify what it replaces and remove the superseded machinery. Do not leave parallel implementations, forwarding layers or compatibility scaffolding without a demonstrated requirement.
4. Make code growth earn its place. New functionality may require more code. Explain what necessary capability the growth buys and why a simpler implementation is insufficient. Measure production code and tests separately. Moving code, compressing formatting, weakening behavior or deleting useful tests does not count as simplification.
5. Use implementation difficulties to reconsider the design. Unexpected layers, repeated conversions, accumulating exceptions or substantially greater scope are reasons to revisit the approach. Do not automatically solve each difficulty by adding another mechanism.
6. Keep the work bounded without protecting a poor design. Simplify the mechanisms involved in the task. Do not turn every task into a codebase-wide rewrite, but do not preserve an unnecessary mechanism merely because replacing it crosses files or modules.
7. Preserve the agreement across context changes. Keep a short task record with the behavioral requirements, baseline, design hypothesis, expected removals, growth constraints and reasons to reconsider. Re-read it after compaction. Do not silently revise these commitments to match the implementation. For cross-cutting semantic repairs, satisfy the [contract gate](.agents/skills/work-on-bray-issues/SKILL.md#close-the-contract-before-changing-it) from the active worktree before editing or validating.
8. Evaluate correctness and structural improvement separately. Passing tests, satisfying acceptance criteria and completing review are necessary. Also assess whether the resulting system has fewer unnecessary concepts and whether its remaining complexity is justified.

Review blank lines only for semantic paragraph structure: separate statements when their purpose changes, and keep statements together when they form one conceptual group. Mechanically decidable blank-line enforcement belongs to the automated style command rather than manual agent review.

## Refactoring modules

When splitting a module into a directory of child namespaces, keep the original module file as a thin root. It should contain only module declarations and reexports. Move implementation details into the submodules.

A directory that only organizes source files within the same logical namespace does not require an empty root file. Bray split contributions keep their explicit module declarations in each implementation file.

Apply the same rule at every level you touch. If a nested module is split into its own submodules, give that nested module the same thin-root shape.

## Crates

If the task involves writing code, read and follow [crates.md](docs/contributing/crates.md).

## Building

Bray uses Cargo as the build system.

Project-specific automation belongs in `xtask/`. Shell and PowerShell scripts in `scripts/` must stay thin wrappers around Cargo or `cargo xtask` commands.

Before building in a worktree, read and follow [docs/contributing/AGENTS.md](docs/contributing/AGENTS.md). It describes how worktrees share compiled crates.

Do not add a second build system, task runner, or command DSL unless explicitly requested. Prefer extending `xtask` over adding Makefiles, Justfiles, cargo-make tasks, Bazel files, or ad hoc scripts.

`cargo test` must continue to work. Additional test runners such as `cargo-nextest` may be used for faster local and CI runs, but they must not be the only way to run the test suite.

When a change touches Rust source, run `cargo xtask style` once, just before the final commit. Do not run it after each edit. It applies deterministic fixes and runs all structural checks described in [coding-conventions.md](docs/contributing/coding-conventions.md). It also formats Rust source with rustfmt and formats Bray source. Do not substitute the non-mutating `cargo xtask style check` in the agent workflow. CI also runs `cargo xtask style check --deny-warnings` on pull requests as a backstop, so a style warning fails CI as well as an error. A style failure in CI means this local step was skipped, and it costs a CI rerun.

A change must not add a style warning or a clippy finding, and must not grow a module that already has a size warning. A finding that already exists is not a reason to leave it.

Native toolchain workflows that spawn LLVM, archiver, linker, or produced-executable processes must run outside the Codex sandbox. On Windows, sandboxed child processes can report `permission denied` even when their temporary files are redirected beneath the workspace. Treat that as an execution-environment restriction, not a compiler defect, and do not add production workarounds for it.

> **Note:** If you do not change any code, you do not need to run tests, linting, or code checks.

## Writing Bray code

Always use the `Use Bray Language` skill.

When a change touches Bray source but no Rust source, run `cargo xtask format` once, just before the final commit. Do not run it after each edit.
