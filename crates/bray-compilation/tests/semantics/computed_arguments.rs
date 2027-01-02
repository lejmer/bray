//! Constant arguments that have to be computed, and type equalities with written-out types.

use bray_diagnostics::DiagnosticKind;

use super::support::fixtures::source_errors;

/// Checks declarations and compares their errors, in source order.
fn assert_errors(declarations: &str, expected: &[(DiagnosticKind, &str)]) {
    let errors = source_errors(&format!("module app; {declarations}"));

    let expected = expected
        .iter()
        .map(|(kind, text)| (*kind, (*text).to_owned()))
        .collect::<Vec<_>>();

    assert_eq!(errors, expected, "{declarations}");
}

#[test]
fn an_implementation_applies_to_a_constant_argument_of_the_same_value() {
    assert_errors(
        r#"
            struct Sized<const N: usize> { value: u32; }
            struct Holder { inner: Sized<4>; }

            trait Named { func name() -> u32; }

            const func count() -> usize { return 3; }
            const EXTRA: usize = 1;

            impl Sized<3 + 1> { func other() -> u32 { return self.value; } }
            impl Sized<count()> { func third() -> u32 { return self.value; } }
            impl SizedNamed = Sized<count() + 2>(Named) { func name() -> u32 { return self.value; } }
            impl SliceNamed = [u8; 2 + EXTRA](Named) { func name() -> u32 { return 3; } }

            func written(pos value: &Sized<4>) -> u32 { return value.other(); }
            func computed(pos value: &Sized<2 + 2>) -> u32 { return value.other(); }
            func contained(pos holder: &Holder) -> u32 { return holder.inner.other(); }
            func called(pos value: &Sized<3>) -> u32 { return value.third(); }
            func through_trait(pos value: &Sized<5>) -> u32 { return value.name(); }
            func of_array(pos value: &[u8; 3]) -> u32 { return value.name(); }

            func show<T>(pos value: &T) -> u32 with(T: Named) { return value.name(); }
            func constrained(pos value: &Sized<5>) -> u32 { return show(value); }
        "#,
        &[],
    );
}

#[test]
fn an_implementation_for_another_constant_value_does_not_apply() {
    assert_errors(
        r#"
            struct Sized<const N: usize> { value: u32; }

            impl Sized<3 + 1> { func other() -> u32 { return self.value; } }

            func check(pos value: &Sized<5>) -> u32 { return value.other(); }
        "#,
        &[(DiagnosticKind::CheckingInapplicableMember, "value.other")],
    );
}

#[test]
fn implementations_overlap_when_their_constant_arguments_have_the_same_value() {
    let source = |argument: &str| {
        format!(
            r#"
                struct Sized<const N: usize> {{ value: u32; }}

                trait Named {{ func name() -> u32; }}

                impl First = Sized<3 + 1>(Named) {{ func name() -> u32 {{ return 1; }} }}
                impl Second = Sized<{argument}>(Named) {{ func name() -> u32 {{ return 2; }} }}
            "#
        )
    };

    assert_errors(&source("5"), &[]);
    assert_errors(&source("2 + 3"), &[]);

    for argument in ["4", "2 + 2"] {
        let errors = source_errors(&format!("module app; {}", source(argument)));

        assert!(
            errors
                .iter()
                .all(|(kind, _)| *kind == DiagnosticKind::CheckingOverlappingImplementation)
                && errors.len() == 2,
            "{argument}: {errors:#?}"
        );
    }
}

#[test]
fn a_call_is_a_constant_argument_wherever_a_type_is_written() {
    assert_errors(
        r#"
            struct Sized<const N: usize> { value: u32; }
            struct Pair { left: usize; right: usize; }

            const func count() -> usize { return 3; }
            const func unchanged<const N: usize>() -> usize { return N; }
            const func larger(pos value: usize) -> usize { return value % 100 + 1; }
            const func pair() -> Pair { return { left = 1, right = 2 }; }
            const SIZES: [usize; 2] = [3, 4];

            struct Holder { inner: Sized<count()>; }

            func parameter(pos value: &Sized<count()>) -> u32 { return value.value; }
            func result(pos value: Sized<3>) -> Sized<count()> { return value; }
            func argument(pos value: &Sized<larger(2)>) -> u32 { return parameter(value); }
            func generic(pos value: &Sized<unchanged<3>()>) -> u32 { return parameter(value); }
            func element(pos value: &Sized<SIZES[0]>) -> u32 { return parameter(value); }
            func field(pos value: &Sized<pair().right>) -> &Sized<2> { return value; }
            func nested(pos value: &Sized<larger(larger(1))>) -> u32 { return parameter(value); }
            func local(pos value: Sized<3>) { let other: Sized<count()> = value; }
        "#,
        &[],
    );
}

#[test]
fn a_type_equality_accepts_every_type_form_on_either_side() {
    assert_errors(
        r#"
            struct Sized<const N: usize> { value: u32; }

            const LENGTH: usize = 8;

            func array<T>(pos value: &T) -> u8 with(T == [u8; 8]) { return value[0]; }
            func reversed<T>(pos value: &T) -> u8 with([u8; 8] == T) { return value[0]; }
            func named<T>(pos value: &T) -> u8 with(T == [u8; LENGTH]) { return value[0]; }
            func nested<T>(pos value: &T) -> u8 with(T == [[u8; 2]; 8]) { return value[0][1]; }
            func applied<T>(pos value: &T) -> u32 with(T == [Sized<2>; 1]) { return value[0].value; }

            func take_nullable(pos value: &u8?) {}
            func take_tuple(pos value: &(u8, bool)) {}
            func take_box(pos value: &box u8) {}
            func take_function(pos value: &func(pos value: u8) -> bool) {}

            func nullable<T>(pos value: &T) with(T == u8?) { take_nullable(value); }
            func tuple<T>(pos value: &T) with((u8, bool) == T) { take_tuple(value); }
            func borrow<T>(pos value: T) -> u8 with(T == &u8) { return value.*; }
            func boxed<T>(pos value: &T) with(T == box u8) { take_box(value); }
            func function<T>(pos value: &T) with(T == func(pos value: u8) -> bool) { take_function(value); }

            func check(pos bytes: &[u8; 8], pos rows: &[[u8; 2]; 8])
            {
                let first = array(bytes) + reversed(bytes) + named(bytes) + nested(rows);
            }
        "#,
        &[],
    );
}

#[test]
fn a_type_equality_with_an_array_type_rejects_other_types() {
    assert_errors(
        r#"
            func first<T>(pos value: &T) with(T == [u8; 8]) {}
            func check(pos value: &[u8; 7]) { first(value); }
        "#,
        &[(DiagnosticKind::CheckingNoApplicableCandidate, "first(value)")],
    );
}

#[test]
fn a_constant_of_a_type_is_a_constant_argument() {
    assert_errors(
        r#"
            struct Sized<const N: usize> { value: u32; }
            struct Other<const N: usize> { value: u32; }
            struct Plain { value: u32; }

            trait Named { const SIZE: usize; }
            trait Indexed<const N: usize> { const PLACE: usize; }

            impl Other<4> { const SIZE: usize = 3; static const func size() -> usize { return 3; } }
            impl Plain { const SIZE: usize = 3; }
            impl PlainNamed = Plain(Named) { const SIZE: usize = 3; }
            impl PlainIndexed = Plain(Indexed<1>) { const PLACE: usize = 3; }

            impl Sized<Other<4>.SIZE> { func other() -> u32 { return self.value; } }

            func found(pos value: &Sized<3>) -> u32 { return value.other(); }
            func applied(pos value: &Sized<Other<4>.SIZE>) -> &Sized<3> { return value; }
            func grouped(pos value: &Sized<(Other<4>.SIZE)>) -> &Sized<3> { return value; }
            func grouped_type(pos value: &Sized<((Other<4>).SIZE)>) -> &Sized<3> { return value; }
            func called(pos value: &Sized<Other<4>.size()>) -> &Sized<3> { return value; }
            func plain(pos value: &Sized<Plain.SIZE>) -> &Sized<3> { return value; }
            func of_trait(pos value: &Sized<Plain(Named).SIZE>) -> &Sized<3> { return value; }
            func of_generic_trait(pos value: &Sized<Plain(Indexed<1>).PLACE>) -> &Sized<3> { return value; }
            func of_parameter<T>(pos value: &Sized<T(Named).SIZE>) with(T: Named) {}
            func inferred(pos value: &Sized<3>) { of_parameter<Plain>(value); }

            func wrong(pos value: &Sized<Other<4>.SIZE>) -> &Sized<4> { return value; }
        "#,
        &[(DiagnosticKind::CheckingIncompatibleExpressionType, "value")],
    );
}

#[test]
fn an_implementation_header_can_compute_with_members() {
    assert_errors(
        r#"
            struct Sized<const N: usize> { value: u32; }
            struct Pair { left: usize; right: usize; }

            impl Pair { const func twice() -> usize { return self.left % 100 + self.left % 100; } }

            const func pair(pos left: usize) -> Pair { return { left = left, right = 7 }; }

            impl Sized<pair(3).left> { func three() -> u32 { return self.value; } }
            impl Sized<pair(3).twice()> { func six() -> u32 { return self.value; } }

            func check(pos first: &Sized<3>, pos second: &Sized<6>) -> u32 { return first.three() + second.six(); }
        "#,
        &[],
    );
}

#[test]
fn a_type_where_a_constant_argument_belongs_is_one_error() {
    let written = [
        "[u8; 4]",
        "&u8",
        "u8?",
        "(u8, u8)",
        "unit",
        "Sized<1>",
        "(Sized<1>)",
    ];

    for argument in written {
        assert_errors(
            &format!("struct Sized<const N: usize> {{ value: u32; }} func check(pos value: &Sized<{argument}>) {{}}"),
            &[(DiagnosticKind::BindingGenericArgumentMustBeConstant, argument)],
        );

        assert_errors(
            &format!(
                "struct Sized<const N: usize> {{ value: u32; }} \
                 func take<const N: usize>() {{}} func check() {{ take<{argument}>(); }}"
            ),
            &[(DiagnosticKind::BindingGenericArgumentMustBeConstant, argument)],
        );
    }
}

#[test]
fn a_constant_argument_without_a_value_is_one_error() {
    let uses = [
        "func check(pos value: &Sized<ARGUMENT>) {}",
        "func check() { take<ARGUMENT>(); }",
        "impl Sized<ARGUMENT> { func other() -> u32 { return 1; } static func make() -> u32 { return 1; } } \
         func check(pos value: &Sized<4>) -> u32 { let found = value.other(); return Sized<4>.make(); }",
    ];

    let arguments = [
        ("1 / 0", DiagnosticKind::CheckingConstantDivisionByZero, "1 / 0"),
        ("nowhere()", DiagnosticKind::BindingUnresolvedName, "nowhere"),
    ];

    for source in uses {
        for (argument, kind, text) in arguments {
            assert_errors(
                &format!(
                    "struct Sized<const N: usize> {{ value: u32; }} func take<const N: usize>() with(N == 7) {{}} {}",
                    source.replace("ARGUMENT", argument)
                ),
                &[(kind, text)],
            );
        }
    }
}

#[test]
fn an_implementation_header_that_needs_its_own_implementation_is_one_error() {
    for argument in ["Sized<4>.SIZE", "Sized<4>.SIZE + 0", "Sized<4>.size()"] {
        assert_errors(
            &format!(
                r#"
                    struct Sized<const N: usize> {{ value: u32; }}

                    impl Sized<{argument}>
                    {{
                        const SIZE: usize = 3;
                        static const func size() -> usize {{ return 3; }}
                        func other() -> u32 {{ return 1; }}
                    }}

                    func check(pos value: &Sized<4>) -> u32 {{ return value.other(); }}
                "#
            ),
            &[(DiagnosticKind::CheckingCyclicConstantDefinition, argument)],
        );
    }
}

#[test]
fn constraints_decide_about_the_values_of_constant_arguments() {
    let source = |argument: &str| {
        format!(
            r#"
                struct Pair {{ left: usize; right: usize; }}
                struct Large<const N: usize> with(N > 3) {{ value: u32; }}

                const func count() -> usize {{ return 3; }}
                const func pair(pos left: usize) -> Pair {{ return {{ left = left, right = 2 }}; }}

                func equal<const N: usize>() with(N == 7) {{}}
                func computed<const N: usize>() with(N + 1 == 8) {{}}
                func called<const N: usize>() with(pair(N).left == 7) {{}}

                func check(pos value: &Large<{argument}>)
                {{
                    equal<{argument}>();
                    computed<{argument}>();
                    called<{argument}>();
                }}
            "#
        )
    };

    for argument in ["7", "3 + 4", "count() + 4"] {
        assert_errors(&source(argument), &[]);
    }

    for argument in ["3", "2 + 1", "count()"] {
        let kinds = source_errors(&format!("module app; {}", source(argument)))
            .into_iter()
            .map(|(kind, _)| kind)
            .collect::<Vec<_>>();

        assert_eq!(
            kinds,
            [
                DiagnosticKind::CheckingGenericTypeConstraintUnsatisfied,
                DiagnosticKind::CheckingNoApplicableCandidate,
                DiagnosticKind::CheckingNoApplicableCandidate,
                DiagnosticKind::CheckingNoApplicableCandidate,
            ],
            "{argument}"
        );
    }
}

#[test]
fn a_constraint_can_name_a_constant_of_its_own_type() {
    assert_errors(
        r#"
            struct Loop<const N: usize> with(N == Loop<1>.SIZE) { value: u32; }

            impl Loop<1> { const SIZE: usize = 1; }

            func check(pos value: &Loop<1>) {}
        "#,
        &[],
    );
}
