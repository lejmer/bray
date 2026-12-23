use bray_diagnostics::DiagnosticKind;
use bray_testing::assert_goal_state_diagnostic_kind;

use super::fixtures::{compilation, execution_consumer};

const API: &str = r#"
    module api;

    struct Item { mut id: i32; }

    trait Indexer<T>
    {
        func at(pos value: &T) -> usize
            when(T: Copyable) { executes(total) ensures(result < 3) };
    }

    trait Chooser<T>
    {
        func choose(pos seen: &T, pos left: &Item, pos right: &Item) -> &Item
            when(T: Copyable) { borrows(left) };
    }

    func small<T>(pos value: &T, flag: bool) -> usize
        when(T: Copyable) { ensures(result < 3) when(flag) { executes(pure, total) } }
    {
        return 2;
    }

    predicate enough<const N: usize>() = N > 3;

    func ended<T>(pos value: &T) -> usize when(disposable<T>()) { ensures(result < 3) } { return 2; }
    func words<T>(pos value: &T) -> usize when(T == u32) { ensures(result < 3) } { return 2; }
    func many<T, const N: usize>(pos value: &T) -> usize when(N > 3) { ensures(result < 3) } { return 2; }
    func named<T, const N: usize>(pos value: &T) -> usize when(enough<N>()) { ensures(result < 3) } { return 2; }

    callable Limited<T> = func(pos seen: &T, pos left: &Item, pos right: &Item) -> &Item
        when(T: Copyable) { borrows(left) ensures(result.id == left.id) executes(pure, total) };

    func kept<T>(pos action: Limited<T>) -> Limited<T> { return action; }

    func pick<I>(pos indexer: &I, pos values: &[i32; 3]) -> i32
        with(I: Indexer<i32>)
    {
        let seen: i32 = 1;

        return values[indexer.at(&seen)];
    }
"#;

/// Checks a module that uses the package of `API`.
fn assert_consumer(source: &str, expected: Option<DiagnosticKind>) {
    let provider = compilation(API);

    assert!(!provider.check_diagnostics().has_errors(), "{:?}", provider.check_diagnostics());

    let source = source.replace("API", "example.package.api");

    let consumer = execution_consumer(
        &provider,
        &format!("module app; using example.package.api; struct Heavy {{}} struct Provider {{}} {source}"),
    );

    match expected {
        Some(kind) => assert_goal_state_diagnostic_kind(consumer.check_diagnostics(), kind),
        None => assert!(
            !consumer.check_diagnostics().has_errors(),
            "{source}: {:?}",
            consumer.check_diagnostics()
        ),
    }
}

#[test]
fn an_implementation_in_another_package_keeps_the_groups_of_its_trait_member() {
    let index = |ty: &str, contract: &str, index: u32| {
        format!(
            "impl Provider(API.Indexer<{ty}>) {{ func at(pos value: &{ty}) -> usize {contract} {{ return {index}; }} }}"
        )
    };

    assert_consumer(&index("i32", "executes(total) ensures(result < 3)", 2), None);
    assert_consumer(&index("Heavy", "", 7_000_000), None);

    assert_consumer(
        &index("i32", "executes(total)", 7_000_000),
        Some(DiagnosticKind::CheckingPostconditionNotProven),
    );

    let choose = |ty: &str, result: &str| {
        format!(
            r#"
                impl Provider(API.Chooser<{ty}>)
                {{
                    func choose(pos seen: &{ty}, pos left: &API.Item, pos right: &API.Item) -> &API.Item
                    {{
                        return {result};
                    }}
                }}
            "#
        )
    };

    assert_consumer(&choose("i32", "left"), None);
    assert_consumer(&choose("Heavy", "right"), None);

    assert_consumer(&choose("i32", "right"), Some(DiagnosticKind::CheckingUndeclaredResultBorrow));
}

#[test]
fn a_call_relies_on_the_groups_of_another_package_whose_static_guards_hold() {
    for (ty, value, expected) in [
        ("i32", "1", None),
        ("Heavy", "{}", Some(DiagnosticKind::CheckingPostconditionNotProven)),
    ] {
        let source = format!(
            r#"
                func caller() -> usize
                    ensures(result < 3)
                {{
                    let seen: {ty} = {value};

                    return API.small(&seen, flag = true);
                }}
            "#
        );

        assert_consumer(&source, expected);
    }

    for (flag, expected) in [
        ("true", None),
        ("false", Some(DiagnosticKind::CheckingExecutionGuaranteeNotProven)),
    ] {
        let source = format!(
            r#"
                func caller(pos seen: &i32) -> usize
                    executes(pure, total)
                {{
                    return API.small(seen, flag = {flag});
                }}
            "#
        );

        assert_consumer(&source, expected);
    }

    for (ty, expected) in [
        ("i32", None),
        ("Heavy", Some(DiagnosticKind::CheckingConflictingBorrow)),
    ] {
        let source = format!(
            r#"
                func caller<C>(pos chooser: &C, pos seen: &{ty}) -> i32
                    with(C: API.Chooser<{ty}>)
                {{
                    let left: API.Item = {{ id = 1 }};
                    let mut right: API.Item = {{ id = 2 }};
                    let picked = chooser.choose(seen, &left, &right);

                    right.id = 3;

                    return picked.id;
                }}
            "#
        );

        assert_consumer(&source, expected);
    }
}

#[test]
fn a_call_relies_on_each_form_of_static_guard_in_another_package() {
    for (call, constraint, met) in [
        ("ended<i32>(value)", "", true),
        ("ended<T>(other)", "with(disposable<T>())", true),
        ("ended<T>(other)", "", false),
        ("words<T>(other)", "with(T == u32)", true),
        ("words<i32>(value)", "", false),
        ("many<i32, 4>(value)", "", true),
        ("many<i32, 3>(value)", "", false),
        ("many<i32, N>(value)", "with(N > 3)", true),
        ("many<i32, N>(value)", "", false),
        ("named<i32, 4>(value)", "", true),
        ("named<i32, 3>(value)", "", false),
        ("named<i32, N>(value)", "with(API.enough<N>())", true),
        ("small<T>(other, flag = true)", "with(T: Copyable)", true),
        ("small<T>(other, flag = true)", "", false),
    ] {
        let source = format!(
            r#"
                func caller<T, const N: usize>(pos value: &i32, pos other: &T) -> usize
                    {constraint}
                    ensures(result < 3)
                {{
                    return API.{call};
                }}
            "#
        );

        assert_consumer(&source, (!met).then_some(DiagnosticKind::CheckingPostconditionNotProven));
    }
}

#[test]
fn a_callable_type_of_another_package_keeps_its_groups_with_static_guards() {
    for (ty, expected) in [
        ("i32", None),
        ("Heavy", Some(DiagnosticKind::CheckingConflictingBorrow)),
    ] {
        let source = format!(
            r#"
                func caller(pos seen: &{ty}, pos action: API.Limited<{ty}>) -> i32
                {{
                    let left: API.Item = {{ id = 1 }};
                    let mut right: API.Item = {{ id = 2 }};
                    let choose = API.kept<{ty}>(action);
                    let picked = choose(seen, &left, &right);

                    right.id = 3;

                    return picked.id;
                }}
            "#
        );

        assert_consumer(&source, expected);
    }
}
