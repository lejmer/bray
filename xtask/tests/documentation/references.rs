use bray_formatter::{FormatTextError, FormatterConfiguration, format_text};
use prose_style::markdown_prose;

use crate::link::{is_external, link_targets, resolve};
use crate::repository::{read, tracked_files};

const REFERENCES: &str = ".agents/skills/use-bray-language/references";

/// Installed copies of the skill live outside this repository, so specification links name the published pages.
const SPECIFICATION_URL: &str = "https://github.com/lejmer/bray/blob/develop/docs/language/";

/// An example that uses syntax the specification defines but the parser does not accept yet.
struct AwaitingParserSupport {
    reference: &'static str,
    /// Text that identifies the example's code block.
    example: &'static str,
    syntax: &'static str,
}

/// Remove an entry when the parser accepts its example. BRA-788 tracks the missing parser support, except for trait
/// refinements, which BRA-797 adds.
const AWAITING_PARSER_SUPPORT: [AwaitingParserSupport; 4] = [
    AwaitingParserSupport {
        reference: "lifecycle.md",
        example: "with (view, version): (&StoreView, Version) = store",
        syntax: "a type annotation on a `with` expression pattern",
    },
    AwaitingParserSupport {
        reference: "patterns.md",
        example: "for Point { x, y } in shared_points",
        syntax: "a product pattern in a `for` expression",
    },
    AwaitingParserSupport {
        reference: "types.md",
        example: "cursor: Sequence<u8>.Cursor",
        syntax: "an inherent type-valued member after generic arguments",
    },
    AwaitingParserSupport {
        reference: "types.md",
        example: "trait PureShape = Shape",
        syntax: "a trait refinement declaration",
    },
];

#[test]
fn reference_examples_parse_and_are_formatted() {
    let configuration = FormatterConfiguration::default();
    let mut matched_pending = [false; AWAITING_PARSER_SUPPORT.len()];
    let mut failures = Vec::new();

    for reference in references() {
        let name = reference.rsplit('/').next().expect("a reference path has a file name");

        for example in bray_examples(&read(&reference)) {
            let pending = AWAITING_PARSER_SUPPORT
                .iter()
                .position(|pending| pending.reference == name && example.code.contains(pending.example));

            let source = source_unit(&example.code);
            let result = format_text(&source, &configuration);

            match (pending, result) {
                (Some(index), Err(_)) => matched_pending[index] = true,
                (Some(index), Ok(_)) => failures.push(format!(
                    "{reference}:{}: the parser now accepts {}, so remove its entry from AWAITING_PARSER_SUPPORT",
                    example.line, AWAITING_PARSER_SUPPORT[index].syntax
                )),
                (None, Err(error)) => {
                    failures.push(format!(
                        "{reference}:{}: the example does not parse: {}",
                        example.line,
                        first_error(&source, error)
                    ));
                }
                (None, Ok(formatted)) if formatted.text() != source => failures.push(format!(
                    "{reference}:{}: the example is not formatted. The formatter writes:\n{}",
                    example.line,
                    formatted.text().strip_prefix(EXAMPLE_MODULE).unwrap_or(formatted.text())
                )),
                (None, Ok(_)) => {}
            }
        }
    }

    for (pending, matched) in AWAITING_PARSER_SUPPORT.iter().zip(matched_pending) {
        if !matched {
            failures.push(format!(
                "{REFERENCES}/{}: no example contains `{}` and fails to parse, so remove its entry from AWAITING_PARSER_SUPPORT",
                pending.reference, pending.example
            ));
        }
    }

    assert!(failures.is_empty(), "use-bray-language examples:\n{}", failures.join("\n\n"));
}

#[test]
fn reference_specification_links_are_absolute() {
    let mut failures = Vec::new();

    for reference in references() {
        for (line, text) in markdown_prose(&read(&reference)).lines.iter().enumerate() {
            for target in link_targets(text) {
                if let Some(problem) = specification_link_problem(&reference, target) {
                    failures.push(format!("{reference}:{}: {problem}", line + 1));
                }
            }
        }
    }

    assert!(
        failures.is_empty(),
        "use-bray-language specification links:\n{}",
        failures.join("\n")
    );
}

#[test]
fn references_end_with_a_remember_line() {
    let failures = references()
        .into_iter()
        .filter(|reference| {
            !read(reference)
                .lines()
                .rev()
                .find(|line| !line.trim().is_empty())
                .is_some_and(|line| line.starts_with("**Remember:** "))
        })
        .collect::<Vec<_>>();

    assert!(
        failures.is_empty(),
        "these references must end with a `**Remember:**` line:\n{}",
        failures.join("\n")
    );
}

/// Names the first syntax error and the source line where it starts.
fn first_error(source: &str, error: FormatTextError) -> String {
    let FormatTextError::SyntaxErrors(errors) = error else {
        return format!("{error:?}");
    };

    let (_, diagnostics) = errors.into_parts();

    let first = diagnostics.iter().next().expect("a syntax error has a diagnostic");

    let line = first
        .primary_span()
        .and_then(|span| span.range().to_usize_range())
        .map(|range| {
            source[..range.start].lines().last().unwrap_or_default().to_owned()
                + source[range.start..].lines().next().unwrap_or_default()
        })
        .unwrap_or_default();

    format!("{:?} in `{}`", first.kind(), line.trim())
}

pub(crate) fn references() -> Vec<String> {
    tracked_files(&format!("{REFERENCES}/*.md"))
}

/// A `bray` code block and the one-based line of its opening fence.
pub(crate) struct Example {
    line: usize,
    pub(crate) code: String,
}

pub(crate) fn bray_examples(text: &str) -> Vec<Example> {
    let mut examples = Vec::new();
    let mut current: Option<Example> = None;

    for (index, line) in text.lines().enumerate() {
        let line = line.strip_suffix('\r').unwrap_or(line);

        match &mut current {
            None if line == "```bray" => current = Some(Example { line: index + 1, code: String::new() }),
            Some(_) if line == "```" => examples.extend(current.take()),
            Some(example) => {
                example.code.push_str(line);
                example.code.push('\n');
            }
            None => {}
        }
    }

    examples
}

const EXAMPLE_MODULE: &str = "module example;\n\n";

/// Examples without a source module declaration show module items, so they parse after one.
fn source_unit(code: &str) -> String {
    let declares_module = code.lines().any(|line| {
        line.trim_end().ends_with(';')
            && !line.trim_start().starts_with("//")
            && line.split_whitespace().any(|word| word == "module")
    });

    if declares_module {
        code.to_owned()
    } else {
        format!("{EXAMPLE_MODULE}{code}")
    }
}

fn specification_link_problem(reference: &str, target: &str) -> Option<String> {
    if is_external(target) {
        let names_specification =
            target.starts_with("https://github.com/lejmer/bray/") && target.contains("/docs/language/");

        return (names_specification && !target.starts_with(SPECIFICATION_URL))
            .then(|| format!("link the specification through `{SPECIFICATION_URL}`, not `{target}`"));
    }

    resolve(reference, target)
        .filter(|path| path.starts_with("docs/language/"))
        .map(|path| format!("link to `{path}` with an absolute `{SPECIFICATION_URL}` URL, not `{target}`"))
}

#[cfg(test)]
mod rules {
    use super::{EXAMPLE_MODULE, bray_examples, source_unit, specification_link_problem};

    const REFERENCE: &str = ".agents/skills/use-bray-language/references/types.md";

    #[test]
    fn specification_links_must_use_the_published_url() {
        let problem = |target: &str| specification_link_problem(REFERENCE, target);

        assert_eq!(
            problem("https://github.com/lejmer/bray/blob/develop/docs/language/types.md#forms"),
            None
        );

        assert_eq!(problem("patterns.md"), None);
        assert_eq!(problem("https://example.com/docs/language/types.md"), None);
        assert!(problem("../../../../docs/language/types.md").is_some());
        assert!(problem("https://github.com/lejmer/bray/blob/main/docs/language/types.md").is_some());
    }

    #[test]
    fn examples_are_bray_fences_with_their_lines() {
        let examples = bray_examples("Text\r\n```bray\r\nfunc main() {}\r\n```\r\n```text\r\nnot code\r\n```\r\n");

        assert_eq!(examples.len(), 1);
        assert_eq!((examples[0].line, examples[0].code.as_str()), (2, "func main() {}\n"));
    }

    #[test]
    fn examples_without_a_source_module_get_one() {
        assert_eq!(source_unit("func main() {}\n"), format!("{EXAMPLE_MODULE}func main() {{}}\n"));
        assert_eq!(source_unit("@test\nmodule package.tests;\n"), "@test\nmodule package.tests;\n");

        assert_eq!(
            source_unit("trusted internal module codec;\n"),
            "trusted internal module codec;\n"
        );
    }
}
