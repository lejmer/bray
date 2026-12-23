use bray_diagnostics::DiagnosticKind;

use crate::support::fixtures::source_errors;

const DECLARATIONS: &str = r#"
    module app;

    using core.atomic;

    struct Marker {}

    struct Pair
    {
        hits: core.atomic.Atomic<usize>;
        misses: core.atomic.Atomic<usize>;
    }

    const THREE: usize = 3;

    static COUNT<const N: usize>: core.atomic.Atomic<usize> = core.atomic.initialize<usize>(N);
    static TYPED<T>: core.atomic.Atomic<usize> = core.atomic.initialize<usize>(0);

    static PAIRS<const N: usize>: Pair = {
        hits = core.atomic.initialize<usize>(N),
        misses = core.atomic.initialize<usize>(N),
    };

    func count<const N: usize>()
        writes(COUNT<N>)
    {
        core.atomic.store<usize, 0>(&COUNT<N>, 1);
    }

    func mark<T>()
        writes(TYPED<T>)
    {
        core.atomic.store<usize, 0>(&TYPED<T>, 1);
    }
"#;

/// Checks declarations whose only errors have `kind`.
fn assert_errors(declarations: &str, kind: DiagnosticKind) {
    let errors = source_errors(&format!("{DECLARATIONS}{declarations}"));

    assert!(
        !errors.is_empty() && errors.iter().all(|(found, _)| *found == kind),
        "{declarations}: {errors:#?}"
    );
}

fn assert_accepted(declarations: &str) {
    let errors = source_errors(&format!("{DECLARATIONS}{declarations}"));

    assert!(errors.is_empty(), "{declarations}: {errors:#?}");
}

#[test]
fn a_write_set_names_one_instance_of_a_generic_static() {
    for (written, called) in [
        ("COUNT<3>", "count<3>()"),
        ("COUNT<THREE>", "count<3>()"),
        ("COUNT<1 + 2>", "count<3>()"),
        ("COUNT<M>", "count<M>()"),
        ("TYPED<i32>", "mark<i32>()"),
        ("PAIRS<M>.hits", "core.atomic.store<usize, 0>(&PAIRS<M>.hits, 1)"),
        ("COUNT<3>", "count<THREE>()"),
        ("COUNT<3>", "core.atomic.store<usize, 0>(&COUNT<1 + 2>, 1)"),
    ] {
        assert_accepted(&format!("func caller<const M: usize>() writes({written}) {{ {called}; }}"));
    }

    for (written, called) in [
        ("COUNT<4>", "count<3>()"),
        ("COUNT<M>", "count<3>()"),
        ("COUNT<4>", "core.atomic.store<usize, 0>(&COUNT<3>, 1)"),
        ("TYPED<i64>", "mark<i32>()"),
        ("PAIRS<M>.hits", "core.atomic.store<usize, 0>(&PAIRS<M>.misses, 1)"),
    ] {
        assert_errors(
            &format!("func caller<const M: usize>() writes({written}) {{ {called}; }}"),
            DiagnosticKind::CheckingWriteSetExceeded,
        );
    }
}

#[test]
fn a_result_can_borrow_from_an_instance_of_a_generic_static() {
    assert_accepted(
        r#"
            func shared<const N: usize>() -> &core.atomic.Atomic<usize>
                borrows(&COUNT<N>)
            {
                return &COUNT<N>;
            }
        "#,
    );
}

#[test]
fn a_trait_member_can_name_a_static_with_its_type_arguments() {
    const RUNNER: &str = "trait Runner<T> { func run() writes(TYPED<T>); }";

    let runner = |contract: &str, marked: &str, written: &str| {
        format!(
            r#"
                {RUNNER}

                impl Marker(Runner<i32>)
                {{
                    func run() {contract} {{ mark<{marked}>(); }}
                }}

                func caller(pos marker: &Marker) writes(TYPED<{written}>) {{ marker.run(); }}
            "#
        )
    };

    assert_accepted(&runner("", "i32", "i32"));

    for (contract, marked, written) in [
        ("", "i32", "i64"),
        ("", "i64", "i32"),
        ("writes(TYPED<i64>)", "i64", "i32"),
    ] {
        assert_errors(&runner(contract, marked, written), DiagnosticKind::CheckingWriteSetExceeded);
    }

    let bound = |argument: &str| {
        format!(
            r#"
                {RUNNER}

                func caller<R, U>(pos runner: &R)
                    writes(TYPED<U>)
                    with(R: Runner<{argument}>)
                {{
                    runner.run();
                }}
            "#
        )
    };

    assert_accepted(&bound("U"));
    assert_errors(&bound("i32"), DiagnosticKind::CheckingWriteSetExceeded);

    assert_accepted(
        r#"
            trait Marked { func run() writes(TYPED<Self>); }
            impl Marker(Marked) { func run() { mark<Marker>(); } }
            func caller(pos marker: &Marker) writes(TYPED<Marker>) { marker.run(); }
        "#,
    );
}

#[test]
fn a_trait_refinement_can_name_a_static_with_its_type_arguments() {
    let bound = |constraints: &str, written: &str| {
        format!(
            r#"
                trait Runner<T> {{ func run() writes(TYPED<T>, COUNT<1>); }}
                trait NarrowRunner<T> = Runner<T> {{ func run() writes(TYPED<T>); }}
                trait TotalRunner<T> = Runner<T> {{ func run() executes(total) writes(TYPED<T>, COUNT<1>); }}

                func caller<R, U>(pos runner: &R)
                    writes({written})
                    with({constraints})
                {{
                    runner.run();
                }}
            "#
        )
    };

    for (constraints, written) in [
        ("R: NarrowRunner<U>", "TYPED<U>"),
        ("R: NarrowRunner<i32>", "TYPED<i32>"),
        ("R: NarrowRunner<U>, R: TotalRunner<U>", "TYPED<U>"),
        ("R: TotalRunner<U>, R: NarrowRunner<U>", "TYPED<U>"),
        ("R: TotalRunner<U>", "TYPED<U>, COUNT<1>"),
    ] {
        assert_accepted(&bound(constraints, written));
    }

    for (constraints, written) in [
        ("R: NarrowRunner<i32>", "TYPED<U>"),
        ("R: NarrowRunner<U>", "COUNT<1>"),
        ("R: NarrowRunner<U>, R: TotalRunner<U>", "TYPED<i32>"),
        ("R: TotalRunner<U>", "TYPED<U>"),
    ] {
        assert_errors(&bound(constraints, written), DiagnosticKind::CheckingWriteSetExceeded);
    }

    let marked = |written: &str| {
        format!(
            r#"
                trait Marked {{ func run() writes(TYPED<Self>, COUNT<1>); }}
                trait NarrowMarked = Marked {{ func run() writes(TYPED<Self>); }}

                func caller<R>(pos marker: &R) writes(TYPED<{written}>) with(R: NarrowMarked) {{ marker.run(); }}
            "#
        )
    };

    assert_accepted(&marked("R"));
    assert_errors(&marked("i32"), DiagnosticKind::CheckingWriteSetExceeded);
}

#[test]
fn a_callable_type_and_a_lambda_can_name_an_instance_of_a_static() {
    let generic = |argument: u32| {
        format!(
            r#"
                callable Count<const N: usize> = func() writes(COUNT<N>);

                func caller(pos action: Count<{argument}>) writes(COUNT<3>) {{ action(); }}
            "#
        )
    };

    assert_accepted(&generic(3));
    assert_errors(&generic(4), DiagnosticKind::CheckingWriteSetExceeded);

    let lambda = |argument: &str| {
        format!(
            r#"
                func caller<const N: usize>()
                    writes(COUNT<N>)
                {{
                    let action = lambda() writes(COUNT<N>) {{ count<{argument}>(); }};

                    action();
                }}
            "#
        )
    };

    assert_accepted(&lambda("N"));
    assert_errors(&lambda("3"), DiagnosticKind::CheckingWriteSetExceeded);

    let value = |argument: u32| {
        format!(
            r#"
                callable Count = func() writes(COUNT<3>);

                func run(pos action: Count) writes(COUNT<3>) {{ action(); }}
                func caller() writes(COUNT<3>) {{ run(count<{argument}>); }}
            "#
        )
    };

    assert_accepted(&value(3));
    assert_errors(&value(4), DiagnosticKind::CheckingIncompatibleExpressionType);
}

#[test]
fn a_conditional_group_can_name_an_instance_of_a_static() {
    let caller = |flag: bool| {
        format!(
            r#"
                func either<const N: usize>(flag: bool)
                    writes(COUNT<N>, COUNT<1>)
                    when(flag) {{ writes(COUNT<N>) }}
                {{
                    if flag {{ count<N>(); }} else {{ count<1>(); }}
                }}

                func caller() writes(COUNT<7>) {{ either<7>(flag = {flag}); }}
            "#
        )
    };

    assert_accepted(&caller(true));
    assert_errors(&caller(false), DiagnosticKind::CheckingWriteSetExceeded);

    let fulfilled = |flag: bool| {
        format!(
            r#"
                trait Runner {{ func run(flag: bool) writes(TYPED<Self>, COUNT<1>) when(flag) {{ writes(TYPED<Self>) }}; }}
                impl Marker(Runner) {{ func run(flag: bool) {{ mark<Marker>(); }} }}
                func caller(pos marker: &Marker) writes(TYPED<Marker>) {{ marker.run(flag = {flag}); }}
            "#
        )
    };

    assert_accepted(&fulfilled(true));
    assert_errors(&fulfilled(false), DiagnosticKind::CheckingWriteSetExceeded);
}

#[test]
fn only_a_generic_static_takes_arguments_in_a_clause() {
    for (declaration, kind) in [
        (
            "func wrong() writes(COUNT) {}",
            DiagnosticKind::BindingGenericArgumentCountMismatch,
        ),
        (
            "func wrong() writes(COUNT<1, 2>) {}",
            DiagnosticKind::BindingGenericArgumentCountMismatch,
        ),
        (
            "static ONE: core.atomic.Atomic<usize> = core.atomic.initialize<usize>(0); func wrong() writes(ONE<3>) {}",
            DiagnosticKind::BindingGenericArgumentCountMismatch,
        ),
        ("func wrong() writes(COUNT<i32>) {}", DiagnosticKind::BindingWrongNameKind),
        (
            "func wrong() writes(COUNT<true>) {}",
            DiagnosticKind::CheckingIncompatibleExpressionType,
        ),
        ("func wrong() writes(COUNT<MISSING>) {}", DiagnosticKind::BindingUnresolvedName),
        (
            "func wrong(pos value: &mut i32) writes(value<3>) {}",
            DiagnosticKind::CheckingAccessPathClauseUnsupported,
        ),
        (
            "func wrong(pos pair: &mut Pair) writes(pair.hits<3>) {}",
            DiagnosticKind::CheckingAccessPathClauseUnsupported,
        ),
        (
            "const func wrong() -> usize writes(COUNT<wrong()>) { return 1; }",
            DiagnosticKind::CheckingCyclicConstantDefinition,
        ),
    ] {
        assert_errors(declaration, kind);
    }
}
