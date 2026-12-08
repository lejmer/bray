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

/// Methods whose failure carries nothing beyond the fact that it happened, or hands back a value that is not a failure,
/// with their argument counts. `None` accepts any count.
const INFORMATIONLESS_METHODS: &[(&str, Option<usize>)] = &[
    // An integer conversion or checked arithmetic fails only on overflow or an out-of-range value.
    ("try_into", Some(0)),
    // The failure of a binary search is the insertion index.
    ("binary_search", Some(1)),
    ("binary_search_by", Some(1)),
    ("binary_search_by_key", Some(2)),
    // An atomic update's failure is the current value.
    ("compare_exchange", Some(4)),
    ("compare_exchange_weak", Some(4)),
    ("fetch_update", Some(3)),
    ("try_update", Some(3)),
    // These hand back their input when it cannot be converted.
    ("into_string", Some(0)),
    // A path that does not start with the prefix is the whole failure.
    ("strip_prefix", Some(1)),
    // Allocation and borrow failures carry no further cause.
    ("try_reserve", Some(1)),
    ("try_reserve_exact", Some(1)),
    ("try_borrow", Some(0)),
    ("try_borrow_mut", Some(0)),
    // A closed channel is the whole failure, and a failed send hands back the message.
    ("recv", Some(0)),
    ("recv_timeout", Some(1)),
    ("send", Some(1)),
    ("try_recv", Some(0)),
    ("try_send", Some(1)),
];

/// Path functions whose failure carries nothing beyond the fact that it happened.
const INFORMATIONLESS_FUNCTIONS: &[&str] = &[
    "Arc::try_unwrap",
    "Layout::array",
    "Layout::from_size_align",
    "Rc::try_unwrap",
    // The host's parallelism is either known or not.
    "available_parallelism",
    "std::alloc::Layout::array",
    "std::alloc::Layout::from_size_align",
    "std::sync::Arc::try_unwrap",
    "std::thread::available_parallelism",
    "thread::available_parallelism",
];

/// Failure types that carry nothing beyond the fact that the operation failed.
const INFORMATIONLESS_TYPES: &[&str] = &[
    "()",
    "BorrowError",
    "BorrowMutError",
    "LayoutError",
    "RecvError",
    "StripPrefixError",
    "TryFromIntError",
    "TryFromSliceError",
    "TryReserveError",
];

/// Primitive types whose `try_from` and `from_str_radix` fail only on an out-of-range or malformed value.
const PRIMITIVE_TYPES: &[&str] = &[
    "char", "i128", "i16", "i32", "i64", "i8", "isize", "u128", "u16", "u32", "u64", "u8", "usize", "TextSize",
];

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum SourceClass {
    /// Lock, condition-variable, and thread-join results, whose failure is poisoning or a panic.
    Synchronization,
    /// Standard I/O and codec results, whose failure always describes what went wrong.
    Described,
    /// Results whose failure carries nothing beyond the fact that it happened.
    Informationless,
    /// Any other result, including one held in a variable.
    Unclassified,
}

/// The expression that produced a discarded result, after pass-through adapters are removed.
pub(super) struct Producer {
    pub(super) name: String,
    pub(super) class: SourceClass,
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
                    let Some(ast::Expr::PathExpr(callee)) = call.expr() else {
                        return Some(Self::unclassified("call"));
                    };

                    let path = without_generic_arguments(&compact(callee.syntax().text().to_string()));
                    let class = path_class(&path);

                    return Some(Self { name: format!("{path}()"), class });
                }
                ast::Expr::PathExpr(path) => return Some(Self::unclassified(&path.syntax().text().to_string())),
                ast::Expr::MacroExpr(call) => {
                    let name = call
                        .macro_call()
                        .and_then(|call| call.path())
                        .map(|path| path.syntax().text().to_string());

                    return Some(Self::unclassified(&format!("{}!", name.unwrap_or_default())));
                }
                _ => return Some(Self::unclassified("expression")),
            };
        }
    }

    fn unclassified(name: &str) -> Self {
        Self {
            name: name.to_owned(),
            class: SourceClass::Unclassified,
        }
    }
}

/// Classifies the source type of a `From` conversion.
pub(super) fn type_class(ty: &ast::Type) -> SourceClass {
    let path = compact(ty.syntax().text().to_string());
    let path = path.split('<').next().unwrap_or(&path);

    let (qualifier, name) = path.rsplit_once("::").unwrap_or(("", path));

    if name.ends_with("PoisonError") || name == "TryLockError" {
        return SourceClass::Synchronization;
    }

    if INFORMATIONLESS_TYPES.contains(&name) {
        return SourceClass::Informationless;
    }

    let crate_name = qualifier.split("::").next().unwrap_or(qualifier);

    let described = name == "Error"
        && (IO_QUALIFIERS.contains(&qualifier) || CODEC_CRATES.contains(&crate_name) || qualifier == "std::env");

    if described {
        SourceClass::Described
    } else {
        SourceClass::Unclassified
    }
}

fn method_class(name: &str, arguments: usize) -> SourceClass {
    if SYNCHRONIZATION_METHODS.contains(&(name, arguments)) {
        return SourceClass::Synchronization;
    }

    if IO_METHODS.contains(&(name, arguments)) {
        return SourceClass::Described;
    }

    let informationless = name.starts_with("checked_")
        || INFORMATIONLESS_METHODS
            .iter()
            .any(|&(method, count)| method == name && count.is_none_or(|count| count == arguments));

    if informationless {
        SourceClass::Informationless
    } else {
        SourceClass::Unclassified
    }
}

fn path_class(path: &str) -> SourceClass {
    if INFORMATIONLESS_FUNCTIONS.contains(&path) {
        return SourceClass::Informationless;
    }

    let Some((qualifier, function)) = path.rsplit_once("::") else {
        return SourceClass::Unclassified;
    };

    // Turbofish and array qualifiers such as `<[u8; 4]>::try_from` are removed before classification.
    let primitive = PRIMITIVE_TYPES.contains(&qualifier) || qualifier.is_empty();

    if (primitive && matches!(function, "try_from" | "from_str_radix")) || function.starts_with("checked_") {
        return SourceClass::Informationless;
    }

    let crate_name = qualifier.split("::").next().unwrap_or(qualifier);

    let environment = matches!(qualifier, "env" | "std::env") && ENVIRONMENT_FUNCTIONS.contains(&function);

    let temporary_file = crate_name == "tempfile";

    let codec = CODEC_CRATES.contains(&crate_name);

    if IO_QUALIFIERS.contains(&qualifier) || environment || temporary_file || codec {
        SourceClass::Described
    } else {
        SourceClass::Unclassified
    }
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
