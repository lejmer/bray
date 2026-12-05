use std::collections::BTreeSet;

use serde::Deserialize;
use syn::visit::Visit;

use super::workspace::{RustWorkspace, is_fixture_anchor};

#[derive(Deserialize)]
struct FormatInventory {
    formats: Vec<PersistedFormat>,
    exemptions: Vec<Exemption>,
}

/// One persisted format, schema, protocol, cache, or ABI and the versions it still decodes.
#[derive(Deserialize)]
struct PersistedFormat {
    name: String,
    path: String,
    constant: String,
    decodes: Vec<u64>,
}

/// A version-named constant that does not version a persisted contract.
#[derive(Deserialize)]
struct Exemption {
    path: String,
    constant: String,
    reason: String,
}

pub(super) fn audit(workspace: &RustWorkspace) -> Result<(), String> {
    let inventory: FormatInventory = workspace.read_fixture("format-versions.json")?;
    let mut listed = BTreeSet::new();

    for format in &inventory.formats {
        let constants = production_constants(&format.path, &workspace.read_text(&format.path)?)?;

        let Some((_, current)) = constants
            .iter()
            .find(|(constant, _)| *constant == format.constant)
        else {
            return Err(format!(
                "missing version constant for {}: {} in {}",
                format.name, format.constant, format.path
            ));
        };

        let current = current.ok_or_else(|| {
            format!(
                "{} in {} has no integer version",
                format.constant, format.path
            )
        })?;

        require_decoded_versions(&format.name, current, &format.decodes)?;
        require_unique(&mut listed, &format.path, &format.constant)?;
    }

    for exemption in &inventory.exemptions {
        if !is_fixture_anchor(&exemption.reason) {
            return Err(format!(
                "format version exemption {} in {} needs a reason",
                exemption.constant, exemption.path
            ));
        }

        let constants =
            production_constants(&exemption.path, &workspace.read_text(&exemption.path)?)?;

        if !constants
            .iter()
            .any(|(constant, _)| *constant == exemption.constant)
        {
            return Err(format!(
                "stale format version exemption: {} is not in {}",
                exemption.constant, exemption.path
            ));
        }

        require_unique(&mut listed, &exemption.path, &exemption.constant)?;
    }

    for (path, contents) in workspace.files() {
        if is_test_source(path) || !(contents.contains("VERSION") || contents.contains("REVISION"))
        {
            continue;
        }

        require_listed(path, production_constants(path, contents)?, &listed)?;
    }

    Ok(())
}

/// Requires a contiguous set of decoded versions that ends at the current version.
///
/// A format that decodes only its current version has never kept an older compatibility contract, so it stays at
/// version 1.
fn require_decoded_versions(name: &str, current: u64, decodes: &[u64]) -> Result<(), String> {
    let contiguous = decodes.windows(2).all(|pair| pair[1] == pair[0] + 1);

    if !contiguous || decodes.last() != Some(&current) {
        return Err(format!(
            "{name} decodes {decodes:?}, which must be contiguous and end at its current version {current}"
        ));
    }

    if decodes.len() == 1 && current != 1 {
        return Err(format!(
            "{name} is at version {current} without an older decoder and must be version 1"
        ));
    }

    Ok(())
}

fn require_unique<'row>(
    listed: &mut BTreeSet<(&'row str, &'row str)>,
    path: &'row str,
    constant: &'row str,
) -> Result<(), String> {
    if listed.insert((path, constant)) {
        Ok(())
    } else {
        Err(format!(
            "format version inventory repeats {constant} in {path}"
        ))
    }
}

fn require_listed(
    path: &str,
    constants: Vec<(String, Option<u64>)>,
    listed: &BTreeSet<(&str, &str)>,
) -> Result<(), String> {
    for (constant, _) in constants {
        let name = constant.rsplit("::").next().unwrap_or(&constant);

        if (name.ends_with("VERSION") || name.ends_with("REVISION"))
            && !listed.contains(&(path, constant.as_str()))
        {
            return Err(format!(
                "{path} declares {constant} without a format version inventory row or exemption"
            ));
        }
    }

    Ok(())
}

fn is_test_source(path: &str) -> bool {
    path.contains("/tests/") || path.ends_with("/tests.rs")
}

/// Returns the production constants of a Rust source and the first integer version in each value.
///
/// Associated constants are named `Type::CONSTANT`. Test modules and test-only implementations are skipped.
fn production_constants(path: &str, contents: &str) -> Result<Vec<(String, Option<u64>)>, String> {
    let file =
        syn::parse_file(contents).map_err(|error| format!("could not parse {path}: {error}"))?;

    let mut constants = Vec::new();

    collect_constants(&file.items, &mut constants);

    Ok(constants)
}

fn collect_constants(items: &[syn::Item], constants: &mut Vec<(String, Option<u64>)>) {
    for item in items {
        match item {
            syn::Item::Const(item) if !is_test(&item.attrs) => {
                constants.push((item.ident.to_string(), first_version(&item.expr)));
            }
            syn::Item::Impl(item) if !is_test(&item.attrs) => {
                let syn::Type::Path(owner) = item.self_ty.as_ref() else {
                    continue;
                };

                let Some(owner) = owner.path.segments.last() else {
                    continue;
                };

                for item in &item.items {
                    if let syn::ImplItem::Const(constant) = item {
                        constants.push((
                            format!("{}::{}", owner.ident, constant.ident),
                            first_version(&constant.expr),
                        ));
                    }
                }
            }
            syn::Item::Mod(item) if !is_test(&item.attrs) => {
                if let Some((_, items)) = &item.content {
                    collect_constants(items, constants);
                }
            }
            _ => {}
        }
    }
}

fn is_test(attributes: &[syn::Attribute]) -> bool {
    attributes.iter().any(|attribute| match &attribute.meta {
        syn::Meta::List(list) => list.path.is_ident("cfg") && list.tokens.to_string() == "test",
        _ => false,
    })
}

fn first_version(expression: &syn::Expr) -> Option<u64> {
    #[derive(Default)]
    struct FirstVersion(Option<u64>);

    impl Visit<'_> for FirstVersion {
        fn visit_lit(&mut self, literal: &syn::Lit) {
            if self.0.is_some() {
                return;
            }

            self.0 = match literal {
                syn::Lit::Int(literal) => literal.base10_parse().ok(),
                syn::Lit::Str(literal) => literal.value().parse().ok(),
                _ => None,
            };
        }
    }

    let mut version = FirstVersion::default();

    version.visit_expr(expression);

    version.0
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::{production_constants, require_decoded_versions, require_listed};

    #[test]
    fn a_format_above_version_one_without_an_older_decoder_fails() {
        assert_eq!(
            require_decoded_versions("report", 2, &[2]),
            Err("report is at version 2 without an older decoder and must be version 1".to_owned())
        );

        assert_eq!(require_decoded_versions("report", 1, &[1]), Ok(()));
    }

    #[test]
    fn older_decoders_are_contiguous_and_end_at_the_current_version() {
        assert_eq!(require_decoded_versions("index", 3, &[2, 3]), Ok(()));
        assert_eq!(require_decoded_versions("index", 3, &[1, 2, 3]), Ok(()));

        for decodes in [&[][..], &[1, 3], &[1, 2], &[3, 2], &[3, 3]] {
            assert_eq!(
                require_decoded_versions("index", 3, decodes),
                Err(format!(
                    "index decodes {decodes:?}, which must be contiguous and end at its current version 3"
                ))
            );
        }
    }

    #[test]
    fn version_constants_resolve_outside_test_code() {
        let source = r#"
            const FORMAT_REVISION: u16 = 4;
            const BACKEND_REVISION: &str = "7";
            pub const ABI_VERSION: AbiVersion = AbiVersion::new(2, 0);

            impl SectionRevision {
                pub const CURRENT: Self = Self(3);
            }

            mod wire {
                pub(super) const WIRE_VERSION: u32 = 5;
            }

            #[cfg(test)]
            mod tests {
                const FIXTURE_VERSION: u32 = 9;
            }
        "#;

        assert_eq!(
            production_constants("source.rs", source),
            Ok(vec![
                ("FORMAT_REVISION".to_owned(), Some(4)),
                ("BACKEND_REVISION".to_owned(), Some(7)),
                ("ABI_VERSION".to_owned(), Some(2)),
                ("SectionRevision::CURRENT".to_owned(), Some(3)),
                ("WIRE_VERSION".to_owned(), Some(5)),
            ])
        );
    }

    #[test]
    fn unlisted_version_constants_fail() {
        let constants = || {
            vec![
                ("MANIFEST_REVISION".to_owned(), Some(1)),
                ("SectionRevision::CURRENT".to_owned(), Some(1)),
                ("REVISION_WORD".to_owned(), None),
            ]
        };

        assert_eq!(
            require_listed("source.rs", constants(), &BTreeSet::new()),
            Err(
                "source.rs declares MANIFEST_REVISION without a format version inventory row or exemption"
                    .to_owned()
            )
        );

        let listed = BTreeSet::from([("source.rs", "MANIFEST_REVISION")]);

        assert_eq!(require_listed("source.rs", constants(), &listed), Ok(()));
    }
}
