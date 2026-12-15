use std::collections::BTreeMap;

use crate::references::{bray_examples, references};
use crate::repository::read;

const GRAMMAR: &str = "docs/language/syntax-grammar.ebnf";
const COVERAGE: &str = "xtask/tests/documentation/fixtures/reference-coverage.md";

/// Grammar indexes route to the specification instead of showing every form, so no form is covered by one.
const GRAMMAR_INDEXES: [&str; 2] = ["lexical-grammar.md", "syntax-grammar.md"];

/// A form whose only use is rejected is shown in a block that starts with this comment. Its row starts with `rejected`.
const REJECTED_MARKER: &str = "// Rejected: ";
const REJECTED_ROW: &str = "rejected ";

/// A reference example with its whitespace normalized to single spaces.
struct CoverageExample {
    rejected: bool,
    code: String,
}

#[test]
fn every_grammar_form_appears_in_its_reference_examples() {
    let mut examples = BTreeMap::new();

    for reference in references() {
        let name = reference
            .rsplit('/')
            .next()
            .expect("a reference path has a file name")
            .to_owned();

        let code = bray_examples(&read(&reference))
            .into_iter()
            .map(|example| CoverageExample {
                rejected: example.code.trim_start().starts_with(REJECTED_MARKER),
                code: normalized(&example.code),
            })
            .collect();

        examples.insert(name, code);
    }

    let problems = coverage_problems(&nonterminals(&read(GRAMMAR)), &read(COVERAGE), &examples);

    assert!(problems.is_empty(), "{COVERAGE}:\n{}", problems.join("\n"));
}

fn nonterminals(grammar: &str) -> Vec<&str> {
    grammar
        .lines()
        .filter_map(|line| line.strip_suffix(" =").or_else(|| line.split_once(" =").map(|(name, _)| name)))
        .filter(|name| {
            !name.is_empty() && name.chars().all(|character| character.is_ascii_lowercase() || character == '-')
        })
        .collect()
}

/// Compares the coverage rows with the grammar's nonterminals and each row's excerpt with its reference's examples. A
/// `rejected` row matches only rejected examples, and any other row only examples that are not rejected.
fn coverage_problems(
    nonterminals: &[&str],
    coverage: &str,
    examples: &BTreeMap<String, Vec<CoverageExample>>,
) -> Vec<String> {
    let mut problems = Vec::new();
    let mut covered = Vec::new();

    for (line, cells) in coverage_rows(coverage) {
        let [nonterminal, reference, example] = cells.as_slice() else {
            problems.push(format!("line {line}: a coverage row needs three cells"));

            continue;
        };

        let nonterminal = nonterminal.trim_matches('`');
        let reference = reference.trim_matches('`');

        covered.push(nonterminal.to_owned());

        let Some(reference_examples) = examples.get(reference).filter(|_| !GRAMMAR_INDEXES.contains(&reference)) else {
            problems.push(format!(
                "line {line}: `{nonterminal}` names `{reference}`, which is not a feature reference"
            ));

            continue;
        };

        let (rejected, example) = match example.strip_prefix(REJECTED_ROW) {
            Some(example) => (true, example),
            None => (false, example.as_str()),
        };

        let Some(excerpt) = example.strip_prefix('`').and_then(|example| example.strip_suffix('`')) else {
            problems.push(format!("line {line}: `{nonterminal}` needs a backticked excerpt"));

            continue;
        };

        let excerpt = normalized(excerpt);

        let kind = if rejected {
            "rejected example"
        } else {
            "example that is not rejected"
        };

        if !reference_examples
            .iter()
            .any(|candidate| candidate.rejected == rejected && candidate.code.contains(&excerpt))
        {
            problems.push(format!("line {line}: no {kind} in `{reference}` contains `{excerpt}`"));
        }
    }

    if covered != nonterminals {
        problems.push(format!(
            "the rows must list every grammar nonterminal once in grammar order: expected {nonterminals:?}, found {covered:?}"
        ));
    }

    problems
}

/// Returns each table row that starts with a backticked nonterminal, with its one-based line and its cells. A cell can
/// contain an escaped `\|`.
fn coverage_rows(coverage: &str) -> Vec<(usize, Vec<String>)> {
    let mut rows = Vec::new();

    for (index, line) in coverage.lines().enumerate() {
        let Some(row) = line.trim().strip_prefix('|').and_then(|row| row.strip_suffix('|')) else {
            continue;
        };

        let mut cells = vec![String::new()];
        let mut characters = row.chars().peekable();

        while let Some(character) = characters.next() {
            match character {
                '\\' if characters.peek() == Some(&'|') => cells
                    .last_mut()
                    .expect("one cell")
                    .push(characters.next().expect("the peeked pipe")),
                '|' => cells.push(String::new()),
                _ => cells.last_mut().expect("one cell").push(character),
            }
        }

        let cells = cells.iter().map(|cell| cell.trim().to_owned()).collect::<Vec<_>>();

        if cells.first().is_some_and(|cell| cell.starts_with('`')) {
            rows.push((index + 1, cells));
        }
    }

    rows
}

fn normalized(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod rules {
    use std::collections::BTreeMap;

    use super::{CoverageExample, coverage_problems, nonterminals};

    const GRAMMAR: &str = "source-unit =\n    module ;\n\nmodule =\n    \"module\" identifier ;\n";

    fn problems(coverage: &str) -> Vec<String> {
        let example = |rejected: bool, code: &str| CoverageExample { rejected, code: code.to_owned() };

        let examples = BTreeMap::from([
            (
                "modules.md".to_owned(),
                vec![
                    example(false, "module example; func run() { a | b; }"),
                    example(true, "// Rejected: a reason. let ?value = maybe;"),
                ],
            ),
            ("syntax-grammar.md".to_owned(), vec![example(false, "module example;")]),
        ]);

        coverage_problems(&nonterminals(GRAMMAR), coverage, &examples)
    }

    fn row(nonterminal: &str, reference: &str, example: &str) -> String {
        format!("| `{nonterminal}` | `{reference}` | {example} |\n")
    }

    fn with_module(example: &str) -> String {
        row("source-unit", "modules.md", "`module example;`") + &row("module", "modules.md", example)
    }

    #[test]
    fn nonterminals_come_from_rule_heads() {
        assert_eq!(nonterminals(GRAMMAR), ["source-unit", "module"]);
    }

    #[test]
    fn excerpts_must_occur_in_one_example_of_the_reference() {
        assert!(problems(&with_module("`module   example;`")).is_empty());
        assert!(problems(&with_module("`a \\| b`")).is_empty());
        assert_eq!(problems(&with_module("`module other;`")).len(), 1);
        assert_eq!(problems(&with_module("module example;")).len(), 1);
    }

    #[test]
    fn rejected_rows_match_only_rejected_examples() {
        assert!(problems(&with_module("rejected `let ?value = maybe;`")).is_empty());
        assert_eq!(problems(&with_module("`let ?value = maybe;`")).len(), 1);
        assert_eq!(problems(&with_module("rejected `module example;`")).len(), 1);
    }

    #[test]
    fn rows_name_a_feature_reference() {
        let source = row("source-unit", "modules.md", "`module example;`");

        assert_eq!(
            problems(&(source.clone() + &row("module", "syntax-grammar.md", "`module example;`"))).len(),
            1
        );

        assert_eq!(problems(&(source + &row("module", "missing.md", "`module example;`"))).len(), 1);
    }

    #[test]
    fn rows_list_every_nonterminal_once_in_grammar_order() {
        let source = row("source-unit", "modules.md", "`module example;`");
        let module = row("module", "modules.md", "`module example;`");

        assert_eq!(problems(&source).len(), 1);
        assert_eq!(problems(&(module.clone() + &source)).len(), 1);
        assert_eq!(problems(&(source.clone() + &module + &module)).len(), 1);
    }
}
