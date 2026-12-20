use bray_diagnostics::DiagnosticKind;
use bray_testing::{assert_goal_state_diagnostic_kind, assert_goal_state_diagnostic_outcome};

use super::test_support::compilation;

/// A cursor that counts down, and a source that gives one.
const COUNTDOWN: &str = r#"
    module app;

    struct Items { count: u32; }
    struct Countdown { mut left: u32; }

    impl ItemsIterable = &Items(Iterable)
    {
        type Element = bool;
        type Cursor = Countdown;

        consume func iterate() -> Countdown executes(total) { return Countdown { left = self.count }; }
    }

    impl CountdownIterator = Countdown(Iterator)
    {
        type Element = bool;

        mut func next() -> bool? executes(total)
        {
            if self.left == 0 { return none; }

            STEP
        }
    }
"#;

fn countdown(step: &str, rest: &str) -> String {
    format!("{}{rest}", COUNTDOWN.replace("STEP", step))
}

#[test]
fn a_cursor_that_counts_down_ends() {
    let source = countdown(
        "self.left -= 1; return self.left > 1;",
        "
        impl CountdownFinite = Countdown(FiniteIterator) {}

        func every(pos items: &Items) -> bool executes(total) { return all(items); }

        func bound(pos cursor: &Countdown) -> usize? { return cursor.remaining(); }",
    );

    assert_goal_state_diagnostic_outcome(compilation(&source).check_diagnostics(), None, &source);
}

#[test]
fn a_finite_cursor_gets_closer_to_its_end_before_every_element() {
    for step in [
        "return true;",
        "self.left = 3; return true;",
        "self.left += 1; return true;",
    ] {
        let source = countdown(step, "impl CountdownFinite = Countdown(FiniteIterator) {}");

        assert_goal_state_diagnostic_outcome(
            compilation(&source).check_diagnostics(),
            Some(DiagnosticKind::CheckingUnendingFiniteIterator),
            step,
        );
    }
}

#[test]
fn a_cursor_ends_when_its_index_approaches_its_count() {
    for (step, valid) in [
        (
            "if self.index >= self.count { return none; } self.index += 1; return true;",
            true,
        ),
        (
            "let index = self.index; if index >= self.count { return none; } self.index = index + 1; return true;",
            true,
        ),
        ("self.index += 1; return true;", false),
        (
            "if self.index >= self.count { return none; } self.index += 1; self.count += 1; return true;",
            false,
        ),
        ("if self.index >= self.count { return none; } return true;", false),
    ] {
        let source = format!(
            "module app;

            struct Ascending {{ mut index: usize; mut count: usize; }}

            impl AscendingIterator = Ascending(Iterator)
            {{
                type Element = bool;

                mut func next() -> bool? executes(total) {{ {step} }}
            }}

            impl AscendingFinite = Ascending(FiniteIterator) {{}}"
        );

        assert_goal_state_diagnostic_outcome(
            compilation(&source).check_diagnostics(),
            (!valid).then_some(DiagnosticKind::CheckingUnendingFiniteIterator),
            step,
        );
    }
}

#[test]
fn a_generic_finite_cursor_finds_its_iterator_through_its_constraints() {
    let source = "module app;

        struct Limit<I, E> { mut source: I; mut left: usize; }

        impl LimitIterator = Limit<I, E>(Iterator)
            with(I: Iterator, I(Iterator).Element == E)
        {
            type Element = E;

            mut func next() -> E?
            {
                if self.left == 0 { return none; }

                self.left -= 1;

                return self.source(Iterator).next();
            }
        }

        impl LimitFinite = Limit<I, E>(FiniteIterator)
            with(I: Iterator, I(Iterator).Element == E)
        {
        }";

    assert_goal_state_diagnostic_outcome(compilation(source).check_diagnostics(), None, source);
}

#[test]
fn a_finite_cursor_implements_iterator() {
    let source = "module app;

        struct Lone { left: u32; }

        impl LoneFinite = Lone(FiniteIterator) {}";

    assert_goal_state_diagnostic_kind(
        compilation(source).check_diagnostics(),
        DiagnosticKind::CheckingFiniteIteratorWithoutIterator,
    );
}

#[test]
fn a_fold_needs_a_finite_cursor() {
    let source = countdown(
        "self.left -= 1; return true;",
        "func every(pos items: &Items) -> bool { return all(items); }",
    );

    assert_goal_state_diagnostic_outcome(
        compilation(&source).check_diagnostics(),
        Some(DiagnosticKind::CheckingFoldCursorNotFinite),
        &source,
    );
}

#[test]
fn a_fold_needs_bool_elements() {
    let source = countdown(
        "self.left -= 1; return 1;",
        "
        impl CountdownFinite = Countdown(FiniteIterator) {}

        func every(pos items: &Items) -> bool { return any(items); }",
    )
    .replace("type Element = bool;", "type Element = u32;")
    .replace("bool?", "u32?");

    assert_goal_state_diagnostic_outcome(
        compilation(&source).check_diagnostics(),
        Some(DiagnosticKind::CheckingFoldElementNotBool),
        &source,
    );
}
