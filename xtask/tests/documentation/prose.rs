use prose_style::check_markdown_prose;

use crate::repository::{read, tracked_files};

#[test]
fn markdown_prose_uses_plain_characters() {
    let mut failures = Vec::new();

    for path in tracked_files("*.md") {
        for finding in check_markdown_prose(&read(&path)) {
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
