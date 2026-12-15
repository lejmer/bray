use bray_diagnostics::DiagnosticBag;
use bray_parser::{lex_source_unit, parse_compilation_unit, parse_source_unit};
use bray_source::{SourceSnapshot, SourceStore};
use bray_syntax::{SyntaxText, SyntaxToken};

use crate::{assert_single_final_eof, assert_tokens_cover_source_text};

/// Asserts the robustness invariants that lexing and parsing keep for any source text.
///
/// Lexing ends in exactly one EOF token, and the tokens cover each source without gaps. Source-unit parsing keeps every
/// lexer token and starts its diagnostics with the lexer diagnostics. Compilation-unit parsing holds one source unit
/// per source in source order, reconstructs the text and reports the source-unit diagnostics in order. Failure messages
/// name the source origin.
pub fn assert_lexer_parser_robustness(sources: &SourceStore) {
    let compilation = parse_compilation_unit(sources);
    let tree = compilation.syntax_tree();
    let tree_source_units = tree.root().source_units();

    assert_eq!(
        tree_source_units.len(),
        sources.len(),
        "compilation unit must hold one source unit per source"
    );

    assert_eq!(
        tree.full_text(),
        sources.iter().map(SourceSnapshot::text).collect::<String>(),
        "compilation unit must reconstruct its sources in order"
    );

    let mut source_unit_diagnostics = Vec::with_capacity(sources.len());

    for (snapshot, tree_source_unit) in sources.iter().zip(tree_source_units) {
        let origin = snapshot.origin();
        let lexed = lex_source_unit(snapshot);

        assert_single_final_eof(snapshot, lexed.tokens());
        assert_tokens_cover_source_text(snapshot, lexed.tokens());

        let parsed = parse_source_unit(snapshot);

        let parsed_tokens = parsed
            .source_unit()
            .tokens()
            .filter(SyntaxToken::is_present)
            .collect::<Vec<_>>();

        assert_eq!(
            parsed.source_id(),
            snapshot.source_id(),
            "source-unit result must keep the ID of {origin:?}"
        );

        assert_eq!(
            parsed_tokens,
            lexed.tokens(),
            "source-unit parsing must keep every lexer token of {origin:?}"
        );

        assert!(
            parsed
                .diagnostics()
                .iter()
                .take(lexed.diagnostics().len())
                .eq(lexed.diagnostics().iter()),
            "source-unit parsing must start with the lexer diagnostics of {origin:?}"
        );

        assert_eq!(
            parsed.source_unit().full_text(),
            snapshot.text(),
            "source-unit parsing must reconstruct {origin:?}"
        );

        assert_eq!(
            tree_source_unit.full_text(),
            snapshot.text(),
            "compilation-unit parsing must reconstruct {origin:?}"
        );

        source_unit_diagnostics.push(parsed.diagnostics().clone());
    }

    assert!(
        compilation
            .diagnostics()
            .iter()
            .eq(source_unit_diagnostics.iter().flat_map(DiagnosticBag::iter)),
        "compilation-unit parsing must report the source-unit diagnostics in source order"
    );
}
