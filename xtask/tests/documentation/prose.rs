use rust_style::check_markdown_prose;

use crate::repository::{root, tracked_files};

/// Every edit to the language specification needs the BDFL's approval. Its prose stays outside the check until an
/// approved edit list removes its violations. Delete this exclusion then.
const SPECIFICATION_AWAITING_APPROVED_PROSE_EDITS: &str = "docs/language/";

#[test]
fn markdown_prose_uses_plain_characters() {
    let root = root();
    let mut failures = Vec::new();

    for path in tracked_files("*.md") {
        if path.starts_with(SPECIFICATION_AWAITING_APPROVED_PROSE_EDITS) {
            continue;
        }

        let text =
            std::fs::read_to_string(root.join(&path)).unwrap_or_else(|error| panic!("cannot read {path}: {error}"));

        for finding in check_markdown_prose(&text) {
            failures.push(format!(
                "{path}:{}:{}: {} ({})",
                finding.line + 1,
                finding.column + 1,
                finding.violation,
                finding.violation.help()
            ));
        }
    }

    assert!(failures.is_empty(), "Markdown prose violations:\n{}", failures.join("\n"));
}
