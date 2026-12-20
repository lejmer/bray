use bray_diagnostics::DiagnosticKind;
use bray_testing::assert_goal_state_diagnostic_kind;

use crate::test_support::compilation;

const CURSORS: &str = r#"
    module app;

    struct WriteCursor<T>
    {
        internal mut values: &mut [T];
        internal mut index: usize = 0;
    }

    impl WriteCursor<T>(Iterator)
    {
        type Element = &mut T;

        mut func next() -> (&mut T)?
        {
            let index = self.index;

            if index == self.values.length()
            {
                return none;
            }

            self.index += 1;

            return &mut self.values[index];
        }
    }

    struct ReadCursor<T>
    {
        internal values: &[T];
        internal mut index: usize = 0;
    }

    impl ReadCursor<T>(Iterator)
    {
        type Element = &T;

        mut func next() -> (&T)?
            borrows(self)
        {
            let index = self.index;

            if index == self.values.length()
            {
                return none;
            }

            self.index += 1;

            return &self.values[index];
        }
    }

    func restart<T>(pos cursor: &mut WriteCursor<T>) { cursor.index = 0; }
    func use_one<T>(pos item: T) with(disposable<T>()) {}
    func use_three<T>(pos first: T, pos second: T, pos third: T) with(disposable<T>()) {}
"#;

fn assert_accepted(source: &str) {
    let application = compilation(&format!("{CURSORS}{source}"));
    let diagnostics = application.check_diagnostics();

    assert!(!diagnostics.has_errors(), "{source}: {diagnostics:#?}");
}

fn assert_rejected(source: &str, kind: DiagnosticKind) {
    let application = compilation(&format!("{CURSORS}{source}"));

    assert_goal_state_diagnostic_kind(application.check_diagnostics(), kind);
}

#[test]
fn a_cursor_can_lend_one_mutable_element_after_another() {
    assert_accepted(
        r#"
            func visit<T>(pos cursor: &mut WriteCursor<T>)
            {
                let first = cursor(Iterator).next();
                use_one<((&mut T)?)>(first);

                restart<T>(cursor);

                let second = cursor(Iterator).next();
                use_one<((&mut T)?)>(second);
            }
        "#,
    );
}

#[test]
fn a_mutable_element_ends_when_its_cursor_is_used_again() {
    for again in [
        "let second = cursor(Iterator).next();",
        "restart<i32>(cursor);",
    ] {
        assert_rejected(
            &format!(
                r#"
                func keep(pos cursor: &mut WriteCursor<i32>)
                {{
                    let first = cursor(Iterator).next();
                    {again}

                    use_one<((&mut i32)?)>(first);
                }}
            "#
            ),
            DiagnosticKind::CheckingConflictingBorrow,
        );
    }
}

#[test]
fn a_mutable_element_does_not_outlive_its_cursor() {
    assert_rejected(
        r#"
            func take_first(mut pos cursor: WriteCursor<i32>) -> (&mut i32)?
            {
                return cursor(Iterator).next();
            }
        "#,
        DiagnosticKind::CheckingEscapingStorageDependency,
    );
}

#[test]
fn elements_that_do_not_borrow_the_cursor_can_be_kept() {
    assert_accepted(
        r#"
            func keep<T>(mut pos cursor: ReadCursor<T>) -> (&T)?
            {
                let first = cursor(Iterator).next();
                let second = cursor(Iterator).next();
                let third = cursor(Iterator).next();

                use_three<((&T)?)>(first, second, third);

                return first;
            }
        "#,
    );
}

#[test]
fn a_generic_caller_keeps_no_element_of_an_unknown_type() {
    const ADVANCE: &str = "let second: E? = cursor(Iterator).next();";

    for (advance, valid) in [(ADVANCE, false), ("", true)] {
        let source = format!(
            r#"
                func keep<I, E>(pos cursor: &mut I)
                    with(I: Iterator, I(Iterator).Element == E, disposable<E>())
                {{
                    let first: E? = cursor(Iterator).next();
                    {advance}

                    use_one<(E?)>(first);
                }}
            "#
        );

        if valid {
            assert_accepted(&source);
        } else {
            assert_rejected(&source, DiagnosticKind::CheckingConflictingBorrow);
        }
    }

    assert_rejected(
        r#"
            func take_first<I, E>(mut pos cursor: I) -> E?
                with(I: Iterator, I(Iterator).Element == E, disposable<I>())
            {
                return cursor(Iterator).next();
            }
        "#,
        DiagnosticKind::CheckingEscapingStorageDependency,
    );

    assert_accepted(
        r#"
            func take_first<I, E>(pos cursor: &mut I) -> E?
                with(I: Iterator, I(Iterator).Element == E)
                borrows(cursor)
            {
                return cursor(Iterator).next();
            }

            func keep_numbers<I>(pos cursor: &mut I) -> i32
                with(I: Iterator, I(Iterator).Element == i32)
            {
                let first: i32? = cursor(Iterator).next();
                let second: i32? = cursor(Iterator).next();

                return match first
                {
                    case ?value { yield value; }
                    case none { yield 0; }
                };
            }
        "#,
    );
}

#[test]
fn an_adapter_passes_the_elements_of_its_source_on() {
    const ADAPTER: &str = r#"
        struct Counted<I, E> { internal mut source: I; internal mut count: usize = 0; }

        impl Counted<I, E>(Iterator)
            with(I: Iterator, I(Iterator).Element == E)
        {
            type Element = (usize, E);

            mut func next() -> (usize, E)?
            CLAUSE
            {
                let item: E? = self.source(Iterator).next();
                let value: E = item?;
                let pair: (usize, E) = (self.count, value);

                self.count += 1;

                return pair;
            }
        }
    "#;

    assert_accepted(&ADAPTER.replace("CLAUSE", ""));

    assert_rejected(
        &ADAPTER.replace("CLAUSE", "borrows()"),
        DiagnosticKind::CheckingUndeclaredResultBorrow,
    );
}
