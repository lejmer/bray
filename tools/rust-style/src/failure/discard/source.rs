//! Classifies the call that produced a discarded failure.

use ra_ap_syntax::AstNode;
use ra_ap_syntax::ast::{self, HasArgList};

/// Methods that pass a result through without changing where its failure came from.
const PASS_THROUGH_METHODS: &[&str] = &[
    "and_then", "as_deref", "as_mut", "as_ref", "cloned", "copied", "inspect", "map",
];

/// Synchronization methods whose failure reports poisoning or a panicked thread, with their argument counts.
const SYNCHRONIZATION_METHODS: &[(&str, usize)] = &[
    ("into_inner", 0),
    ("join", 0),
    ("lock", 0),
    ("read", 0),
    ("try_lock", 0),
    ("wait", 1),
    ("wait_timeout", 2),
    ("wait_timeout_while", 3),
    ("wait_while", 2),
    ("write", 0),
];

/// Standard I/O methods, with their argument counts.
const IO_METHODS: &[(&str, usize)] = &[
    ("canonicalize", 0),
    ("flush", 0),
    ("kill", 0),
    ("metadata", 0),
    ("output", 0),
    ("read", 1),
    ("read_dir", 0),
    ("read_exact", 1),
    ("read_line", 1),
    ("read_to_end", 1),
    ("read_to_string", 1),
    ("seek", 1),
    ("set_len", 1),
    ("spawn", 0),
    ("status", 0),
    ("symlink_metadata", 0),
    ("sync_all", 0),
    ("sync_data", 0),
    ("try_wait", 0),
    ("wait", 0),
    ("wait_with_output", 0),
    ("write", 1),
    ("write_all", 1),
    ("write_fmt", 1),
];

/// Path qualifiers whose fallible functions report a standard I/O failure.
const IO_QUALIFIERS: &[&str] = &[
    "File",
    "OpenOptions",
    "fs",
    "fs::File",
    "fs::OpenOptions",
    "io",
    "std::fs",
    "std::fs::File",
    "std::fs::OpenOptions",
    "std::io",
];

/// Standard environment functions that report an I/O or decoding failure.
const ENVIRONMENT_FUNCTIONS: &[&str] = &["current_dir", "current_exe", "var"];

/// Crates whose encoding and decoding failures always describe the malformed input.
const CODEC_CRATES: &[&str] = &["serde_json", "toml", "zstd"];

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum SourceClass {
    /// Lock, condition-variable, and thread-join results, whose failure is poisoning or a panic.
    Synchronization,
    /// Standard I/O and codec results, whose failure always describes what went wrong.
    Described,
}

/// The call that produced a discarded result, after pass-through adapters are removed.
pub(super) struct Producer {
    pub(super) name: String,
    pub(super) class: Option<SourceClass>,
}

impl Producer {
    pub(super) fn of(expression: Option<ast::Expr>) -> Option<Self> {
        let mut expression = expression?;

        loop {
            expression = match expression {
                ast::Expr::AwaitExpr(inner) => inner.expr()?,
                ast::Expr::ParenExpr(inner) => inner.expr()?,
                ast::Expr::TryExpr(inner) => inner.expr()?,
                ast::Expr::MethodCallExpr(call) => {
                    let name = call.name_ref()?.text().to_string();

                    if PASS_THROUGH_METHODS.contains(&name.as_str()) {
                        call.receiver()?
                    } else {
                        let arguments = call.arg_list().map_or(0, |arguments| arguments.args().count());
                        let class = method_class(&name, arguments);

                        return Some(Self { name: format!("{name}()"), class });
                    }
                }
                ast::Expr::CallExpr(call) => {
                    let ast::Expr::PathExpr(callee) = call.expr()? else {
                        return None;
                    };

                    let path = without_generic_arguments(&compact(callee.syntax().text().to_string()));
                    let class = path_class(&path);

                    return Some(Self { name: format!("{path}()"), class });
                }
                _ => return None,
            };
        }
    }
}

/// Classifies the source type of a `From` conversion.
pub(super) fn type_class(ty: &ast::Type) -> Option<SourceClass> {
    let path = compact(ty.syntax().text().to_string());
    let path = path.split('<').next().unwrap_or(&path);

    let (qualifier, name) = path.rsplit_once("::").unwrap_or(("", path));


    if name.ends_with("PoisonError") || name == "TryLockError" {
        return Some(SourceClass::Synchronization);
    }

    let crate_name = qualifier.split("::").next().unwrap_or(qualifier);

    let described = name == "Error"
        && (IO_QUALIFIERS.contains(&qualifier) || CODEC_CRATES.contains(&crate_name) || qualifier == "std::env");

    described.then_some(SourceClass::Described)
}

fn method_class(name: &str, arguments: usize) -> Option<SourceClass> {
    if SYNCHRONIZATION_METHODS.contains(&(name, arguments)) {
        return Some(SourceClass::Synchronization);
    }

    IO_METHODS.contains(&(name, arguments)).then_some(SourceClass::Described)
}

fn path_class(path: &str) -> Option<SourceClass> {
    let (qualifier, function) = path.rsplit_once("::")?;

    let crate_name = qualifier.split("::").next().unwrap_or(qualifier);

    let environment = matches!(qualifier, "env" | "std::env") && ENVIRONMENT_FUNCTIONS.contains(&function);

    let temporary_file = crate_name == "tempfile";

    let codec = CODEC_CRATES.contains(&crate_name);

    (IO_QUALIFIERS.contains(&qualifier) || environment || temporary_file || codec).then_some(SourceClass::Described)
}

fn compact(text: String) -> String {
    text.chars().filter(|character| !character.is_whitespace()).collect()
}

/// Removes turbofish arguments such as `::<Value>`, which do not change where a failure comes from.
fn without_generic_arguments(path: &str) -> String {
    let mut depth = 0_usize;
    let mut result = String::new();

    for character in path.chars() {
        match character {
            '<' => depth += 1,
            '>' => depth = depth.saturating_sub(1),
            _ if depth == 0 => result.push(character),
            _ => {}
        }
    }

    result.replace("::::", "::").trim_end_matches("::").to_owned()
}
