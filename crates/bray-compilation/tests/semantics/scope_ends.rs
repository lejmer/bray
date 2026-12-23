use crate::test_support::compilation;
use bray_diagnostics::{DiagnosticKind, SeverityKind};
use bray_testing::assert_goal_state_diagnostic_kind;

const DECLARATIONS: &str = r#"
    module app;

    struct Item { mut id: i32; }

    struct Guard { mut id: i32; }
    impl Guard { destruct() {} }

    struct Slot<T> { mut item: T; }

    func fail() { panic("not called"); }
"#;

/// Checks a body in which `last` borrows from an outer value at first.
fn assert_outlives(statements: &str, outlives: bool) {
    let source = format!(
        r#"{DECLARATIONS}
        func caller(pos flag: bool) -> i32
        {{
            let outer: Item = {{ id = 1 }};
            let mut last: &Item = &outer;
            let mut count: i32 = 0;

            {statements}

            return last.id + count;
        }}"#
    );

    let application = compilation(&source);
    let diagnostics = application.check_diagnostics();

    if !outlives {
        assert!(!diagnostics.has_errors(), "{statements}: {diagnostics:#?}");

        return;
    }

    let kind = DiagnosticKind::CheckingEscapingStorageDependency;

    assert_goal_state_diagnostic_kind(diagnostics, kind);

    let text = |range: bray_source::TextRange| source.get(range.start().bytes() as usize..range.end().bytes() as usize);

    for diagnostic in diagnostics.by_kind(kind) {
        let primary = diagnostic.primary_span().expect("the error has a source");

        assert_eq!(text(application.text_span(primary).range()), Some("&inner"), "{statements}");

        assert_eq!(
            text(application.text_span(diagnostic.related_locations()[0].span()).range()),
            Some("inner"),
            "{statements}"
        );
    }
}

#[test]
fn a_borrow_ends_before_the_block_of_its_storage() {
    for (statements, outlives) in [
        ("{ let inner: Item = { id = 2 }; last = &inner; }", true),
        ("{ let inner: Item = { id = 2 }; last = &inner; } last = &outer;", false),
        ("{ let inner: Item = { id = 2 }; last = &inner; last = &outer; }", false),
        (
            "{ let inner: Item = { id = 2 }; last = &inner; count = last.id; last = &outer; }",
            false,
        ),
        ("{ { let inner: Item = { id = 2 }; last = &inner; } last = &outer; }", false),
        ("if flag { let inner: Item = { id = 2 }; last = &inner; }", true),
        ("last = { let inner: Item = { id = 2 }; yield &inner; };", true),
    ] {
        assert_outlives(statements, outlives);
    }
}

#[test]
fn every_way_out_of_a_loop_ends_the_storage_of_its_body() {
    for (statements, outlives) in [
        (
            "while count < 3 { let inner: Item = { id = count }; let held: &Item = &inner; count = held.id + 1; }",
            false,
        ),
        (
            "while count < 3 { count = last.id + 1; let inner: Item = { id = count }; last = &inner; }",
            true,
        ),
        ("while flag { let inner: Item = { id = 2 }; last = &inner; break; }", true),
        (
            "while flag { let inner: Item = { id = 2 }; last = &inner; if flag { continue; } last = &outer; }",
            true,
        ),
        (
            "while flag { let inner: Item = { id = 2 }; last = &inner; last = &outer; break; }",
            false,
        ),
    ] {
        assert_outlives(statements, outlives);
    }
}

#[test]
fn a_caught_panic_ends_the_storage_between_it_and_its_catch() {
    for (statements, outlives) in [
        (
            "let caught = catch { let inner: Item = { id = 2 }; last = &inner; last = &outer; fail(); };",
            false,
        ),
        (
            "let caught = catch { let inner: Item = { id = 2 }; last = &inner; fail(); last = &outer; };",
            true,
        ),
        // The end of the guard makes the way to the catch run a cleanup.
        (
            "let caught = catch { let inner: Guard = { id = 2 }; let held: Item = { id = 2 }; fail(); };",
            false,
        ),
    ] {
        assert_outlives(statements, outlives);
    }
}

#[test]
fn storage_with_a_destructor_ends_with_its_block_too() {
    for (last, outlives) in [("last = &inner;", true), ("", false)] {
        let application = compilation(&format!(
            r#"{DECLARATIONS}
            func caller() -> i32
            {{
                let outer: Guard = {{ id = 1 }};
                let mut last: &Guard = &outer;

                {{
                    let inner: Guard = {{ id = 2 }};
                    last = &inner;
                    last = &outer;
                    {last}
                }}

                return last.id;
            }}"#
        ));

        let diagnostics = application.check_diagnostics();

        if outlives {
            assert_goal_state_diagnostic_kind(diagnostics, DiagnosticKind::CheckingEscapingStorageDependency);
        } else {
            assert!(!diagnostics.has_errors(), "{diagnostics:#?}");
        }
    }
}

#[test]
fn a_destructor_can_store_one_borrow_of_its_value_behind_another() {
    let source = |statements: &str| {
        format!(
            r#"{DECLARATIONS}
            struct Holder {{ mut item: &Item; }}

            struct Store {{ holder: &mut Holder; item: &Item; }}
            impl Store {{ destruct() {{ self.holder.item = self.item; }} }}

            func caller() -> i32
            {{
                let first: Item = {{ id = 1 }};
                let mut holder: Holder = {{ item = &first }};

                {statements}

                return holder.item.id;
            }}"#
        )
    };

    let inner =
        source("{ let second: Item = { id = 2 }; let store: Store = { holder = &mut holder, item = &second }; }");

    let outer =
        source("let second: Item = { id = 2 }; { let store: Store = { holder = &mut holder, item = &second }; }");

    assert_goal_state_diagnostic_kind(
        compilation(&inner).check_diagnostics(),
        DiagnosticKind::CheckingEscapingStorageDependency,
    );

    let accepted = compilation(&outer);
    let diagnostics = accepted.check_diagnostics();

    assert!(!diagnostics.has_errors(), "{diagnostics:#?}");
}

#[test]
fn a_destructor_stores_a_borrow_also_when_a_declaration_hides_the_type_of_its_value() {
    let source = |statements: &str| {
        format!(
            r#"{DECLARATIONS}
            struct Holder {{ mut item: &Item; }}

            struct Store {{ mut holder: &mut Holder; mut item: &Item; }}
            impl Store {{ destruct() {{ self.holder.item = self.item; }} }}

            func discard<T>(pos value: T) with(disposable<T>()) {{}}

            trait Finish {{ consume func finish(); }}
            impl Store(Finish) {{ consume func finish() {{}} }}
            impl Holder(Finish) {{ consume func finish() {{}} }}

            struct Job {{ mut job: box view Finish; }}

            trait Give
            {{
                consume func give(pos holder: &mut Holder);
                func lend(pos holder: &mut Holder);
            }}

            impl Holder(Give)
            {{
                consume func give(pos holder: &mut Holder) {{ holder.item = self.item; }}
                func lend(pos holder: &mut Holder) {{ holder.item = self.item; }}
            }}

            func caller(pos flag: bool) -> i32
            {{
                let first: Item = {{ id = 1 }};
                let mut holder: Holder = {{ item = &first }};

                {statements}

                return holder.item.id;
            }}"#
        )
    };

    let errors = |statements: &str| {
        compilation(&source(statements))
            .check_diagnostics()
            .iter()
            .filter(|diagnostic| diagnostic.severity() == SeverityKind::Error)
            .map(|diagnostic| diagnostic.kind())
            .collect::<Vec<_>>()
    };

    let store = "box(Store { holder = &mut holder, item = &second })";
    let plain = "box(Holder { item = &second })";

    for statements in [
        "discard<Store>({ holder = &mut holder, item = &second });",
        &format!("let store: box view Finish = {store}; store.finish();"),
        &format!("let store: box view Finish = {store}; if flag {{ store.finish(); }} else {{ store.finish(); }}"),
        &format!("let store: box box view Finish = box({store}); store.finish();"),
        &format!("let job: Job = {{ job = {store} }}; job.job.finish();"),
        &format!("let job: box view Give = {plain}; job.give(&mut holder);"),
        &format!("let job: box view Give = {plain}; job.lend(&mut holder);"),
        "let own: Holder = { item = &second }; let job: &view Give = &own; job.lend(&mut holder);",
    ] {
        assert_eq!(
            errors(&format!("{{ let second: Item = {{ id = 2 }}; {statements} }}")),
            [DiagnosticKind::CheckingEscapingStorageDependency],
            "{statements}"
        );
    }

    for statements in [
        "let second: Item = { id = 2 }; discard<Store>({ holder = &mut holder, item = &second });",
        "{ let second: Item = { id = 2 }; discard<Holder>({ item = &second }); }",
        &format!("let second: Item = {{ id = 2 }}; {{ let store: box view Finish = {store}; store.finish(); }}"),
        "{ let second: Item = { id = 2 }; let own: box view Finish = box(Holder { item = &second }); own.finish(); }",
        "{ let store: box view Finish = box(Store { holder = &mut holder, item = &first }); store.finish(); }",
    ] {
        assert_eq!(errors(statements), [], "{statements}");
    }
}

#[test]
fn the_end_of_a_value_of_an_unknown_type_can_store_a_borrow_that_it_took_in() {
    let source = |statements: &str| {
        format!(
            r#"{DECLARATIONS}
            struct Holder {{ mut item: &Item; }}

            trait Put {{ mut func put(pos given: Holder); }}

            func fill<T>(pos value: T, pos given: Holder) with(T: Put, disposable<T>())
            {{
                let second: Item = {{ id = 2 }};
                let mut own: T = value;

                {statements}
            }}"#
        )
    };

    assert_goal_state_diagnostic_kind(
        compilation(&source("own.put({ item = &second });")).check_diagnostics(),
        DiagnosticKind::CheckingEscapingStorageDependency,
    );

    let accepted = compilation(&source("own.put(given);"));
    let diagnostics = accepted.check_diagnostics();

    assert!(!diagnostics.has_errors(), "{diagnostics:#?}");
}
