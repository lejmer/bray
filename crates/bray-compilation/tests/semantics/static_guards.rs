//! `when(...)` groups whose guard is a condition on the generic arguments: what the body keeps, and what calls rely on.

use crate::test_support::compilation;
use bray_diagnostics::DiagnosticKind;
use bray_testing::assert_goal_state_diagnostic_kind;

const DECLARATIONS: &str = r#"
    module app;

    struct Item { mut id: i32; }
    struct Heavy {}

    predicate enough<const N: usize>() = N > 3;
    predicate thread_bound<const N: usize>() = N > 3 && same_thread_execution();

    func small<T, const N: usize>(pos value: &T) -> usize
        when(T: Copyable) { ensures(result < 3) executes(pure, total) }
    {
        return 2;
    }
"#;

fn assert_valid(source: &str) {
    let application = compilation(&format!("{DECLARATIONS}{source}"));
    let diagnostics = application.check_diagnostics();

    assert!(!diagnostics.has_errors(), "{source}: {diagnostics:#?}");
}

#[track_caller]
fn assert_rejected(source: &str, kind: DiagnosticKind) {
    let application = compilation(&format!("{DECLARATIONS}{source}"));

    assert_goal_state_diagnostic_kind(application.check_diagnostics(), kind);
}

/// The guards of each form, with generic arguments that meet it and some that don't.
const FORMS: &[(&str, &str, &str)] = &[
    ("T: Copyable", "i32, 1", "Heavy, 1"),
    ("disposable<T>()", "i32, 1", "&mut i32, 1"),
    ("T == u32", "u32, 1", "i32, 1"),
    ("N > 3", "i32, 4", "i32, 3"),
    ("enough<N>()", "i32, 4", "i32, 3"),
];

/// A function that promises something in a group with a guard, and a caller that relies on it.
fn relies_on(guard: &str, arguments: &str) -> String {
    let ty = arguments.split(',').next().expect("the arguments name a type");

    format!(
        r#"
            func limited<T, const N: usize>(pos value: &T) -> usize
                when({guard}) {{ ensures(result < 3) executes(pure, total) }}
            {{
                return 2;
            }}

            func caller(pos value: &{ty}) -> usize
                ensures(result < 3)
                executes(pure, total)
            {{
                return limited<{arguments}>(value);
            }}
        "#
    )
}

#[test]
fn a_call_relies_on_a_group_when_its_arguments_meet_the_static_guard() {
    for (guard, met, unmet) in FORMS {
        if *guard != "disposable<T>()" {
            assert_rejected(&relies_on(guard, unmet), DiagnosticKind::CheckingPostconditionNotProven);
        }

        assert_valid(&relies_on(guard, met));
    }
}

#[test]
fn a_body_keeps_what_each_group_with_a_static_guard_promises() {
    for (guard, ..) in FORMS {
        let source = |body: &str| {
            format!(
                r#"
                    func limited<T, const N: usize>(pos value: &T) -> usize
                        when({guard}) {{ ensures(result < 3) }}
                    {{
                        {body}
                    }}
                "#
            )
        };

        assert_valid(&source("return 2;"));
        assert_rejected(&source("return 7;"), DiagnosticKind::CheckingPostconditionNotProven);
    }
}

#[test]
fn a_body_relies_on_the_static_guard_in_its_group() {
    assert_valid(
        r#"
            func count<const N: usize>() -> usize
                when(N > 3) { ensures(result > 3) }
            {
                return N;
            }
        "#,
    );

    assert_rejected(
        r#"
            func count<const N: usize>() -> usize
                when(N > 2) { ensures(result > 3) }
            {
                return N;
            }
        "#,
        DiagnosticKind::CheckingPostconditionNotProven,
    );
}

#[test]
fn a_guard_about_the_call_is_not_static() {
    // The body of a group with a guard on the entry state is checked for the calls that meet it, and a call that doesn't
    // can't rely on it, whatever its generic arguments are.
    assert_rejected(
        &relies_on("thread_bound<N>()", "i32, 3"),
        DiagnosticKind::CheckingPostconditionNotProven,
    );

    assert_rejected(
        r#"
            async func limited<const N: usize>() -> usize
                when(thread_bound<N>()) { ensures(result < 3) }
            {
                return 2;
            }

            async func caller() -> usize
                ensures(result < 3)
            {
                return await limited<4>();
            }
        "#,
        DiagnosticKind::CheckingPostconditionNotProven,
    );
}

#[test]
fn a_static_guard_reports_what_is_wrong_with_it() {
    for (guard, kind) in [
        ("T: Missing", DiagnosticKind::BindingUnresolvedName),
        ("Missing: Copyable", DiagnosticKind::BindingUnresolvedName),
        ("disposable<Missing>()", DiagnosticKind::BindingUnresolvedName),
    ] {
        let source =
            format!("func limited<T>(pos value: &T) -> usize when({guard}) {{ ensures(result < 3) }} {{ return 2; }}");

        assert_rejected(&source, kind);
    }
}

/// What generic code can state about its parameters, with a guard that follows from it.
const KNOWN: &[(&str, &str)] = &[
    ("T: Copyable", "T: Copyable"),
    ("T: Copyable", "disposable<T>()"),
    ("disposable<T>()", "disposable<T>()"),
    ("T == u32", "T == u32"),
    ("T == u32", "T: Copyable"),
    ("N > 3", "N > 3"),
    ("enough<N>()", "enough<N>()"),
];

/// A generic caller that relies on a group, under what `clause` says.
fn generic_caller(guard: &str, constraint: &str, promises: &str) -> String {
    format!(
        r#"
            func limited<T, const N: usize>(pos value: &T, flag: bool) -> usize
                when({guard}) {{ ensures(result < 3) when(flag) {{ executes(pure, total) }} }}
            {{
                return 2;
            }}

            func caller<T, const N: usize>(pos value: &T) -> usize
                {constraint}
                {promises}
            {{
                return limited<T, N>(value, flag = true);
            }}
        "#
    )
}

#[test]
fn generic_code_relies_on_the_groups_that_its_own_constraints_meet() {
    for (known, guard) in KNOWN {
        let promises = "ensures(result < 3) executes(pure, total)";

        assert_valid(&generic_caller(guard, &format!("with({known})"), promises));
        assert_valid(&generic_caller(guard, &format!("when({known}) {{ {promises} }}"), ""));

        assert_rejected(
            &generic_caller(guard, "", promises),
            DiagnosticKind::CheckingPostconditionNotProven,
        );

        assert_rejected(
            &generic_caller(guard, "", "executes(pure, total)"),
            DiagnosticKind::CheckingExecutionGuaranteeNotProven,
        );
    }
}

#[test]
fn generic_code_relies_on_the_access_clauses_that_its_own_constraints_meet() {
    let source = |constraint: &str| {
        format!(
            r#"
                func choose<T>(pos seen: &T, pos left: &Item, pos right: &Item) -> &Item
                    when(T: Copyable) {{ borrows(left) }}
                {{
                    return left;
                }}

                func caller<T>(pos seen: &T) -> i32 {constraint}
                {{
                    let left: Item = {{ id = 1 }};
                    let mut right: Item = {{ id = 2 }};
                    let picked = choose(seen, &left, &right);

                    right.id = 3;

                    return picked.id;
                }}
            "#
        )
    };

    assert_valid(&source("with(T: Copyable)"));
    assert_rejected(&source(""), DiagnosticKind::CheckingConflictingBorrow);
}

const LIMITED: &str = r#"(pos seen: &T, pos left: &Item, pos right: &Item) -> &Item
        when(T: Copyable) { borrows(left) ensures(result.id == left.id) executes(pure, total) }"#;

/// A generic function that calls a value of the type `LIMITED`.
fn calls_value(constraint: &str, promises: &str) -> String {
    format!(
        r#"
            func caller<T>(pos seen: &T, pos choose: func{LIMITED}) -> i32
                {constraint}
                {promises}
            {{
                let left: Item = {{ id = 1 }};
                let mut right: Item = {{ id = 2 }};
                let picked = choose(seen, &left, &right);

                right.id = 3;

                return picked.id;
            }}
        "#
    )
}

#[test]
fn a_call_of_a_value_relies_on_the_groups_whose_static_guards_hold() {
    let promises = "ensures(result == 1) executes(pure, total)";

    assert_valid(&calls_value("with(T: Copyable)", promises));
    assert_rejected(&calls_value("", ""), DiagnosticKind::CheckingConflictingBorrow);

    let concrete = |ty: &str| {
        calls_value("", "")
            .replace("caller<T>", "caller")
            .replace("&T", &format!("&{ty}"))
            .replace("T: C", &format!("{ty}: C"))
    };

    assert_valid(&concrete("i32"));
    assert_rejected(&concrete("Heavy"), DiagnosticKind::CheckingConflictingBorrow);
}

/// A generic function that makes a value of the type `LIMITED`.
fn makes_value(contract: &str, body: &str) -> String {
    format!(
        r#"
            func make<T>() -> func{LIMITED}
            {{
                return lambda(pos seen: &T, pos left: &Item, pos right: &Item) -> &Item
                    {contract}
                {{
                    {body}
                }};
            }}
        "#
    )
}

#[test]
fn a_lambda_keeps_its_groups_with_static_guards() {
    let group = |clause: &str| format!("when(T: Copyable) {{ {clause} }}");

    let all = group("borrows(left) ensures(result.id == left.id) executes(pure, total)");

    assert_valid(&makes_value(&all, "return left;"));

    for (clause, body, kind) in [
        (
            "borrows(left)",
            "return &right.*;",
            DiagnosticKind::CheckingUndeclaredResultBorrow,
        ),
        (
            "ensures(result.id == left.id)",
            "return &right.*;",
            DiagnosticKind::CheckingPostconditionNotProven,
        ),
        (
            "executes(total)",
            "loop {} return left;",
            DiagnosticKind::CheckingExecutionGuaranteeNotProven,
        ),
        (
            "writes()",
            "right.id = 3; return left;",
            DiagnosticKind::CheckingWriteSetExceeded,
        ),
    ] {
        let source = format!(
            r#"
                func run<T>(pos value: &T)
                {{
                    let choose = lambda(pos seen: &T, pos left: &Item, pos right: &mut Item) -> &Item
                        {}
                    {{
                        {body}
                    }};
                }}
            "#,
            group(clause)
        );

        assert_rejected(&source, kind);
    }
}

#[test]
fn a_conversion_keeps_the_groups_of_the_target_with_static_guards() {
    let mismatch = DiagnosticKind::CheckingIncompatibleExpressionType;

    for (contract, valid) in [
        ("borrows(left) ensures(result.id == left.id) executes(pure, total)", true),
        (
            "when(disposable<T>()) { borrows(left) ensures(result.id == left.id) executes(pure, total) }",
            true,
        ),
        (
            "when(T == i32) { borrows(left) } ensures(result.id == left.id) executes(pure, total)",
            false,
        ),
        ("borrows(left) ensures(result.id == left.id)", false),
        ("borrows(left) executes(pure, total)", false),
        ("ensures(result.id == left.id) executes(pure, total)", false),
    ] {
        let source = format!(
            r#"
                func form<T>(
                    pos value: func(pos seen: &T, pos left: &Item, pos right: &Item) -> &Item {contract},
                ) -> func{LIMITED}
                {{
                    return value as func{LIMITED};
                }}
            "#
        );

        if valid {
            assert_valid(&source);
        } else {
            assert_rejected(&source, DiagnosticKind::CheckingNoApplicableCandidate);
        }
    }

    // Nobody can rely on a group that the types of the target don't meet.
    let converts = |ty: &str| {
        format!(
            r#"
                func take<T>(pos value: &T, pos action: func(pos value: &T) when(T: Copyable) {{ executes(total) }}) {{}}
                func act(pos value: &{ty}) {{}}

                func caller(pos value: &{ty}) {{ take(value, act); }}
            "#
        )
    };

    assert_valid(&converts("Heavy"));
    assert_rejected(&converts("i32"), mismatch);
}

#[test]
fn a_declared_function_keeps_its_groups_as_a_value() {
    assert_valid(
        r#"
            func make<T>() -> func(pos value: &T) -> usize when(T: Copyable) { ensures(result < 3) executes(total) }
            {
                return small<T, 1>;
            }
        "#,
    );
}

#[test]
fn a_group_in_the_other_kind_of_group_limits_calls_that_meet_both_guards() {
    for groups in [
        "when(flag) { when(T: Copyable) { borrows(left) } }",
        "when(T: Copyable) { when(flag) { borrows(left) } }",
    ] {
        let source = |constraint: &str, flag: &str| {
            format!(
                r#"
                    func caller<T>(
                        pos seen: &T,
                        pos choose: func(pos seen: &T, pos left: &Item, pos right: &Item, flag: bool) -> &Item {groups},
                    ) -> i32 {constraint}
                    {{
                        let left: Item = {{ id = 1 }};
                        let mut right: Item = {{ id = 2 }};
                        let picked = choose(seen, &left, &right, flag = {flag});

                        right.id = 3;

                        return picked.id;
                    }}
                "#
            )
        };

        assert_valid(&source("with(T: Copyable)", "true"));

        assert_rejected(&source("with(T: Copyable)", "false"), DiagnosticKind::CheckingConflictingBorrow);
        assert_rejected(&source("", "true"), DiagnosticKind::CheckingConflictingBorrow);
    }
}

#[test]
fn what_a_group_knows_helps_only_its_own_promises() {
    assert_rejected(
        r#"
            func caller<T>(pos value: &T) -> usize
                ensures(result < 3)
                when(T: Copyable) { executes(pure, total) }
            {
                return small<T, 1>(value);
            }
        "#,
        DiagnosticKind::CheckingPostconditionNotProven,
    );
}

#[test]
fn generic_code_relies_on_the_groups_of_a_trait_member() {
    let source = |constraint: &str| {
        format!(
            r#"
                trait Indexer<T>
                {{
                    func at(pos value: &T) -> usize
                        when(T: Copyable) {{ ensures(result < 3) executes(pure, total) }};
                }}

                func caller<I, T>(pos indexer: &I, pos value: &T) -> usize
                    with(I: Indexer<T>{constraint})
                    ensures(result < 3)
                    executes(pure, total)
                {{
                    return indexer.at(value);
                }}
            "#
        )
    };

    assert_valid(&source(", T: Copyable"));
    assert_rejected(&source(""), DiagnosticKind::CheckingPostconditionNotProven);
}

#[test]
fn generic_code_relies_on_the_groups_of_a_method_and_of_an_async_function() {
    for (constraint, valid) in [("with(T: Copyable)", true), ("", false)] {
        let sources = [
            format!(
                r#"
                    struct Holder<T>
                    {{
                        value: T;
                        limit: usize;

                        func size() -> usize
                            when(T: Copyable) {{ ensures(result == self.limit) }}
                        {{
                            return self.limit;
                        }}
                    }}

                    func caller<T>(pos holder: &Holder<T>) -> usize
                        {constraint}
                        ensures(result == holder.limit)
                    {{
                        return holder.size();
                    }}
                "#
            ),
            format!(
                r#"
                    async func later<T>(pos value: &T) -> usize
                        when(T: Copyable) {{ ensures(result < 3) }}
                    {{
                        return 2;
                    }}

                    async func caller<T>(pos value: &T) -> usize
                        {constraint}
                        ensures(result < 3)
                    {{
                        return await later(value);
                    }}
                "#
            ),
        ];

        for source in sources {
            if valid {
                assert_valid(&source);
            } else {
                assert_rejected(&source, DiagnosticKind::CheckingPostconditionNotProven);
            }
        }
    }
}

#[test]
fn an_implementation_keeps_each_form_of_static_guard_of_its_trait_member() {
    let source = |guard: &str, contract: &str, result: u32| {
        format!(
            r#"
                trait Sizer<T, const N: usize>
                {{
                    func size() -> usize when({guard}) {{ ensures(result < 3) }};
                }}

                struct Fixed<T, const N: usize> {{ value: T; }}

                impl<T, const N: usize> Fixed<T, N>(Sizer<T, N>)
                {{
                    func size() -> usize {contract} {{ return {result}; }}
                }}
            "#
        )
        .replace("impl<T, const N: usize> ", "impl ")
    };

    for (guard, ..) in FORMS {
        assert_valid(&source(guard, "ensures(result < 3)", 2));
        assert_valid(&source(guard, &format!("when({guard}) {{ ensures(result < 3) }}"), 2));

        assert_rejected(&source(guard, "", 2), DiagnosticKind::CheckingPostconditionNotProven);

        assert_rejected(
            &source(guard, "when(N == 9) { ensures(result < 3) }", 2),
            DiagnosticKind::CheckingPostconditionNotProven,
        );
    }
}

#[test]
fn a_lambda_changes_only_what_its_groups_with_static_guards_name() {
    let source = |change: &str| {
        format!(
            r#"
                func run<T>(pos value: &T)
                {{
                    let change = lambda(pos seen: &T, pos left: &mut Item, pos right: &mut Item)
                        writes(left, right)
                        when(T: Copyable) {{ writes(left) }}
                    {{
                        {change}
                    }};
                }}
            "#
        )
    };

    assert_valid(&source("left.id = 1;"));
    assert_rejected(&source("right.id = 1;"), DiagnosticKind::CheckingWriteSetExceeded);
}

#[test]
fn generic_code_relies_on_the_groups_of_a_refined_member() {
    let source = |constraint: &str, promises: &str| {
        format!(
            r#"
                trait Indexer<T>
                {{
                    func at(pos value: &T) -> usize;
                }}

                trait LowIndexer<T> = Indexer<T>
                {{
                    func at(pos value: &T) -> usize
                        when(T: Copyable) {{ ensures(result < 3) executes(pure, total) }};
                }}

                func caller<I, T>(pos indexer: &I, pos value: &T) -> usize
                    with(I: LowIndexer<T>{constraint})
                    {promises}
                {{
                    return indexer.at(value);
                }}
            "#
        )
    };

    let promises = "ensures(result < 3) executes(pure, total)";

    assert_valid(&source(", T: Copyable", promises));
    assert_valid(&source("", &format!("when(T: Copyable) {{ {promises} }}")));
    assert_rejected(&source("", promises), DiagnosticKind::CheckingPostconditionNotProven);
}

#[test]
fn generic_code_that_passes_a_value_on_relies_on_its_own_constraint() {
    let source = |constraint: &str| {
        format!(
            r#"
                func other<T>(pos value: T) -> T
                    when(T: Copyable) {{ executes(pure) }}
                {{
                    return value;
                }}

                func caller<T>(pos value: T) executes(pure) {constraint} {{ _ = other<T>(value); }}
            "#
        )
    };

    assert_valid(&source("with(T: Copyable)"));

    assert_rejected(
        &source("with(disposable<T>())"),
        DiagnosticKind::CheckingExecutionGuaranteeNotProven,
    );
}

#[test]
fn a_guard_can_call_what_has_a_group_with_the_same_guard() {
    assert_valid(
        r#"
            const func ready<const N: usize>() -> bool when(ready<N>()) { ensures(result) } { return true; }

            predicate certain<const N: usize>() = ready<N>();

            callable Action<const N: usize> = func() -> usize when(certain<N>()) { ensures(result < 3) };

            func run<const N: usize>(pos action: Action<N>) -> usize
                with(certain<N>())
                ensures(result < 3)
            {
                let other = lambda() -> usize when(certain<N>()) { ensures(result < 3) } { return 2; };

                _ = other();

                return action();
            }
        "#,
    );
}

#[test]
fn recursion_under_a_static_guard_has_to_end() {
    for source in [
        "func forever<T>(pos value: &T) when(T: Copyable) { executes(total) } { forever(value); }",
        "func forever<const N: usize>() when(N > 3) { executes(total) } { forever<N>(); }",
        "func forever<T>(pos value: &i32) when(i32: Copyable) { executes(total) } { forever<T>(value); }",
        r#"
            func first<T>(pos value: &T) when(T: Copyable) { executes(total) } { second(value); }

            func second<T>(pos value: &T) when(T: Copyable) { executes(total) } { first(value); }
        "#,
        r#"
            struct Holder<T>
            {
                func forever() when(T: Copyable) { executes(total) } { self.forever(); }
            }
        "#,
        r#"
            func forever<T>(pos value: &T)
                when(T: Copyable) { executes(total) }
            {
                let again = lambda(pos other: &T) when(T: Copyable) { executes(total) } { forever(other); };

                again(value);
            }
        "#,
    ] {
        assert_rejected(source, DiagnosticKind::CheckingExecutionGuaranteeNotProven);
    }

    assert_valid(
        r#"
            func count<T>(pos value: &T, pos left: usize)
                when(T: Copyable) { executes(total) }
            {
                if left > 0
                {
                    count(value, left - 1);
                }
            }
        "#,
    );
}

#[test]
fn a_view_method_that_is_total_under_a_static_guard_can_not_take_its_view() {
    for (parameter, guard) in [
        ("T", "disposable<T>()"),
        ("T", "T: Copyable"),
        ("const N: usize", "N > 3"),
    ] {
        let argument = parameter.trim_start_matches("const ").trim_end_matches(": usize");

        assert_rejected(
            &format!(
                r#"
                    trait Step<{parameter}>
                    {{
                        func run(pos other: &view Step<{argument}>) when({guard}) {{ executes(total) }};
                    }}
                "#
            ),
            DiagnosticKind::CheckingSelfTakingTotalFunction,
        );
    }
}

#[test]
fn a_finalizer_can_depend_on_whether_other_types_are_disposable() {
    let source = |container: &str, value: &str| {
        format!(
            r#"
                struct Slow
                {{
                    async finalize() {{}}
                }}

                struct Other
                {{
                    async finalize() when(disposable<Same>()) {{ executes(pure, total) }} {{}}
                }}

                struct Same
                {{
                    async finalize() when(disposable<Other>()) {{ executes(pure, total) }} {{}}
                }}

                struct Container<T>
                {{
                    value: T;

                    {container}
                }}

                struct Node
                {{
                    id: i32;
                    next: (box Container<Node>)?;
                }}

                func ends<T>(pos value: T) with(disposable<T>()) {{}}

                func caller(pos value: {value})
                {{
                    ends<{value}>(value);
                }}
            "#
        )
    };

    let waits = "async finalize() when(disposable<T>()) { executes(pure, total) } {}";

    let either =
        "async finalize() when(T == Slow) { executes(pure, total) } when(disposable<T>()) { executes(pure, total) } {}";

    let own = "async finalize() when(disposable<Container<T>>()) { executes(pure, total) } {}";
    let synchronous = "finalize() when(disposable<T>()) { executes(pure, total) } {}";

    for (container, value) in [
        (waits, "Node"),
        (waits, "Container<Node>"),
        (waits, "Container<Same>"),
        (waits, "Container<i32>"),
        (either, "Container<i32>"),
        (own, "Container<Node>"),
        (synchronous, "Container<Node>"),
    ] {
        assert_valid(&source(container, value));
    }

    for container in [waits, either, own, synchronous] {
        assert_rejected(
            &source(container, "Container<Slow>"),
            DiagnosticKind::CheckingTypeConditionNotSatisfied,
        );
    }
}

#[test]
fn a_guard_about_a_constant_follows_from_stronger_constraints() {
    let source = |guard: &str, constraint: &str| {
        format!(
            r#"
                func least<const N: usize>() -> usize when({guard}) {{ ensures(result < 3) }} {{ return 2; }}

                func caller<const N: usize>() -> usize with({constraint}) ensures(result < 3) {{ return least<N>(); }}
            "#
        )
    };

    for (guard, constraint) in [
        ("N > 3", "N > 5"),
        ("N > 3", "3 < N"),
        ("N > 3", "N > 3 && N < 9"),
        ("N > 3", "N == 4"),
        ("N >= 4", "N > 3"),
    ] {
        assert_valid(&source(guard, constraint));
    }

    for (guard, constraint) in [("N > 3", "N > 2"), ("N > 3", "N < 5"), ("N == 4", "N > 3")] {
        assert_rejected(&source(guard, constraint), DiagnosticKind::CheckingPostconditionNotProven);
    }
}

#[test]
fn a_constant_can_not_depend_on_a_guard_that_reads_it() {
    for promises in ["executes(pure)", "ensures(result > 3)"] {
        assert_rejected(
            &format!(
                r#"
                    const LIMIT: usize = limit();

                    const func limit() -> usize when(LIMIT > 3) {{ {promises} }} {{ return 4; }}
                "#
            ),
            DiagnosticKind::CheckingCyclicConstantDefinition,
        );
    }

    // Which part of the cycle is checked first depends on the threads, so one check could miss a lost error.
    for _ in 0..20 {
        for source in [
            "const FIRST: usize = limit(); const LAST: usize = FIRST;
            const func limit() -> usize when(LAST > 3) { executes(pure) } { return 4; }",
            "const LAST: usize = FIRST; const FIRST: usize = limit(4);
            const func limit(pos value: usize) -> usize when(value > LAST) { executes(pure) } { return 4; }",
        ] {
            assert_rejected(source, DiagnosticKind::CheckingCyclicConstantDefinition);
        }
    }
}

#[test]
fn values_of_a_generic_type_end_as_the_static_guard_says() {
    let source = |guard: &str, ty: &str| {
        format!(
            r#"
                struct Guarded<T> with(disposable<T>())
                {{
                    value: T;

                    destruct() when(T: Copyable) {{ executes(pure, total) }} {{}}
                }}

                struct Calm {{ destruct() executes(pure, total) {{}} }}
                struct Loud {{ destruct() {{}} }}

                func eat<T>(pos value: {ty}) with(disposable<T>()) when({guard}) {{ executes(total) }} {{}}
            "#
        )
    };

    for (guard, ty) in [
        ("T: Copyable", "T"),
        ("T: Copyable", "(T, T)"),
        ("T: Copyable", "Guarded<T>"),
        ("T == i32", "T"),
        ("T == Calm", "T"),
    ] {
        assert_valid(&source(guard, ty));
    }

    for (guard, ty) in [
        ("disposable<T>()", "T"),
        ("T == Loud", "T"),
        ("T == Loud", "Guarded<T>"),
    ] {
        assert_rejected(&source(guard, ty), DiagnosticKind::CheckingExecutionGuaranteeNotProven);
    }

    assert_valid(
        r#"
            struct Guarded<T> { value: T; destruct() when(T: Copyable) { executes(pure, total) } {} }

            func eat<T>(pos value: Guarded<T>) with(T: Copyable) executes(total) {}
        "#,
    );
}

#[test]
fn many_values_with_several_ways_to_end_are_checked_quickly() {
    let source = |last: &str| {
        let fields = (1..=40)
            .map(|length| format!("field{length}: Part<[i32; {length}]>;"))
            .collect::<String>();

        format!(
            r#"
                struct Slow {{ async finalize() {{}} }}

                struct Part<T>
                {{
                    value: T;

                    async finalize()
                        when(disposable<T>()) {{ executes(pure, total) }}
                        when(T: Copyable) {{ executes(pure, total) }}
                    {{}}
                }}

                struct Whole {{ {fields} last: {last}; }}

                func ends<T>(pos value: T) with(disposable<T>()) {{}}

                func caller(pos value: Whole) {{ ends<Whole>(value); }}
            "#
        )
    };

    assert_valid(&source("i32"));
    assert_rejected(&source("Slow"), DiagnosticKind::CheckingTypeConditionNotSatisfied);
}

#[test]
fn a_finalizer_can_depend_on_a_trait_that_asks_whether_its_type_is_disposable() {
    assert_rejected(
        r#"
            trait Ends {}

            struct Container<T>
            {
                value: T;

                async finalize() when(Container<T>: Ends) { executes(pure, total) } {}
            }

            impl Container<T>(Ends) with(disposable<Container<T>>()) {}

            func ends<T>(pos value: T) with(disposable<T>()) {}

            func caller(pos value: Container<i32>) { ends<Container<i32>>(value); }
        "#,
        DiagnosticKind::CheckingTypeConditionNotSatisfied,
    );
}

#[test]
fn a_guard_can_not_call_what_takes_a_value_of_its_type() {
    for clause in [
        "when(measure(action) > size) { executes(total) }",
        "requires(measure(action) > size)",
    ] {
        assert_rejected(
            &format!("const func measure(pos action: func(pos size: usize) {clause}) -> usize {{ return 1; }}"),
            DiagnosticKind::CheckingRecursiveCondition,
        );
    }
}
