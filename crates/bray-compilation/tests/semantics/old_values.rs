use bray_diagnostics::{DiagnosticArg, DiagnosticArgName, DiagnosticKind, SeverityKind};

use crate::test_support::compilation;

const DECLARATIONS: &str = r#"
    trusted module app;

    trusted predicate witnessed();

    struct Pair { mut first: usize; mut second: usize; }

    predicate ordered(value: &Pair) = value.first <= value.second;

    const func total(pos value: &Pair) -> usize
        requires(value.first < 100, value.second < 100)
        ensures(result == value.first + value.second)
    {
        return value.first + value.second;
    }

    func swap(pos pair: &mut Pair)
        ensures(pair.first == old.pair.second, pair.second == old.pair.first)
    {
        let first: usize = pair.first;

        pair.first = pair.second;
        pair.second = first;
    }
"#;

/// Returns the kind of each error in a module with `body`, and the source it points at, in source order.
fn errors(body: &str) -> Vec<(DiagnosticKind, String)> {
    let source = format!("{DECLARATIONS}{body}");

    let compilation = compilation(&source);

    let mut errors = compilation
        .check_diagnostics()
        .iter()
        .filter(|diagnostic| diagnostic.severity() == SeverityKind::Error)
        .map(|diagnostic| {
            let range = compilation
                .text_span(diagnostic.primary_span().expect("the error names its source"))
                .range();

            (
                range.start().bytes(),
                diagnostic.kind(),
                range.slice_str(&source).expect("the error lies in the source").to_owned(),
            )
        })
        .collect::<Vec<_>>();

    errors.sort_by_key(|(start, ..)| *start);

    errors.into_iter().map(|(_, kind, source)| (kind, source)).collect()
}

fn assert_accepted(body: &str) {
    assert_eq!(errors(body), [], "{body}");
}

/// Checks that the only errors are these postconditions, which their bodies don't establish.
fn assert_unproven(body: &str, expected: &[&str]) {
    let expected = expected
        .iter()
        .map(|clause| (DiagnosticKind::CheckingPostconditionNotProven, (*clause).to_owned()))
        .collect::<Vec<_>>();

    assert_eq!(errors(body), expected, "{body}");
}

#[test]
fn a_body_has_to_keep_a_promise_about_an_earlier_value() {
    assert_unproven(
        r#"
            struct Counter
            {
                mut count: usize;

                mut func add()
                    requires(self.count < 10)
                    ensures(self.count == old.self.count + 1)
                {
                    self.count += 1;
                }

                mut func forget() ensures(self.count == old.self.count) { self.count = 0; }
            }

            func bump(pos value: &mut usize)
                requires(value.* < 10)
                ensures(value.* == old.value.* + 1)
            {
                value.* += 1;
            }

            func keep(pos value: &mut usize) ensures(old.value.* == 0) { value.* = 0; }
        "#,
        &["self.count == old.self.count", "old.value.* == 0"],
    );
}

#[test]
fn a_caller_relies_on_what_changed_since_before_the_call() {
    assert_unproven(
        r#"
            func swap_twice(pos pair: &mut Pair)
                ensures(pair.first == old.pair.first, pair.second == old.pair.second)
            {
                swap(pair);
                swap(pair);
            }

            func swap_once(pos pair: &mut Pair) ensures(pair.first == old.pair.first) { swap(pair); }

            func swap_known(pos pair: &mut Pair) requires(pair.second == 7) ensures(pair.first == 7) { swap(pair); }
        "#,
        &["pair.first == old.pair.first"],
    );
}

#[test]
fn a_promise_can_speak_of_an_owned_input_that_the_body_changes_or_moves() {
    assert_unproven(
        r#"
            func next(pos mut value: usize) -> usize
                requires(value < 10)
                ensures(result == old.value + 1)
            {
                value += 1;

                return value;
            }

            func unchanged(pos mut value: usize) -> usize ensures(result == old.value)
            {
                value = 0;

                return value;
            }

            func replace(pos mut pair: Pair) -> usize ensures(result == old.pair.first)
            {
                let before: usize = pair.first;

                pair = { first = 0, second = 0 };

                return before;
            }

            func five() -> usize ensures(result == 5) { return next(4); }
        "#,
        &["result == old.value"],
    );
}

#[test]
fn predicates_and_const_functions_read_earlier_values_as_they_were() {
    assert_accepted(
        r#"
            func keep_order(pos pair: &mut Pair)
                requires(ordered(value = &pair.*))
                ensures(ordered(value = &old.pair.*), pair.second <= pair.first)
            {
                swap(pair);
            }

            func remember(pos pair: &mut Pair) -> usize
                requires(pair.first < 100, pair.second < 100)
                ensures(result == total(&old.pair.*))
            {
                let sum: usize = total(&pair.*);

                pair.first = 0;

                return sum;
            }
        "#,
    );

    // What `total` requires has to hold for the earlier value too.
    assert_eq!(
        errors(
            r#"
                func forget(pos pair: &mut Pair)
                    requires(pair.first < 100)
                    ensures(total(&old.pair.*) == total(&old.pair.*))
                {
                    pair.first = 0;
                }
            "#,
        )
        .iter()
        .map(|(kind, _)| *kind)
        .collect::<std::collections::BTreeSet<_>>(),
        [DiagnosticKind::CheckingRequirementNotProven].into(),
    );
}

#[test]
fn a_promise_can_name_an_earlier_element_of_a_slice() {
    assert_unproven(
        r#"
            func bump(pos values: &mut [usize], pos index: usize)
                requires(index < values.length(), values[index] < 5)
                ensures(values[index] == old.values[index] + 1, values.length() == old.values.length())
            {
                values[index] += 1;
            }

            func clear(pos values: &mut [usize], pos index: usize)
                requires(index < values.length())
                ensures(values[index] == old.values[index])
            {
                values[index] = 0;
            }

            func read(pos values: &[usize], pos index: usize) -> usize
                requires(index < values.length(), values[index] < 5)
                ensures(result == old.values[index] + 1, values[index] == old.values[index])
            {
                return values[index] + 1;
            }
        "#,
        &["values[index] == old.values[index]"],
    );
}

#[test]
fn a_promise_in_a_group_can_name_earlier_values() {
    assert_unproven(
        r#"
            func turn(pos pair: &mut Pair, pos flag: bool)
                when(flag) { ensures(pair.first == old.pair.second) }
                when(!flag) { ensures(pair.first == old.pair.second) }
            {
                if flag { swap(pair); }
            }
        "#,
        &["pair.first == old.pair.second"],
    );
}

#[test]
fn trait_members_callable_types_and_lambdas_can_promise_something_about_earlier_values() {
    assert_unproven(
        r#"
            trait Growing
            {
                const func size() -> usize executes(pure, total);

                mut func grow() requires(self.size() < 10) ensures(self.size() == old.self.size() + 1);
            }

            struct Good { mut size: usize; }

            impl Good(Growing)
            {
                const func size() -> usize ensures(result == self.size) executes(pure, total) { return self.size; }
                mut func grow() { self.size += 1; }
            }

            struct Bad { mut size: usize; }

            impl Bad(Growing)
            {
                const func size() -> usize ensures(result == self.size) executes(pure, total) { return self.size; }
                mut func grow() { self.size += 2; }
            }

            func change(
                pos step: func(pos value: &mut usize) ensures(value.* == old.value.* + 1),
                pos number: &mut usize,
            )
                requires(number.* == 1)
                ensures(number.* == 2)
            {
                step(number);
            }

            func three() -> usize ensures(result == 3)
            {
                let next = lambda(pos mut value: usize) -> usize
                    requires(value < 10)
                    ensures(result == old.value + 1)
                {
                    value += 1;

                    return value;
                };

                let unchanged = lambda(pos mut value: usize) -> usize ensures(result == old.value) { value = 0; return value; };

                _ = unchanged(1);

                return next(2);
            }
        "#,
        &["mut func grow() { self.size += 2; }", "result == old.value"],
    );
}

#[test]
fn implementations_for_borrows_and_generic_types_can_promise_something_about_their_earlier_self() {
    assert_accepted(
        r#"
            struct Holder<T> { mut size: usize; }

            trait Emptied { consume func empty() -> usize; }

            impl HolderEmptied = Holder<T>(Emptied)
            {
                consume func empty() -> usize ensures(result == old.self.size) { return self.size; }
            }

            impl BorrowedHolderEmptied = &mut Holder<T>(Emptied)
            {
                consume func empty() -> usize ensures(result == old.self.size)
                {
                    let size: usize = self.size;

                    self.size = 0;

                    return size;
                }
            }
        "#,
    );
}

#[test]
fn a_trusted_promise_states_its_condition_about_an_earlier_value_at_the_end() {
    assert_accepted(
        r#"
            trusted predicate seen(value: usize);

            trusted func note(pos value: &mut usize)
                requires(value.* < 10)
                ensures(trusted seen(value = old.value.*))
            {
                value.* += 1;
            }

            trusted func rely(pos value: usize) requires(trusted seen(value = value)) {}

            func use_it(pos value: &mut usize) requires(value.* < 10)
            {
                let before: usize = value.*;

                note(value);
                trusted rely(before);
            }
        "#,
    );
}

#[test]
fn old_is_an_ordinary_name_outside_postconditions() {
    assert_accepted(
        r#"
            func keep(pos old: usize) -> usize
                requires(old < 5)
                ensures(result == old.old)
            {
                let next: usize = old;

                return next;
            }
        "#,
    );
}

#[test]
fn old_needs_an_input_after_it() {
    for (clause, kind, source, hint) in [
        ("ensures(old == 1)", DiagnosticKind::BindingOldWithoutInput, "old", None),
        (
            "ensures(self.count == old(self.count))",
            DiagnosticKind::BindingOldCalled,
            "old(self.count)",
            Some("old.self.count"),
        ),
        (
            "ensures(by == old(by))",
            DiagnosticKind::BindingOldCalled,
            "old(by)",
            Some("old.by"),
        ),
        (
            "ensures(assert(self.count == old.self.count))",
            DiagnosticKind::BindingOldInAssertedPostcondition,
            "old",
            None,
        ),
        (
            "requires(self.count == old.self.count)",
            DiagnosticKind::BindingSelfMemberOutsideOld,
            "self",
            None,
        ),
        (
            "ensures(self.count == by.self)",
            DiagnosticKind::BindingSelfMemberOutsideOld,
            "self",
            None,
        ),
        (
            "ensures(self.count == old.other)",
            DiagnosticKind::BindingUnresolvedName,
            "other",
            None,
        ),
    ] {
        let text = format!(
            "module app; struct Counter {{ mut count: usize; mut func add(pos by: usize) {clause} {{ _ = by; }} }}"
        );

        let application = compilation(&text);
        let diagnostics = application.check_diagnostics();

        bray_testing::assert_goal_state_diagnostic_kind(diagnostics, kind);

        let [error] = diagnostics.iter().collect::<Vec<_>>()[..] else {
            panic!("{clause}: {diagnostics:#?}");
        };

        let range = application
            .text_span(error.primary_span().expect("the error names its source"))
            .range();

        assert_eq!(range.slice_str(&text), Some(source), "{clause}");

        let shown = error.notes().iter().flat_map(|note| note.args()).cloned().collect::<Vec<_>>();

        let expected = hint.map(|path| {
            DiagnosticArg::spelling(DiagnosticArgName::ReferencedName, bray_testing::diagnostic_snippet(path))
        });

        assert_eq!(shown, expected.into_iter().collect::<Vec<_>>(), "{clause}");
    }
}

#[test]
fn a_constructor_has_no_earlier_self() {
    assert_eq!(
        errors(
            r#"
                struct Counter
                {
                    count: usize;

                    construct make(pos count: usize) -> Self ensures(old.self.count == 0) { return { count = count }; }
                }
            "#,
        ),
        [(DiagnosticKind::BindingUnresolvedName, "self".to_owned())],
    );
}

#[test]
fn only_a_postcondition_reads_self_after_a_name() {
    for source in [
        "func read(pos pair: &Pair) -> usize { return pair.self.first; }",
        "func change(pos pair: &mut Pair) writes(pair.self.first) {}",
        "func read() -> usize { return app.self; }",
    ] {
        let kinds = errors(source).into_iter().map(|(kind, _)| kind).collect::<Vec<_>>();

        assert_eq!(kinds, [DiagnosticKind::BindingSelfMemberOutsideOld], "{source}");
    }
}
