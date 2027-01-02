use bray_diagnostics::DiagnosticKind;
use bray_testing::{assert_goal_state_diagnostic_kind, assert_goal_state_diagnostic_outcome};

use crate::test_support::compilation;

fn assert_outcome(source: &str, expected: Option<DiagnosticKind>) {
    let source = format!("module app;\n{source}");

    assert_goal_state_diagnostic_outcome(compilation(&source).check_diagnostics(), expected, &source);
}

#[test]
fn arrays_and_slices_are_iteration_sources() {
    for source in [
        "func sum(pos values: [i32; 4]) -> i32
        {
            let mut total: i32 = 0;

            for value in values
            {
                total += value.*;
            }

            return total;
        }",
        "func sum(pos values: &[i32]) -> i32
        {
            let mut total: i32 = 0;

            for value in move values
            {
                total += value.*;
            }

            return total;
        }",
        "func sum(pos values: &[i32]) -> i32
        {
            let mut total: i32 = 0;

            for value in values.*
            {
                total += value.*;
            }

            return total;
        }",
        "func clear()
        {
            let mut values: [i32; 3] = [1, 2, 3];

            for value in mut values
            {
                value.* = 0;
            }

            for value in mut values[1..]
            {
                value.* = 1;
            }
        }",
        "func clear(pos values: &mut [i32])
        {
            for value in mut values.*
            {
                value.* = 0;
            }

            for value in move values
            {
                value.* = 1;
            }
        }",
        "struct Item { name: string; }

        func keep(pos item: Item) {}

        func take(pos values: [Item; 2])
        {
            for value in move values
            {
                keep(value);
            }
        }",
    ] {
        assert_outcome(source, None);
    }
}

#[test]
fn borrowed_elements_outlive_the_cursor_and_mutable_ones_end_at_the_next_step() {
    let hold = |receiver: &str, element: &str| {
        format!(
            "func use_two<T>(pos first: T, pos second: T) with(disposable<T>()) {{}}

            func hold(pos values: {receiver})
            {{
                let mut cursor = values.iterate();
                let first = cursor.next();
                let second = cursor.next();

                use_two<{element}>(first, second);
            }}"
        )
    };

    assert_outcome(&hold("&[i32]", "(&i32)?"), None);
    assert_outcome(&hold("&[i32; 4]", "(&i32)?"), None);
    assert_outcome(&hold("[string; 4]", "string?"), None);

    assert_outcome(
        &hold("&mut [i32]", "(&mut i32)?"),
        Some(DiagnosticKind::CheckingConflictingBorrow),
    );
}

#[test]
fn a_range_bound_can_be_read_through_a_borrow() {
    assert_outcome(
        "func main(pos count: &mut usize) { for index in 0..count.* { let copied: usize = index; } }",
        None,
    );
}

#[test]
fn arrays_and_slices_iterate_through_generic_code() {
    assert_outcome(
        "func finite<I>(pos items: I)
            with(I: Iterable, I(Iterable).Cursor: FiniteIterator, disposable<I>()) {}

        func independent<I>(pos items: I)
            with(I: Iterable, I(Iterable).Cursor: IndependentIterator, disposable<I>()) {}

        func main()
        {
            let mut values: [i32; 3] = [1, 2, 3];

            finite(&mut values);
            finite(&mut values[..]);
            finite(&values);
            finite(&values[..]);
            finite(values);
            independent(&values);
            independent(&values[..]);
            independent(values);
        }",
        None,
    );

    let compilation = compilation(
        "module app;

        func independent<I>(pos items: I)
            with(I: Iterable, I(Iterable).Cursor: IndependentIterator, disposable<I>()) {}

        func main()
        {
            let mut values: [i32; 3] = [1, 2, 3];

            independent(&mut values);
        }",
    );

    assert_goal_state_diagnostic_kind(compilation.check_diagnostics(), DiagnosticKind::CheckingNoApplicableCandidate);
}

#[test]
fn array_generators_count_the_elements_of_arrays_and_slices() {
    for source in [
        "func double(pos values: [i32; 4]) -> [i32; 4]
        {
            return [each value in values { yield value.* * 2; }];
        }",
        "func unchanged<T, const N: usize>(pos values: [T; N]) -> [T; N]
            with(disposable<T>())
        {
            return [each value in move values { yield value; }];
        }",
        "func double(pos values: &[i32]) -> [i32; 4]
        {
            assert(values.length() == 4);

            return [each value in move values { yield value.* * 2; }];
        }",
        "func double(pos values: &[i32]) -> [i32; 4]
            requires(values.length() == 4)
        {
            return [each value in values.* { yield value.* * 2; }];
        }",
    ] {
        assert_outcome(source, None);
    }
}

#[test]
fn array_generators_reject_arrays_and_slices_with_another_number_of_elements() {
    for source in [
        "func grow(pos values: [i32; 4]) -> [i32; 5]
        {
            return [each value in values { yield value.*; }];
        }",
        "func fill(pos values: &[i32]) -> [i32; 4]
        {
            return [each value in values.* { yield value.*; }];
        }",
        "func resize<const N: usize, const M: usize>(pos values: [i32; N]) -> [i32; M]
        {
            return [each value in values { yield value.*; }];
        }",
    ] {
        assert_outcome(source, Some(DiagnosticKind::CheckingArrayGeneratorCardinalityNotProvable));
    }
}

#[test]
fn packages_cannot_declare_iteration_for_arrays_and_slices() {
    for source in [
        "&[i32; 2]",
        "&mut [i32; 2]",
        "[i32; 2]",
        "&[i32]",
        "&mut [i32]",
    ] {
        let compilation = compilation(&format!(
            "module app;

            struct Nothing {{}}

            impl NothingIterator = Nothing(Iterator)
            {{
                type Element = i32;

                mut func next() -> i32?
                {{
                    return none;
                }}
            }}

            impl Replacement = {source}(Iterable)
            {{
                type Element = i32;
                type Cursor = Nothing;

                consume func iterate() -> Nothing
                {{
                    return Nothing {{}};
                }}
            }}"
        ));

        let kinds = compilation
            .check_diagnostics()
            .iter()
            .map(|diagnostic| diagnostic.kind())
            .collect::<Vec<_>>();

        assert_eq!(kinds, [DiagnosticKind::CheckingOverlappingImplementation], "{source}");
    }
}

#[test]
fn elements_keep_what_the_iteration_borrowed() {
    for source in [
        "func read(pos value: (&i32)?) {}

        func main()
        {
            let mut values: [i32; 2] = [1, 2];
            let mut cursor = (&values).iterate();
            let first = cursor.next();

            values[0] = 5;
            read(first);
        }",
        "func read(pos value: (&i32)?) {}

        func main()
        {
            let mut value: i32 = 1;
            let values: [&i32; 1] = [&value];
            let mut cursor = values.iterate();
            let first = cursor.next();

            value = 5;
            read(first);
        }",
    ] {
        assert_outcome(source, Some(DiagnosticKind::CheckingConflictingBorrow));
    }
}

#[test]
fn a_borrow_in_an_element_outlives_the_collection() {
    let pick = |held: &str, source: &str, returned: &str| {
        format!(
            "func pick(pos outer: &i32) -> &i32
            {{
                let own: i32 = 1;
                let held: [&i32; 2] = {held};

                for value in {source}
                {{
                    return {returned};
                }}

                return outer;
            }}"
        )
    };

    for source in ["held", "held[1..]", "move held"] {
        let returned = if source == "move held" {
            "value"
        } else {
            "value.*"
        };

        assert_outcome(&pick("[outer, outer]", source, returned), None);

        assert_outcome(
            &pick("[outer, &own]", source, returned),
            Some(DiagnosticKind::CheckingEscapingStorageDependency),
        );
    }

    assert_outcome(
        "func pick(pos outer: &i32) -> &&i32
        {
            let held: [&i32; 1] = [outer];

            for value in held
            {
                return value;
            }

            panic(\"no element\");
        }",
        Some(DiagnosticKind::CheckingEscapingStorageDependency),
    );
}

#[test]
fn constant_evaluation_iterates_over_arrays_and_slices() {
    for body in [
        "for value in values { total = total % 100 + value.* % 100; }",
        "for value in move values { total = total % 100 + value % 100; }",
        "for value in values[1..] { total = total % 100 + value.* % 100; }

         total = total % 100 + values[0] % 100;",
        "if all({ each value in values { yield value.* > 0; } }) { total = 6; }",
    ] {
        assert_outcome(
            &format!(
                "const func sum(pos values: [usize; 3]) -> usize
                {{
                    let mut total: usize = 0;

                    {body}

                    return total;
                }}

                func build() -> [u8; sum([1, 2, 3])]
                {{
                    let bytes: [u8; 6] = [0; 6];

                    return bytes;
                }}"
            ),
            None,
        );
    }
}
