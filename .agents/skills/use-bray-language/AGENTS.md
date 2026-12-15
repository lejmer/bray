## Maintain the references of this skill

Keep each language reference concise, evidence-backed, and independently useful.

- Do not reproduce the specification. Summarize only what an agent must retrieve quickly to use the feature correctly.
- Give each feature reference a compact, exhaustive example set that covers every language form in its routed domain at least once. Prefer one cohesive scenario, but use independent fragments when source contexts or product modes are mutually exclusive.
- Treat lexical and syntax grammar indexes as compact routing summaries rather than feature references. They do not need exhaustive examples. Record only the non-obvious rules an agent may need before opening the linked prose specification or plain EBNF grammar.
- Show a form whose only use is rejected in a `bray` block whose first line is `// Rejected: <reason>`. The block must still parse and be formatted, and it never counts as an example of a valid form.
- Examples may assume stated imports and support declarations, and bodies may use `// ...` for irrelevant behavior. Every shown form must remain valid, and non-`unit` bodies should retain the required result exit.
- Compress bodies and explanation before omitting a language form. The example is the agent's syntax inventory, not merely a representative tutorial.
- Describe Bray through the forms it actually provides. Prefer a positive rule that names the correct construct or selection mechanism, and avoid naming hypothetical syntax solely to reject it.
- Make every example follow the repository's [Bray source style guide](https://github.com/lejmer/bray/blob/develop/docs/contributing/bray-style-guide.md) beyond what the formatter decides, such as naming and semantic paragraphs.
- Maximize semantic coverage per line, not brevity per line. Keep meaningful names, semantic paragraphs, and enough structure for a human to scan correctly.
- Open with one dense, task-relevant orientation sentence and close with a short `**Remember:**` line covering the decisive semantics and common traps. Use `Why` only when a feature has a non-obvious selection rationale.
- The documentation tests check that specification links are absolute, that each reference ends with its `**Remember:**` line, and that every example parses and is formatted. They also check that each syntax grammar form appears in the examples of the reference that `xtask/tests/documentation/fixtures/reference-coverage.md` assigns it to. Update that fixture when a reference gains, loses or moves an example it quotes.
- Verify every addition against authoritative repository sources. Update stale entries to describe the current language, not compatibility guidance or implementation history.
