//! Markdown code is not prose. Fenced code blocks and inline code spans may use any character. Rust comments follow the
//! same rule, because rustdoc reads them as Markdown, so code in a comment must be backticked.

use std::fmt;

/// A character that prose must not use.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ProseViolation {
    /// A semicolon outside code.
    Semicolon,
    /// An em dash.
    EmDash,
    /// An emoji or another symbol that a keyboard does not type, other than mathematical notation.
    Symbol(char),
}

impl ProseViolation {
    /// Returns how to fix the violation.
    pub const fn help(self) -> &'static str {
        match self {
            Self::Semicolon => "split the sentence, or join the clauses with a comma and a conjunction",
            Self::EmDash => "use a comma, a colon, parentheses or a new sentence",
            Self::Symbol(_) => "use plain keyboard characters, or put code in backticks",
        }
    }
}

impl fmt::Display for ProseViolation {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Semicolon => formatter.write_str("prose uses a semicolon"),
            Self::EmDash => formatter.write_str("prose uses an em dash"),
            Self::Symbol(symbol) => {
                write!(formatter, "prose uses the symbol {symbol:?} (U+{:04X})", u32::from(*symbol))
            }
        }
    }
}

/// A violation at a zero-based line and byte column of the checked text.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ProseFinding {
    pub line: usize,
    pub column: usize,
    pub violation: ProseViolation,
}

/// Checks the prose of a Markdown text. Line endings may be LF or CRLF.
pub fn check_markdown_prose(text: &str) -> Vec<ProseFinding> {
    check_markdown_lines(text.split('\n'))
}

/// The prose of a Markdown text and its inline code.
#[derive(Debug, Default, Eq, PartialEq)]
pub struct MarkdownProse {
    /// Each line with its code replaced by spaces. Fence lines, fenced lines and inline code spans become spaces of the
    /// same byte length, so prose keeps its byte columns.
    pub lines: Vec<String>,
    /// The zero-based line where each inline code span starts, and the span's code.
    pub inline_code: Vec<(usize, String)>,
}

/// Separates the prose of a Markdown text from its code. Line endings may be LF or CRLF.
pub fn markdown_prose(text: &str) -> MarkdownProse {
    markdown_prose_lines(text.split('\n'))
}

/// Checks Markdown given as lines, such as the bodies of consecutive Rust comments.
pub fn check_markdown_lines<'text>(lines: impl IntoIterator<Item = &'text str>) -> Vec<ProseFinding> {
    let mut findings = Vec::new();

    for (line, prose) in markdown_prose_lines(lines).lines.iter().enumerate() {
        for (column, character) in prose.char_indices() {
            if let Some(violation) = character_violation(character) {
                findings.push(ProseFinding { line, column, violation });
            }
        }
    }

    findings
}

fn markdown_prose_lines<'text>(lines: impl IntoIterator<Item = &'text str>) -> MarkdownProse {
    let mut prose = MarkdownProse::default();
    let mut fence: Option<(char, usize)> = None;
    let mut paragraph = Paragraph::default();

    for text in lines {
        let text = text.strip_suffix('\r').unwrap_or(text);
        let content = text.trim_start_matches([' ', '\t', '>']);

        if let Some((marker, length)) = fence {
            if fence_run(content).is_some_and(|(close, rest)| {
                close.starts_with(marker) && close.len() >= length && rest.trim().is_empty()
            }) {
                fence = None;
            }

            prose.lines.push(" ".repeat(text.len()));
        } else if let Some((open, _)) = fence_run(content) {
            paragraph.flush(&mut prose);
            fence = open.chars().next().map(|marker| (marker, open.len()));
            prose.lines.push(" ".repeat(text.len()));
        } else if content.trim().is_empty() {
            paragraph.flush(&mut prose);
            prose.lines.push(text.to_owned());
        } else {
            paragraph.push(prose.lines.len(), text);
            prose.lines.push(String::new());
        }
    }

    paragraph.flush(&mut prose);

    prose
}

/// Consecutive lines of Markdown text. A code span may continue onto later lines of its paragraph.
#[derive(Default)]
struct Paragraph {
    text: String,
    /// The output line and paragraph offset where each paragraph line starts.
    lines: Vec<(usize, usize)>,
}

impl Paragraph {
    fn push(&mut self, line: usize, text: &str) {
        if !self.text.is_empty() {
            self.text.push('\n');
        }

        self.lines.push((line, self.text.len()));
        self.text.push_str(text);
    }

    /// Writes each paragraph line to its output line with its code spans replaced by spaces, and records the spans.
    fn flush(&mut self, prose: &mut MarkdownProse) {
        let mut masked = String::with_capacity(self.text.len());
        let mut position = 0;

        while let Some(character) = self.text[position..].chars().next() {
            if character == '`' {
                let end = code_span_end(&self.text, position);
                let run = backtick_run(&self.text[position..]);

                if end > position + run {
                    let span = self.text[position + run..end - run].replace('\n', " ");
                    let index = self.lines.partition_point(|&(_, start)| start <= position) - 1;

                    prose.inline_code.push((self.lines[index].0, span.trim().to_owned()));
                }

                for code in self.text[position..end].chars() {
                    match code {
                        '\n' => masked.push('\n'),
                        _ => masked.extend(std::iter::repeat_n(' ', code.len_utf8())),
                    }
                }

                position = end;

                continue;
            }

            masked.push(character);
            position += character.len_utf8();
        }

        for (&(line, _), text) in self.lines.iter().zip(masked.split('\n')) {
            prose.lines[line] = text.to_owned();
        }

        self.text.clear();
        self.lines.clear();
    }
}

/// Returns the offset after the code span that starts at `start`. A backtick run without a closing run of the same
/// length is literal text, so the offset is the end of the run.
fn code_span_end(text: &str, start: usize) -> usize {
    let run = backtick_run(&text[start..]);
    let mut position = start + run;

    while let Some(found) = text[position..].find('`') {
        let candidate = position + found;
        let length = backtick_run(&text[candidate..]);

        if length == run {
            return candidate + length;
        }

        position = candidate + length;
    }

    start + run
}

fn backtick_run(text: &str) -> usize {
    text.len() - text.trim_start_matches('`').len()
}

/// Returns the fence run and the text after it when `content` opens or closes a code fence.
fn fence_run(content: &str) -> Option<(&str, &str)> {
    let marker = content.chars().next().filter(|marker| matches!(marker, '`' | '~'))?;
    let rest = content.trim_start_matches(marker);
    let run = &content[..content.len() - rest.len()];

    (run.len() >= 3 && !(marker == '`' && rest.contains('`'))).then_some((run, rest))
}

fn character_violation(character: char) -> Option<ProseViolation> {
    match character {
        ';' => Some(ProseViolation::Semicolon),
        '\u{2014}' => Some(ProseViolation::EmDash),
        _ if character.is_ascii() || character.is_alphabetic() || character.is_numeric() => None,
        _ if is_mathematical_notation(character) => None,
        _ => Some(ProseViolation::Symbol(character)),
    }
}

/// Mathematical operators and arrows, such as `×`, `≤` and `→`.
fn is_mathematical_notation(character: char) -> bool {
    matches!(
        character,
        '\u{AC}' | '\u{B1}' | '\u{D7}' | '\u{F7}' | '\u{2190}'..='\u{22FF}' | '\u{27C0}'..='\u{27FF}' | '\u{2900}'..='\u{2AFF}'
    )
}

#[cfg(test)]
mod tests {
    use super::{MarkdownProse, ProseFinding, ProseViolation, check_markdown_prose, markdown_prose};

    fn violations(text: &str) -> Vec<ProseViolation> {
        check_markdown_prose(text)
            .into_iter()
            .map(|finding| finding.violation)
            .collect()
    }

    #[test]
    fn semicolons_are_rejected_only_in_prose() {
        assert_eq!(violations("One clause; another clause.\n"), [ProseViolation::Semicolon]);

        assert!(violations("Write `let value = 1;` here.\n").is_empty());
        assert!(violations("A span ``with ` and ;`` stays code.\n").is_empty());
        assert!(violations("A span `that wraps\nonto; the next line` stays code.\n").is_empty());
        assert!(violations("```bray\nlet value = 1;\n```\n").is_empty());
        assert!(violations("~~~~\n```\nlet value = 1;\n~~~~\n").is_empty());
        assert!(violations("> ```rust\n> let value = 1;\n> ```\n").is_empty());
    }

    #[test]
    fn unmatched_backticks_and_closed_fences_return_to_prose() {
        assert_eq!(violations("A lone ` backtick; then prose.\n"), [ProseViolation::Semicolon]);

        assert_eq!(
            violations("A span `does not\n\ncross; paragraphs`.\n"),
            [ProseViolation::Semicolon]
        );

        assert_eq!(violations("```\ncode;\n```\nprose;\n"), [ProseViolation::Semicolon]);
    }

    #[test]
    fn em_dashes_are_rejected() {
        assert_eq!(violations("A pause \u{2014} then more.\n"), [ProseViolation::EmDash]);
    }

    #[test]
    fn symbols_are_rejected_except_mathematical_notation() {
        for symbol in [
            '\u{1F600}',
            '\u{2713}',
            '\u{201C}',
            '\u{2019}',
            '\u{2013}',
            '\u{2026}',
            '\u{A0}',
        ] {
            assert_eq!(violations(&format!("Text {symbol} here.\n")), [ProseViolation::Symbol(symbol)]);
        }

        assert!(violations("Na\u{EF}ve caf\u{E9}, \u{3BB} calculus, x\u{B2}.\n").is_empty());
        assert!(violations("2 \u{D7} 3 \u{2264} 7 and 5 \u{2192} 6, \u{2200}x \u{2208} S.\n").is_empty());
        assert!(violations("Code may use `\u{1F600}` freely.\n").is_empty());
    }

    #[test]
    fn prose_keeps_byte_columns_and_blanks_code() {
        let text = "Use `\u{E9};\nwraps` then ; here.\r\n```\r\nfence\r\n```\r\n";

        assert_eq!(
            markdown_prose(text),
            MarkdownProse {
                lines: ["Use     ", "       then ; here.", "   ", "     ", "   ", ""]
                    .map(str::to_owned)
                    .to_vec(),
                inline_code: vec![(0, "\u{E9}; wraps".to_owned())],
            }
        );
    }

    #[test]
    fn findings_report_zero_based_lines_and_byte_columns_in_crlf_text() {
        let findings = check_markdown_prose("```\r\ncode;\r\n```\r\nFirst line.\r\nSecond \u{E9}; line\r\n");

        assert_eq!(
            findings,
            [ProseFinding {
                line: 4,
                column: 9,
                violation: ProseViolation::Semicolon,
            }]
        );
    }
}
