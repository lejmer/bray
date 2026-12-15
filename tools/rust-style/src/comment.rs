//! Prose rules for Rust comments.

use ra_ap_syntax::{AstNode, SyntaxKind, SyntaxToken, ast};

use super::diagnostic::{Diagnostic, Rule};
use super::prose::{ProseViolation, check_markdown_lines};
use super::source::text_size;

pub(super) fn check(file: &ast::SourceFile) -> Vec<Diagnostic> {
    let mut diagnostics = Vec::new();
    let mut group = CommentGroup::default();

    for token in file
        .syntax()
        .descendants_with_tokens()
        .filter_map(|element| element.into_token())
    {
        match token.kind() {
            SyntaxKind::COMMENT => group.add(&token, &mut diagnostics),
            SyntaxKind::WHITESPACE if token.text().matches('\n').count() <= 1 => {}
            _ => group.check(&mut diagnostics),
        }
    }

    group.check(&mut diagnostics);

    diagnostics
}

/// Consecutive line comments of one kind, which rustdoc reads as one Markdown text.
#[derive(Default)]
struct CommentGroup {
    prefix: &'static str,
    /// The source offset and text of each comment body.
    lines: Vec<(usize, String)>,
}

impl CommentGroup {
    fn add(&mut self, token: &SyntaxToken, diagnostics: &mut Vec<Diagnostic>) {
        let text = token.text();
        let start = usize::from(token.text_range().start());

        if let Some(prefix) = line_comment_prefix(text) {
            if prefix != self.prefix {
                self.check(diagnostics);
                self.prefix = prefix;
            }

            self.lines.push((start + prefix.len(), text[prefix.len()..].to_owned()));

            return;
        }

        self.check(diagnostics);

        let body = text.strip_prefix("/*").and_then(|body| body.strip_suffix("*/")).unwrap_or(text);
        let mut offset = start + 2;

        for line in body.split('\n') {
            self.lines.push((offset, line.to_owned()));
            offset += line.len() + 1;
        }

        self.check(diagnostics);
    }

    fn check(&mut self, diagnostics: &mut Vec<Diagnostic>) {
        let findings = check_markdown_lines(self.lines.iter().map(|(_, line)| line.as_str()));

        diagnostics.extend(findings.into_iter().map(|finding| {
            let offset = self.lines[finding.line].0 + finding.column;

            Diagnostic::new(rule(finding.violation), text_size(offset))
                .with_message(finding.violation.to_string())
                .with_help(finding.violation.help())
        }));

        self.lines.clear();
        self.prefix = "";
    }
}

/// Returns the prefix of a line comment. `////` starts an ordinary comment, not a doc comment.
fn line_comment_prefix(text: &str) -> Option<&'static str> {
    if text.starts_with("////") {
        Some("//")
    } else {
        ["///", "//!", "//"].into_iter().find(|prefix| text.starts_with(prefix))
    }
}

const fn rule(violation: ProseViolation) -> Rule {
    match violation {
        ProseViolation::Semicolon => Rule::ProseSemicolon,
        ProseViolation::EmDash => Rule::ProseEmDash,
        ProseViolation::Symbol(_) => Rule::ProseSymbol,
    }
}

#[cfg(test)]
mod tests {
    use ra_ap_syntax::{Edition, SourceFile};

    use super::check;
    use crate::diagnostic::Rule;

    fn findings(source: &str) -> Vec<(Rule, usize)> {
        let file = SourceFile::parse(source, Edition::Edition2024).tree();

        check(&file)
            .into_iter()
            .map(|diagnostic| (diagnostic.rule, usize::from(diagnostic.offset)))
            .collect()
    }

    #[test]
    fn comment_prose_reports_each_rule_at_its_source_offset() {
        let source = "/// Docs; more.\nfn first() {} // Trailing \u{2014} note.\n// Smile \u{1F600}.\n";

        assert_eq!(
            findings(source),
            [
                (Rule::ProseSemicolon, source.find(';').unwrap_or_default()),
                (Rule::ProseEmDash, source.find('\u{2014}').unwrap_or_default()),
                (Rule::ProseSymbol, source.find('\u{1F600}').unwrap_or_default()),
            ]
        );
    }

    #[test]
    fn backticked_code_in_comments_is_not_prose() {
        let source = "\
/// Call `run();` first.
///
/// ```
/// let value = 1;
/// ```
//! ```text
//! a; b
//! ```
/* Block `code;` only. */
fn first() {}
";

        assert!(findings(source).is_empty());
    }

    #[test]
    fn a_fence_belongs_to_one_comment_group() {
        let doc_fence_then_plain = "/// ```\nfn first() {}\n// a; b\n";

        assert_eq!(findings(doc_fence_then_plain).len(), 1);

        let separated_by_blank_line = "// ```\n\n// a; b\n";

        assert_eq!(findings(separated_by_blank_line).len(), 1);

        let four_slashes_are_ordinary = "/// ```\n//// a; b\n";

        assert_eq!(findings(four_slashes_are_ordinary).len(), 1);
    }
}
