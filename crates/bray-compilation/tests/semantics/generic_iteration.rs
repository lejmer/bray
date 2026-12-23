//! Iteration over values whose `Iterable` implementation a constraint provides.

use bray_diagnostics::DiagnosticKind;
use bray_testing::assert_goal_state_diagnostic_outcome;

use super::test_support::compilation;

fn assert_outcome(source: &str, expected: Option<DiagnosticKind>) {
    let source = format!("module app; {source}");

    assert_goal_state_diagnostic_outcome(compilation(&source).check_diagnostics(), expected, &source);
}

#[test]
fn a_loop_iterates_over_a_constrained_source() {
    for source in [
        "func walk<I>(pos items: I)
            with(I: Iterable, disposable<I(Iterable).Cursor>(), disposable<I(Iterable).Element>())
        {
            for item in move items {}
        }

        func main() { walk([1, 2, 3]); walk(0..4); let values: [i32; 2] = [1, 2]; walk(&values); }",
        "func walk<I>(pos items: &I)
            with(&I: Iterable, disposable<(&I)(Iterable).Cursor>(), disposable<(&I)(Iterable).Element>())
        {
            for item in items.* {}
        }

        func main() { let values: [i32; 2] = [1, 2]; walk(&values); }",
        "func walk<I>(pos items: &mut I)
            with(&mut I: Iterable, disposable<(&mut I)(Iterable).Cursor>(), disposable<(&mut I)(Iterable).Element>())
        {
            for item in mut items.* {}
        }

        func main() { let mut values: [i32; 2] = [1, 2]; walk(&mut values); }",
    ] {
        assert_outcome(source, None);
    }
}

#[test]
fn a_constrained_source_gives_its_elements() {
    let source = |element: &str| {
        format!(
            "func first<I, E>(pos items: I, pos fallback: E) -> E
                with(
                    I: Iterable,
                    I(Iterable).Element == E,
                    I(Iterable).Cursor: IndependentIterator,
                    disposable<I(Iterable).Cursor>(),
                    disposable<E>()
                )
            {{
                for item in move items {{ return {element}; }}

                return fallback;
            }}

            func main() -> i32 {{ return first([1, 2, 3], 4); }}"
        )
    };

    assert_outcome(&source("item"), None);
    assert_outcome(&source("5"), Some(DiagnosticKind::CheckingIncompatibleExpressionType));
}

#[test]
fn generators_iterate_over_a_constrained_source() {
    assert_outcome(
        "func forward<I>(pos items: I) -> bool
            with(
                I: Iterable,
                I(Iterable).Element == bool,
                I(Iterable).Cursor: FiniteIterator,
                disposable<I(Iterable).Cursor>()
            )
        {
            return any({ each item in move items { yield !item; } });
        }

        func main() -> bool { return forward([true, false]); }",
        None,
    );
}

#[test]
fn an_array_generator_needs_to_know_the_count_of_a_constrained_source() {
    assert_outcome(
        "func collect<I>(pos items: I) -> [bool; 4]
            with(I: Iterable, I(Iterable).Element == bool, disposable<I(Iterable).Cursor>())
        {
            return [each item in move items { yield item; }];
        }",
        Some(DiagnosticKind::CheckingArrayGeneratorCardinalityNotProvable),
    );
}

#[test]
fn folds_iterate_over_a_constrained_source() {
    for fold in ["all", "any"] {
        for (finite, expected) in [
            ("I(Iterable).Cursor: FiniteIterator,", None),
            ("", Some(DiagnosticKind::CheckingFoldCursorNotFinite)),
        ] {
            assert_outcome(
                &format!(
                    "func fold<I>(pos items: I) -> bool
                        with(
                            I: Iterable,
                            I(Iterable).Element == bool,
                            {finite}
                            disposable<I(Iterable).Cursor>()
                        )
                    {{
                        return {fold}(items);
                    }}"
                ),
                expected,
            );
        }
    }
}

#[test]
fn a_loop_follows_the_refinement_that_a_source_meets() {
    for (source, expected) in [
        ("TotalIterable", None),
        ("Iterable", Some(DiagnosticKind::CheckingExecutionGuaranteeNotProven)),
    ] {
        assert_outcome(
            &format!(
                "trait TotalIterable = Iterable {{ consume func iterate() -> Cursor executes(total); }}

                func walk<I>(pos items: I) with(I: {source}, I(Iterable).Cursor == Range<u32>) executes(total)
                {{
                    for item in move items {{}}
                }}"
            ),
            expected,
        );
    }
}

/// The number of declarations in a program decides the identities of all later ones.
#[test]
fn a_constrained_source_gives_known_elements_whatever_the_identities_of_its_declarations() {
    for count in 0..12 {
        let others = (0..count).map(|index| format!("struct Other{index} {{}} ")).collect::<String>();

        assert_outcome(
            &format!(
                "{others} func sum<I>(pos items: I) -> u32 with(I: Iterable, I(Iterable).Cursor == Range<u32>)
                {{
                    let mut last: u32 = 0;

                    for item in move items {{ last = item; }}

                    return last;
                }}"
            ),
            None,
        );
    }
}

#[test]
fn the_cursor_of_a_constrained_source_is_an_iterator() {
    assert_outcome(
        "func step<C>(pos cursor: &mut C) -> C(Iterator).Element? with(C: IndependentIterator) { return cursor.next(); }

        func first<I>(pos items: I) -> I(Iterable).Element?
            with(I: Iterable, I(Iterable).Cursor: IndependentIterator, disposable<I(Iterable).Cursor>())
        {
            let mut cursor = items.iterate();

            return step(&mut cursor);
        }

        func main() -> i32? { return first([1, 2]); }",
        None,
    );
}

/// A source whose cursor is of type `CURSOR` and gives elements of type `ELEMENT`.
fn source(cursor: &str, element: &str) -> String {
    format!(
        "module app;

        struct Items {{}}
        struct Ones {{}}

        impl Ones(Iterator) {{ type Element = u32; mut func next() -> u32? {{ return 1; }} }}

        impl Items(Iterable)
        {{
            type Element = {element};
            type Cursor = {cursor};

            consume func iterate() -> {cursor} {{ return {cursor} {{}}; }}
        }}"
    )
}

#[test]
fn the_cursor_of_an_implementation_is_an_iterator_over_its_elements() {
    for (cursor, element, expected) in [
        ("Ones", "u32", None),
        ("Items", "u32", Some(DiagnosticKind::CheckingIterableCursorNotIterator)),
        ("Ones", "bool", Some(DiagnosticKind::CheckingIterableElementMismatch)),
    ] {
        let source = source(cursor, element);

        assert_goal_state_diagnostic_outcome(compilation(&source).check_diagnostics(), expected, &source);
    }
}

#[test]
fn a_generic_cursor_follows_the_constraints_of_its_implementation() {
    let wrapped = |constraint: &str| {
        format!(
            "struct Wrapped<C> {{ cursor: C; }}

            impl Wrapped<C>(Iterable) with({constraint})
            {{
                type Element = C(Iterator).Element;
                type Cursor = C;

                consume func iterate() -> C {{ return self.cursor; }}
            }}"
        )
    };

    assert_outcome(&wrapped("C: Iterator"), None);
}

#[test]
fn an_implementation_can_hand_out_the_cursor_of_what_it_wraps() {
    let bucket = |result: &str| {
        format!(
            "struct Bucket<T> {{ items: &[T]; }}

            impl &Bucket<T>(Iterable)
            {{
                type Element = &T;
                type Cursor = (&[T])(Iterable).Cursor;

                consume func iterate() -> {result} {{ return self.items.iterate(); }}
            }}"
        )
    };

    assert_outcome(&bucket("(&[T])(Iterable).Cursor"), None);

    assert_outcome(
        &bucket("(&[u8])(Iterable).Cursor"),
        Some(DiagnosticKind::CheckingIncompatibleTraitFulfillment),
    );
}
