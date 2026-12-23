use crate::test_support::compilation;
use bray_diagnostics::{
    DiagnosticArgValue, DiagnosticArrayGeneratorCardinalityProblem as Problem, DiagnosticArrayLength, DiagnosticKind,
};
use bray_testing::assert_goal_state_diagnostic_kind;

const YIELDS: &str = "
    module app;

    func filled(pos skip: bool, pos values: &[u8]) -> [u8; 2]
        requires(!skip)
    {
        return [each index in 0..2 { BODY }];
    }
";

#[test]
fn fixed_array_generators_accept_one_yield_on_every_path_that_can_be_reached() {
    for body in [
        "yield if index == 0 { yield 1; } else { yield 2; };",
        "yield 1; if index == 0 { continue; }",
        "if skip { continue; } yield 1;",
        "if skip { break; } yield 1;",
        "let mut sum: u8 = 0; for value in values.* { if value.* > 1 { sum = value.*; } } yield sum;",
        "yield 1; loop { break; }",
        "loop { yield 1; break; }",
        "yield match index { case 0 { yield 1; } case _ { yield 2; } };",
        "if index == 1 { return [0, 0]; } yield 1;",
    ] {
        assert_accepted(&YIELDS.replace("BODY", body));
    }
}

#[test]
fn fixed_array_generators_reject_paths_without_exactly_one_yield() {
    for (body, place) in [
        ("yield 1; yield 2;", "{ yield 1; yield 2; }"),
        ("let unused = index;", "{ let unused"),
        ("if index == 0 { continue; } yield 1;", "continue"),
        ("yield 1; yield 2; if index == 1 { return [0, 0]; }", "{ yield 1;"),
        ("for value in values.* { yield value.*; }", "{ for value"),
        ("while index == 0 { yield 1; break; }", "{ while"),
    ] {
        assert_generator_problem(&YIELDS.replace("BODY", body), place, |problem| {
            matches!(problem, Problem::YieldCountNotExact { .. })
        });
    }

    assert_goal_state_diagnostic_kind(
        compilation(&YIELDS.replace("BODY", "yield 1; yield 2;")).check_diagnostics(),
        DiagnosticKind::CheckingArrayGeneratorCardinalityNotProvable,
    );
}

#[test]
fn fixed_array_generators_reject_a_break_that_can_be_reached() {
    for body in ["yield 1; break;", "if index == 0 { break; } yield 1;"] {
        assert_generator_problem(&YIELDS.replace("BODY", body), "break", |problem| {
            matches!(problem, Problem::BreakReachable { .. })
        });
    }
}

#[test]
fn fixed_array_generators_accept_literal_ranges_with_as_many_elements_as_the_array() {
    for (range, length) in [
        ("0..4", 4),
        ("4..4", 0),
        ("4..0", 0),
        ("-2..2", 4),
        ("2..(-2)", 0),
        ("-2147483648..2147483647", 4_294_967_295),
    ] {
        assert_accepted(&literal_range_generator(range, length));
    }
}

#[test]
fn fixed_array_generators_report_how_many_elements_a_literal_range_has() {
    for (range, length, elements) in [
        ("0..4", 3, 4),
        ("0..2", 3, 2),
        ("4..0", 4, 0),
        ("-2..2", 0, 4),
    ] {
        assert_generator_problem(&literal_range_generator(range, length), range, |problem| {
            matches!(
                problem,
                Problem::SourceLengthMismatch {
                    source_length: DiagnosticArrayLength::Exact(actual),
                    required: DiagnosticArrayLength::Exact(required),
                    ..
                } if *actual == elements && *required == length
            )
        });
    }
}

#[test]
fn fixed_array_generators_accept_ranges_whose_count_follows_from_what_is_known() {
    for source in [
        r#"
        module app;

        func build<const N: usize>() -> [usize; N]
        {
            return [each item in 0..N { yield item; }];
        }
        "#,
        r#"
        module app;

        const COUNT: i32 = 3;

        func build() -> [i32; 3]
        {
            return [each item in 0..COUNT { yield item; }];
        }
        "#,
        r#"
        module app;

        func build(pos count: i32) -> [i32; 3]
        {
            assert(count == 3);

            return [each item in 0..count { yield item; }];
        }
        "#,
        r#"
        module app;

        func build(pos start: i32, pos end: i32) -> [i32; 3]
            requires(start <= end, end - start == 3)
        {
            return [each item in start..end { yield item; }];
        }
        "#,
        r#"
        module app;

        func build(pos start: i32, pos end: i32) -> [i32; 0]
            requires(end <= start)
        {
            return [each item in start..end { yield item; }];
        }
        "#,
        r#"
        module app;

        func build() -> [i32; 3]
        {
            let source = 0..3;

            return [each item in source { yield item; }];
        }
        "#,
    ] {
        assert_accepted(source);
    }
}

#[test]
fn fixed_array_generators_reject_ranges_whose_count_is_not_known() {
    for (source, range) in [
        (
            r#"
            module app;

            func build(pos count: i32) -> [i32; 2]
            {
                return [each item in 0..count { yield item; }];
            }
            "#,
            "0..count",
        ),
        (
            r#"
            module app;

            func build(pos start: i32, pos end: i32) -> [i32; 3]
                requires(end > start)
            {
                return [each item in start..end { yield item; }];
            }
            "#,
            "start..end",
        ),
        (
            r#"
            module app;

            func build<const N: usize>() -> [i32; N]
            {
                return [each item in 0..4 { yield item; }];
            }
            "#,
            "0..4",
        ),
        (
            r#"
            module app;

            func build(pos input: i32) -> [i32; 3]
            {
                let mut count = 3;

                if input > 0
                {
                    count = input;
                }

                return [each item in 0..count { yield item; }];
            }
            "#,
            "0..count",
        ),
    ] {
        assert_generator_problem(source, range, |problem| {
            matches!(
                problem,
                Problem::SourceLengthNotProven { .. } | Problem::SourceLengthMismatch { .. }
            )
        });
    }
}

#[test]
fn iterations_inside_fixed_array_generators_can_have_any_number_of_elements() {
    assert_accepted(
        r#"
        module app;

        func build(pos count: i32) -> [i32; 3]
        {
            return [
                each item in 0..3
                {
                    each other in 0..count
                    {
                    }

                    yield item;
                }
            ];
        }
        "#,
    );
}

#[test]
fn fixed_array_generators_reject_cursors_that_can_give_any_number_of_elements() {
    assert_generator_problem(
        r#"
        module app;

        struct Repeat
        {
            mut left: usize;
        }

        impl RepeatIterator = Repeat(Iterator)
        {
            type Element = i32;

            mut func next() -> i32?
            {
                if self.left == 0
                {
                    return none;
                }

                self.left -= 1;

                return 1;
            }
        }

        struct Items {}

        impl ItemsIterable = &Items(Iterable)
        {
            type Element = i32;
            type Cursor = Repeat;

            consume func iterate() -> Repeat
            {
                return Repeat { left = 100 };
            }
        }

        func build(pos items: Items) -> [i32; 2]
        {
            return [each item in items { yield item; }];
        }
        "#,
        "items",
        |problem| matches!(problem, Problem::SourceCountUnavailable { .. }),
    );
}

#[test]
fn array_generators_check_yielded_values_against_the_element_type() {
    let source = r#"
        module app;

        func build() -> [usize; 4]
        {
            return [each item in 0..4 { yield item; }];
        }
    "#;

    let compilation = compilation(source);

    assert_goal_state_diagnostic_kind(
        compilation.check_diagnostics(),
        DiagnosticKind::CheckingIncompatibleExpressionType,
    );
}

#[test]
fn array_generators_fill_a_new_array_each_time_they_run() {
    for body in [
        "let rows: [[u8; 2]; 2] = [each row in 0..2 { yield [each column in 0..2 { yield 1; }]; }];",
        "for row in 0..2 { take([each column in 0..2 { yield 1; }]); }",
    ] {
        assert_accepted(&format!(
            "module app; func take(pos bytes: [u8; 2]) {{ }} func main() {{ {body} }}"
        ));
    }
}

fn literal_range_generator(range: &str, length: u64) -> String {
    format!(
        r#"
        module app;

        func main()
        {{
            let generated: [i32; {length}] = [each item in {range} {{ yield item; }}];
        }}
        "#
    )
}

#[track_caller]
fn assert_accepted(source: &str) {
    let compilation = compilation(source);
    let diagnostics = compilation.check_diagnostics();

    assert!(!diagnostics.has_errors(), "{source}\n{diagnostics:#?}");
}

/// Expects one error about a generator, at source that starts with `place`.
#[track_caller]
fn assert_generator_problem(source: &str, place: &str, expected: impl Fn(&Problem) -> bool) {
    let compilation = compilation(source);
    let diagnostics = compilation.check_diagnostics();
    let errors = diagnostics.errors().collect::<Vec<_>>();

    let [error] = errors.as_slice() else {
        panic!("expected one generator error: {source}\n{diagnostics:#?}");
    };

    assert_eq!(
        error.kind(),
        DiagnosticKind::CheckingArrayGeneratorCardinalityNotProvable,
        "{source}"
    );

    assert!(
        error.args().iter().any(|argument| matches!(argument.value(),
        DiagnosticArgValue::ArrayGeneratorCardinalityProblem(problem) if expected(problem))),
        "{source}\n{error:#?}"
    );

    let range = compilation
        .text_span(error.primary_span().expect("a generator diagnostic has a place"))
        .range();

    let marked = range.slice_str(source).expect("the place is in the source");

    assert!(marked.starts_with(place), "{marked} should start with {place}");
}
