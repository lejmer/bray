//! What the destructor of a value can still read when the value ends.

use bray_diagnostics::DiagnosticKind::{self, CheckingConflictingBorrow};

use super::support::fixtures::assert_source_errors;

/// Checks bodies that get two items and `Watch`, which has a destructor that reads the item it borrows.
fn assert_errors(cases: &[(&str, &[(DiagnosticKind, &str)])]) {
    for (body, expected) in cases {
        let source = format!(
            r"
            module app;

            struct Item {{ mut id: i32; }}

            struct Watch
            {{
                mut seen: &Item;

                destruct() {{ let id = self.seen.id; }}
            }}

            struct Plain {{ mut seen: &Item; }}

            struct Holder<T> {{ mut value: T; }}

            trait Named {{ func name() -> i32; }}

            impl WatchNamed = Watch(Named) {{ func name() -> i32 {{ return 1; }} }}

            func eat(pos item: Item) {{}}

            func drop_watch(pos watch: Watch) {{}}

            func run(mut pos item: Item, pos other: Item)
            {{
                {body}
            }}"
        );

        assert_source_errors(&source, expected, body);
    }
}

#[test]
fn what_a_destructor_reads_stays_unchanged_until_the_value_ends() {
    assert_errors(&[
        (
            "let watch: Watch = { seen = &item }; item.id = 2;",
            &[(CheckingConflictingBorrow, "item.id")],
        ),
        (
            "let watch: Watch = { seen = &item }; eat(item);",
            &[(CheckingConflictingBorrow, "item")],
        ),
        ("let plain: Plain = { seen = &item }; item.id = 2;", &[]),
        ("{ let watch: Watch = { seen = &item }; } item.id = 2;", &[]),
        ("let watch: Watch = { seen = &item }; drop_watch(watch); item.id = 2;", &[]),
        (
            "let mut watch: Watch = { seen = &item }; item.id = 2; watch = { seen = &other };",
            &[(CheckingConflictingBorrow, "item.id")],
        ),
        (
            "let mut watch: Watch = { seen = &item }; watch = { seen = &other }; item.id = 2;",
            &[],
        ),
    ]);
}

#[test]
fn a_destructor_counts_wherever_its_value_is_kept() {
    for kept in [
        "let kept: box Watch = box({ seen = &item });",
        "let kept: Watch? = { seen = &item };",
        "let kept: (Watch, i32) = ({ seen = &item }, 3);",
        "let kept: [Watch; 1] = [{ seen = &item }];",
        "let kept: Holder<Watch> = { value = { seen = &item } };",
        "let kept: box view Named = box(Watch { seen = &item });",
    ] {
        assert_errors(&[
            (&format!("{kept} item.id = 2;"), &[(CheckingConflictingBorrow, "item.id")]),
            (&format!("{{ {kept} }} item.id = 2;"), &[]),
        ]);
    }
}
