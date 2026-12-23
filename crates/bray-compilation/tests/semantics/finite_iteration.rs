use bray_diagnostics::DiagnosticKind;
use bray_testing::{
    assert_goal_state_diagnostic, assert_goal_state_diagnostic_kind, assert_goal_state_diagnostic_outcome,
    single_diagnostic,
};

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
fn a_cursor_ends_with_the_slice_in_it() {
    for (next, valid) in [
        (
            "if self.index >= self.values.length() { return none; } self.index += 1; return true;",
            true,
        ),
        (
            "if self.values.length() == 0 { return none; } self.values = &self.values[1..]; return true;",
            true,
        ),
        ("if self.index >= self.values.length() { return none; } return true;", false),
        (
            "if self.index > self.values.length() { return none; } self.index += 1; return true;",
            true,
        ),
        (
            "if self.index == self.values.length() { return none; } self.index += 1; return true;",
            false,
        ),
    ] {
        let source = format!(
            "module app;

            struct Walk<T> {{ mut values: &[T]; mut index: usize; }}

            impl WalkIterator = Walk<T>(Iterator)
            {{
                type Element = bool;

                mut func next() -> bool? {{ {next} }}
            }}

            impl WalkFinite = Walk<T>(FiniteIterator) {{}}"
        );

        assert_goal_state_diagnostic_outcome(
            compilation(&source).check_diagnostics(),
            (!valid).then_some(DiagnosticKind::CheckingUnendingFiniteIterator),
            &source,
        );
    }
}

/// A cursor that gives one element, which no number in its fields shows.
fn once(next: &str, remaining: &str) -> String {
    format!(
        "module app;

        struct Once {{ mut used: bool; }}

        impl OnceIterator = Once(Iterator)
        {{
            type Element = bool;

            mut func next() -> bool? executes(total) {{ {next} }}
        }}

        impl OnceFinite = Once(FiniteIterator)
        {{
            {remaining}
        }}"
    )
}

#[test]
fn a_cursor_ends_when_fewer_elements_remain() {
    let next = "if self.used { return none; } self.used = true; return true;";
    let counted = "const func remaining() -> usize? { if self.used { return 0; } return 1; }";
    let always = "const func remaining() -> usize { if self.used { return 0; } return 1; }";

    let unending = Some(DiagnosticKind::CheckingUnendingFiniteIterator);

    for (next, remaining, expected) in [
        (next, counted, None),
        (next, always, None),
        (next, "", unending),
        ("return true;", counted, unending),
        ("self.used = true; return true;", counted, unending),
        (next, "const func remaining() -> usize? { return 1; }", unending),
        (
            next,
            "const func remaining() -> usize? { if self.used { return 0; } return none; }",
            unending,
        ),
    ] {
        let source = once(next, remaining);

        assert_goal_state_diagnostic_outcome(compilation(&source).check_diagnostics(), expected, &source);
    }
}

#[test]
fn next_follows_the_exact_number_that_remaining_returns() {
    let counting = "if self.left == 0 { return none; } self.left -= 1; return true;";
    let exact = "const func remaining() -> usize { return self.left; }";

    for (next, remaining, valid) in [
        (counting, exact, true),
        (counting, "const func remaining() -> usize? { return self.left; }", true),
        (counting, "const func remaining() -> usize? { return none; }", true),
        // Only some values say how many elements are left.
        (
            counting,
            "const func remaining() -> usize? { if self.left > 9 { return none; } return self.left; }",
            true,
        ),
        // An upper bound isn't exact.
        (counting, "const func remaining() -> usize { return self.left / 2; }", false),
        ("if self.left < 2 { return none; } self.left -= 1; return true;", exact, false),
        (
            "if self.left < 2 { self.left = 0; return none; } self.left -= 2; return true;",
            exact,
            false,
        ),
        (
            "if self.left > 9 { self.left = 0; return none; }
            if self.left == 0 { return none; }

            self.left -= 1;

            return true;",
            exact,
            false,
        ),
    ] {
        let source = format!(
            "module app;

            struct Counted {{ mut left: usize; }}

            impl CountedNext = Counted(Iterator)
            {{
                type Element = bool;

                mut func next() -> bool? executes(total) {{ {next} }}
            }}

            impl CountedFinite = Counted(FiniteIterator) {{ {remaining} }}"
        );

        assert_goal_state_diagnostic_outcome(
            compilation(&source).check_diagnostics(),
            (!valid).then_some(DiagnosticKind::CheckingInexactRemainingCount),
            &source,
        );
    }
}

#[test]
fn a_cursor_that_always_knows_its_count_meets_counted_iterator() {
    for (remaining, valid) in [
        ("const func remaining() -> usize { return self.left; }", true),
        ("const func remaining() -> usize? { return self.left; }", false),
        ("", false),
    ] {
        let source = countdown(
            "self.left -= 1; return true;",
            &format!(
                "impl CountdownFinite = Countdown(FiniteIterator) {{ {remaining} }}

                func count<I>(pos cursor: &I) -> usize
                    with(I: CountedIterator)
                {{
                    return cursor.remaining();
                }}

                func run(pos cursor: &Countdown) -> usize {{ return count(cursor); }}"
            ),
        )
        .replace("left: u32", "left: usize")
        .replace("count: u32", "count: usize");

        assert_goal_state_diagnostic_outcome(
            compilation(&source).check_diagnostics(),
            (!valid).then_some(DiagnosticKind::CheckingNoApplicableCandidate),
            &source,
        );
    }
}

/// A cursor that takes its elements from another one.
fn adapter(next: &str, constraints: &str) -> String {
    format!(
        "module app;

        struct Adapter<I, E> {{ mut source: I; mut other: I; mut skipped: usize; }}

        impl AdapterIterator = Adapter<I, E>(Iterator)
            with(I: Iterator, I(Iterator).Element == E, disposable<E>())
        {{
            type Element = E;

            mut func next() -> E? {{ {next} }}
        }}

        impl AdapterFinite = Adapter<I, E>(FiniteIterator)
            with(I: Iterator, I(Iterator).Element == E, disposable<E>(){constraints})
        {{
        }}"
    )
}

#[test]
fn a_cursor_ends_when_a_cursor_in_it_ends() {
    let finite = ", I: FiniteIterator";
    let forwards = "let item: E? = self.source(Iterator).next(); return item;";

    for (next, constraints, valid) in [
        (forwards, finite, true),
        (forwards, "", false),
        ("return self.source(Iterator).next();", finite, true),
        (
            "let item: E? = self.source(Iterator).next(); let value: E = item?; self.skipped = 7; return value;",
            finite,
            true,
        ),
        (
            "while self.skipped > 0
            {
                let item: E? = self.source(Iterator).next();

                match consume item
                {
                    case ?_ { self.skipped -= 1; }
                    case none { return none; }
                }
            }

            let item: E? = self.source(Iterator).next();

            return item;",
            finite,
            true,
        ),
        // One cursor after the other.
        (
            "let item: E? = self.source(Iterator).next();

            match consume item
            {
                case ?value { return value; }
                case none { return self.other(Iterator).next(); }
            }",
            finite,
            true,
        ),
        // An element from both cursors.
        (
            "let first: E? = self.source(Iterator).next();
            let item: E? = self.other(Iterator).next();
            _ = first;

            return item;",
            finite,
            true,
        ),
    ] {
        let source = adapter(next, constraints);

        assert_goal_state_diagnostic_outcome(
            compilation(&source).check_diagnostics(),
            (!valid).then_some(DiagnosticKind::CheckingUnendingFiniteIterator),
            &source,
        );
    }
}

#[test]
fn a_cursor_that_replaces_the_one_in_it_may_not_end() {
    let source = countdown(
        "self.left -= 1; return true;",
        "impl CountdownFinite = Countdown(FiniteIterator) {}

        struct Repeated { mut source: Countdown; }

        impl RepeatedIterator = Repeated(Iterator)
        {
            type Element = bool;

            mut func next() -> bool? executes(total)
            {
                let item = self.source.next();

                if item matches none { self.source = Countdown { left = 3 }; }

                return self.source.next();
            }
        }

        impl RepeatedFinite = Repeated(FiniteIterator) {}",
    );

    assert_goal_state_diagnostic_outcome(
        compilation(&source).check_diagnostics(),
        Some(DiagnosticKind::CheckingUnendingFiniteIterator),
        &source,
    );
}

#[test]
fn a_loop_ends_when_a_finite_iterator_gives_its_elements() {
    let finite = "impl CountdownFinite = Countdown(FiniteIterator) {}";

    for (body, finite, valid) in [
        (
            "while true
            {
                let item: bool? = values.next();

                if item matches none { return; }
            }",
            finite,
            true,
        ),
        (
            "while true
            {
                let item: bool? = values.next();

                if item matches none { return; }
            }",
            "",
            false,
        ),
        (
            "while true
            {
                match consume values.next()
                {
                    case ?_ {}
                    case none { break; }
                }
            }",
            finite,
            true,
        ),
        // The pass that gets no element is the last one.
        (
            "let mut item: bool? = values.next();

            while item matches ?_ { item = values.next(); }",
            finite,
            true,
        ),
        ("while let ?_ = values.next() {}", finite, true),
        ("while let ?_ = values.next() {}", "", false),
        // Nothing says that a pass got an element.
        ("while true { _ = values.next(); }", finite, false),
        (
            "while true
            {
                let item: bool? = values.next();

                if item matches ?_ { return; }
            }",
            finite,
            false,
        ),
        // A pass that keeps the last element takes no new one.
        (
            "let mut item: bool? = values.next();

            while item matches ?_
            {
                if flag { item = values.next(); }
            }",
            finite,
            false,
        ),
        // Every pass starts with all the elements.
        (
            "while true
            {
                let item: bool? = values.next();

                if item matches none { return; }

                values = start();
            }",
            finite,
            false,
        ),
        (
            "while true
            {
                let item: bool? = values.next();

                if item matches none { return; }

                restart(&mut values);
            }",
            finite,
            false,
        ),
        // One iterator for each element of another one.
        (
            "while true
            {
                let item: bool? = values.next();

                if item matches none { return; }

                let mut inner = start();

                while true
                {
                    let other: bool? = inner.next();

                    if other matches none { break; }
                }
            }",
            finite,
            true,
        ),
        // Only some passes take an element, and the others count.
        (
            "let mut left: usize = 10;

            while left > 0
            {
                if left % 2 == 0
                {
                    let item: bool? = values.next();

                    if item matches none { return; }
                }
                else
                {
                    left -= 1;
                }
            }",
            finite,
            true,
        ),
    ] {
        let source = countdown(
            "self.left -= 1; return true;",
            &format!(
                "{finite}

                func start() -> Countdown executes(total) {{ return Countdown {{ left = 3 }}; }}
                func restart(pos cursor: &mut Countdown) executes(total) {{ cursor.left = 3; }}

                func drains(pos flag: bool) executes(total)
                {{
                    let mut values = start();

                    {body}
                }}"
            ),
        );

        assert_goal_state_diagnostic_outcome(
            compilation(&source).check_diagnostics(),
            (!valid).then_some(DiagnosticKind::CheckingExecutionGuaranteeNotProven),
            &source,
        );
    }
}

#[test]
fn a_loop_ends_with_an_iterator_that_the_caller_lent() {
    let source = countdown(
        "self.left -= 1; return true;",
        "impl CountdownFinite = Countdown(FiniteIterator) {}

        struct Holder { mut inner: Countdown; }

        func drains(pos holder: &mut Holder) executes(total)
        {
            while true
            {
                if holder.inner.next() matches none { return; }
            }
        }

        func counts(pos values: &mut Countdown) -> usize executes(total)
        {
            let mut count: usize = 0;

            while values.next() matches ?_
            {
                if count >= 10 { break; }

                count += 1;
            }

            return count;
        }

        async func starts(items: Items) executes(total)
        {
            for item in items
            {
                if item { continue; }
            }
        }",
    );

    assert_goal_state_diagnostic_outcome(compilation(&source).check_diagnostics(), None, &source);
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

#[test]
fn a_fold_over_a_source_with_an_error_reports_only_that_error() {
    let source = "module app; func every() -> bool { return all({ each item in missing { yield item; } }); }";

    assert_goal_state_diagnostic(single_diagnostic(compilation(source).check_diagnostics()));

    assert_goal_state_diagnostic_kind(compilation(source).check_diagnostics(), DiagnosticKind::BindingUnresolvedName);
}

#[test]
fn a_predicate_iterates_over_finite_cursors() {
    for (finite, valid) in [
        ("impl CountdownFinite = Countdown(FiniteIterator) {}", true),
        ("", false),
    ] {
        let source = countdown(
            "self.left -= 1; return true;",
            &format!(
                "{finite}

                predicate every(items: &Items) = all({{ each item in move items {{ yield item; }} }});"
            ),
        )
        .replace("consume func", "const consume func")
        .replace("mut func", "const mut func")
        .replace("executes(total)", "");

        assert_goal_state_diagnostic_outcome(
            compilation(&source).check_diagnostics(),
            (!valid).then_some(DiagnosticKind::CheckingExecutionGuaranteeNotProven),
            &source,
        );
    }
}
