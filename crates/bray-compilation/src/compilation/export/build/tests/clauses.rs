use bray_diagnostics::{DiagnosticKind, SeverityKind};

use super::fixtures::{assert_execution_consumer_checks, compilation, execution_consumer};

const LIMITS: &str = r#"
    module api;

    trait Limit
    {
        predicate fits(value: u32);

        predicate fits_twice(value: u32) = value < 1000 && fits(value * 2);
    }

    struct Small {}

    impl SmallLimit = Small(Limit)
    {
        predicate fits(value: u32) = value < 10;
    }

    func need<T>(pos value: u32)
        with(T: Limit)
        requires(T(Limit).fits(value))
    {
    }

    func need_twice<T>(pos value: u32)
        with(T: Limit)
        requires(T(Limit).fits_twice(value))
    {
    }
"#;

#[test]
fn a_clause_of_another_package_can_name_a_slice() {
    assert_execution_consumer_checks(
        r#"
            module api;

            func need_second(pos values: &[u32])
                requires(values.length() >= 2 && values[1..2][0] == 7)
            {
            }
        "#,
        r#"
            module app;

            using example.package.api;

            func slice(pos values: &[u32])
                requires(values.length() >= 2 && values[1] == 7)
            {
                example.package.api.need_second(values);
            }
        "#,
    );
}

#[test]
fn a_clause_of_another_package_can_omit_an_argument() {
    assert_execution_consumer_checks(
        r#"
            module api;

            const func is_below(pos value: u32, limit: u32 = 10) -> bool
                executes(pure, total)
            {
                return value < limit;
            }

            func need_below(pos value: u32)
                requires(is_below(value))
            {
            }
        "#,
        r#"
            module app;

            using example.package.api;

            func compare(pos value: u32)
            {
                if value < 10
                {
                    example.package.api.need_below(value);
                }
            }

            func own_clause(pos value: u32)
                requires(example.package.api.is_below(value))
                ensures(value < 10)
            {
                example.package.api.need_below(value);
            }
        "#,
    );
}

#[test]
fn a_clause_of_another_package_can_name_a_trait_predicate_on_a_type() {
    assert_execution_consumer_checks(
        LIMITS,
        r#"
            module app;

            using example.package.api;
            using example.package.api.SmallLimit;

            struct Large {}

            impl LargeLimit = Large(example.package.api.Limit)
            {
                predicate fits(value: u32) = value < 100;
            }

            func known()
            {
                example.package.api.need<example.package.api.Small>(9);
                example.package.api.need<Large>(99);
                example.package.api.need_twice<example.package.api.Small>(4);
                example.package.api.need_twice<Large>(49);
            }

            func pass<T>(pos value: u32)
                with(T: example.package.api.Limit)
                requires(T(example.package.api.Limit).fits(value))
            {
                example.package.api.need<T>(value);
            }
        "#,
    );

    let provider = compilation(LIMITS);

    let consumer = execution_consumer(
        &provider,
        r#"
            module app;

            using example.package.api;
            using example.package.api.SmallLimit;

            func unknown() { example.package.api.need<example.package.api.Small>(10); }
        "#,
    );

    let diagnostics = consumer.check_diagnostics();

    assert_eq!(
        diagnostics.iter().map(|diagnostic| diagnostic.kind()).collect::<Vec<_>>(),
        [DiagnosticKind::CheckingRequirementNotProven],
    );
}

#[test]
fn a_caller_knows_the_storage_that_another_package_promises() {
    assert_execution_consumer_checks(
        r#"
            module api;

            struct Machine { mut state: u32; }

            func state_of(pos machine: &Machine) -> &u32
                ensures(same(result.*, machine.state))
            {
                return &machine.state;
            }

            func need_state(pos machine: &Machine, pos state: &u32)
                requires(same(state.*, machine.state))
            {
            }
        "#,
        r#"
            module app;

            using example.package.api;

            func pass(pos machine: &example.package.api.Machine)
            {
                let state = example.package.api.state_of(machine);

                example.package.api.need_state(machine, state);
                example.package.api.need_state(machine, &machine.state);
            }
        "#,
    );
}

#[test]
fn a_caller_shows_the_isolation_that_another_package_requires() {
    assert_execution_consumer_checks(
        r#"
            module api;

            struct Slot { item: &u32; }

            func apart(pos item: &u32, pos slot: &Slot)
                requires(isolated(storage = item.*, from = slot))
            {
            }
        "#,
        r#"
            module app;

            using example.package.api;

            func own(pos slot: &example.package.api.Slot)
            {
                let item: u32 = 1;

                example.package.api.apart(&item, slot);
            }

            func pass(pos item: &u32, pos slot: &example.package.api.Slot)
                requires(isolated(storage = item.*, from = slot))
            {
                example.package.api.apart(item, slot);
            }
        "#,
    );
}

#[test]
fn a_clause_of_another_package_can_name_a_generic_static() {
    let library = r#"
        trusted module api;

        using core.atomic;

        static COUNT<const N: usize>: core.atomic.Atomic<usize> = core.atomic.initialize<usize>(N);
        static TYPED<T>: core.atomic.Atomic<usize> = core.atomic.initialize<usize>(0);

        const THREE: usize = 3;

        func count<const N: usize>()
            writes(COUNT<N>)
        {
            core.atomic.store<usize, 0>(&COUNT<N>, 1);
        }

        func count_three()
            writes(COUNT<THREE>)
        {
            count<3>();
        }

        trait Runner
        {
            func run()
                writes(TYPED<Self>);
        }
    "#;

    let consumer = |written: &str| {
        format!(
            r#"
                trusted module app;

                using core.atomic;
                using example.package.api;

                struct Marker {{}}

                impl Marker(example.package.api.Runner)
                {{
                    func run()
                    {{
                        core.atomic.store<usize, 0>(&example.package.api.TYPED<Marker>, 1);
                    }}
                }}

                func caller(pos marker: &Marker)
                    writes(example.package.api.COUNT<3>, example.package.api.TYPED<{written}>)
                {{
                    example.package.api.count<3>();
                    example.package.api.count_three();

                    marker.run();
                }}
            "#
        )
    };

    assert_execution_consumer_checks(library, &consumer("Marker"));

    let wrong = execution_consumer(&compilation(library), &consumer("i32"));

    assert_eq!(
        wrong
            .check_diagnostics()
            .iter()
            .map(|diagnostic| diagnostic.kind())
            .collect::<Vec<_>>(),
        [DiagnosticKind::CheckingWriteSetExceeded]
    );
}

/// The consumer reads which statics a result leads to from the declaration, and for a default value from the interface.
#[test]
fn a_consumer_knows_which_statics_of_another_package_a_result_leads_to() {
    let library = r#"
        trusted module api;

        using core.atomic;

        static COUNT: core.atomic.Atomic<usize> = core.atomic.initialize<usize>(0);
        internal static HIDDEN: core.atomic.Atomic<usize> = core.atomic.initialize<usize>(0);

        func count() -> &core.atomic.Atomic<usize>
            borrows(&COUNT)
            writes()
        {
            return &COUNT;
        }

        func change(pos count: &core.atomic.Atomic<usize> = &HIDDEN)
            writes(count)
        {
            core.atomic.store<usize, 0>(count, 1);
        }
    "#;

    let provider = compilation(library);

    for (declaration, error) in [
        (
            "func result() -> &core.atomic.Atomic<usize> { return api.count(); }",
            Some(DiagnosticKind::CheckingUnnamedStaticInResult),
        ),
        (
            "func result() -> &core.atomic.Atomic<usize> borrows(&api.COUNT) { return api.count(); }",
            None,
        ),
        (
            "func caller() writes() { api.change(api.count()); }",
            Some(DiagnosticKind::CheckingWriteSetExceeded),
        ),
        ("func caller() writes(api.COUNT) { api.change(api.count()); }", None),
        (
            "func caller() writes(api.COUNT) { api.change(); }",
            Some(DiagnosticKind::CheckingWriteSetExceeded),
        ),
        ("func caller() { api.change(); }", None),
    ] {
        let declaration = declaration.replace("api.", "example.package.api.");

        let consumer = execution_consumer(
            &provider,
            &format!("module app; using core.atomic; using example.package.api; {declaration}"),
        );

        let errors = consumer
            .check_diagnostics()
            .iter()
            .filter(|diagnostic| diagnostic.severity() == SeverityKind::Error)
            .map(|diagnostic| diagnostic.kind())
            .collect::<Vec<_>>();

        assert_eq!(errors, error.into_iter().collect::<Vec<_>>(), "{declaration}");
    }
}
