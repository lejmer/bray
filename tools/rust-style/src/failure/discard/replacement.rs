//! Decides whether the code that replaces a failure keeps its cause, panics, or reports a failure.

use ra_ap_syntax::ast::HasName;
use ra_ap_syntax::{AstNode, NodeOrToken, SyntaxKind, SyntaxNode, ast};

/// Macros that end execution on an internal invariant failure.
const PANIC_MACROS: &[&str] = &["assert", "panic", "todo", "unimplemented", "unreachable"];

/// Functions that end execution without returning.
const DIVERGING_FUNCTIONS: &[&str] = &["abort", "resume_unwind"];

/// The bindings that a failure pattern introduces.
pub(super) enum Binding {
    /// The pattern binds nothing, such as `_` or a let-else that has no error pattern.
    Nothing,
    /// The pattern names the case it handles, such as `Cancelled` or `TryLockError::WouldBlock`.
    Named,
    /// The pattern binds these names.
    Names(Vec<String>),
}

impl Binding {
    pub(super) fn of(pattern: Option<&ast::Pat>) -> Self {
        let Some(pattern) = pattern else {
            return Self::Nothing;
        };

        if !matches!(pattern, ast::Pat::IdentPat(_) | ast::Pat::WildcardPat(_) | ast::Pat::RestPat(_)) {
            return Self::Named;
        }

        let names = std::iter::once(pattern.syntax().clone())
            .chain(pattern.syntax().descendants())
            .filter_map(ast::IdentPat::cast)
            .filter_map(|pattern| pattern.name())
            .map(|name| name.text().to_string())
            .collect::<Vec<_>>();

        if names.iter().any(|name| name.starts_with(char::is_uppercase)) {
            return Self::Named;
        }

        let names = names.into_iter().filter(|name| !name.starts_with('_')).collect::<Vec<_>>();

        if names.is_empty() {
            Self::Nothing
        } else {
            Self::Names(names)
        }
    }

    /// Returns whether some bound name is used by one of `uses`.
    pub(super) fn keeps_cause<'node>(&self, uses: impl IntoIterator<Item = &'node SyntaxNode>) -> bool {
        match self {
            Self::Nothing => false,
            Self::Named => true,
            Self::Names(names) => uses.into_iter().any(|node| names.iter().any(|name| references(node, name))),
        }
    }
}

/// Returns whether `replacement` ends execution unconditionally.
pub(super) fn panics(replacement: &SyntaxNode) -> bool {
    if let Some(block) = ast::BlockExpr::cast(replacement.clone()) {
        let Some(statements) = block.stmt_list() else {
            return false;
        };

        let statements = statements
            .statements()
            .filter_map(|statement| match statement {
                ast::Stmt::ExprStmt(statement) => statement.expr(),
                _ => None,
            })
            .chain(statements.tail_expr());

        return statements.into_iter().any(|expression| panics(expression.syntax()));
    }

    if let Some(macro_expression) = ast::MacroExpr::cast(replacement.clone()) {
        return macro_expression
            .macro_call()
            .and_then(|call| call.path())
            .and_then(|path| path.segment())
            .is_some_and(|segment| PANIC_MACROS.contains(&segment.syntax().text().to_string().as_str()));
    }

    if let Some(call) = ast::CallExpr::cast(replacement.clone()) {
        return call
            .expr()
            .and_then(|callee| ast::PathExpr::cast(callee.syntax().clone()))
            .and_then(|callee| callee.path())
            .and_then(|path| path.segment())
            .is_some_and(|segment| DIVERGING_FUNCTIONS.contains(&segment.syntax().text().to_string().as_str()));
    }

    false
}

/// Returns whether `guard` limits the replacement to a `Drop` that runs while the thread unwinds.
pub(super) fn runs_while_unwinding(guard: &SyntaxNode) -> bool {
    let text = guard
        .text()
        .to_string()
        .chars()
        .filter(|character| !character.is_whitespace())
        .collect::<String>();

    text.ends_with("thread::panicking()")
}

/// Returns whether `replacement` names a declared poisoning contract.
pub(super) fn names_poisoning(replacement: &SyntaxNode) -> bool {
    identifiers(replacement).any(|identifier| identifier.to_ascii_lowercase().contains("poison"))
}

/// Returns whether `replacement` produces a failure rather than a success value.
pub(super) fn reports_failure(replacement: &SyntaxNode) -> bool {
    identifiers(replacement).any(|identifier| identifier == "Err")
}

fn identifiers(node: &SyntaxNode) -> impl Iterator<Item = String> {
    node.descendants_with_tokens()
        .filter_map(NodeOrToken::into_token)
        .filter(|token| token.kind() == SyntaxKind::IDENT)
        .map(|token| token.text().to_owned())
}

/// Returns whether `node` uses `name` as a value, including inside macro arguments and inline format arguments.
fn references(node: &SyntaxNode, name: &str) -> bool {
    node.descendants_with_tokens().any(|element| match element {
        NodeOrToken::Node(node) => {
            ast::NameRef::cast(node).is_some_and(|reference| reference.text() == name && is_value_use(&reference))
        }
        NodeOrToken::Token(token) => match token.kind() {
            SyntaxKind::IDENT => {
                token.text() == name && token.parent().is_some_and(|parent| ast::TokenTree::can_cast(parent.kind()))
            }
            SyntaxKind::STRING => {
                let text = token.text();

                text.contains(&format!("{{{name}}}")) || text.contains(&format!("{{{name}:"))
            }
            _ => false,
        },
    })
}

/// Distinguishes a variable use from a field or method name that happens to share its spelling.
fn is_value_use(reference: &ast::NameRef) -> bool {
    let Some(parent) = reference.syntax().parent() else {
        return false;
    };

    if ast::PathSegment::can_cast(parent.kind()) {
        return true;
    }

    ast::RecordExprField::cast(parent).is_some_and(|field| field.expr().is_none())
}
