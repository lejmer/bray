//! Exemptions that a source file states for itself.

use super::violation::{Rule, Violation, describe};

const MARKER: &str = "// bray-style:";

/// Returns the failures of a file after its exemptions, with those exemptions that are malformed or have no effect.
pub(super) fn apply(path: &str, text: &str, mut violations: Vec<Violation>) -> Vec<String> {
    let mut failures = Vec::new();

    let comments = text
        .lines()
        .enumerate()
        .take_while(|(_, line)| line.is_empty() || line.starts_with("//"))
        .filter_map(|(index, line)| Some((index + 1, line.strip_prefix(MARKER)?.trim())));

    for (line, exemption) in comments {
        let Some(rule) = exempt_rule(exemption) else {
            failures.push(format!(
                "{path}:{line}: write the exemption as `{MARKER} allow(<rule>, reason = \"<why>\")`"
            ));

            continue;
        };

        let count = violations.len();

        violations.retain(|violation| violation.rule != rule);

        if violations.len() == count {
            failures.push(format!("{path}:{line}: the exemption from {} has no effect", rule.identifier()));
        }
    }

    violations.sort_by_key(|violation| violation.offset);

    failures.extend(violations.iter().map(|violation| describe(path, text, violation)));

    failures
}

fn exempt_rule(exemption: &str) -> Option<Rule> {
    let (identifier, reason) = exemption.strip_prefix("allow(")?.strip_suffix(')')?.split_once(',')?;

    let reason = reason.trim().strip_prefix("reason = \"")?.strip_suffix('"')?;

    if reason.trim().is_empty() {
        return None;
    }

    Rule::ALL.into_iter().find(|rule| rule.identifier() == identifier.trim())
}
