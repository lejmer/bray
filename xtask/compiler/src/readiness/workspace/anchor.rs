use std::collections::{BTreeMap, BTreeSet};

use serde::Deserialize;
use syn::parse::Parser;
use syn::visit::Visit;

use super::source::cfg_allows;

/// A fixture reference to a production Rust item, resolved from the syntax tree of one workspace file.
///
/// `handles` names an `Enum::Variant` that the item's own patterns or expressions must name.
#[derive(Deserialize)]
pub(in crate::readiness) struct SourceAnchor {
    path: String,
    item: String,
    handles: Option<String>,
}

/// The production items that each workspace Rust file defines, with the enum variants each item names.
///
/// An item is `name` for a function, imported foreign function, type, trait, constant, static, or macro, and
/// `Owner::name` for an associated item of an `impl Owner`, `impl Trait for Owner`, or `trait Owner`, and for a variant
/// of `enum Owner`. Items in inline modules belong to their file. Items that only exist under `cfg(test)` and items
/// nested in function bodies are not production items.
///
/// An item names a variant when a path in one of its patterns or expressions, including the arguments of `matches!`
/// and of other macros whose arguments parse as expressions, ends in `Enum::Variant`. A `use ... as` alias in the same
/// file counts as the name it imports. `Self::Variant` and a variant imported by its own name do not name the variant.
#[derive(Default)]
pub(in crate::readiness) struct SourceItems {
    files: BTreeMap<String, BTreeMap<String, BTreeSet<String>>>,
}

impl SourceItems {
    pub(super) fn insert(&mut self, path: String, file: &syn::File) {
        let mut aliases = BTreeMap::new();

        collect_aliases(&file.items, &mut aliases);

        let mut collector = ItemCollector { aliases: &aliases, items: BTreeMap::new() };

        collector.collect(&file.items);

        self.files.insert(path, collector.items);
    }

    pub(in crate::readiness) fn require(&self, anchor: &SourceAnchor, category: &str, row: &str) -> Result<(), String> {
        let Some(items) = self.files.get(&anchor.path) else {
            return Err(format!("missing {category} production file for {row}: {}", anchor.path));
        };

        let Some(variants) = items.get(&anchor.item) else {
            return Err(format!(
                "missing {category} production item for {row}: {} in {}",
                anchor.item, anchor.path
            ));
        };

        match &anchor.handles {
            Some(variant) if !variants.contains(variant) => Err(format!(
                "missing {category} production handling for {row}: {} in {} does not name {variant}",
                anchor.item, anchor.path
            )),
            _ => Ok(()),
        }
    }
}

struct ItemCollector<'file> {
    aliases: &'file BTreeMap<String, String>,
    items: BTreeMap<String, BTreeSet<String>>,
}

impl ItemCollector<'_> {
    fn collect(&mut self, items: &[syn::Item]) {
        for item in items {
            match item {
                syn::Item::Fn(item) if cfg_allows(&item.attrs, false) => {
                    self.insert(item.sig.ident.to_string(), |paths| paths.visit_block(&item.block));
                }
                syn::Item::Const(item) if cfg_allows(&item.attrs, false) => {
                    self.insert(item.ident.to_string(), |paths| paths.visit_expr(&item.expr));
                }
                syn::Item::Static(item) if cfg_allows(&item.attrs, false) => {
                    self.insert(item.ident.to_string(), |paths| paths.visit_expr(&item.expr));
                }
                syn::Item::Struct(item) if cfg_allows(&item.attrs, false) => self.declare(&item.ident),
                syn::Item::Union(item) if cfg_allows(&item.attrs, false) => self.declare(&item.ident),
                syn::Item::Type(item) if cfg_allows(&item.attrs, false) => self.declare(&item.ident),
                syn::Item::Macro(item) if cfg_allows(&item.attrs, false) => {
                    if let Some(name) = &item.ident {
                        self.declare(name);
                    }
                }
                syn::Item::Enum(item) if cfg_allows(&item.attrs, false) => {
                    self.declare(&item.ident);

                    for variant in item.variants.iter().filter(|variant| cfg_allows(&variant.attrs, false)) {
                        self.insert(format!("{}::{}", item.ident, variant.ident), |_| {});
                    }
                }
                syn::Item::Trait(item) if cfg_allows(&item.attrs, false) => {
                    self.declare(&item.ident);

                    for member in &item.items {
                        match member {
                            syn::TraitItem::Fn(member) if cfg_allows(&member.attrs, false) => {
                                self.insert(format!("{}::{}", item.ident, member.sig.ident), |paths| {
                                    if let Some(block) = &member.default {
                                        paths.visit_block(block);
                                    }
                                });
                            }
                            syn::TraitItem::Const(member) if cfg_allows(&member.attrs, false) => {
                                self.insert(format!("{}::{}", item.ident, member.ident), |_| {});
                            }
                            syn::TraitItem::Type(member) if cfg_allows(&member.attrs, false) => {
                                self.insert(format!("{}::{}", item.ident, member.ident), |_| {});
                            }
                            _ => {}
                        }
                    }
                }
                syn::Item::Impl(item) if cfg_allows(&item.attrs, false) => {
                    let syn::Type::Path(owner) = item.self_ty.as_ref() else {
                        continue;
                    };

                    let owner = &owner.path.segments.last().expect("a type path has a segment").ident;

                    for member in &item.items {
                        match member {
                            syn::ImplItem::Fn(member) if cfg_allows(&member.attrs, false) => {
                                self.insert(format!("{owner}::{}", member.sig.ident), |paths| {
                                    paths.visit_block(&member.block);
                                });
                            }
                            syn::ImplItem::Const(member) if cfg_allows(&member.attrs, false) => {
                                self.insert(format!("{owner}::{}", member.ident), |paths| {
                                    paths.visit_expr(&member.expr);
                                });
                            }
                            syn::ImplItem::Type(member) if cfg_allows(&member.attrs, false) => {
                                self.insert(format!("{owner}::{}", member.ident), |_| {});
                            }
                            _ => {}
                        }
                    }
                }
                syn::Item::ForeignMod(item) if cfg_allows(&item.attrs, false) => {
                    for member in &item.items {
                        match member {
                            syn::ForeignItem::Fn(member) if cfg_allows(&member.attrs, false) => {
                                self.declare(&member.sig.ident);
                            }
                            syn::ForeignItem::Static(member) if cfg_allows(&member.attrs, false) => {
                                self.declare(&member.ident);
                            }
                            // syn keeps `safe fn` declarations of an `unsafe extern` block as verbatim tokens.
                            syn::ForeignItem::Verbatim(tokens) => {
                                if let Ok(Some(name)) = safe_foreign_function.parse2(tokens.clone()) {
                                    self.declare(&name);
                                }
                            }
                            _ => {}
                        }
                    }
                }
                syn::Item::Mod(item) if cfg_allows(&item.attrs, false) => {
                    if let Some((_, items)) = &item.content {
                        self.collect(items);
                    }
                }
                _ => {}
            }
        }
    }

    fn declare(&mut self, name: &syn::Ident) {
        self.insert(name.to_string(), |_| {});
    }

    fn insert(&mut self, name: String, visit: impl FnOnce(&mut VariantPaths<'_>)) {
        let mut paths = VariantPaths { aliases: self.aliases, variants: BTreeSet::new() };

        visit(&mut paths);

        self.items.entry(name).or_default().extend(paths.variants);
    }
}

fn safe_foreign_function(input: syn::parse::ParseStream<'_>) -> syn::Result<Option<syn::Ident>> {
    let attributes = input.call(syn::Attribute::parse_outer)?;

    input.parse::<syn::Visibility>()?;

    let safe = input.parse::<syn::Ident>()?;

    if safe != "safe" || !cfg_allows(&attributes, false) {
        return Ok(None);
    }

    let signature = input.parse::<syn::Signature>()?;

    input.parse::<syn::Token![;]>()?;

    Ok(Some(signature.ident))
}

fn collect_aliases(items: &[syn::Item], aliases: &mut BTreeMap<String, String>) {
    fn visit(tree: &syn::UseTree, aliases: &mut BTreeMap<String, String>) {
        match tree {
            syn::UseTree::Path(path) => visit(&path.tree, aliases),
            syn::UseTree::Group(group) => group.items.iter().for_each(|tree| visit(tree, aliases)),
            syn::UseTree::Rename(rename) => {
                aliases.insert(rename.rename.to_string(), rename.ident.to_string());
            }
            syn::UseTree::Name(_) | syn::UseTree::Glob(_) => {}
        }
    }

    for item in items {
        match item {
            syn::Item::Use(item) => visit(&item.tree, aliases),
            syn::Item::Mod(item) => {
                if let Some((_, items)) = &item.content {
                    collect_aliases(items, aliases);
                }
            }
            _ => {}
        }
    }
}

struct VariantPaths<'file> {
    aliases: &'file BTreeMap<String, String>,
    variants: BTreeSet<String>,
}

impl VariantPaths<'_> {
    fn record(&mut self, path: &syn::Path) {
        let [.., owner, variant] = path.segments.iter().collect::<Vec<_>>()[..] else {
            return;
        };

        let owner = owner.ident.to_string();
        let owner = self.aliases.get(&owner).cloned().unwrap_or(owner);

        self.variants.insert(format!("{owner}::{}", variant.ident));
    }
}

impl<'syntax> Visit<'syntax> for VariantPaths<'_> {
    fn visit_expr_path(&mut self, expression: &'syntax syn::ExprPath) {
        self.record(&expression.path);
    }

    fn visit_expr_struct(&mut self, expression: &'syntax syn::ExprStruct) {
        self.record(&expression.path);

        syn::visit::visit_expr_struct(self, expression);
    }

    fn visit_pat_struct(&mut self, pattern: &'syntax syn::PatStruct) {
        self.record(&pattern.path);

        syn::visit::visit_pat_struct(self, pattern);
    }

    fn visit_pat_tuple_struct(&mut self, pattern: &'syntax syn::PatTupleStruct) {
        self.record(&pattern.path);

        syn::visit::visit_pat_tuple_struct(self, pattern);
    }

    fn visit_macro(&mut self, invocation: &'syntax syn::Macro) {
        if invocation.path.is_ident("matches") {
            let parser = |input: syn::parse::ParseStream<'_>| {
                let expression = input.parse::<syn::Expr>()?;

                input.parse::<syn::Token![,]>()?;

                let pattern = syn::Pat::parse_multi_with_leading_vert(input)?;

                let guard = if input.parse::<Option<syn::Token![if]>>()?.is_some() {
                    Some(input.parse::<syn::Expr>()?)
                } else {
                    None
                };

                input.parse::<Option<syn::Token![,]>>()?;

                Ok((expression, pattern, guard))
            };

            if let Ok((expression, pattern, guard)) = parser.parse2(invocation.tokens.clone()) {
                self.visit_expr(&expression);
                self.visit_pat(&pattern);

                if let Some(guard) = &guard {
                    self.visit_expr(guard);
                }
            }
        } else if let Ok(arguments) =
            syn::punctuated::Punctuated::<syn::Expr, syn::Token![,]>::parse_terminated.parse2(invocation.tokens.clone())
        {
            for argument in &arguments {
                self.visit_expr(argument);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{SourceAnchor, SourceItems};

    const SOURCE: &str = r#"
        use bray_ir::MirTerminatorKind as Kind;

        // fn commented() {}
        const TEXT: &str = "fn quoted() {}";

        pub struct Parser;
        struct Other;

        impl Parser {
            pub fn source(&self) {}
        }

        impl Other {
            fn helper() {}
        }

        pub fn translate_terminator(kind: MirTerminatorKind, operation: MirOperationKind) {
            // MirOperationKind::Commented
            let _ = "MirOperationKind::Quoted";

            match operation {
                MirOperationKind::Goto => {}
                MirOperationKind::Branch { .. } => {}
                bray_ir::MirOperationKind::Call(_) => {}
                _ => {}
            }

            let _ = Kind::Return;
            let _ = matches!(operation, MirOperationKind::Matched | MirOperationKind::Alternative);
        }

        fn translate_elsewhere() {
            let _ = MirOperationKind::Elsewhere;
        }

        enum Kind {
            Goto,
        }

        unsafe extern "C" {
            pub safe fn imported_entry();
        }

        mod inline {
            pub(super) fn nested() {}
        }

        #[cfg(test)]
        mod tests {
            #[test]
            fn test_only() {}
        }
    "#;

    fn items() -> SourceItems {
        let mut items = SourceItems::default();

        items.insert(
            "crates/a/src/lib.rs".to_owned(),
            &syn::parse_file(SOURCE).expect("fixture parses"),
        );

        items.insert(
            "crates/b/src/moved.rs".to_owned(),
            &syn::parse_file("pub fn relocated() {}").expect("fixture parses"),
        );

        items
    }

    fn require_handling(path: &str, item: &str, handles: Option<&str>) -> Result<(), String> {
        let anchor = SourceAnchor {
            path: path.to_owned(),
            item: item.to_owned(),
            handles: handles.map(str::to_owned),
        };

        items().require(&anchor, "code generation", "Goto")
    }

    fn require(path: &str, item: &str) -> Result<(), String> {
        require_handling(path, item, None)
    }

    #[test]
    fn anchors_resolve_items_defined_in_their_file() {
        for item in [
            "Parser",
            "Parser::source",
            "Other::helper",
            "translate_terminator",
            "nested",
            "TEXT",
            "Kind::Goto",
            "imported_entry",
        ] {
            assert_eq!(require("crates/a/src/lib.rs", item), Ok(()), "{item}");
        }
    }

    #[test]
    fn anchors_reject_missing_items_and_mentions_in_comments_strings_and_tests() {
        for item in ["missing", "commented", "quoted", "test_only"] {
            assert_eq!(
                require("crates/a/src/lib.rs", item),
                Err(format!(
                    "missing code generation production item for Goto: {item} in crates/a/src/lib.rs"
                ))
            );
        }
    }

    #[test]
    fn method_anchors_require_the_named_owner() {
        assert_eq!(require("crates/a/src/lib.rs", "Parser::source"), Ok(()));

        assert!(require("crates/a/src/lib.rs", "Other::source").is_err());
        assert!(require("crates/a/src/lib.rs", "source").is_err());
    }

    #[test]
    fn anchors_reject_items_that_moved_to_another_file() {
        assert_eq!(require("crates/b/src/moved.rs", "relocated"), Ok(()));

        assert_eq!(
            require("crates/a/src/lib.rs", "relocated"),
            Err("missing code generation production item for Goto: relocated in crates/a/src/lib.rs".to_owned())
        );

        assert_eq!(
            require("crates/a/src/moved.rs", "relocated"),
            Err("missing code generation production file for Goto: crates/a/src/moved.rs".to_owned())
        );
    }

    #[test]
    fn handled_variants_are_paths_in_the_item_patterns_and_expressions() {
        for variant in [
            "MirOperationKind::Goto",
            "MirOperationKind::Branch",
            "MirOperationKind::Call",
            "MirOperationKind::Matched",
            "MirOperationKind::Alternative",
        ] {
            assert_eq!(
                require_handling("crates/a/src/lib.rs", "translate_terminator", Some(variant)),
                Ok(()),
                "{variant}"
            );
        }
    }

    #[test]
    fn handled_variants_reject_comments_strings_wildcards_and_other_items() {
        for variant in [
            "MirOperationKind::Commented",
            "MirOperationKind::Quoted",
            "MirOperationKind::Unlisted",
            "MirOperationKind::Elsewhere",
        ] {
            assert_eq!(
                require_handling("crates/a/src/lib.rs", "translate_terminator", Some(variant)),
                Err(format!(
                    "missing code generation production handling for Goto: translate_terminator in crates/a/src/lib.rs \
                     does not name {variant}"
                ))
            );
        }

        assert_eq!(
            require_handling(
                "crates/a/src/lib.rs",
                "translate_elsewhere",
                Some("MirOperationKind::Elsewhere")
            ),
            Ok(())
        );
    }

    #[test]
    fn handled_variants_name_the_enum_that_an_alias_imports() {
        assert_eq!(
            require_handling("crates/a/src/lib.rs", "translate_terminator", Some("MirTerminatorKind::Return")),
            Ok(())
        );

        assert!(require_handling("crates/a/src/lib.rs", "translate_terminator", Some("Kind::Return")).is_err());
    }
}
