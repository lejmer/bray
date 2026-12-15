//! Link targets and addresses in Markdown prose.

/// Returns the targets of inline links, autolinks and link reference definitions on a prose line.
pub(crate) fn link_targets(line: &str) -> Vec<&str> {
    let mut targets = Vec::new();

    let trimmed = line.trim_start();

    if trimmed.starts_with('[')
        && let Some((_, target)) = trimmed.split_once("]: ")
    {
        targets.extend(target.split_whitespace().next());
    }

    let mut rest = line;

    while let Some(start) = rest.find("](") {
        let target = &rest[start + 2..];
        let end = target.find([')', ' ']).unwrap_or(target.len());

        targets.push(target[..end].trim_matches(['<', '>']));
        rest = &target[end..];
    }

    let mut rest = line;

    while let Some(start) = rest.find('<') {
        let target = &rest[start + 1..];
        let end = target.find('>').unwrap_or(target.len());

        if is_external(&target[..end]) {
            targets.push(&target[..end]);
        }

        rest = &target[end..];
    }

    targets
}

/// Returns the addresses written as plain text, such as `https://example.com` outside a link.
pub(crate) fn bare_addresses(line: &str) -> Vec<&str> {
    let mut addresses = Vec::new();
    let mut rest = line;

    while let Some(separator) = rest.find("://") {
        let start = rest[..separator]
            .rfind(|character: char| !(character.is_ascii_alphanumeric() || matches!(character, '+' | '-' | '.')))
            .map_or(0, |index| index + 1);

        let end = separator + rest[separator..].find([' ', ')', '>', '<']).unwrap_or(rest.len() - separator);

        addresses.push(rest[start..end].trim_end_matches(['.', ',', ':']));
        rest = &rest[end..];
    }

    addresses
}

pub(crate) fn is_external(target: &str) -> bool {
    let scheme = target.split_once(':').map(|(scheme, _)| scheme);

    target.starts_with("//")
        || scheme.is_some_and(|scheme| {
            scheme.starts_with(|character: char| character.is_ascii_alphabetic())
                && scheme
                    .chars()
                    .all(|character| character.is_ascii_alphanumeric() || matches!(character, '+' | '-' | '.'))
        })
}

/// Resolves a repository link target against the page that contains it. A target that is only a fragment names the page
/// itself and needs no resolution.
pub(crate) fn resolve(page: &str, target: &str) -> Option<String> {
    let path = target.split(['#', '?']).next().unwrap_or_default();

    if path.is_empty() {
        return None;
    }

    let mut components = if path.starts_with('/') {
        Vec::new()
    } else {
        page.split('/').collect::<Vec<_>>()[..page.split('/').count() - 1].to_vec()
    };

    for component in path.split('/') {
        match component {
            "" | "." => {}
            ".." => {
                components.pop();
            }
            component => components.push(component),
        }
    }

    Some(components.join("/"))
}

#[cfg(test)]
mod rules {
    use super::resolve;

    #[test]
    fn links_resolve_against_their_page() {
        assert_eq!(
            resolve("docs/language/types/page.md", "../index.md#scope").as_deref(),
            Some("docs/language/index.md")
        );

        assert_eq!(
            resolve("docs/language/types/page.md", "/crates/x.rs").as_deref(),
            Some("crates/x.rs")
        );

        assert_eq!(resolve("docs/language/types/page.md", "#scope"), None);
    }
}
