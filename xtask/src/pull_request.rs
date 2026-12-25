//! Checks a pull request's title, description, labels and base branch against the contribution rules.
//!
//! The check reads the GitHub event payload and a list of the changed files, so it needs no token and no network access.

use std::path::Path;
use std::process::ExitCode;

use prose_style::check_markdown_prose;
use serde::Deserialize;

use crate::{command, workspace};

const USAGE: &str = "usage: cargo xtask pull-request check <event.json> <changed-files.txt>";

/// Conventional Commits types that a title may use.
const TITLE_TYPES: [&str; 11] = [
    "build", "chore", "ci", "docs", "feat", "fix", "perf", "refactor", "revert", "style", "test",
];

const PROBLEM: &str = "Problem";
const CHANGE_SUMMARY: &str = "Change Summary";
const RELATED_ISSUES: &str = "Related Issues";
const LLM_CONTRIBUTIONS: &str = "LLM Contributions";

const BUG: &str = "bug";
const DOCUMENTATION: &str = "documentation";
const ENHANCEMENT: &str = "enhancement";

/// Imperative verbs that end like a past-tense or third-person form.
const IMPERATIVE_EXCEPTIONS: [&str; 5] = ["alias", "bias", "embed", "shed", "shred"];

#[derive(Deserialize)]
struct Event {
    pull_request: PullRequest,
}

#[derive(Deserialize)]
struct PullRequest {
    title: String,
    body: Option<String>,
    labels: Vec<Label>,
    base: Branch,
    head: Branch,
}

#[derive(Deserialize)]
struct Label {
    name: String,
}

#[derive(Deserialize)]
struct Branch {
    #[serde(rename = "ref")]
    name: String,
    repo: Option<Repository>,
}

#[derive(Deserialize, PartialEq)]
struct Repository {
    full_name: String,
}

pub(crate) fn run(mut arguments: impl Iterator<Item = String>) -> ExitCode {
    let result = match arguments.next().as_deref() {
        Some("check") => match (arguments.next(), arguments.next()) {
            (Some(event), Some(changed_files)) => command::reject_trailing_argument(arguments)
                .and_then(|()| check_event(Path::new(&event), Path::new(&changed_files))),
            _ => Err(USAGE.to_owned()),
        },
        Some(action) => Err(format!("unexpected pull-request command: {action}\n{USAGE}")),
        None => Err(USAGE.to_owned()),
    };

    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{error}");

            ExitCode::FAILURE
        }
    }
}

/// Checks the pull request of the event at `path`. The file at `changed_files` names one changed path per line.
fn check_event(path: &Path, changed_files: &Path) -> Result<(), String> {
    let payload = std::fs::read(path).map_err(|error| workspace::io_error("read", path, error))?;

    let changed_files =
        std::fs::read_to_string(changed_files).map_err(|error| workspace::io_error("read", changed_files, error))?;

    let event: Event = serde_json::from_slice(&payload)
        .map_err(|error| format!("{} is not a pull request event: {error}", path.display()))?;

    let changed_files = changed_files.lines().collect::<Vec<_>>();
    let problems = check(&event.pull_request, &changed_files);

    if problems.is_empty() {
        return Ok(());
    }

    Err(format!(
        "the pull request does not follow the contribution rules in CONTRIBUTING.md:\n{}",
        problems
            .iter()
            .map(|problem| format!("- {problem}"))
            .collect::<Vec<_>>()
            .join("\n")
    ))
}

fn check(pull_request: &PullRequest, changed_files: &[&str]) -> Vec<String> {
    let mut problems = Vec::new();

    check_title(&pull_request.title, &mut problems);
    check_description(pull_request.body.as_deref().unwrap_or_default(), &mut problems);

    check_labels(pull_request, changed_files, &mut problems);

    if !targets_allowed_base(&pull_request.base, &pull_request.head) {
        problems.push(format!(
            "target `develop`, or the head branch of the pull request below in a stack, not `{}`",
            pull_request.base.name
        ));
    }

    problems
}

/// A pull request targets `develop`. A stacked pull request targets the head branch of the one below it, which lives in
/// the same repository and is never `main`.
fn targets_allowed_base(base: &Branch, head: &Branch) -> bool {
    base.name == "develop" || (base.name != "main" && base.repo.is_some() && base.repo == head.repo)
}

/// Requires the labels that follow from the title and the changed files. Whether another label applies needs a reader.
fn check_labels(pull_request: &PullRequest, changed_files: &[&str], problems: &mut Vec<String>) {
    let labels = &pull_request.labels;

    if labels.is_empty() {
        problems.push("apply at least one label".to_owned());
    }

    let label_of_title = match title_type(&pull_request.title) {
        Some("fix") => Some(BUG),
        Some("feat" | "perf") => Some(ENHANCEMENT),
        Some("docs") => Some(DOCUMENTATION),
        _ => None,
    };

    let is_missing = |name: &str| !labels.iter().any(|label| label.name == name);

    if let Some(name) = label_of_title.filter(|name| is_missing(name)) {
        problems.push(format!("apply the label `{name}`, which belongs to the type in the title"));
    }

    if label_of_title != Some(DOCUMENTATION)
        && is_missing(DOCUMENTATION)
        && let Some(path) = changed_files.iter().find(|path| is_documentation(path))
    {
        problems.push(format!(
            "apply the label `{DOCUMENTATION}`, because the pull request changes `{path}`"
        ));
    }
}

/// Documentation is everything in `docs/` and the Markdown files in the repository root.
fn is_documentation(path: &str) -> bool {
    path.starts_with("docs/") || (!path.contains('/') && path.ends_with(".md"))
}

/// Returns the type of a title in the form `type: description`, without the mark of a breaking change.
fn title_type(title: &str) -> Option<&str> {
    let (kind, _) = title.split_once(": ")?;

    Some(kind.strip_suffix('!').unwrap_or(kind))
}

fn check_title(title: &str, problems: &mut Vec<String>) {
    let (Some(kind), Some((_, description))) = (title_type(title), title.split_once(": ")) else {
        problems.push(format!("write the title as `type: description`, not `{title}`"));

        return;
    };

    if !TITLE_TYPES.contains(&kind) {
        problems.push(format!(
            "start the title with one of the types {}, without a scope, not `{kind}`",
            TITLE_TYPES.join(", ")
        ));
    }

    if let Some(word) = non_imperative_start(description) {
        problems.push(format!("start the title description with an imperative verb, not `{word}`"));
    }
}

fn check_description(body: &str, problems: &mut Vec<String>) {
    let sections = sections(body);
    let names = sections.iter().map(|section| section.name).collect::<Vec<_>>();
    let documented = [PROBLEM, CHANGE_SUMMARY, RELATED_ISSUES, LLM_CONTRIBUTIONS];

    if !matches!(
        names.as_slice(),
        [PROBLEM, CHANGE_SUMMARY, LLM_CONTRIBUTIONS] | [PROBLEM, CHANGE_SUMMARY, RELATED_ISSUES, LLM_CONTRIBUTIONS]
    ) {
        problems.push(format!(
            "use the sections {} in this order, with `## Related Issues` optional, not {}",
            documented.map(|name| format!("`## {name}`")).join(", "),
            if names.is_empty() {
                "none".to_owned()
            } else {
                names.iter().map(|name| format!("`## {name}`")).collect::<Vec<_>>().join(", ")
            }
        ));
    }

    for section in &sections {
        if section.text().trim().is_empty() {
            problems.push(format!("write the `## {}` section", section.name));
        }

        match section.name {
            CHANGE_SUMMARY => check_change_summary(section, problems),
            RELATED_ISSUES => check_related_issues(section, problems),
            _ => {}
        }

        // Model names cannot be checked, and agent tools may append an attribution line to this section.
        if section.name != LLM_CONTRIBUTIONS {
            for finding in check_markdown_prose(&section.text()) {
                problems.push(format!(
                    "`## {}` line {}: {} ({})",
                    section.name,
                    finding.line + 1,
                    finding.violation,
                    finding.violation.help()
                ));
            }
        }
    }
}

fn check_change_summary(section: &Section<'_>, problems: &mut Vec<String>) {
    let bullets = section
        .lines
        .iter()
        .filter_map(|line| line.strip_prefix("- ").or_else(|| line.strip_prefix("* ")))
        .collect::<Vec<_>>();

    if bullets.is_empty() {
        problems.push("list the changes as bullets in `## Change Summary`".to_owned());
    }

    for bullet in bullets {
        if let Some(word) = non_imperative_start(bullet) {
            problems.push(format!(
                "start each change summary bullet with an imperative verb, not `{word}`"
            ));
        }
    }
}

fn check_related_issues(section: &Section<'_>, problems: &mut Vec<String>) {
    for line in &section.lines {
        for text in link_texts(line) {
            if !is_issue_id(text) {
                problems.push(format!(
                    "use only the issue ID, such as `BRA-123` or `#123`, as link text, not `{text}`"
                ));
            }
        }
    }
}

/// Returns the first word when it is a past-tense or third-person form, such as `Added` or `Adds`.
fn non_imperative_start(text: &str) -> Option<&str> {
    let text = text.trim_start_matches(['*', '_', '[', ' ']);

    if text.starts_with('`') {
        return None;
    }

    let word = text
        .split(|character: char| !character.is_ascii_alphabetic())
        .next()
        .unwrap_or_default();

    let lower = word.to_ascii_lowercase();

    let imperative = IMPERATIVE_EXCEPTIONS.contains(&lower.as_str())
        || lower.ends_with("ss")
        || lower.ends_with("us")
        || lower.ends_with("eed")
        || !(lower.ends_with("ed") || lower.ends_with('s'));

    (!imperative).then_some(word)
}

fn link_texts(line: &str) -> Vec<&str> {
    let mut texts = Vec::new();
    let mut rest = line;

    while let Some(open) = rest.find('[') {
        let Some(close) = rest[open..].find("](") else {
            break;
        };

        texts.push(&rest[open + 1..open + close]);
        rest = &rest[open + close + 2..];
    }

    texts
}

fn is_issue_id(text: &str) -> bool {
    let number = match text.strip_prefix('#') {
        Some(number) => number,
        None => match text.split_once('-') {
            Some((team, number))
                if team.starts_with(|character: char| character.is_ascii_uppercase())
                    && team
                        .chars()
                        .all(|character| character.is_ascii_uppercase() || character.is_ascii_digit()) =>
            {
                number
            }
            _ => return false,
        },
    };

    !number.is_empty() && number.chars().all(|character| character.is_ascii_digit())
}

/// A `##` section of a pull request description.
struct Section<'body> {
    name: &'body str,
    lines: Vec<&'body str>,
}

impl Section<'_> {
    fn text(&self) -> String {
        self.lines.join("\n")
    }
}

/// Splits a description into its `##` sections. Text before the first section has no name and fails the section order.
fn sections(body: &str) -> Vec<Section<'_>> {
    let mut sections: Vec<Section<'_>> = Vec::new();
    let mut in_fence = false;

    for line in body.lines() {
        let line = line.strip_suffix('\r').unwrap_or(line);

        if line.trim_start().starts_with("```") {
            in_fence = !in_fence;
        }

        if !in_fence && let Some(name) = line.strip_prefix("## ") {
            sections.push(Section { name: name.trim(), lines: Vec::new() });
        } else if let Some(section) = sections.last_mut() {
            section.lines.push(line);
        } else if !line.trim().is_empty() {
            sections.push(Section { name: "", lines: vec![line] });
        }
    }

    sections
}

#[cfg(test)]
mod tests {
    use super::{BUG, Branch, DOCUMENTATION, ENHANCEMENT, Label, PullRequest, Repository, check};

    const BODY: &str = "\
## Problem

Prose rules were enforced only by review.

## Change Summary

- Add a prose check
- Fix existing violations

## Related Issues

- [BRA-755](https://linear.app/bray-lang/issue/BRA-755)
- [#123](https://github.com/lejmer/bray/issues/123)

## LLM Contributions

- Opus 5.5

\u{1F916} Generated with an agent tool
";

    fn branch(name: &str, repository: &str) -> Branch {
        Branch {
            name: name.to_owned(),
            repo: Some(Repository { full_name: repository.to_owned() }),
        }
    }

    fn pull_request(title: &str, body: &str) -> PullRequest {
        PullRequest {
            title: title.to_owned(),
            body: Some(body.to_owned()),
            labels: labels(&[BUG, DOCUMENTATION, ENHANCEMENT]),
            base: branch("develop", "lejmer/bray"),
            head: branch("feature", "lejmer/bray"),
        }
    }

    fn labels(names: &[&str]) -> Vec<Label> {
        names.iter().map(|name| Label { name: (*name).to_owned() }).collect()
    }

    fn problems_with(title: &str, body: &str) -> Vec<String> {
        check(&pull_request(title, body), &[])
    }

    #[test]
    fn a_conforming_pull_request_passes() {
        assert_eq!(problems_with("feat: check prose", BODY), Vec::<String>::new());

        assert_eq!(
            problems_with("fix!: address the parser", &BODY.replace("## Related Issues\n\n- [BRA-755](https://linear.app/bray-lang/issue/BRA-755)\n- [#123](https://github.com/lejmer/bray/issues/123)\n\n", "")),
            Vec::<String>::new()
        );
    }

    #[test]
    fn titles_use_a_known_type_without_scope_and_an_imperative_verb() {
        for title in [
            "check prose",
            "feat(parser): check prose",
            "feature: check prose",
            "feat: checked prose",
            "feat: checks prose",
        ] {
            assert_eq!(problems_with(title, BODY).len(), 1, "{title}");
        }

        for title in [
            "feat: process input",
            "fix: focus the editor",
            "fix: seed the corpus",
            "docs: embed the guide",
        ] {
            assert!(problems_with(title, BODY).is_empty(), "{title}");
        }
    }

    #[test]
    fn sections_appear_in_the_documented_order() {
        let missing = BODY.replace("## Problem\n\nProse rules were enforced only by review.\n\n", "");

        let reordered = BODY
            .replace("## Problem", "## Swap")
            .replace("## Change Summary", "## Problem")
            .replace("## Swap", "## Change Summary");

        let extra = BODY.replace("## LLM Contributions", "## Testing\n\nRan it.\n\n## LLM Contributions");
        let preamble = format!("Intro.\n\n{BODY}");

        for body in [missing, reordered, extra, preamble] {
            assert!(
                problems_with("feat: check prose", &body)
                    .iter()
                    .any(|problem| problem.contains("sections")),
                "{body}"
            );
        }
    }

    #[test]
    fn sections_are_not_empty() {
        let body = BODY.replace("- Opus 5.5\n\n\u{1F916} Generated with an agent tool\n", "");

        assert_eq!(
            problems_with("feat: check prose", &body),
            ["write the `## LLM Contributions` section"]
        );
    }

    #[test]
    fn change_summary_bullets_start_with_an_imperative_verb() {
        let body = BODY.replace("- Fix existing violations", "- Fixed existing violations");

        assert_eq!(problems_with("feat: check prose", &body).len(), 1);

        let without_bullets = BODY.replace("- Add a prose check\n- Fix existing violations", "Add a prose check.");

        assert_eq!(problems_with("feat: check prose", &without_bullets).len(), 1);
    }

    #[test]
    fn related_issue_links_use_only_the_issue_id() {
        for text in ["the issue", "BRA-755 prose", "bra-755", "#12a"] {
            let body = BODY.replace("[BRA-755]", &format!("[{text}]"));

            assert_eq!(problems_with("feat: check prose", &body).len(), 1, "{text}");
        }
    }

    #[test]
    fn description_prose_follows_the_prose_rules_outside_llm_contributions() {
        let body = BODY.replace("enforced only by review.", "enforced only by review; never by tools.");

        assert_eq!(problems_with("feat: check prose", &body).len(), 1);
    }

    #[test]
    fn a_label_is_required() {
        let mut pull_request = pull_request("refactor: check prose", BODY);

        pull_request.labels.clear();

        assert_eq!(check(&pull_request, &[]), ["apply at least one label"]);
    }

    #[test]
    fn the_type_in_the_title_requires_its_label() {
        for (title, label) in [
            ("fix: check prose", BUG),
            ("feat!: check prose", ENHANCEMENT),
            ("perf: check prose", ENHANCEMENT),
            ("docs: check prose", DOCUMENTATION),
        ] {
            let mut pull_request = pull_request(title, BODY);

            pull_request.labels = labels(&[label]);

            assert!(check(&pull_request, &[]).is_empty(), "{title}");

            pull_request.labels = labels(&["question"]);

            assert_eq!(
                check(&pull_request, &[]),
                [format!(
                    "apply the label `{label}`, which belongs to the type in the title"
                )]
            );
        }
    }

    #[test]
    fn changed_documentation_requires_its_label() {
        let mut pull_request = pull_request("fix: check prose", BODY);

        pull_request.labels = labels(&[BUG]);

        for path in [
            "docs/language/types.md",
            "docs/design/images/graph.svg",
            "CONTRIBUTING.md",
        ] {
            assert_eq!(
                check(&pull_request, &["xtask/src/lib.rs", path]),
                [format!(
                    "apply the label `documentation`, because the pull request changes `{path}`"
                )]
            );
        }

        assert!(check(&pull_request, &["xtask/src/lib.rs", "fuzz/README.md"]).is_empty());

        pull_request.labels = labels(&[BUG, DOCUMENTATION]);

        assert!(check(&pull_request, &["CONTRIBUTING.md"]).is_empty());
    }

    #[test]
    fn the_base_is_develop_or_a_stacked_head_branch() {
        let mut stacked = pull_request("feat: check prose", BODY);

        stacked.base = branch("bra-755-prose", "lejmer/bray");

        assert!(check(&stacked, &[]).is_empty());

        for (name, repository) in [("main", "lejmer/bray"), ("feature", "someone/fork")] {
            let mut pull_request = pull_request("feat: check prose", BODY);

            pull_request.base = branch(name, repository);

            assert_eq!(check(&pull_request, &[]).len(), 1, "{name}");
        }
    }
}
