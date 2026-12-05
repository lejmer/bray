use std::collections::{BTreeMap, BTreeSet};
use std::path::{Component, Path, PathBuf};

use syn::visit::Visit;

use super::workspace::{RustWorkspace, cfg_allows};

const CAPABILITY: &str = "MirConstructionCapability";

/// Crates that construct and rewrite MIR bodies in production code.
const OWNERS: &[&str] = &["crates/bray-ir/", "crates/bray-lowering/"];

/// The only production source outside the owner crates that obtains the capability, and why.
const OTHER_OWNERS: &[(&str, &str)] = &[(
    "crates/bray-package-interface/src/implementation/executable/decoding.rs",
    "reassembles an already-lowered serialized body and makes no lowering decisions",
)];

/// Test support crates whose fixtures construct MIR for tests in other crates.
const TEST_FIXTURES: &[&str] = &["crates/bray-testing/"];

pub(super) fn audit(workspace: &RustWorkspace) -> Result<(), String> {
    require_construction_owners(workspace.files())
}

/// Fails when production code outside the listed owners names the construction capability.
fn require_construction_owners(files: &BTreeMap<String, String>) -> Result<(), String> {
    let test_modules = test_module_paths(files)?;
    let mut violations = Vec::new();

    for (path, contents) in files {
        if !contents.contains(CAPABILITY)
            || OWNERS.iter().any(|owner| path.starts_with(owner))
            || OTHER_OWNERS.iter().any(|(owner, _)| path == owner)
            || TEST_FIXTURES.iter().any(|fixtures| path.starts_with(fixtures))
            || is_test_target(path)
            || test_modules.iter().any(|module| {
                path == &format!("{module}.rs") || path.starts_with(&format!("{module}/"))
            })
        {
            continue;
        }

        let file = syn::parse_file(contents)
            .map_err(|error| format!("could not parse {path}: {error}"))?;

        let mut uses = CapabilityUses::default();

        uses.visit_file(&file);

        if uses.found {
            violations.push(path.as_str());
        }
    }

    if violations.is_empty() {
        Ok(())
    } else {
        Err(format!(
            "only bray-lowering and the imported executable decoder may obtain the MIR construction capability in production code, found it in {}",
            violations.join(", ")
        ))
    }
}

fn is_test_target(path: &str) -> bool {
    let mut segments = path.split('/');

    matches!(
        (segments.next(), segments.next(), segments.next()),
        (Some("crates"), Some(_), Some("tests" | "benches" | "examples"))
    )
}

/// Returns the file paths, without extension, of modules compiled only for tests.
/// A returned path also covers every module file beneath its directory.
fn test_module_paths(files: &BTreeMap<String, String>) -> Result<BTreeSet<String>, String> {
    let mut modules = BTreeSet::new();

    for (path, contents) in files {
        if !contents.contains("cfg(") {
            continue;
        }

        let file = syn::parse_file(contents)
            .map_err(|error| format!("could not parse {path}: {error}"))?;

        let file_path = Path::new(path);
        let mut directory = file_path.parent().unwrap_or(Path::new("")).to_path_buf();

        if !holds_child_modules_beside_itself(path) {
            directory.push(file_path.file_stem().expect("Rust module has a file stem"));
        }

        let parent = file_path.parent().unwrap_or(Path::new(""));

        collect_test_modules(&file.items, &directory, parent, true, &mut modules);
    }

    Ok(modules)
}

/// Crate target roots and `mod.rs` files declare child modules in their own directory.
fn holds_child_modules_beside_itself(path: &str) -> bool {
    let segments = path.split('/').collect::<Vec<_>>();

    matches!(
        segments.as_slice(),
        ["crates", _, "build.rs"]
            | ["crates", _, "src", "lib.rs" | "main.rs"]
            | ["crates", _, "src", "bin", _]
    ) || segments.last() == Some(&"mod.rs")
}

/// `directory` holds child module files and `explicit` resolves `#[path]` attributes.
fn collect_test_modules(
    items: &[syn::Item],
    directory: &Path,
    explicit: &Path,
    production: bool,
    modules: &mut BTreeSet<String>,
) {
    for item in items {
        let syn::Item::Mod(module) = item else {
            continue;
        };

        let enabled = production && cfg_allows(&module.attrs, false);
        let name = module.ident.to_string();

        match &module.content {
            Some((_, items)) => {
                let directory = directory.join(&name);

                collect_test_modules(items, &directory, &directory, enabled, modules);
            }
            None if !enabled => {
                let path = explicit_module_path(module).map_or_else(
                    || directory.join(&name),
                    |path| explicit.join(path).with_extension(""),
                );

                modules.insert(normalized(&path));
            }
            None => {}
        }
    }
}

fn explicit_module_path(module: &syn::ItemMod) -> Option<String> {
    module
        .attrs
        .iter()
        .filter(|attribute| attribute.path().is_ident("path"))
        .find_map(|attribute| match &attribute.meta {
            syn::Meta::NameValue(syn::MetaNameValue {
                value:
                    syn::Expr::Lit(syn::ExprLit {
                        lit: syn::Lit::Str(path),
                        ..
                    }),
                ..
            }) => Some(path.value()),
            _ => None,
        })
}

fn normalized(path: &Path) -> String {
    let mut normalized = PathBuf::new();

    for component in path.components() {
        match component {
            Component::ParentDir => {
                normalized.pop();
            }
            Component::Normal(segment) => normalized.push(segment),
            Component::CurDir | Component::RootDir | Component::Prefix(_) => {}
        }
    }

    normalized.to_string_lossy().replace('\\', "/")
}

/// Finds the capability named by production items, skipping items compiled only for tests.
#[derive(Default)]
struct CapabilityUses {
    found: bool,
}

impl<'syntax> Visit<'syntax> for CapabilityUses {
    fn visit_item(&mut self, item: &'syntax syn::Item) {
        if cfg_allows(item_attributes(item), false) {
            syn::visit::visit_item(self, item);
        }
    }

    fn visit_impl_item_fn(&mut self, function: &'syntax syn::ImplItemFn) {
        if cfg_allows(&function.attrs, false) {
            syn::visit::visit_impl_item_fn(self, function);
        }
    }

    fn visit_ident(&mut self, ident: &'syntax syn::Ident) {
        self.found |= ident == CAPABILITY;
    }

    // Macro arguments stay unparsed token streams, so search their identifiers directly.
    fn visit_macro(&mut self, invocation: &'syntax syn::Macro) {
        syn::visit::visit_macro(self, invocation);

        self.found |= invocation
            .tokens
            .to_string()
            .split(|character: char| !(character.is_alphanumeric() || character == '_'))
            .any(|word| word == CAPABILITY);
    }
}

fn item_attributes(item: &syn::Item) -> &[syn::Attribute] {
    match item {
        syn::Item::Const(item) => &item.attrs,
        syn::Item::Enum(item) => &item.attrs,
        syn::Item::ExternCrate(item) => &item.attrs,
        syn::Item::Fn(item) => &item.attrs,
        syn::Item::ForeignMod(item) => &item.attrs,
        syn::Item::Impl(item) => &item.attrs,
        syn::Item::Macro(item) => &item.attrs,
        syn::Item::Mod(item) => &item.attrs,
        syn::Item::Static(item) => &item.attrs,
        syn::Item::Struct(item) => &item.attrs,
        syn::Item::Trait(item) => &item.attrs,
        syn::Item::TraitAlias(item) => &item.attrs,
        syn::Item::Type(item) => &item.attrs,
        syn::Item::Union(item) => &item.attrs,
        syn::Item::Use(item) => &item.attrs,
        _ => &[],
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::require_construction_owners;

    fn sources(files: &[(&str, &str)]) -> BTreeMap<String, String> {
        files
            .iter()
            .map(|(path, contents)| ((*path).to_owned(), (*contents).to_owned()))
            .collect()
    }

    #[test]
    fn construction_capability_outside_its_owners_fails_the_audit() {
        let files = sources(&[
            (
                "crates/bray-lowering/src/body.rs",
                "fn lower() { bray_ir::MirConstructionCapability::obtain(); }",
            ),
            (
                "crates/bray-compilation/src/query.rs",
                r#"
                use bray_ir::MirConstructionCapability as Authority;

                fn rewrite() {
                    Authority::obtain();
                }
            "#,
            ),
            (
                "crates/bray-codegen/src/model.rs",
                "fn build() { let _ = vec![bray_ir::MirConstructionCapability::obtain()]; }",
            ),
            (
                "crates/bray-package-interface/src/implementation/executable/decoding.rs",
                "fn decode() { bray_ir::MirConstructionCapability::obtain(); }",
            ),
            (
                "crates/bray-package-interface/src/implementation/executable/encoding.rs",
                "fn encode() { bray_ir::MirConstructionCapability::obtain(); }",
            ),
        ]);

        assert_eq!(
            require_construction_owners(&files),
            Err(
                "only bray-lowering and the imported executable decoder may obtain the MIR construction capability in production code, found it in crates/bray-codegen/src/model.rs, crates/bray-compilation/src/query.rs, crates/bray-package-interface/src/implementation/executable/encoding.rs"
                    .to_owned()
            )
        );
    }

    #[test]
    fn construction_capability_in_test_code_passes_the_audit() {
        let files = sources(&[
            (
                "crates/bray-codegen/src/unit.rs",
                r#"
                #[cfg(test)]
                mod fixtures;

                fn unit() {}

                #[cfg(test)]
                mod tests {
                    fn build() {
                        bray_ir::MirConstructionCapability::obtain();
                    }
                }
            "#,
            ),
            (
                "crates/bray-codegen/src/unit/fixtures.rs",
                "fn build() { bray_ir::MirConstructionCapability::obtain(); }",
            ),
            (
                "crates/bray-codegen/src/unit/fixtures/nested.rs",
                "fn build() { bray_ir::MirConstructionCapability::obtain(); }",
            ),
            (
                "crates/bray-compilation/src/export/build.rs",
                "#[cfg(test)]\nmod tests;",
            ),
            (
                "crates/bray-compilation/src/export/build/tests/lifecycle.rs",
                "fn build() { bray_ir::MirConstructionCapability::obtain(); }",
            ),
            (
                "crates/bray-codegen/tests/units.rs",
                "fn build() { bray_ir::MirConstructionCapability::obtain(); }",
            ),
            (
                "crates/bray-testing/src/mir_unit.rs",
                "pub fn unit() { bray_ir::MirConstructionCapability::obtain(); }",
            ),
        ]);

        assert_eq!(require_construction_owners(&files), Ok(()));
    }
}
