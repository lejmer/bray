//! Checks that every Cargo manifest explains the features that it uses and declares.

use std::path::Path;

use crate::workspace;

/// Requires a comment for each feature that a manifest enables on an outside dependency, and for each feature that a
/// crate of this repository declares. A dependency on a repository crate needs no comment, because that crate explains
/// its own features.
pub(crate) fn check_feature_comments(root: &Path) -> Result<(), String> {
    let mut violations = Vec::new();

    for path in workspace::cargo_manifests(root)? {
        let source = std::fs::read_to_string(&path).map_err(|error| workspace::io_error("read", &path, error))?;

        let path = path
            .strip_prefix(root)
            .unwrap_or(&path)
            .display()
            .to_string()
            .replace('\\', "/");

        violations.extend(
            unexplained_features(&source)
                .into_iter()
                .map(|(line, message)| format!("{path}:{line}: {message}")),
        );
    }

    if violations.is_empty() {
        return Ok(());
    }

    Err(format!(
        "{}\nexplain the features in a comment directly above",
        violations.join("\n")
    ))
}

/// One declaration of a manifest: a key with its value, or a whole dependency table.
struct Entry<'a> {
    section: &'a str,
    line: usize,
    text: String,
}

impl Entry<'_> {
    /// Describes the features that the entry needs to explain.
    fn features(&self) -> Option<String> {
        let name = self.text.split(['=', ']']).next()?.trim();

        if self.section == "features" {
            return (name != "default").then(|| format!("feature `{name}` has no explanation"));
        }

        let (_, list) = self.keyed("features")?.split_once('[')?;

        let is_empty = list.trim_start().starts_with(']');

        (!is_empty && self.keyed("path").is_none())
            .then(|| format!("the features of dependency `{name}` have no explanation"))
    }

    /// Returns the text after `key =` when the entry contains that key.
    fn keyed(&self, key: &str) -> Option<&str> {
        self.text.match_indices(key).find_map(|(index, _)| {
            let is_whole_key = self.text[..index].ends_with(['{', ',', ' ', '\n']);

            let value = self.text[index + key.len()..].trim_start().strip_prefix('=')?;

            is_whole_key.then_some(value)
        })
    }
}

/// Returns the line and the problem of every entry with unexplained features.
fn unexplained_features(source: &str) -> Vec<(usize, String)> {
    let lines = source.lines().map(str::trim).collect::<Vec<_>>();

    entries(&lines)
        .into_iter()
        .filter(|entry| !entry.line.checked_sub(1).is_some_and(|above| lines[above].starts_with('#')))
        .filter_map(|entry| Some((entry.line + 1, entry.features()?)))
        .collect()
}

/// Splits the dependency and feature sections of a manifest into their entries.
fn entries<'a>(lines: &[&'a str]) -> Vec<Entry<'a>> {
    let mut entries: Vec<Entry<'a>> = Vec::new();
    let mut section = "";
    let mut depth = 0;

    for (line, text) in lines.iter().enumerate() {
        if text.is_empty() || text.starts_with('#') {
            continue;
        }

        if depth == 0 && text.starts_with('[') {
            section = text.trim_matches(['[', ']']);

            // `[dependencies.name]` holds one dependency in a table of its own.
            if let Some((_, name)) = section.rsplit_once("dependencies.") {
                entries.push(Entry { section, line, text: format!("{name}]\n") });
            }

            continue;
        }

        let continues = depth > 0 || section.contains("dependencies.");

        depth += nesting(text);

        if continues {
            if let Some(entry) = entries.last_mut().filter(|entry| entry.section == section) {
                entry.text.push_str(text);
                entry.text.push('\n');
            }
        } else if section == "features" || section.ends_with("dependencies") {
            entries.push(Entry { section, line, text: format!("{text}\n") });
        }
    }

    entries
}

/// Counts the brackets that a line opens and leaves open, outside of its strings.
fn nesting(line: &str) -> i32 {
    line.split('"')
        .step_by(2)
        .flat_map(str::chars)
        .map(|character| match character {
            '[' | '{' => 1,
            ']' | '}' => -1,
            _ => 0,
        })
        .sum()
}

#[cfg(test)]
mod tests {
    use super::unexplained_features;

    fn lines(source: &str) -> Vec<usize> {
        unexplained_features(source).into_iter().map(|(line, _)| line).collect()
    }

    #[test]
    fn features_of_outside_dependencies_need_a_comment() {
        let source = "\
[dependencies]
serde = { version = \"1\", features = [\"derive\"] }
# `full` parses whole files.
syn = { version = \"2\", features = [\"full\"] }
object = {
    version = \"1\",
    features = [
        \"read\",
    ],
}
plain = \"1\"

[target.'cfg(windows)'.dev-dependencies]
clap = { version = \"4\", default-features = false, features = [\"std\"] }

[build-dependencies.regex]
version = \"1\"
features = [\"std\"]
";

        assert_eq!(lines(source), [2, 5, 14, 16]);
        assert_eq!(lines(&source.replace('\n', "\r\n")), [2, 5, 14, 16]);
    }

    #[test]
    fn declared_features_need_a_comment() {
        let source = "\
[package]
name = \"example\"

[features]
default = [\"std\"]
std = []
# Gives tests access to internal state.
test-support = [
    \"std\",
]
";

        assert_eq!(lines(source), [6]);
    }

    #[test]
    fn dependencies_without_outside_features_are_accepted() {
        let source = "\
[dependencies]
zstd = { version = \"1\", default-features = false }
empty = { version = \"1\", features = [] }
local = { path = \"../local\", features = [\"test-support\"] }

[package.metadata.docs]
features = [\"all\"]
";

        assert!(lines(source).is_empty());
    }
}
