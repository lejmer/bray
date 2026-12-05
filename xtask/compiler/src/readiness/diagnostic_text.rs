//! Rejects prepared text passed as a typed diagnostic text value in production compiler code.

use std::collections::BTreeSet;

use quote::ToTokens;
use syn::punctuated::Punctuated;
use syn::visit::Visit;

use super::workspace::RustWorkspace;

/// Constructors of the typed text values that diagnostic arguments carry.
const TEXT_CONSTRUCTORS: &[&str] = &["DiagnosticName", "DiagnosticSnippet", "DiagnosticForeignText"];

/// Renderer sources, which embed only the bounded form of a snippet.
const RENDERER_SOURCE: &str = "crates/bray-messages/src/";

/// Requires typed diagnostic text values to come from domain values, never from literals or
/// `format!` results.
pub(super) fn audit(workspace: &RustWorkspace) -> Result<(), String> {
    let mut violations = Vec::new();

    for (path, contents) in workspace.files() {
        let renderer = path.starts_with(RENDERER_SOURCE);

        if !is_production_source(path) || !(renderer || mentions_text_constructor(contents)) {
            continue;
        }

        let file = syn::parse_file(contents)
            .map_err(|error| format!("could not parse {path}: {error}"))?;

        violations.extend(source_violations(path, &file, renderer));
    }

    if violations.is_empty() {
        Ok(())
    } else {
        Err(format!(
            "{} diagnostic text values are built from string literals or format! results, or a renderer embeds a complete snippet source: {violations:?}",
            violations.len(),
        ))
    }
}

fn is_production_source(path: &str) -> bool {
    path.starts_with("crates/")
        && !path.starts_with("crates/bray-testing/")
        && !path.contains("/tests/")
        && !path.ends_with("/tests.rs")
        && !path.ends_with("/test_support.rs")
}

fn mentions_text_constructor(contents: &str) -> bool {
    TEXT_CONSTRUCTORS
        .iter()
        .any(|constructor| contents.contains(constructor))
}

fn source_violations(path: &str, file: &syn::File, renderer: bool) -> Vec<String> {
    let mut collector = TextValueCollector {
        path,
        renderer,
        prepared_locals: vec![BTreeSet::new()],
        violations: Vec::new(),
    };

    collector.visit_file(file);

    collector.violations
}

struct TextValueCollector<'input> {
    path: &'input str,
    renderer: bool,
    /// Local bindings in each enclosing block that hold a literal or `format!` result.
    prepared_locals: Vec<BTreeSet<String>>,
    violations: Vec<String>,
}

impl TextValueCollector<'_> {
    fn is_prepared_text(&self, argument: &syn::Expr) -> bool {
        match argument {
            syn::Expr::Reference(reference) => self.is_prepared_text(&reference.expr),
            syn::Expr::Paren(parenthesized) => self.is_prepared_text(&parenthesized.expr),
            syn::Expr::Lit(literal) => matches!(literal.lit, syn::Lit::Str(_)),
            syn::Expr::Macro(invocation) => is_format_macro(&invocation.mac),
            syn::Expr::MethodCall(call) => self.is_prepared_text(&call.receiver),
            syn::Expr::Call(call) => {
                is_string_from(&call.func)
                    && call
                        .args
                        .iter()
                        .any(|argument| self.is_prepared_text(argument))
            }
            syn::Expr::Path(path) => path.path.get_ident().is_some_and(|name| {
                let name = name.to_string();

                self.prepared_locals
                    .iter()
                    .any(|locals| locals.contains(&name))
            }),
            _ => false,
        }
    }
}

impl<'ast> Visit<'ast> for TextValueCollector<'_> {
    fn visit_item_mod(&mut self, module: &'ast syn::ItemMod) {
        if !is_test_only(&module.attrs) {
            syn::visit::visit_item_mod(self, module);
        }
    }

    fn visit_item_impl(&mut self, implementation: &'ast syn::ItemImpl) {
        if !is_test_only(&implementation.attrs) {
            syn::visit::visit_item_impl(self, implementation);
        }
    }

    fn visit_item_fn(&mut self, function: &'ast syn::ItemFn) {
        if !is_test_only(&function.attrs) {
            syn::visit::visit_item_fn(self, function);
        }
    }

    fn visit_impl_item_fn(&mut self, function: &'ast syn::ImplItemFn) {
        if !is_test_only(&function.attrs) {
            syn::visit::visit_impl_item_fn(self, function);
        }
    }

    fn visit_block(&mut self, block: &'ast syn::Block) {
        self.prepared_locals.push(BTreeSet::new());

        syn::visit::visit_block(self, block);

        self.prepared_locals.pop();
    }

    fn visit_local(&mut self, local: &'ast syn::Local) {
        syn::visit::visit_local(self, local);

        let syn::Pat::Ident(binding) = &local.pat else {
            return;
        };

        let prepared = local
            .init
            .as_ref()
            .is_some_and(|init| self.is_prepared_text(&init.expr));

        let locals = self
            .prepared_locals
            .last_mut()
            .expect("the collector always has an enclosing scope");

        if prepared {
            locals.insert(binding.ident.to_string());
        } else {
            locals.remove(&binding.ident.to_string());
        }
    }

    fn visit_macro(&mut self, invocation: &'ast syn::Macro) {
        // Macro bodies such as `vec![..]` or `assert_eq!(..)` hold ordinary expressions that syn
        // keeps as tokens.
        if let Ok(arguments) = invocation
            .parse_body_with(Punctuated::<syn::Expr, syn::Token![,]>::parse_terminated)
        {
            for argument in &arguments {
                self.visit_expr(argument);
            }
        }
    }

    fn visit_expr_call(&mut self, call: &'ast syn::ExprCall) {
        if let Some(constructor) = text_constructor(&call.func)
            && let [argument] = call.args.iter().collect::<Vec<_>>().as_slice()
            && self.is_prepared_text(argument)
        {
            let argument = argument.to_token_stream().to_string();

            self.violations
                .push(format!("{}: {constructor}::new({argument})", self.path));
        }

        syn::visit::visit_expr_call(self, call);
    }

    fn visit_expr_method_call(&mut self, call: &'ast syn::ExprMethodCall) {
        if self.renderer && call.method == "source" && call.args.is_empty() {
            let receiver = call.receiver.to_token_stream().to_string();

            self.violations
                .push(format!("{}: {receiver}.source()", self.path));
        }

        syn::visit::visit_expr_method_call(self, call);
    }
}

fn is_test_only(attributes: &[syn::Attribute]) -> bool {
    attributes.iter().any(|attribute| {
        attribute.path().is_ident("test")
            || attribute.path().is_ident("cfg")
                && attribute
                    .parse_args::<syn::Meta>()
                    .is_ok_and(|condition| condition.path().is_ident("test"))
    })
}

fn text_constructor(function: &syn::Expr) -> Option<&'static str> {
    let syn::Expr::Path(path) = function else {
        return None;
    };

    let mut segments = path.path.segments.iter().rev();

    if segments.next()?.ident != "new" {
        return None;
    }

    let owner = segments.next()?.ident.to_string();

    TEXT_CONSTRUCTORS
        .iter()
        .copied()
        .find(|constructor| owner == *constructor)
}

fn is_format_macro(invocation: &syn::Macro) -> bool {
    invocation
        .path
        .segments
        .last()
        .is_some_and(|segment| segment.ident == "format")
}

fn is_string_from(function: &syn::Expr) -> bool {
    let syn::Expr::Path(path) = function else {
        return false;
    };

    let mut segments = path.path.segments.iter().rev();

    segments.next().is_some_and(|segment| segment.ident == "from")
        && segments.next().is_some_and(|segment| segment.ident == "String")
}

#[cfg(test)]
mod tests {
    use super::source_violations;

    fn violations(source: &str) -> Vec<String> {
        let file = syn::parse_file(source).expect("test source must parse");

        source_violations("crates/example/src/lib.rs", &file, false)
    }

    #[test]
    fn literals_and_formatted_text_are_rejected_as_diagnostic_text() {
        let found = violations(
            r#"
            fn produce(name: &str) {
                let _ = DiagnosticName::new("value");
                let _ = bray_diagnostics::DiagnosticSnippet::new(&format!("{name}()"));
                let _ = DiagnosticForeignText::new("report".to_owned().as_str());
                let _ = DiagnosticName::new(&String::from("value"));
                let _ = vec![DiagnosticName::new(&std::format!("{name}"))];
                let prepared = format!("{name}.value");
                let _ = DiagnosticName::new(&prepared);
            }
            "#,
        );

        assert_eq!(found.len(), 6, "{found:?}");
    }

    #[test]
    fn domain_values_and_test_code_are_accepted() {
        let found = violations(
            r#"
            fn produce(name: &Symbol) {
                let _ = DiagnosticName::new(name.as_str());
            }

            #[cfg(test)]
            mod tests {
                fn fixture() {
                    let _ = DiagnosticName::new("value");
                }
            }

            #[cfg(test)]
            impl Fixture {
                fn name() -> DiagnosticName {
                    DiagnosticName::new("value")
                }
            }
            "#,
        );

        assert_eq!(found, Vec::<String>::new());
    }

    #[test]
    fn renderers_cannot_embed_complete_snippet_sources() {
        let file = syn::parse_file(
            r#"
            fn render(snippet: &DiagnosticSnippet) -> String {
                snippet.source().to_owned()
            }
            "#,
        )
        .expect("test source must parse");

        let found = source_violations("crates/bray-messages/src/render.rs", &file, true);

        assert_eq!(found.len(), 1, "{found:?}");
    }
}
