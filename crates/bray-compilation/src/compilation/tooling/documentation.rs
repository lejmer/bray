use bray_source::{SourceId, TextSize};
use bray_syntax::{SourceSyntaxNode, SyntaxKind, SyntaxWalkControl, SyntaxWalkEvent, walk_syntax_node};

use crate::compilation::state::Compilation;

impl Compilation {
    /// Returns the documentation comments of the declaration whose syntax starts at `start`.
    ///
    /// The documentation comments directly before a declaration, separated from it only by whitespace and ordinary
    /// comments, document it. Their text comes without the comment delimiters, one line per source line.
    pub fn declaration_documentation(&self, source_id: SourceId, start: TextSize) -> Option<String> {
        let syntax = self.source_unit_syntax(source_id)?;
        let source_unit = syntax.source_unit();
        let text = source_unit.source().text();
        let mut first = None;

        walk_syntax_node(source_unit, |event| match event {
            SyntaxWalkEvent::EnterNode(node) if node.full_range().end() <= start => SyntaxWalkControl::SkipChildren,
            SyntaxWalkEvent::Token(token) if token.range().start() >= start && !token.is_missing() => {
                first = Some(token.to_token());

                SyntaxWalkControl::Stop
            }
            _ => SyntaxWalkControl::Continue,
        });

        let lines = first?
            .leading_trivia()
            .iter()
            .filter_map(|trivia| {
                let comment = trivia.range().slice_str(text).expect("trivia lies within its source text");

                match trivia.kind() {
                    SyntaxKind::DocumentationLineCommentTrivia => Some(vec![comment_line(&comment[3..])]),
                    SyntaxKind::DocumentationBlockCommentTrivia => Some(block_lines(&comment[3..comment.len() - 2])),
                    _ => None,
                }
            })
            .flatten()
            .collect::<Vec<_>>();

        (!lines.is_empty()).then(|| lines.join("\n"))
    }
}

/// Removes the single space that usually follows a comment delimiter.
fn comment_line(line: &str) -> String {
    line.strip_prefix(' ').unwrap_or(line).trim_end().to_owned()
}

/// Returns the lines of a block documentation comment body, without the `*` that may begin each line.
fn block_lines(body: &str) -> Vec<String> {
    let lines = body
        .lines()
        .map(|line| {
            let line = line.trim_start();

            comment_line(line.strip_prefix('*').unwrap_or(line))
        })
        .collect::<Vec<_>>();

    let first = lines.iter().position(|line| !line.is_empty()).unwrap_or(lines.len());
    let last = lines.iter().rposition(|line| !line.is_empty()).map_or(first, |last| last + 1);

    lines[first..last].to_vec()
}
