use bray_diagnostics::{
    DiagnosticArgValue, DiagnosticArrayGeneratorCardinalityProblem as Problem, DiagnosticKind, DiagnosticNoteKind,
};
use bray_testing::assert_goal_state_diagnostic_outcome;

use super::test_support::compilation;

/// A source whose cursor says how many elements are left.
const SAMPLES: &str = "
    module app;

    struct Samples { count: usize; }
    struct SampleCursor { mut left: usize; }

    impl SamplesIterable = &Samples(Iterable)
    {
        type Element = i32;
        type Cursor = SampleCursor;

        consume func iterate() -> SampleCursor
            PROMISE
        {
            return SampleCursor { left = self.count };
        }
    }

    impl SampleCursorIterator = SampleCursor(Iterator)
    {
        type Element = i32;

        mut func next() -> i32? executes(total)
        {
            if self.left == 0 { return none; }

            self.left -= 1;

            return 7;
        }
    }

    impl SampleCursorFinite = SampleCursor(FiniteIterator)
    {
        const func remaining() -> RESULT { return self.left; }
    }
";

fn samples(promise: &str, result: &str, rest: &str) -> String {
    format!("{}{rest}", SAMPLES.replace("PROMISE", promise).replace("RESULT", result))
}

#[test]
fn array_generators_accept_sources_whose_cursor_knows_the_count() {
    for body in [
        "func collect(pos samples: &Samples) -> [i32; 4]
        {
            assert(samples.count == 4);

            return [each sample in samples.* { yield sample; }];
        }",
        "func collect(pos samples: &Samples) -> [i32; 4]
            requires(samples.count == 4)
        {
            return [each sample in samples.* { yield sample; }];
        }",
        "func collect<const N: usize>(pos samples: &Samples) -> [i32; N]
            requires(samples.count == N)
        {
            return [each sample in samples.* { yield sample; }];
        }",
        "func collect() -> [i32; 3]
        {
            let samples = Samples { count = 3 };

            return [each sample in samples { yield sample; }];
        }",
    ] {
        let source = samples("ensures(result.remaining() == self.count)", "usize", body);

        assert_goal_state_diagnostic_outcome(compilation(&source).check_diagnostics(), None, &source);
    }
}

#[test]
fn array_generators_need_the_exact_count_of_a_source() {
    let collect = "func collect(pos samples: &Samples) -> [i32; 4]
        requires(samples.count == COUNT)
    {
        return [each sample in samples.* { yield sample; }];
    }";

    let promise = "ensures(result.remaining() == self.count)";

    for (promise, result, count, is_counted) in [
        (promise, "usize", "5", true),
        // Nothing connects the number of samples with what the cursor returns.
        ("", "usize", "4", true),
        // This cursor may not know the number.
        ("", "usize?", "4", false),
    ] {
        let source = samples(promise, result, &collect.replace("COUNT", count));
        let compilation = compilation(&source);
        let diagnostics = compilation.check_diagnostics();

        let [error] = diagnostics.errors().collect::<Vec<_>>()[..] else {
            panic!("expected one generator error: {source}\n{diagnostics:#?}");
        };

        assert_eq!(error.kind(), DiagnosticKind::CheckingArrayGeneratorCardinalityNotProvable);

        assert!(
            error.args().iter().any(|argument| match argument.value() {
                DiagnosticArgValue::ArrayGeneratorCardinalityProblem(Problem::SourceLengthNotProven { .. }) =>
                    is_counted,
                DiagnosticArgValue::ArrayGeneratorCardinalityProblem(Problem::SourceCountUnavailable { .. }) =>
                    !is_counted,
                _ => false,
            }),
            "{source}\n{error:#?}"
        );

        let note = if is_counted {
            DiagnosticNoteKind::ArrayGeneratorSourceMustMatchLength
        } else {
            DiagnosticNoteKind::ArrayGeneratorNeedsCountedSource
        };

        assert!(error.notes().iter().any(|found| found.kind() == note), "{error:#?}");
    }
}

#[test]
fn an_implementation_of_iterate_proves_the_count_that_it_promises() {
    let source = samples(
        "ensures(result.remaining() == self.count + 1) requires(self.count < 100)",
        "usize",
        "",
    );

    assert_goal_state_diagnostic_outcome(
        compilation(&source).check_diagnostics(),
        Some(DiagnosticKind::CheckingPostconditionNotProven),
        &source,
    );
}

#[test]
fn built_in_cursors_know_their_count_when_usize_can_hold_it() {
    for (source, valid) in [
        ("&[bool; 3]", true),
        ("&mut [bool; 3]", true),
        ("[bool; 3]", true),
        ("&[bool]", true),
        ("Range<i8>", true),
        ("Range<u32>", true),
        ("Range<isize>", true),
        ("Range<usize>", true),
        ("Range<u64>", false),
        ("Range<i128>", false),
    ] {
        let source = format!(
            "module app;

            func count<S>(pos source: S) -> usize
                with(S: Iterable, S(Iterable).Cursor: CountedIterator, disposable<S(Iterable).Cursor>())
            {{
                let cursor = source.iterate();

                return cursor.remaining();
            }}

            func run(pos source: {source}) -> usize {{ return count(source); }}"
        );

        assert_goal_state_diagnostic_outcome(
            compilation(&source).check_diagnostics(),
            (!valid).then_some(DiagnosticKind::CheckingNoApplicableCandidate),
            &source,
        );
    }
}

#[test]
fn array_generators_accept_wide_ranges() {
    for ty in ["u64", "i64", "u128", "i128"] {
        let source = format!(
            "module app;

            func build(pos count: {ty}) -> [{ty}; 4]
            {{
                assert(count == 4);

                return [each item in 0..count {{ yield item; }}];
            }}"
        );

        assert_goal_state_diagnostic_outcome(compilation(&source).check_diagnostics(), None, &source);
    }
}

#[test]
fn constants_can_count_what_is_left_of_a_cursor() {
    for cursor in [
        "(&values).iterate()",
        "(&mut values).iterate()",
        "values.iterate()",
        "(-2..2).iterate()",
    ] {
        let source = format!(
            "module app;

            const func left() -> usize
            {{
                let mut values = [1, 2, 3, 4];
                let mut cursor = {cursor};

                let first = cursor.next();

                if cursor.remaining() == 3 {{ return 3; }}

                return 0;
            }}

            const LEFT: usize = left();

            func filled() -> [u8; LEFT] {{ return [0, 0, 0]; }}"
        );

        assert_goal_state_diagnostic_outcome(compilation(&source).check_diagnostics(), None, &source);
    }
}

#[test]
fn the_cursor_of_a_mutable_slice_starts_with_the_length_of_the_slice() {
    let source = "module app;

        func count(pos values: &mut [i32]) -> usize
            ensures(result == old.values.length())
        {
            let cursor: (&mut [i32])(Iterable).Cursor = values.iterate();

            return cursor.remaining();
        }";

    assert_goal_state_diagnostic_outcome(compilation(source).check_diagnostics(), None, source);
}

#[test]
fn an_array_of_written_length_fills_another_array() {
    for function in [
        "func moved(pos numbers: [i32; 2]) -> [i64; 2]
        {
            return [each number in move numbers { yield number as i64; }];
        }",
        "func moved<T>(pos values: [T; 3]) -> [T?; 3]
            with(disposable<T>())
        {
            return [each value in move values { yield value; }];
        }",
        "async func moved(pos tasks: [Task<i32>; 2]) -> [RunResult<i32>; 2]
        {
            return [each task in move tasks { yield await task.join(); }];
        }",
        "const LENGTH: usize = 2;

        func moved(pos numbers: [i32; LENGTH + 1]) -> [i64; 3]
        {
            return [each number in move numbers { yield number as i64; }];
        }",
    ] {
        let source = format!("module app; {function}");

        assert_goal_state_diagnostic_outcome(compilation(&source).check_diagnostics(), None, &source);
    }
}

#[test]
fn a_quotient_changes_by_one_when_its_dividend_changes_by_the_divisor() {
    for (requirement, promise, is_proven) in [
        ("left >= 2", "(left - 2) / 2 == left / 2 - 1", true),
        ("left >= 0", "(left + 2) / 2 == left / 2 + 1", true),
        ("left >= 0", "(left + 7) / 3 == (left + 1) / 3 + 2", true),
        // The quotient rounds toward zero, so this fails for -1.
        ("left >= -1", "(left + 2) / 2 == left / 2 + 1", false),
        ("left >= 1", "(left - 2) / 2 == left / 2 - 1", false),
        ("left >= 2", "(left - 2) / 2 == left / 2", false),
    ] {
        let source = format!(
            "module app;

            func halves(pos left: i64)
                requires(left < 1000 && {requirement})
                ensures({promise})
            {{}}"
        );

        assert_eq!(!compilation(&source).check_diagnostics().has_errors(), is_proven, "{source}");
    }
}

#[test]
fn a_cursor_over_pairs_counts_half_of_its_elements() {
    for (count, is_proven) in [("self.left / 2", true), ("self.left / 2 + 1", false)] {
        let source = format!(
            "module app;

            struct Pairs {{ mut left: usize; }}

            impl PairsIterator = Pairs(Iterator)
            {{
                type Element = i32;

                mut func next() -> i32? executes(total)
                {{
                    if self.left < 2 {{ return none; }}

                    self.left -= 2;

                    return 7;
                }}
            }}

            impl PairsFinite = Pairs(FiniteIterator)
            {{
                const func remaining() -> usize {{ return {count}; }}
            }}"
        );

        assert_eq!(!compilation(&source).check_diagnostics().has_errors(), is_proven, "{source}");
    }
}
