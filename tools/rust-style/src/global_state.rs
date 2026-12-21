//! Requires a reason for every production static that can change after it's initialized.

use ra_ap_syntax::{AstNode, NodeOrToken, SyntaxKind, SyntaxNode, TextRange, ast};

use super::diagnostic::{Diagnostic, Rule};
use super::source::range_is_test_only;

/// Standard types whose value can change through a shared reference. Atomic types are recognized by their prefix.
const INTERIOR_MUTABILITY: [&str; 12] = [
    "Cell",
    "Condvar",
    "LazyCell",
    "LazyLock",
    "Mutex",
    "Once",
    "OnceCell",
    "OnceLock",
    "RefCell",
    "RwLock",
    "SyncUnsafeCell",
    "UnsafeCell",
];

pub(super) fn check(file: &ast::SourceFile, test_ranges: &[TextRange]) -> Vec<Diagnostic> {
    let mut diagnostics = Vec::new();

    for node in file.syntax().descendants().filter(is_static_owner) {
        let range = node.text_range();

        if range_is_test_only(range, test_ranges) {
            continue;
        }

        for (name, name_range) in mutable_statics(&node) {
            diagnostics.push(
                Diagnostic::new(Rule::GlobalMutableState, name_range.start())
                    .with_message(format!("static `{name}` holds state that can change"))
                    .with_help(
                        "pass the state to the code that needs it; when it has to be global, add a source exemption \
                         that says why",
                    )
                    .for_item(range),
            );
        }
    }

    diagnostics
}

/// Returns whether a node is a `static` item or a `thread_local!` call, which hold the statics that this rule checks.
pub(super) fn is_static_owner(node: &SyntaxNode) -> bool {
    ast::Static::can_cast(node.kind())
        || ast::MacroCall::cast(node.clone())
            .and_then(|call| call.path()?.segment()?.name_ref())
            .is_some_and(|name| name.text() == "thread_local")
}

/// Finds the statics by their tokens, because the body of `thread_local!` has no syntax nodes for them.
fn mutable_statics(node: &SyntaxNode) -> Vec<(String, TextRange)> {
    let mut statics = Vec::new();

    let mut tokens = node
        .descendants_with_tokens()
        .filter_map(NodeOrToken::into_token)
        .filter(|token| !token.kind().is_trivia());

    while let Some(token) = tokens.next() {
        if token.kind() != SyntaxKind::STATIC_KW {
            continue;
        }

        let declaration = tokens
            .by_ref()
            .take_while(|token| !matches!(token.kind(), SyntaxKind::EQ | SyntaxKind::SEMICOLON))
            .collect::<Vec<_>>();

        let changes = declaration.iter().any(|token| match token.kind() {
            SyntaxKind::MUT_KW => true,
            SyntaxKind::IDENT => has_interior_mutability(token.text()),
            _ => false,
        });

        if let Some(name) = declaration.iter().find(|token| token.kind() == SyntaxKind::IDENT)
            && changes
        {
            statics.push((name.text().to_owned(), name.text_range()));
        }
    }

    statics
}

fn has_interior_mutability(name: &str) -> bool {
    INTERIOR_MUTABILITY.contains(&name)
        || name
            .strip_prefix("Atomic")
            .is_some_and(|kind| kind.starts_with(|first: char| first.is_ascii_uppercase()))
}

#[cfg(test)]
mod tests {
    use ra_ap_syntax::{Edition, SourceFile};

    use super::check;
    use crate::source::test_only_ranges;

    fn messages(source: &str) -> Vec<String> {
        let file = SourceFile::parse(source, Edition::Edition2024).tree();

        check(&file, &test_only_ranges(&file, source))
            .into_iter()
            .map(|diagnostic| diagnostic.message)
            .collect()
    }

    #[test]
    fn statics_that_can_change_are_reported() {
        for (source, name) in [
            ("static NEXT: AtomicU64 = AtomicU64::new(0);", "NEXT"),
            (
                "pub(crate) static ROOTS: std::sync::Mutex<Vec<u8>> = Mutex::new(Vec::new());",
                "ROOTS",
            ),
            ("static CACHE: OnceLock<String> = OnceLock::new();", "CACHE"),
            ("static HELD: ManuallyDrop<RefCell<u8>> = value();", "HELD"),
            ("static SLOTS: [AtomicUsize; 2] = value();", "SLOTS"),
            ("static mut COUNT: u8 = 0;", "COUNT"),
            ("fn run() { static DEPTH: Cell<u8> = Cell::new(0); }", "DEPTH"),
            (
                "thread_local! {\r\n    static DEPTH: Cell<u8> = const { Cell::new(0) };\r\n}",
                "DEPTH",
            ),
        ] {
            assert_eq!(
                messages(source),
                [format!("static `{name}` holds state that can change")],
                "{source}"
            );
        }
    }

    #[test]
    fn each_static_of_a_thread_local_call_is_reported() {
        let source =
            "std::thread_local! { static A: Cell<u8> = Cell::new(0); static B: RefCell<u8> = RefCell::new(0); }";

        assert_eq!(messages(source).len(), 2);
    }

    #[test]
    fn constant_data_and_tests_are_accepted() {
        for source in [
            "static NAMES: [&str; 2] = [\"Mutex\", \"Cell\"];",
            "static ALLOCATOR: Allocator = Allocator;",
            "static SHAPE: AtomicityTable = AtomicityTable::new();",
            "const LIMIT: Cell<u8> = Cell::new(0);",
            "fn first(names: &'static Mutex<u8>) {}",
            "#[cfg(test)]\nmod tests { static COUNT: AtomicU8 = AtomicU8::new(0); }",
            "#[cfg(test)]\nthread_local! { static COUNT: Cell<u8> = Cell::new(0); }",
        ] {
            assert_eq!(messages(source), Vec::<String>::new(), "{source}");
        }
    }
}
