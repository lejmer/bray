# Compiler diagnostics

Bray diagnostics are a locale-neutral protocol between compiler producers and user-facing tools. A producer reports a
`DiagnosticKind`, typed arguments, source relationships, and mechanically valid corrections. `bray-messages` owns the
text seen by users.

This protocol covers source diagnostics and legitimate external or operational failures. Impossible internal states
and violated compiler phase contracts must assert or panic with developer debugging context, rather than becoming
recoverable diagnostics. Assertion and panic messages are outside this user-facing text protocol. Follow
[Errors and panics](coding-conventions.md#errors-and-panics).

## Typed text

Names, identities, source spellings, and external reports in diagnostic arguments use three types. None of them has a
public constructor that takes a string. Each value comes from a typed origin:

- `DiagnosticName` holds a source name or project identity, such as a declaration, package, product, or target. Build
  it with `DiagnosticName::of` from a domain type that implements `DiagnosticNameSource`. That implementation is the
  only place that decides how the type is named, and the type's own construction rules decide what a valid name is
- `DiagnosticSnippet` holds an exact spelling. Build it with `DiagnosticSnippet::from_source` from a Bray source range,
  or with `DiagnosticSnippet::of` from a type that implements `DiagnosticSnippetSource`. Every name source is also a
  snippet source. Text from outside Bray source enters through a boundary type that only its boundary creates, such as
  `CommandLineText` from the argument parser or `ProjectDocumentText` from manifest decoding. Construction keeps at most
  80 characters in the bounded form, stops at a line break, and marks omitted text with `...`
- `DiagnosticForeignText` holds a report from an external tool, library, or the host. Build it with
  `DiagnosticForeignText::of` from an error type or a report type such as `BackendReport`. Renderers quote it as
  foreign output

Text a user wrote that did not resolve to a domain value is a snippet, never a name. `DiagnosticArg::spelling` attaches
such a snippet to a name-shaped argument. Compile-time assertions in `bray-diagnostics` reject `str`, `String`, and
their owning pointers as name, snippet, or foreign-text sources. Do not add a type that wraps arbitrary text only to
make it a source.

Messages embed only the bounded form of a snippet. Structured output such as JSON reads the complete spelling through
`DiagnosticSnippet::structured_output_source`. Renderers use `bounded_snippet` to bound text they assemble from typed
values.

The `bray-messages` renderer tests reject listed compiler implementation terms in the English messages. They also reject
a vague predicate such as `invalid` or `missing` in a primary message that renders no argument naming the affected
construct.

## Choose exact structure

Use the narrowest diagnostic kind that describes the failure the producer observed. Split catch-all kinds when the
producer can distinguish causes with different corrections. Keep domain values typed, including paths, types, syntax
kinds, target requirements, counts, revisions, and I/O categories.

A source diagnostic should identify its primary span and attach a primary label that explains the role of that span.
Labels annotate the current failure. A separate source location that explains an origin, prior declaration, conflict,
or requirement must use `DiagnosticRelatedLocation` so text, JSON, and LSP clients preserve the relationship.

The primary message states only what failed and why. Every recovery step, next action, and hint belongs in a typed
`DiagnosticNote`. A concrete source correction may additionally use `DiagnosticSuggestion`, but a suggestion does not
replace the explanatory note and action prose never belongs in the primary message.

Use `DiagnosticNote` when information beyond the primary message materially improves understanding, explains a
constraint, or tells the user what to do next. Do not add generic notes that merely restate the error. Reuse a note kind
only when its guidance is accurate for every diagnostic that emits it.

## Translations

`bray-messages` compiles the English messages into every tool. Translations come from a message catalog bundle, which
is a directory with a manifest and one catalog for each locale. An installed toolchain keeps its bundle in
`share/bray/messages`.

The manifest `bundle.json` lists the installed locales by canonical BCP 47 tag. English is built in, so a bundle cannot
list `en`:

```json
{"format": 1, "message_set": 1234567890, "locales": ["de", "pt-BR"]}
```

The catalog `messages-<tag>.json` translates every message. Each entry names one message by its key and lists its text
and arguments in display order:

```json
[
    {
        "message": "diagnostic.binding_unresolved_name",
        "english": ["could not resolve ", {"argument": "referenced_name"}],
        "text": [{"argument": "referenced_name"}, " konnte nicht aufgelöst werden"]
    }
]
```

A translation must not be empty. It must show each argument of the English message at least once and no other argument.
A locale request loads and validates every catalog in the bundle, so one incomplete translation makes the whole bundle
invalid. A directory without a manifest has no installed locales. The `english` field shows the translator the English
message and has no effect on the translation.

`message_set` identifies the messages that the bundle translates. The revision covers every message key and the
arguments of each message. It changes when you add, remove, or rename a message or change its arguments, and every
installed translation must then be updated. A change to English wording alone does not change it.

### Create or update a translation

```console
cargo xtask message-catalogs export <directory> [--locale <tag>]...
```

The command updates every translation in the bundle at `<directory>` and starts a new one for each `--locale` that the
bundle does not have. It creates the bundle if the directory has none. It never replaces the text of a translation:

- A new message gets an empty `text`. The bundle stays invalid until you translate it, so a translation can't be
  forgotten.
- A translation whose message has other arguments now keeps its text and counts as unfinished until you change it.
- A message that no longer exists is left out, and the command prints its translation. A renamed message counts as a
  new one, so copy the printed text to its new entry.

The command then prints how many messages of each language still need a translation. It also updates the `english`
fields, so the diff of a translation shows where the English wording changed.

### What stays in English

Translations cover diagnostics, including their labels, notes, and suggestions. Phrases that describe an argument,
progress, reports, command help, and the language server's own notifications are always English.

Tests that need a translation can install one with `write_translated_bundle` from the `test-support` feature of
`bray-messages`.

## Suggestions and edits

Use `DiagnosticSuggestion::try_edits` for corrections with source edits. Applicable suggestions require a nonempty
ordered set of non-overlapping edits. Edits with the same start position conflict. Use `Manual` for useful guidance
without edits.

Applicability describes confidence that applying the edit preserves intent:

- `MachineApplicable` means the correction is mechanically determined
- `MaybeApplicable` means the edit is plausible but user intent is not proven
- `Manual` provides guidance that tooling must not apply

Text and JSON output preserve every suggestion. The language server offers structurally valid applicable suggestions as
quick fixes and respects the diagnostic context and requested code-action kinds supplied by the client.

## Producer tests

Tests must exercise the real production or conversion boundary and call `assert_goal_state_diagnostic_kind` on the
produced bag with the exact expected `DiagnosticKind`. Every distinct kind emitted by a producer path needs its own
exact assertion. A table-driven test may pass the kind through the binding of a `for` loop over rows that name each
`DiagnosticKind`. A test that expects either success or one kind may instead call `assert_goal_state_diagnostic_outcome`
with `Some(kind)`, `condition.then_some(kind)`, or such a binding. The assertion checks the kind's exhaustive quality
contract, verifies that the primary message contains no recovery instruction, and renders every message component.
Missing arguments in the primary message, labels, notes, related locations, or suggestions fail the test. Generic
bag-wide assertions may supplement this check, but do not establish readiness coverage.

Add rendered text and JSON snapshots for representative user experiences. Add an LSP protocol test when a change affects
related information or safe code actions. Catalog-only diagnostics created directly with `Diagnostic::new` do not
establish producer coverage.

Run the diagnostic readiness audit after adding or changing a diagnostic kind:

```console
cargo xtask readiness diagnostics
```

The audit requires every registered kind to have quality-asserted executable producer coverage and requires the text,
JSON, and LSP surfaces to retain the structured information.

## Unused using declarations

Unused `using` declarations are valid language constructs. The compiler reports `BindingUnusedUsing` (6022) as a
warning when a validated declaration has no usage in the enabled contributions to its logical module. The diagnostic
points to the declaration and includes a removal hint. This warning is compiler behavior, rather than a language
validity rule.

Named references to the declared path or its descendants count as usage in expressions, signatures, types, contracts,
defaults, and exports. A `using` declaration's own target does not count. An internal member access also counts when
`using internal` acknowledges its scope, including field selection, construction, and destructuring through values
that do not spell the provider's namespace. An explicit import that activates a dependency's trait implementation
counts even without a named reference. Syntax or semantic errors suppress the warning because incomplete reference
data cannot establish that a dependency is unused.
