use std::fs;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};

use bray_diagnostics::DiagnosticKind;
use bray_parser::lex_source_unit;
use bray_source::{SourceIdentity, SourceInput, SourceStore, SourceVersion};
use bray_syntax::SyntaxKind;
use bray_testing::{
    assert_lexer_parser_robustness, assert_single_final_eof, assert_tokens_cover_source_text, panic_payload_text,
    test_source_snapshot, test_source_store,
};

/// Curated lexer and parser seeds, relative to the repository root. cargo-fuzz starts from the same directory.
const CURATED_SEED_DIRECTORY: &str = "fuzz/corpus/lexer_parser";

#[test]
fn conformance_sources_keep_lexer_parser_robustness() {
    assert_lexer_parser_robustness(&test_source_store(conformance_sources()));
}

#[test]
fn curated_fuzz_seeds_keep_lexer_parser_robustness() {
    let seeds = curated_seed_paths();

    assert!(!seeds.is_empty(), "{CURATED_SEED_DIRECTORY} must hold curated seeds");

    for seed in seeds {
        let bytes = fs::read(repository_root().join(&seed))
            .unwrap_or_else(|error| panic!("curated seed {} must be readable: {error}", seed.display()));

        let mut sources = SourceStore::new();

        // The source loader owns UTF-8 decoding. A seed it rejects never reaches the lexer, so it would test nothing.
        sources
            .insert_input(SourceInput::file_bytes(
                SourceIdentity::new(0),
                &seed,
                SourceVersion::new(0),
                bytes,
            ))
            .unwrap_or_else(|error| panic!("curated seed {} must load as source text: {error:?}", seed.display()));

        assert_lexer_parser_robustness(&sources);
    }
}

#[test]
fn token_coverage_rejects_a_corrupted_token_stream() {
    let snapshot = test_source_snapshot("let value = 1");
    let tokens = lex_source_unit(&snapshot).tokens().to_vec();

    let mut gap = tokens.clone();

    gap.remove(1);

    assert_rejected(
        || assert_tokens_cover_source_text(&snapshot, &gap),
        "token stream has a gap or overlap",
    );

    let truncated = &tokens[..tokens.len() - 2];

    assert_rejected(
        || assert_tokens_cover_source_text(&snapshot, truncated),
        "token stream must end at the end of",
    );
}

#[test]
fn final_eof_check_rejects_a_missing_or_repeated_eof() {
    let snapshot = test_source_snapshot("value");
    let tokens = lex_source_unit(&snapshot).tokens().to_vec();

    let (eof, without_eof) = tokens
        .split_last()
        .unwrap_or_else(|| panic!("lexing must produce an EOF token"));

    let repeated_eof = [tokens.as_slice(), std::slice::from_ref(eof)].concat();

    for corrupted in [&[][..], without_eof, &repeated_eof] {
        assert_rejected(|| assert_single_final_eof(&snapshot, corrupted), "must end in");
    }
}

#[test]
fn lexer_recognizes_byte_strings_and_reports_invalid_escapes() {
    for spelling in [r#"b"""#, r#"b"a\0\x00\xFFé\u{1F600}""#] {
        let snapshot = test_source_snapshot(spelling);
        let result = lex_source_unit(&snapshot);

        assert!(result.diagnostics().is_empty(), "{spelling}");

        assert_eq!(result.tokens()[0].kind(), SyntaxKind::ByteStringLiteralToken);

        assert_tokens_cover_source_text(&snapshot, result.tokens());
    }

    for (spelling, kind) in [
        (r#"b"\xG0""#, DiagnosticKind::LexicalUnknownEscape),
        (r#"b"\x0""#, DiagnosticKind::LexicalUnknownEscape),
        (r#"b"\u{D800}""#, DiagnosticKind::LexicalInvalidUnicodeEscape),
    ] {
        let snapshot = test_source_snapshot(spelling);
        let result = lex_source_unit(&snapshot);

        assert_eq!(result.tokens()[0].kind(), SyntaxKind::InvalidToken);

        assert!(result.diagnostics().iter().any(|diagnostic| diagnostic.kind() == kind));

        assert_tokens_cover_source_text(&snapshot, result.tokens());
    }
}

#[test]
fn character_literals_reject_surrogate_code_points() {
    let snapshot = test_source_snapshot(r"'\u{D800}'");
    let result = lex_source_unit(&snapshot);

    assert_eq!(result.tokens()[0].kind(), SyntaxKind::InvalidToken);

    assert!(
        result
            .diagnostics()
            .iter()
            .any(|diagnostic| { diagnostic.kind() == DiagnosticKind::LexicalInvalidUnicodeEscape })
    );
}

/// Selects every curated seed in stable path order. Anything other than a `.bray` file fails instead of being skipped.
fn curated_seed_paths() -> Vec<PathBuf> {
    let directory = repository_root().join(CURATED_SEED_DIRECTORY);

    let entries =
        fs::read_dir(&directory).unwrap_or_else(|error| panic!("{CURATED_SEED_DIRECTORY} must be readable: {error}"));

    let mut seeds = entries
        .map(|entry| {
            let entry = entry.unwrap_or_else(|error| panic!("{CURATED_SEED_DIRECTORY} must be listable: {error}"));
            let name = entry.file_name();

            let seed = PathBuf::from(format!(
                "{CURATED_SEED_DIRECTORY}/{}",
                name.to_str()
                    .unwrap_or_else(|| panic!("{CURATED_SEED_DIRECTORY} has a seed name that is not UTF-8: {name:?}"))
            ));

            let is_file = entry
                .file_type()
                .unwrap_or_else(|error| panic!("{} must have a file type: {error}", seed.display()))
                .is_file();

            assert!(
                is_file && seed.extension().is_some_and(|extension| extension == "bray"),
                "{} is not a curated seed, which must be a .bray file",
                seed.display()
            );

            seed
        })
        .collect::<Vec<_>>();

    seeds.sort();

    seeds
}

fn repository_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn assert_rejected(check: impl FnOnce(), expected_message: &str) {
    let payload = match catch_unwind(AssertUnwindSafe(check)) {
        Ok(()) => panic!("the corrupted input must fail the check"),
        Err(payload) => payload,
    };

    let message = panic_payload_text(payload.as_ref());

    assert!(message.contains(expected_message), "unexpected failure message: {message}");
}

fn conformance_sources() -> Vec<String> {
    let mut sources = base_sources().into_iter().map(str::to_owned).collect::<Vec<_>>();

    let fragments = generated_case_fragments();

    for (index, first) in fragments.iter().enumerate() {
        let second = fragments[(index * 5 + 3) % fragments.len()];
        let third = fragments[(index * 11 + 7) % fragments.len()];

        sources.push(format!("{first}{second}{third}"));
    }

    sources
}

fn base_sources() -> [&'static str; 16] {
    [
        "",
        " \t\n",
        "module main\nfunc main() {}\n",
        "/// docs\n/** block docs */\nfunc main",
        "/* outer /* inner */ end */ value",
        "let value = 1_000\n0b1010 0xCAFE 1.25i\n",
        r#"'a' '\'' '\n' '\u{1F600}' "text\n\u{41}" b"\xFFé""#,
        "$",
        "é aé",
        "_ _bad __ _1",
        "=== ->> +- :: ...",
        "1u8 0b102 0x 1e+",
        r#"""bad\q" "\u{}" "\u{110000}""#,
        r#"'' 'ab' '\u{110000}'"#,
        "\"unterminated",
        "value /* unterminated",
    ]
}

fn generated_case_fragments() -> [&'static str; 28] {
    [
        "func",
        " main",
        "()",
        " {}",
        "\n",
        "\r\n",
        "\r",
        " ",
        "\t",
        "// comment\n",
        "/// doc\r\n",
        "/* block */",
        "/** doc block */",
        "identifier",
        "_",
        "123",
        "0xFF",
        "1.25",
        "1i",
        "\"string\"",
        "\"bad\\q\"",
        "'x'",
        "'xy'",
        "$",
        "é",
        "===",
        "/* open",
        "a\u{feff}",
    ]
}
