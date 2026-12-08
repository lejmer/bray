//! Finds the places where production code discards a failure, and reports those that lose a cause.

use std::path::Path;

use ra_ap_syntax::ast::{HasArgList, HasName};
use ra_ap_syntax::{AstNode, SyntaxNode, TextRange, TextSize, ast};

use super::replacement::{self, Binding};
use super::source::{self, Producer, SourceClass};
use crate::diagnostic::{Diagnostic, Rule};
use crate::source::{is_test_source, range_is_test_only, test_only_ranges};

/// Result methods whose closure receives the failure, or a placeholder for it.
const CLOSURE_HANDLERS: &[&str] = &["map_err", "map_or_else", "unwrap_or_else"];

/// Result methods that replace a failure with a value given up front.
const VALUE_HANDLERS: &[&str] = &["map_or", "unwrap_or", "unwrap_or_default"];

/// Option methods that turn the absence produced by `.ok()` into a failure.
const ABSENCE_FAILURES: &[&str] = &["ok_or", "ok_or_else"];

pub(crate) fn check(path: &Path, source: &str, file: &ast::SourceFile) -> Vec<Diagnostic> {
    if is_test_source(path) || is_fixture_source(path) {
        return Vec::new();
    }

    let test_ranges = test_only_ranges(file, source);

    file.syntax()
        .descendants()
        .filter_map(|node| Discard::find(&node))
        .filter(|discard| !range_is_test_only(discard.range, &test_ranges))
        .filter_map(Discard::finding)
        .collect()
}

/// Returns whether `node` replaces a failure without using it, as the code that a discard site runs in its place.
pub(in crate::failure) fn erases_failure(node: &SyntaxNode) -> bool {
    node.ancestors()
        .skip(1)
        .filter_map(|ancestor| Discard::find(&ancestor))
        .find(|discard| {
            discard
                .replacement
                .as_ref()
                .is_some_and(|replacement| replacement.text_range().contains_range(node.text_range()))
        })
        .is_some_and(|discard| !discard.binding.keeps_cause([node]))
}

/// Returns whether `path` is an input to tests or benchmarks, whose failures never reach a user.
fn is_fixture_source(path: &Path) -> bool {
    path.components().any(|component| component.as_os_str() == "fixtures")
}

/// One place where a failure is replaced by other code or by a plain value.
struct Discard {
    range: TextRange,
    offset: TextSize,
    producer: String,
    class: SourceClass,
    /// The form turns the result into a plain value, such as `.ok()`, which is how an unclassified result is queried.
    adapter: bool,
    binding: Binding,
    guard: Option<SyntaxNode>,
    replacement: Option<SyntaxNode>,
    reports_failure: bool,
}

impl Discard {
    fn find(node: &SyntaxNode) -> Option<Self> {
        if let Some(call) = ast::MethodCallExpr::cast(node.clone()) {
            return Self::method(&call);
        }

        if let Some(arm) = ast::MatchArm::cast(node.clone()) {
            return Self::match_arm(&arm);
        }

        if let Some(statement) = ast::LetStmt::cast(node.clone()) {
            return Self::let_else(&statement);
        }

        if let Some(expression) = ast::IfExpr::cast(node.clone()) {
            return Self::if_let(&expression);
        }

        if let Some(expression) = ast::WhileExpr::cast(node.clone()) {
            return Self::while_let(&expression);
        }

        ast::Fn::cast(node.clone()).and_then(|function| Self::from_conversion(&function))
    }

    fn method(call: &ast::MethodCallExpr) -> Option<Self> {
        let name = call.name_ref()?.text().to_string();
        let arguments = call.arg_list()?.args().collect::<Vec<_>>();
        let producer = Producer::of(call.receiver())?;
        let mut discard = Self::new(call.syntax(), call.name_ref()?.syntax().text_range().start(), producer);

        if CLOSURE_HANDLERS.contains(&name.as_str()) {
            let ast::Expr::ClosureExpr(closure) = arguments.first()? else {
                return None;
            };

            let parameters = closure.param_list()?.params().collect::<Vec<_>>();

            let [parameter] = parameters.as_slice() else {
                return None;
            };

            discard.binding = Binding::of(parameter.pat().as_ref());
            discard.replacement = closure.body().map(|body| body.syntax().clone());

            // An annotated parameter such as `|_: TryReserveError|` states which failure is dropped.
            if parameter
                .ty()
                .is_some_and(|ty| source::type_class(&ty) == SourceClass::Informationless)
            {
                discard.class = SourceClass::Informationless;
            }

            discard.reports_failure = name == "map_err";

            return Some(discard);
        }

        if VALUE_HANDLERS.contains(&name.as_str()) {
            discard.replacement = arguments.first().map(|argument| argument.syntax().clone());
            discard.adapter = true;

            return Some(discard);
        }

        if name == "filter_map"
            && arguments
                .first()
                .is_some_and(|argument| compact(argument.syntax()) == "Result::ok")
        {
            discard.adapter = true;

            return Some(discard);
        }

        if !arguments.is_empty() {
            return None;
        }

        discard.adapter = true;

        match name.as_str() {
            "ok" => {
                let consumer = call.syntax().parent().and_then(ast::MethodCallExpr::cast);

                let failure = consumer.filter(|consumer| {
                    consumer
                        .name_ref()
                        .is_some_and(|name| ABSENCE_FAILURES.contains(&name.text().as_str()))
                });

                if let Some(failure) = failure {
                    discard.replacement = failure.arg_list()?.args().next().map(|argument| argument.syntax().clone());
                    discard.reports_failure = true;
                }

                Some(discard)
            }
            "is_err" | "is_ok" => {
                discard.replacement = failure_branch(call, name == "is_err");
                discard.reports_failure = discard.replacement.as_ref().is_some_and(replacement::reports_failure);

                Some(discard)
            }
            // Flattening an iterator of results skips every failure.
            "flatten" => Some(discard),
            _ => None,
        }
    }

    fn match_arm(arm: &ast::MatchArm) -> Option<Self> {
        let pattern = arm.pat()?;
        let pattern_text = pattern.syntax().text().to_string();
        let match_expression = arm.syntax().ancestors().find_map(ast::MatchExpr::cast)?;

        let error_pattern = if pattern_text.starts_with("Err(") {
            ast::TupleStructPat::cast(pattern.syntax().clone())?.fields().next()
        } else if pattern_text == "_" && matches_success_only(&match_expression) {
            None
        } else {
            return None;
        };

        let producer = Producer::of(match_expression.expr())?;
        let mut discard = Self::new(arm.syntax(), arm.syntax().text_range().start(), producer);

        discard.binding = Binding::of(error_pattern.as_ref());
        discard.guard = arm.guard().map(|guard| guard.syntax().clone());
        discard.replacement = arm.expr().map(|expression| expression.syntax().clone());
        discard.reports_failure = discard.replacement.as_ref().is_some_and(replacement::reports_failure);

        Some(discard)
    }

    fn let_else(statement: &ast::LetStmt) -> Option<Self> {
        let else_branch = statement.let_else()?.block_expr()?;

        if !statement.pat()?.syntax().text().to_string().starts_with("Ok(") {
            return None;
        }

        let producer = Producer::of(statement.initializer())?;
        let mut discard = Self::new(statement.syntax(), statement.syntax().text_range().start(), producer);

        discard.reports_failure = replacement::reports_failure(else_branch.syntax());
        discard.replacement = Some(else_branch.syntax().clone());

        Some(discard)
    }

    fn if_let(expression: &ast::IfExpr) -> Option<Self> {
        let ast::Expr::LetExpr(condition) = expression.condition()? else {
            return None;
        };

        let pattern = condition.pat()?;
        let pattern_text = pattern.syntax().text().to_string();

        let (error_pattern, replacement) = if pattern_text.starts_with("Ok(") {
            (None, expression.else_branch().map(|branch| branch.syntax().clone()))
        } else if pattern_text.starts_with("Err(") {
            let error_pattern = ast::TupleStructPat::cast(pattern.syntax().clone())?.fields().next();

            (error_pattern, Some(expression.then_branch()?.syntax().clone()))
        } else {
            return None;
        };

        let producer = Producer::of(condition.expr())?;
        let mut discard = Self::new(expression.syntax(), expression.syntax().text_range().start(), producer);

        discard.binding = Binding::of(error_pattern.as_ref());
        discard.reports_failure = replacement.as_ref().is_some_and(replacement::reports_failure);

        // Without an `else`, the failure is ignored the way `.ok()` ignores it.
        discard.adapter = replacement.is_none();
        discard.replacement = replacement;

        Some(discard)
    }

    fn while_let(expression: &ast::WhileExpr) -> Option<Self> {
        let ast::Expr::LetExpr(condition) = expression.condition()? else {
            return None;
        };

        if !condition.pat()?.syntax().text().to_string().starts_with("Ok(") {
            return None;
        }

        let producer = Producer::of(condition.expr())?;
        let mut discard = Self::new(expression.syntax(), expression.syntax().text_range().start(), producer);

        // The loop ends on a failure the way it ends on success.
        discard.adapter = true;

        Some(discard)
    }

    fn from_conversion(function: &ast::Fn) -> Option<Self> {
        if function.name()?.text() != "from" {
            return None;
        }

        let implementation = function.syntax().ancestors().find_map(ast::Impl::cast)?;

        if !implementation.trait_()?.syntax().text().to_string().starts_with("From") {
            return None;
        }

        let parameter = function.param_list()?.params().next()?;
        let source_type = parameter.ty()?;

        Some(Self {
            range: function.syntax().text_range(),
            offset: function.name()?.syntax().text_range().start(),
            producer: format!("From<{}>", source_type.syntax().text()),
            class: source::type_class(&source_type),
            adapter: false,
            binding: Binding::of(parameter.pat().as_ref()),
            guard: None,
            replacement: function.body().map(|body| body.syntax().clone()),
            reports_failure: true,
        })
    }

    fn new(node: &SyntaxNode, offset: TextSize, producer: Producer) -> Self {
        Self {
            range: node.text_range(),
            offset,
            producer: producer.name,
            class: producer.class,
            adapter: false,
            binding: Binding::Nothing,
            guard: None,
            replacement: None,
            reports_failure: false,
        }
    }

    fn finding(self) -> Option<Diagnostic> {
        let class = self.class;

        match class {
            SourceClass::Informationless => return None,
            // An unclassified result is often queried for success, so an adapter is a finding only when the plain
            // value is turned into a failure.
            SourceClass::Unclassified if self.adapter && !self.reports_failure => return None,
            SourceClass::Synchronization | SourceClass::Described | SourceClass::Unclassified => {}
        }

        if self.binding.keeps_cause(self.guard.iter().chain(&self.replacement)) {
            return None;
        }

        if self.guard.as_ref().is_some_and(replacement::runs_while_unwinding) {
            return None;
        }

        if let Some(replacement) = &self.replacement {
            if replacement::panics(replacement) {
                return None;
            }

            if class == SourceClass::Synchronization && replacement::names_poisoning(replacement) {
                return None;
            }
        }

        let producer = &self.producer;

        let diagnostic = Diagnostic::new(Rule::DiscardedFailureCause, self.offset).for_expression(self.range);

        let diagnostic = if self.reports_failure {
            diagnostic
                .with_message(format!(
                    "failure from `{producer}` is discarded; the failure produced here does not carry it"
                ))
                .with_help(
                    "carry the error in the produced failure, or panic with context if this failure means a compiler bug",
                )
        } else {
            diagnostic
                .with_message(format!(
                    "failure from `{producer}` is discarded and execution continues as if it succeeded"
                ))
                .with_help("propagate the failure with its cause, or panic with context if it cannot happen")
        };

        Some(diagnostic)
    }
}

fn compact(node: &SyntaxNode) -> String {
    node.text()
        .to_string()
        .chars()
        .filter(|character| !character.is_whitespace())
        .collect()
}

/// Returns whether a match has an `Ok` arm and no `Err` arm, so that its wildcard arm handles the failure.
fn matches_success_only(expression: &ast::MatchExpr) -> bool {
    let patterns = expression
        .match_arm_list()
        .into_iter()
        .flat_map(|arms| arms.arms())
        .filter_map(|arm| arm.pat())
        .map(|pattern| pattern.syntax().text().to_string())
        .collect::<Vec<_>>();

    patterns.iter().any(|pattern| pattern.starts_with("Ok("))
        && !patterns.iter().any(|pattern| pattern.starts_with("Err("))
}

/// Returns the branch of an `if` that runs when a `.is_err()` or `.is_ok()` condition reports a failure.
fn failure_branch(call: &ast::MethodCallExpr, failure_when_true: bool) -> Option<SyntaxNode> {
    // A check inside a closure, such as `.any(|item| item.is_ok())`, answers the closure, not the `if`.
    let condition = call
        .syntax()
        .ancestors()
        .take_while(|ancestor| !ast::ClosureExpr::can_cast(ancestor.kind()))
        .find_map(|ancestor| {
            let parent = ancestor.parent().and_then(ast::IfExpr::cast)?;

            (parent.condition()?.syntax() == &ancestor).then_some(parent)
        })?;

    let negated = call
        .syntax()
        .parent()
        .and_then(ast::PrefixExpr::cast)
        .is_some_and(|prefix| prefix.op_kind() == Some(ast::UnaryOp::Not));

    if failure_when_true != negated {
        condition.then_branch().map(|branch| branch.syntax().clone())
    } else {
        condition.else_branch().map(|branch| branch.syntax().clone())
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use ra_ap_syntax::{Edition, SourceFile};

    use super::check;
    use crate::diagnostic::{Diagnostic, Rule};
    use crate::exemption;

    fn findings(source: &str) -> Vec<Diagnostic> {
        let file = SourceFile::parse(source, Edition::Edition2024).tree();

        exemption::apply(source, &file, check(Path::new("src/example.rs"), source, &file))
    }

    fn lines(source: &str) -> Vec<usize> {
        findings(source)
            .into_iter()
            .map(|diagnostic| {
                assert_eq!(diagnostic.rule, Rule::DiscardedFailureCause);

                source[..usize::from(diagnostic.offset)].matches('\n').count()
            })
            .collect()
    }

    #[test]
    fn every_discard_form_over_a_described_source_is_reported() {
        let source = r#"
fn discards(path: &Path) -> Result<Option<Vec<u8>>, LoadError> {
    std::fs::read(path).map_err(|_| LoadError::Read)?;
    std::fs::read(path).map_err(|error| LoadError::Read)?;
    match std::fs::read(path) { Ok(bytes) => {} Err(_) => return Err(LoadError::Read) }
    match std::fs::read(path) { Ok(bytes) => {} _ => return Ok(None) }
    let bytes = std::fs::read(path).ok();
    let Ok(bytes) = std::fs::read(path) else { return Ok(None); };
    if let Err(_) = std::fs::read(path) { return Err(LoadError::Read); }
    let bytes = std::fs::read(path).unwrap_or_else(|_| Vec::new());
    if std::fs::read(path).is_err() { return Err(LoadError::Read); }
    let bytes = serde_json::from_slice::<Value>(&bytes).ok().ok_or(LoadError::Read)?;
    Ok(None)
}

impl From<std::io::Error> for LoadError {
    fn from(_: std::io::Error) -> Self {
        Self::Read
    }
}
"#;

        assert_eq!(lines(source), [2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 16]);
    }

    #[test]
    fn messages_distinguish_a_vague_failure_from_continuing_as_success() {
        let source = r#"
fn discards(path: &Path) -> Result<Vec<u8>, LoadError> {
    std::fs::read(path).map_err(|_| LoadError::Read)?;
    Ok(std::fs::read(path).unwrap_or_default())
}
"#;

        let messages = findings(source)
            .into_iter()
            .map(|diagnostic| diagnostic.message)
            .collect::<Vec<_>>();

        assert_eq!(
            messages,
            [
                "failure from `std::fs::read()` is discarded; the failure produced here does not carry it",
                "failure from `std::fs::read()` is discarded and execution continues as if it succeeded",
            ]
        );
    }

    #[test]
    fn handlers_that_keep_the_cause_or_name_the_handled_case_are_accepted() {
        let source = r#"
fn keeps(path: &Path, file: &File) -> Result<(), LoadError> {
    std::fs::read(path).map_err(|error| LoadError::Read(error.kind()))?;
    std::fs::read(path).map_err(|error| LoadError::Message(format!("could not read: {error}")))?;
    std::fs::read(path).map_err(LoadError::Read)?;
    match std::fs::metadata(path) {
        Ok(_) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(LoadError::Read(error.kind())),
    }
    match file.try_lock() {
        Ok(()) => {}
        Err(TryLockError::WouldBlock) => {}
        Err(TryLockError::Error(error)) => return Err(LoadError::Lock(error.kind())),
    }
    Ok(())
}
"#;

        assert_eq!(lines(source), []);
    }

    #[test]
    fn panicking_replacements_and_unwinding_guards_are_accepted() {
        let source = r#"
fn invariants(state: &Mutex<State>, bytes: &[u8]) {
    let state = state.lock().unwrap_or_else(|_| panic!("state must remain available"));
    let text = serde_json::to_string(bytes).map_err(|_| unreachable!("bytes serialize"));
    let Ok(state) = state.lock() else {
        assert!(std::thread::panicking(), "state must remain available");
        return;
    };
    match state.write() {
        Ok(state) => {}
        Err(_) if std::thread::panicking() => return,
        Err(cause) => panic!("state must remain available: {cause}"),
    }
    let output = handle.join().unwrap_or_else(|payload| std::panic::resume_unwind(payload));
}
"#;

        assert_eq!(lines(source), []);
    }

    #[test]
    fn only_synchronization_failures_may_map_to_a_poisoning_contract() {
        let source = r#"
fn poisoning(state: &Mutex<State>, path: &Path) -> Result<(), RuntimeError> {
    let state = state.lock().map_err(|_| RuntimeError::SynchronizationPoisoned)?;
    let state = event.wait(state).map_err(|_| poisoned_event(Operation::Event))?;
    let bytes = std::fs::read(path).map_err(|_| RuntimeError::SynchronizationPoisoned)?;
    Ok(())
}
"#;

        assert_eq!(lines(source), [4]);
    }

    #[test]
    fn unclassified_producers_are_reported_when_their_failure_is_replaced() {
        let source = r#"
fn unclassified(data: &[u8], value: &str, entries: Entries) -> Result<(), LoadError> {
    let file = object::File::parse(data).map_err(|_| LoadError::Object)?;
    let value = value.parse::<u32>().map_err(|_| LoadError::Number)?;
    let entry = entries.next_entry().map_err(|_| LoadError::Entry)?;
    let entry = match entries.next_entry() { Ok(entry) => entry, Err(_) => return Ok(()) };
    Ok(())
}
"#;

        assert_eq!(lines(source), [2, 3, 4, 5]);
    }

    #[test]
    fn informationless_sources_are_not_reported() {
        let source = r#"
fn informationless(values: &[u32], value: usize, queue: &Receiver<u32>, path: &Path) -> Result<(), LoadError> {
    let count = u32::try_from(value).map_err(|_| LoadError::TooLarge)?;
    let count: u32 = value.try_into().map_err(|_| LoadError::TooLarge)?;
    let total = value.checked_add(1).ok_or(LoadError::TooLarge)?;
    let index = values.binary_search(&1).unwrap_or_else(|insertion| insertion);
    let reserved = Vec::<u8>::new().try_reserve(value).map_err(|_| LoadError::TooLarge)?;
    let message = queue.recv().map_err(|_| LoadError::Closed)?;
    let relative = path.strip_prefix(root).map_err(|_| LoadError::Outside)?;
    let workers = std::thread::available_parallelism().map_or(1, NonZeroUsize::get);
    let shared = Arc::try_unwrap(shared).map_err(|_| LoadError::Shared)?;
    let space = AddressSpace::try_from(value).map_err(|_: ()| LoadError::TooLarge)?;
    let narrow = T::try_from(value).map_err(|_: TryFromIntError| LoadError::TooLarge)?;
    Ok(())
}
"#;

        assert_eq!(lines(source), []);
    }

    #[test]
    fn adapters_over_unclassified_sources_are_reported_only_when_they_report_a_failure() {
        let source = r#"
fn adapters(value: &str, entries: Entries) -> Result<Option<u32>, LoadError> {
    let parsed = value.parse::<u32>().ok();
    let valid = value.parse::<u32>().is_ok();
    if let Ok(entry) = entries.next_entry() { record(entry); }
    while let Ok(entry) = entries.next_entry() { record(entry); }
    let entries = entries.all().into_iter().flatten();
    let number = value.parse::<u32>().ok().ok_or(LoadError::Number)?;
    if value.parse::<u32>().is_err() { return Err(LoadError::Number); }
    Ok(parsed)
}
"#;

        assert_eq!(lines(source), [7, 8]);
    }

    #[test]
    fn iteration_forms_over_a_described_source_are_reported() {
        let source = r#"
fn iterations(directory: &Path) -> Vec<DirEntry> {
    if let Ok(entries) = std::fs::read_dir(directory) { record(entries); }
    while let Ok(line) = reader.read_line(&mut buffer) { record(line); }
    let entries = std::fs::read_dir(directory)?.filter_map(Result::ok);
    let entries = Some(std::fs::read_dir(directory).ok()).flatten();
    Vec::new()
}
"#;

        assert_eq!(lines(source), [2, 3, 4, 5]);
    }

    #[test]
    fn test_only_code_is_not_checked_and_exemptions_suppress_findings() {
        let source = r#"
fn exempted(path: &Path) -> Option<Vec<u8>> {
    // rust-style: allow(discarded-failure-cause, reason = "the caller reports the absent file with its path")
    std::fs::read(path).ok()
}

#[cfg(test)]
mod tests {
    fn fixture(path: &Path) -> Option<Vec<u8>> {
        std::fs::read(path).ok()
    }
}
"#;

        assert_eq!(lines(source), []);
    }

    #[test]
    fn exemptions_apply_to_let_else_statements_and_match_arms() {
        let source = r#"
fn statement(path: &Path) -> usize {
    // rust-style: allow(discarded-failure-cause, reason = "an absent file counts as empty for this summary")
    let Ok(bytes) = std::fs::read(path) else {
        return 0;
    };

    bytes.len()
}

fn arm(path: &Path) -> usize {
    match std::fs::read(path) {
        Ok(bytes) => bytes.len(),
        // rust-style: allow(discarded-failure-cause, reason = "an absent file counts as empty for this summary")
        Err(_) => 0,
    }
}
"#;

        assert_eq!(lines(source), []);
    }

    #[test]
    fn fixture_sources_are_not_checked() {
        let source = r#"
fn workload(path: &Path) -> bool {
    std::fs::read(path).is_ok()
}
"#;

        let file = SourceFile::parse(source, Edition::Edition2024).tree();

        assert_eq!(check(Path::new("src/example.rs"), source, &file).len(), 1);
        assert!(check(Path::new("xtask/fixtures/performance-peer.rs"), source, &file).is_empty());
    }
}
