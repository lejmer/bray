//! `isolated(...)` postconditions in `when(...)` groups.

use crate::test_support::compilation;
use bray_diagnostics::DiagnosticKind;
use bray_testing::assert_goal_state_diagnostic_kind;

const DECLARATIONS: &str = r#"
    trusted module app;

    trusted predicate witnessed();

    struct Number { mut value: usize; }
    struct Holder { mut item: &Number; }

    func keep(pos holder: &mut Holder, pos number: &Number, stores: bool)
        requires(isolated(storage = number.*, from = holder))
        when(!stores)
        {
            ensures(isolated(storage = number.*, from = holder))
        }
    {
        if stores { holder.item = number; }
    }

    func needs(pos number: &Number, pos holder: &mut Holder)
        requires(isolated(storage = number.*, from = holder)) {}

    trait Keeper
    {
        func keep(pos holder: &mut Holder, pos number: &Number, stores: bool)
            requires(isolated(storage = number.*, from = holder))
            when(!stores)
            {
                ensures(isolated(storage = number.*, from = holder))
            };
    }

    struct Unit {}

    callable Keep = func(pos holder: &mut Holder, pos number: &Number, stores: bool)
        requires(isolated(storage = number.*, from = holder))
        when(!stores)
        {
            ensures(isolated(storage = number.*, from = holder))
        };
"#;

fn assert_valid(source: &str) {
    let application = compilation(&format!("{DECLARATIONS}{source}"));
    let diagnostics = application.check_diagnostics();

    assert!(!diagnostics.has_errors(), "{source}: {diagnostics:#?}");
}

fn assert_rejected(source: &str, kind: DiagnosticKind) {
    let application = compilation(&format!("{DECLARATIONS}{source}"));

    assert_goal_state_diagnostic_kind(application.check_diagnostics(), kind);
}

/// Calls something that may store the number and then needs it to be isolated from the holder.
fn caller(call: &str) -> String {
    format!(
        r#"
            func caller(pos holder: &mut Holder, pos number: &Number, flag: bool)
                requires(isolated(storage = number.*, from = holder))
            {{
                {call}

                needs(number, holder);
            }}
        "#
    )
}

/// Promises in a group that the number stays isolated when nothing is stored.
fn stores(requirement: &str, body: &str) -> String {
    format!(
        r#"
            func store(pos holder: &mut Holder, pos number: &Number, stores: bool)
                {requirement}
                when(!stores)
                {{
                    ensures(isolated(storage = number.*, from = holder))
                }}
            {{
                {body}
            }}
        "#
    )
}

const REQUIREMENT: &str = "requires(isolated(storage = number.*, from = holder))";

#[test]
fn a_caller_relies_on_isolation_where_it_proves_the_guard() {
    assert_valid(&caller("keep(holder, number, stores = false);"));
    assert_valid(&caller("if !flag { keep(holder, number, stores = flag); }"));

    for stores in ["true", "flag"] {
        assert_rejected(
            &caller(&format!("keep(holder, number, stores = {stores});")),
            DiagnosticKind::CheckingIsolationNotProven,
        );
    }
}

#[test]
fn a_body_keeps_the_isolation_of_a_group_where_its_guard_holds() {
    assert_valid(&stores(REQUIREMENT, "if stores { holder.item = number; }"));

    assert_valid(&stores(
        REQUIREMENT,
        "if stores { return; } keep(holder, number, stores = stores);",
    ));

    assert_rejected(
        &stores(REQUIREMENT, "holder.item = number;"),
        DiagnosticKind::CheckingBrokenIsolation,
    );

    // A change of an input counts only where the guard can hold.
    let change = |body: &str| {
        stores(REQUIREMENT, body)
            .replace("pos holder: &mut Holder,", "pos mut holder: &mut Holder,")
            .replace("stores: bool)", "stores: bool, given: &mut Holder)")
    };

    assert_valid(&change("if stores { holder = &mut given.*; }"));

    assert_rejected(
        &change("if !stores { holder = &mut given.*; }"),
        DiagnosticKind::CheckingIsolationPromiseNotProven,
    );

    // Nothing says what was stored before the call.
    assert_rejected(
        &stores("", "if stores { holder.item = number; }"),
        DiagnosticKind::CheckingIsolationPromiseNotProven,
    );
}

#[test]
fn an_unproven_isolation_is_reported_where_its_group_states_it() {
    let source = format!(
        "{DECLARATIONS}{}",
        r#"
            func store(pos holder: &mut Holder, pos first: &Number, pos second: &Number, stores: bool)
                requires(isolated(storage = first.*, from = holder))
                when(!stores)
                {
                    ensures(isolated(storage = second.*, from = holder))
                }
                ensures(isolated(storage = first.*, from = holder))
            {}
        "#
    );

    let application = compilation(&source);
    let diagnostics = application.check_diagnostics();

    assert_goal_state_diagnostic_kind(diagnostics, DiagnosticKind::CheckingIsolationPromiseNotProven);

    let span = diagnostics
        .iter()
        .find(|diagnostic| diagnostic.kind() == DiagnosticKind::CheckingIsolationPromiseNotProven)
        .and_then(|diagnostic| diagnostic.primary_span())
        .expect("the error names its clause");

    let text = application.text_span(span).range().slice_str(&source);

    assert_eq!(text, Some("isolated(storage = second.*, from = holder)"));
}

#[test]
fn an_implementation_keeps_the_isolation_of_its_trait_member() {
    let implementation = |body: &str| {
        format!(
            r#"
                impl Unit(Keeper)
                {{
                    func keep(pos holder: &mut Holder, pos number: &Number, stores: bool)
                        requires(isolated(storage = number.*, from = holder))
                    {{
                        {body}
                    }}
                }}
            "#
        )
    };

    let call = caller("keeper.keep(holder, number, stores = false);").replace("flag: bool", "keeper: &Unit");

    assert_valid(&format!("{}{call}", implementation("if stores { holder.item = number; }")));

    assert_rejected(
        &implementation("holder.item = number;"),
        DiagnosticKind::CheckingBrokenIsolation,
    );
}

#[test]
fn a_callable_value_promises_isolation_in_its_groups() {
    let call =
        |ty: &str| caller("given(holder, number, stores = false);").replace("flag: bool", &format!("given: {ty}"));

    assert_valid(&call("Keep"));

    assert_rejected(
        &call("func(pos holder: &mut Holder, pos number: &Number, stores: bool)"),
        DiagnosticKind::CheckingIsolationNotProven,
    );
}

#[test]
fn a_lambda_keeps_the_isolation_of_its_groups() {
    let lambda = |body: &str| {
        format!(
            r#"
                func form() -> Keep
                {{
                    return lambda(pos holder: &mut Holder, pos number: &Number, stores: bool)
                        requires(isolated(storage = number.*, from = holder))
                        when(!stores)
                        {{
                            ensures(isolated(storage = number.*, from = holder))
                        }}
                    {{
                        {body}
                    }};
                }}
            "#
        )
    };

    assert_valid(&lambda("if stores { holder.item = number; }"));
    assert_rejected(&lambda("holder.item = number;"), DiagnosticKind::CheckingBrokenIsolation);
}

#[test]
fn a_conversion_keeps_the_isolation_that_the_groups_of_the_target_promise() {
    assert_valid("func form() -> Keep { return keep; }");

    assert_rejected(
        r#"
            func forget(pos holder: &mut Holder, pos number: &Number, stores: bool)
            {
                holder.item = number;
            }

            func form() -> Keep { return forget; }
        "#,
        DiagnosticKind::CheckingIncompatibleExpressionType,
    );
}

#[test]
fn a_group_for_some_types_promises_isolation_for_calls_with_those_types() {
    let generic = r#"
        func keep_for<T>(pos holder: &mut Holder, pos number: &Number, value: &T)
            requires(isolated(storage = number.*, from = holder))
            when(T: Copyable)
            {
                ensures(isolated(storage = number.*, from = holder))
            }
        {}
    "#;

    let call = caller("keep_for(holder, number, value = value);");

    assert_valid(&format!("{generic}{}", call.replace("flag: bool", "value: &i32")));

    assert_rejected(
        &format!("{generic}{}", call.replace("flag: bool", "value: &box i32")),
        DiagnosticKind::CheckingIsolationNotProven,
    );

    assert_rejected(
        &generic.replace("{}", "{ holder.item = number; }"),
        DiagnosticKind::CheckingBrokenIsolation,
    );
}

#[test]
fn a_callable_type_promises_isolation_for_some_types() {
    let shelf = r#"
        struct Shelf<T>
        {
            keep: func(pos holder: &mut Holder, pos number: &Number, value: &T)
                requires(isolated(storage = number.*, from = holder))
                when(T: Copyable)
                {
                    ensures(isolated(storage = number.*, from = holder))
                };
        }

        func fill<T>(value: func(pos holder: &mut Holder, pos number: &Number, value: &T)
            requires(isolated(storage = number.*, from = holder))) -> Shelf<T>
        {
            return { keep = value };
        }
    "#;

    let call = |bound: &str| {
        caller("shelf.keep(holder, number, value = value);")
            .replace("func caller(", "func caller<T>(")
            .replace("flag: bool)", &format!("shelf: &Shelf<T>, value: &T){bound}"))
    };

    let shelf_only = shelf.split("func fill").next().expect("the struct comes first");

    assert_valid(&format!("{shelf_only}{}", call(" with(T: Copyable)")));

    assert_rejected(&format!("{shelf_only}{}", call("")), DiagnosticKind::CheckingIsolationNotProven);

    // A value that doesn't promise it for those types isn't one of this type.
    assert_rejected(shelf, DiagnosticKind::CheckingIncompatibleExpressionType);
}

#[test]
fn a_restated_member_promises_isolation_to_calls_that_meet_what_the_trait_member_requires() {
    let traits = |promise: &str| {
        format!(
            r#"
                trait Open
                {{
                    func keep(pos holder: &mut Holder, pos number: &Number, count: usize)
                        requires(isolated(storage = number.*, from = holder), count > 0);
                }}

                trait Counted = Open
                {{
                    func keep(pos holder: &mut Holder, pos number: &Number, count: usize)
                        requires(isolated(storage = number.*, from = holder), count > 0)
                        {promise};
                }}

                trait Plain = Open
                {{
                    func keep(pos holder: &mut Holder, pos number: &Number, count: usize)
                        requires(isolated(storage = number.*, from = holder));
                }}
            "#
        )
    };

    let call = |count: &str| {
        caller(&format!("keeper.keep(holder, number, count = {count});"))
            .replace("func caller(", "func caller<K>(")
            .replace("flag: bool)", "keeper: &K, count: usize) with(K: Counted, K: Plain)")
    };

    let promise = "ensures(isolated(storage = number.*, from = holder))";

    assert_valid(&format!("{}{}", traits(promise), call("1")));

    // `Plain` leaves out that the count is positive, which a call still has to establish.
    for (promise, count, kind) in [
        (promise, "count", DiagnosticKind::CheckingRequirementNotProven),
        ("", "1", DiagnosticKind::CheckingIsolationNotProven),
    ] {
        assert_rejected(&format!("{}{}", traits(promise), call(count)), kind);
    }
}

#[test]
fn a_trusted_declaration_vouches_for_isolation_in_a_group() {
    // Nothing requires the isolation, so the body can't show it.
    let store = |modifier: &str, condition: &str| {
        stores("", "if stores { holder.item = number; }")
            .replace("func store", &format!("{modifier} func store"))
            .replace("ensures(isolated", &format!("ensures({condition}"))
    };

    let call = |stores: &str| {
        format!(
            "func client(pos holder: &mut Holder, pos number: &Number)
            {{
                store(holder, number, stores = {stores});
                needs(number, holder);
            }}"
        )
    };

    let vouched = store("trusted", "trusted isolated");

    assert_valid(&format!("{vouched}{}", call("false")));

    for (source, kind) in [
        (format!("{vouched}{}", call("true")), DiagnosticKind::CheckingIsolationNotProven),
        (store("trusted", "isolated"), DiagnosticKind::CheckingIsolationPromiseNotProven),
        (store("", "trusted isolated"), DiagnosticKind::CheckingMisplacedTrustedIsolation),
        (
            "func make()
            {
                let store = lambda(pos holder: &mut Holder, pos number: &Number, stores: bool)
                    when(!stores) { ensures(trusted isolated(storage = number.*, from = holder)) } {};
            }"
            .to_owned(),
            DiagnosticKind::CheckingMisplacedTrustedIsolation,
        ),
        (
            "callable Store = func(pos holder: &mut Holder, pos number: &Number, stores: bool)
                when(!stores) { ensures(trusted isolated(storage = number.*, from = holder)) };"
                .to_owned(),
            DiagnosticKind::CheckingMisplacedTrustedIsolation,
        ),
        (
            store("trusted", "trusted isolated").replace("from = holder)", "from = missing)"),
            DiagnosticKind::BindingUnresolvedName,
        ),
    ] {
        assert_rejected(&source, kind);
    }
}

#[test]
fn an_implementation_vouches_for_isolation_in_the_group_of_its_trait_member() {
    let implementation = |condition: &str| {
        let member = |condition: &str| {
            format!(
                "trusted func store(pos holder: &mut Holder, pos number: &Number, stores: bool)
                    when(!stores) {{ ensures({condition}(storage = number.*, from = holder)) }}"
            )
        };

        format!(
            "trait Store {{ {}; }}
            impl Unit(Store) {{ {} {{ if stores {{ holder.item = number; }} }} }}",
            member("isolated"),
            member(condition)
        )
    };

    assert_valid(&implementation("trusted isolated"));

    assert_rejected(&implementation("isolated"), DiagnosticKind::CheckingIsolationPromiseNotProven);
}

#[test]
fn a_type_meets_a_trait_refinement_only_with_the_isolation_that_it_promises() {
    let source = |promise: &str, own: &str, body: &str| {
        format!(
            r#"
                trait Open
                {{
                    func keep(pos holder: &mut Holder, pos number: &Number, stores: bool) {REQUIREMENT};
                }}

                trait Kept = Open
                {{
                    func keep(pos holder: &mut Holder, pos number: &Number, stores: bool) {REQUIREMENT} {promise};
                }}

                impl Unit(Open)
                {{
                    func keep(pos holder: &mut Holder, pos number: &Number, stores: bool) {REQUIREMENT} {own} {{ {body} }}
                }}

                func run<K>(keeper: &K) with(K: Kept) {{}}

                func call(value: &Unit) {{ run(keeper = value); }}
            "#
        )
    };

    let always = "ensures(isolated(storage = number.*, from = holder))";
    let guarded = format!("when(!stores) {{ {always} }}");

    for (promise, own) in [(always, always), (&guarded, &guarded), (&guarded, always)] {
        assert_valid(&source(promise, own, ""));
    }

    for (promise, own) in [(always, ""), (&guarded, ""), (always, &guarded)] {
        assert_rejected(
            &source(promise, own, "if stores { holder.item = number; }"),
            DiagnosticKind::CheckingNoApplicableCandidate,
        );
    }
}

#[test]
fn a_group_for_some_types_inside_one_for_some_calls_keeps_apart_what_is_vouched_for() {
    assert_valid(
        r#"
            trusted func store<T>(pos holder: &mut Holder, pos number: &Number, pos other: &Number, stores: bool, value: &T)
                requires(isolated(storage = other.*, from = holder))
                ensures(trusted isolated(storage = number.*, from = holder))
                when(!stores)
                {
                    when(T: Copyable) { ensures(isolated(storage = other.*, from = holder)) }
                }
            {}
        "#,
    );
}
