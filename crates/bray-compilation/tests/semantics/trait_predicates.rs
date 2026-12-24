//! Conditions that name a trait's predicate on a type.

use bray_diagnostics::DiagnosticKind;
use bray_messages::DiagnosticRenderer;

use super::support::fixtures::source_errors;
use crate::test_support::compilation;

const LIMIT: &str = r#"
    trusted module app;

    trusted predicate witnessed();

    trait Limit
    {
        predicate fits(value: u32);

        predicate fits_twice(value: u32) = value < 1000 && fits(value * 2);
    }

    struct Small {}
    struct Large {}

    impl SmallLimit = Small(Limit)
    {
        predicate fits(value: u32) = value < 10;
    }

    impl LargeLimit = Large(Limit)
    {
        predicate fits(value: u32) = value < 100;
    }

    func need<T>(pos value: u32)
        with(T: Limit)
        requires(T(Limit).fits(value))
    {
    }
"#;

/// Checks a module with `declarations` after [`LIMIT`] and compares what it reports.
fn assert_errors(declarations: &str, expected: &[(DiagnosticKind, &str)]) {
    let errors = source_errors(&format!("{LIMIT}{declarations}"));

    let errors = errors.iter().map(|(kind, text)| (*kind, text.as_str())).collect::<Vec<_>>();

    assert_eq!(errors, expected, "{declarations}");
}

#[test]
fn a_predicate_on_a_type_means_what_the_implementation_says() {
    assert_errors(
        r#"
            func small(pos value: u32)
                requires(Small(Limit).fits(value))
                ensures(value < 10)
            {
                need<Small>(value);
                need<Large>(value);
            }

            func known()
            {
                need<Small>(9);
                need<Large>(99);
            }
        "#,
        &[],
    );

    assert_errors(
        "func large(pos value: u32) requires(Large(Limit).fits(value)) { need<Small>(value); }",
        &[(DiagnosticKind::CheckingRequirementNotProven, "need<Small>(value)")],
    );
}

#[test]
fn a_generic_body_only_knows_the_predicate_by_name() {
    assert_errors(
        r#"
            func pass<T>(pos value: u32)
                with(T: Limit)
                requires(T(Limit).fits(value))
                ensures(T(Limit).fits(value))
            {
                need<T>(value);
            }
        "#,
        &[],
    );

    assert_errors(
        r#"
            func other_type<T, U>(pos value: u32)
                with(T: Limit, U: Limit)
                requires(T(Limit).fits(value))
            {
                need<U>(value);
            }
        "#,
        &[(DiagnosticKind::CheckingRequirementNotProven, "need<U>(value)")],
    );

    assert_errors(
        r#"
            func guess<T>(pos value: u32)
                with(T: Limit)
                requires(value < 10)
            {
                need<T>(value);
            }
        "#,
        &[(DiagnosticKind::CheckingRequirementNotProven, "need<T>(value)")],
    );
}

#[test]
fn an_unproven_predicate_is_shown_with_its_type() {
    let source = format!(
        r#"{LIMIT}
            func other_type<T, U>(pos value: u32)
                with(T: Limit, U: Limit)
                requires(T(Limit).fits(value))
            {{
                need<U>(value);
            }}
        "#
    );

    let messages = compilation(&source)
        .check_diagnostics()
        .iter()
        .map(|diagnostic| DiagnosticRenderer::english().render(diagnostic).message().to_owned())
        .collect::<Vec<_>>();

    assert_eq!(messages, ["cannot establish call requirement `U(app.Limit).fits(value)`"]);
}

#[test]
fn a_predicate_with_a_body_in_the_trait_uses_the_predicates_of_the_type() {
    assert_errors(
        r#"
            func twice(pos value: u32)
                requires(Small(Limit).fits_twice(value))
                ensures(value < 5)
            {
            }

            func generic<T>(pos value: u32)
                with(T: Limit)
                requires(T(Limit).fits_twice(value))
                ensures(value < 1000 && T(Limit).fits(value * 2))
            {
            }
        "#,
        &[],
    );

    assert_errors(
        "func twice(pos value: u32) requires(Large(Limit).fits_twice(value)) ensures(value < 5) {}",
        &[(DiagnosticKind::CheckingPostconditionNotProven, "value < 5")],
    );
}

#[test]
fn a_trait_member_can_require_a_predicate_of_its_trait() {
    const STORE: &str = r#"
        trait Store
        {
            predicate accepts(value: u32);

            func store(pos value: u32) requires(accepts(value));
        }

        func put<S>(pos store: &S, pos value: u32)
            with(S: Store)
            requires(S(Store).accepts(value))
        {
            store.store(value);
        }

        struct Shelf {}
    "#;

    assert_errors(
        &format!(
            r#"{STORE}
                impl ShelfStore = Shelf(Store)
                {{
                    predicate accepts(value: u32) = value < 10;

                    func store(pos value: u32) requires(value < 20) {{}}
                }}

                func use_shelf(pos shelf: &Shelf) {{ put(shelf, 9); shelf.store(9); }}
            "#
        ),
        &[],
    );

    assert_errors(
        &format!(
            r#"{STORE}
                impl ShelfStore = Shelf(Store)
                {{
                    predicate accepts(value: u32) = value < 10;

                    func store(pos value: u32) requires(accepts(value)) {{}}
                }}

                func use_shelf(pos shelf: &Shelf) {{ shelf.store(10); }}
            "#
        ),
        &[(DiagnosticKind::CheckingRequirementNotProven, "shelf.store(10)")],
    );
}

#[test]
fn predicates_can_be_about_values_of_the_type() {
    const SIZED: &str = r#"
        trait Sized
        {
            predicate small(value: &Self);

            predicate both(value: &Self, other: &Self) = small(value) && small(other);

            static func smallest() -> Self ensures(small(&result));
        }

        struct Bag { size: u32; }

        impl BagSized = Bag(Sized)
        {
            predicate small(value: &Self) = value.size < 10;

            static func smallest() -> Self ensures(small(&result)) { return Bag { size = 0 }; }
        }

        struct Wrap<T> { item: T; }

        impl WrapSized = Wrap<T>(Sized)
            with(T: Sized)
        {
            predicate small(value: &Self) = T(Sized).small(&value.item);

            static func smallest() -> Self ensures(small(&result)) { return Wrap { item = T(Sized).smallest() }; }
        }

        func need_small<T>(pos value: &T) with(T: Sized) requires(T(Sized).small(value)) {}
    "#;

    assert_errors(
        &format!(
            r#"{SIZED}
                func one(pos bag: &Bag) requires(bag.size < 10) {{ need_small(bag); }}

                func two(pos bag: &Bag)
                    requires(Bag(Sized).both(bag, bag))
                    ensures(bag.size < 10)
                {{
                    need_small(bag);
                }}

                func either<T>(pos first: &T, pos second: &T)
                    with(T: Sized)
                    requires(T(Sized).both(first, second))
                {{
                    need_small(first);
                    need_small(second);
                }}

                func wrapped(pos bags: &Wrap<Bag>) requires(bags.item.size < 10) {{ need_small(bags); }}
            "#
        ),
        &[],
    );

    assert_errors(
        &format!("{SIZED} func unknown(pos bag: &Bag) {{ need_small(bag); }}"),
        &[(DiagnosticKind::CheckingRequirementNotProven, "need_small(bag)")],
    );
}

#[test]
fn a_function_can_tell_whether_a_predicate_holds() {
    assert_errors(
        r#"
            trait Checked
            {
                predicate allowed(value: u32);

                func check(pos value: u32) -> bool ensures(result == allowed(value));
            }

            impl SmallChecked = Small(Checked)
            {
                predicate allowed(value: u32) = value < 10;

                func check(pos value: u32) -> bool ensures(result == (value < 10)) { return value < 10; }
            }

            func need_allowed<T>(pos value: u32) with(T: Checked) requires(T(Checked).allowed(value)) {}

            func generic<T>(pos checker: &T, pos value: u32) with(T: Checked)
            {
                if checker.check(value)
                {
                    need_allowed<T>(value);
                }
            }

            func known(pos checker: &Small, pos value: u32)
            {
                if checker.check(value)
                {
                    need_allowed<Small>(value);
                }
            }
        "#,
        &[],
    );
}

#[test]
fn a_contract_can_assert_a_predicate_on_a_type() {
    assert_errors(
        r#"
            func checked(pos value: u32)
                requires(assert(Small(Limit).fits(value)))
                ensures(value < 10)
            {
            }
        "#,
        &[],
    );
}

#[test]
fn a_constant_evaluation_checks_a_predicate_on_a_type() {
    const SCALED: &str = r#"
        const func scaled(pos value: u32) -> u32
            requires(Small(Limit).fits(value))
            executes(pure, total)
        {
            return value * 2;
        }
    "#;

    assert_errors(&format!("{SCALED} const GOOD: u32 = scaled(9);"), &[]);

    let source = format!("{LIMIT}{SCALED} const BAD: u32 = scaled(10);");

    assert!(compilation(&source).check_diagnostics().has_errors());
}

#[test]
fn a_trusted_predicate_on_a_type_needs_trusted_evidence() {
    const OPEN: &str = r#"
        trait Door
        {
            trusted predicate unlocked(value: &Self);
        }

        func walk_in<D>(pos door: &D)
            with(D: Door)
            requires(trusted D(Door).unlocked(door))
        {
        }
    "#;

    assert_errors(
        &format!(
            r#"{OPEN}
                func pass<D>(pos door: &D)
                    with(D: Door)
                    requires(trusted D(Door).unlocked(door))
                {{
                    trusted walk_in(door);
                }}
            "#
        ),
        &[],
    );

    assert_errors(
        &format!("{OPEN} func guess<D>(pos door: &D) with(D: Door) {{ trusted walk_in(door); }}"),
        &[(DiagnosticKind::CheckingTrustedObligationNotProven, "walk_in(door)")],
    );

    assert_errors(
        &format!("{OPEN} func unmarked<D>(pos door: &D) with(D: Door) requires(D(Door).unlocked(door)) {{}}"),
        &[(DiagnosticKind::CheckingTrustedPredicateNotMarked, "D(Door).unlocked(door)")],
    );
}

#[test]
fn a_call_that_denies_a_trusted_predicate_ends_what_was_known() {
    const DOORS: &str = r#"
        trait Door
        {
            trusted predicate unlocked(value: &Self);
        }

        func walk_in<D>(pos door: &D)
            with(D: Door)
            requires(trusted D(Door).unlocked(door))
        {
        }

        trusted func lock<D>(pos door: &D)
            with(D: Door)
            ensures(!trusted D(Door).unlocked(door))
            executes(pure, total)
        {
        }

        trusted func look<D>(pos door: &D) with(D: Door) executes(pure, total) {}
    "#;

    let pass = |call: &str, ensures: &str| {
        format!(
            r#"{DOORS}
                trusted func pass<D>(pos door: &D)
                    with(D: Door)
                    requires(trusted D(Door).unlocked(door))
                    {ensures}
                {{
                    {call}(door);

                    trusted walk_in(door);
                }}
            "#
        )
    };

    assert_errors(&pass("look", ""), &[]);

    assert_errors(
        &pass("lock", "ensures(!trusted D(Door).unlocked(door))"),
        &[(DiagnosticKind::CheckingTrustedObligationNotProven, "walk_in(door)")],
    );
}

#[test]
fn predicates_that_lead_back_to_themselves_are_an_error() {
    let source = format!(
        r#"{LIMIT}
            struct Loop {{}}

            impl LoopLimit = Loop(Limit)
            {{
                predicate fits(value: u32) = Loop(Limit).fits(value);
            }}
        "#
    );

    assert!(compilation(&source).check_diagnostics().has_errors());
}

#[test]
fn a_type_without_the_implementation_has_no_such_predicate() {
    for declarations in [
        "struct Other {} func none(pos value: u32) requires(Other(Limit).fits(value)) {}",
        "func none<T>(pos value: u32) requires(T(Limit).fits(value)) {}",
        "func none(pos value: u32) requires(Small(Limit).unknown(value)) {}",
        "struct Bad {} impl BadLimit = Bad(Limit) {} func none(pos value: u32) requires(Bad(Limit).fits(value)) {}",
    ] {
        let source = format!("{LIMIT}{declarations}");

        assert!(compilation(&source).check_diagnostics().has_errors(), "{declarations}");
    }
}

#[test]
fn an_implementation_can_say_what_its_predicate_means_for_the_type_inside_it() {
    const WRAP: &str = r#"
        struct Wrap<T> { item: T; }

        impl WrapLimit = Wrap<T>(Limit)
            with(T: Limit)
        {
            predicate fits(value: u32) = value > 2 && value < 1000 && T(Limit).fits(value + 1);
        }
    "#;

    assert_errors(
        &format!(
            r#"{WRAP}
                func once(pos value: u32) requires(value > 2 && value < 9) {{ need<Wrap<Small>>(value); }}

                func twice(pos value: u32) requires(value > 2 && value < 8) {{ need<Wrap<Wrap<Small>>>(value); }}

                func three_times(pos value: u32)
                    requires(Wrap<Wrap<Wrap<Small>>>(Limit).fits(value))
                    ensures(value > 2 && value < 7)
                {{
                    need<Wrap<Wrap<Small>>>(value + 1);
                }}

                func inner<T>(pos value: u32)
                    with(T: Limit)
                    requires(Wrap<Wrap<T>>(Limit).fits(value))
                {{
                    need<Wrap<T>>(value + 1);
                    need<T>(value + 2);
                }}
            "#
        ),
        &[],
    );

    for (declaration, unproven) in [
        ("requires(value > 2 && value < 9)", "need<Wrap<Wrap<Small>>>(value)"),
        ("requires(value < 8)", "need<Wrap<Wrap<Small>>>(value)"),
        ("requires(Wrap<Small>(Limit).fits(value))", "need<Wrap<Wrap<Small>>>(value)"),
        (
            "requires(Wrap<Wrap<Small>>(Limit).fits(value))",
            "need<Wrap<Wrap<Wrap<Small>>>>(value)",
        ),
    ] {
        assert_errors(
            &format!("{WRAP} func wrapped(pos value: u32) {declaration} {{ {unproven}; }}"),
            &[(DiagnosticKind::CheckingRequirementNotProven, unproven)],
        );
    }
}

#[test]
fn a_predicate_that_needs_itself_for_larger_types_is_reported_once() {
    for (predicate, use_of_it) in [
        ("Wrap<Wrap<T>>(Limit).fits(value)", "need<Wrap<Small>>(1);"),
        ("Wrap<(T,)>(Limit).fits(value)", "need<Wrap<Small>>(1);"),
        ("Wrap<T>(Limit).fits(value + 1)", "need<Wrap<Small>>(1);"),
    ] {
        let errors = source_errors(&format!(
            r#"{LIMIT}
                struct Wrap<T> {{ item: T; }}

                impl WrapLimit = Wrap<T>(Limit) {{ predicate fits(value: u32) = {predicate}; }}

                func use_it() {{ {use_of_it} }}
            "#
        ));

        let circles = errors
            .iter()
            .filter(|(kind, _)| *kind == DiagnosticKind::CheckingRecursiveCondition)
            .count();

        assert_eq!(circles, 1, "{predicate}: {errors:?}");
    }
}
