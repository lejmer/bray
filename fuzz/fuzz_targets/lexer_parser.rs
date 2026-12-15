#![no_main]

use bray_source::{SourceIdentity, SourceInput, SourceLoadError, SourceStore, SourceVersion};
use bray_testing::assert_lexer_parser_robustness;

libfuzzer_sys::fuzz_target!(|bytes: &[u8]| {
    let mut sources = SourceStore::new();
    let input = SourceInput::file_bytes(SourceIdentity::new(0), "fuzz-input.bray", SourceVersion::new(0), bytes);

    match sources.insert_input(input) {
        Ok(_) => assert_lexer_parser_robustness(&sources),
        // The source loader rejects these bytes before lexing, as it does for any source file.
        Err(SourceLoadError::InvalidUtf8(_)) => {}
        Err(error) => panic!("fuzz input must load or be rejected as invalid UTF-8: {error:?}"),
    }
});
