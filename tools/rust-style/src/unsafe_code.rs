//! Keeps unsafe code inside the crates that border native code.

use std::path::Path;

use ra_ap_syntax::{AstNode, NodeOrToken, SyntaxKind, ast};

use super::diagnostic::{Diagnostic, Rule};
use super::policy::is_within;

/// Reports every `unsafe` in a file outside `directories`, including unsafe attributes. The `unsafe_code` lint already
/// requires a reason for each use inside them.
pub(super) fn check(path: &Path, file: &ast::SourceFile, directories: &[&str]) -> Vec<Diagnostic> {
    if is_within(path, directories) {
        return Vec::new();
    }

    file.syntax()
        .descendants_with_tokens()
        .filter_map(NodeOrToken::into_token)
        .filter(|token| token.kind() == SyntaxKind::UNSAFE_KW)
        .map(|token| {
            Diagnostic::new(Rule::UnsafeOutsideNativeCrate, token.text_range().start())
                .with_help("use a safe interface of a crate that borders native code")
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use ra_ap_syntax::{Edition, SourceFile};

    use super::check;

    fn count(path: &str, source: &str) -> usize {
        let file = SourceFile::parse(source, Edition::Edition2024).tree();

        check(Path::new(path), &file, &["crates/native"]).len()
    }

    #[test]
    fn unsafe_code_is_rejected_outside_native_crates() {
        for source in [
            "fn read() { unsafe { load() } }",
            "unsafe fn read() {}",
            "unsafe impl Send for Handle {}",
            "unsafe extern \"C\" { fn load(); }",
            "#[unsafe(no_mangle)]\nfn read() {}",
        ] {
            assert_eq!(count("crates/other/src/lib.rs", source), 1, "{source}");
            assert_eq!(count("crates/native-tools/src/lib.rs", source), 1, "{source}");
            assert_eq!(count("crates/native/src/lib.rs", source), 0, "{source}");
        }
    }

    #[test]
    fn the_word_in_comments_strings_and_lints_is_accepted() {
        let source = "// unsafe\n#![deny(unsafe_code)]\nconst NAME: &str = \"unsafe\";\n";

        assert_eq!(count("crates/other/src/lib.rs", source), 0);
    }
}
