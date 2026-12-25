use bray_compilation::Compilation;
use bray_diagnostics::{DiagnosticKind, DiagnosticNoteKind};
use bray_symbols::ConstantValueKind;
use bray_testing::assert_goal_state_diagnostic_kind;

use crate::support::fixtures::source_errors;
use crate::test_support::{compilation, source_constant_value, source_function_body_key};

const VERSIONS: &str = r#"
    module app;

    struct Version
    {
        major: u32;
    }

    impl Version(Comparable<Version>)
    {
        const func compare(pos rhs: &Version) -> Ordering
        {
            if self.major < rhs.major
            {
                return Ordering.Less;
            }

            if self.major > rhs.major
            {
                return Ordering.Greater;
            }

            return Ordering.Equal;
        }
    }

    struct Unordered
    {
    }

    impl Unordered(Comparable<Unordered>)
    {
        const func compare(pos rhs: &Unordered) -> Ordering?
        {
            return none;
        }
    }

    impl Version(Equatable<Version>)
    {
        const func equals(pos rhs: &Version) -> bool
        {
            return self.major == rhs.major;
        }
    }

    const func versions(pos left: Version, pos right: Version) -> [bool; 5]
    {
        return [left < right, left <= right, left > right, left >= right, left != right];
    }

    const func unordered(pos left: Unordered, pos right: Unordered) -> [bool; 4]
    {
        return [left < right, left <= right, left > right, left >= right];
    }
"#;

#[test]
fn a_type_meets_total_order_when_its_compare_always_returns_an_ordering() {
    let cases = [
        ("i32", true),
        ("bool", true),
        ("char", true),
        ("string", true),
        ("r64", false),
        ("Version", true),
        ("Unordered", false),
        ("u32?", true),
        ("r64?", false),
        ("[Version; 2]", true),
        ("[r32]", false),
        ("&u8", true),
        ("[r64?; 3]", false),
        ("(u32, Version, bool)", true),
        ("(u32, r64)", false),
        ("(r32,)", false),
        ("((u8, char), [Version; 2])", true),
        ("box[Heap] Version", true),
        ("box[Heap] r64", false),
    ];

    let calls = cases
        .iter()
        .map(|(argument, _)| format!("ordered<{argument}>();"))
        .collect::<Vec<_>>()
        .join(" ");

    let errors = source_errors(&format!(
        r#"{VERSIONS}
        func ordered<T>() with(T: TotalOrder<T>) {{}}
        func calls() {{ {calls} }}
    "#
    ))
    .into_iter()
    .filter(|(kind, _)| *kind == DiagnosticKind::CheckingNoApplicableCandidate)
    .collect::<Vec<_>>();

    let expected = cases
        .iter()
        .filter(|(_, total)| !total)
        .map(|(argument, _)| (DiagnosticKind::CheckingNoApplicableCandidate, format!("ordered<{argument}>()")))
        .collect::<Vec<_>>();

    assert_eq!(errors, expected);
}

#[test]
fn tuples_compare_through_their_elements() {
    let errors = source_errors(&format!(
        r#"{VERSIONS}
        func alike<T>(pos left: &T, pos right: &T) -> bool with(T: Equatable<T>)
        {{
            return left == right;
        }}

        func ordered<T>(pos left: &T, pos right: &T) -> bool with(T: Comparable<T>)
        {{
            return left < right;
        }}

        func check(pos left: (u32, Version), pos right: (u32, Version)) -> bool
        {{
            let pair: (u32, string) = (1, "one");
            let other: (u32, string) = (2, "two");

            return left == right
                && left <= right
                && alike<(u32, string)>(&pair, &other)
                && ordered<(u32, string)>(&pair, &other);
        }}
    "#
    ));

    assert!(errors.is_empty(), "{errors:#?}");
}

#[test]
fn boxes_compare_through_their_contents() {
    let errors = source_errors(&format!(
        r#"{VERSIONS}
        struct Plain
        {{
        }}

        func alike<T>(pos left: &T, pos right: &T) -> bool with(T: Equatable<T>)
        {{
            return left == right;
        }}

        func check(pos left: &box[Heap] Version, pos right: &box[Heap] Version) -> bool
        {{
            let name: box[Heap] string = box[Heap]("one");
            let other: box[Heap] string = box[Heap]("two");

            return left.* == right.* && left.* <= right.* && alike<box[Heap] string>(&name, &other);
        }}

        func plain(pos first: &box[Heap] Plain, pos second: &box[Heap] Plain) -> bool
        {{
            return first.* == second.*;
        }}
    "#
    ));

    assert_eq!(
        errors.iter().map(|(_, text)| text.as_str()).collect::<Vec<_>>(),
        ["first.* == second.*"],
        "{errors:#?}"
    );
}

#[test]
fn tuples_need_comparable_elements_of_the_same_count() {
    let errors = source_errors(&format!(
        r#"{VERSIONS}
        func mixed(pos left: (u32, Unordered), pos right: (u32, Unordered)) -> bool
        {{
            return left == right;
        }}

        func lengths(pos left: (u32, u32), pos right: (u32, u32, u32)) -> bool
        {{
            return left == right;
        }}
    "#
    ));

    assert_eq!(
        errors.iter().map(|(_, text)| text.as_str()).collect::<Vec<_>>(),
        ["left == right", "left == right"],
        "{errors:#?}"
    );
}

#[test]
fn right_operands_adapt_to_the_type_of_the_left_operand() {
    let errors = source_errors(&format!(
        r#"{VERSIONS}
        func check(pos first: u32?, pos limit: u32, pos values: [u32; 3]) -> bool
        {{
            return first < 7 && first == limit && values == [1, 2, 3] && (limit, "one") == (1, "one");
        }}

        func compares_present(pos version: Version?, pos other: Version) -> bool
        {{
            if let ?present = version && present == other
            {{
                return true;
            }}

            return false;
        }}
    "#
    ));

    assert_eq!(errors, []);
}

#[test]
fn a_value_that_cannot_be_copied_does_not_adapt() {
    let compilation = compilation(&format!(
        r#"{VERSIONS}
        func compares(pos version: Version?, pos other: Version) -> bool
        {{
            return version != other;
        }}
    "#
    ));

    let diagnostics = compilation.check_diagnostics();

    assert_goal_state_diagnostic_kind(diagnostics, DiagnosticKind::CheckingNoApplicableCandidate);

    let selection = diagnostics
        .by_kind(DiagnosticKind::CheckingNoApplicableCandidate)
        .next()
        .expect("a value that can't be copied has no comparison with its nullable type");

    assert!(
        selection
            .notes()
            .iter()
            .any(|note| note.kind() == DiagnosticNoteKind::ComparePresentValue),
        "{selection:?}"
    );
}

#[test]
fn type_form_comparisons_are_const_when_their_parts_are() {
    let compilation = compilation(&format!(
        r#"{VERSIONS}
        const FIRST: u32? = none;
        const SECOND: u32? = 7;
        const LIMIT: u32 = 7;
        const VALUES: [u32; 3] = [1, 2, 3];

        const ORDERED: bool = FIRST < 7;
        const ABSENT: bool = FIRST == LIMIT;
        const PRESENT: bool = SECOND == LIMIT;
        const LISTED: bool = VALUES == [1, 2, 3];
        const LONGER: bool = VALUES < [1, 2, 4];
        const PAIR: bool = (1, "one") == (1, "one");
        const TUPLE: bool = (2, true) < (2, false);
        const SOURCE: bool = versions_ordered({{ major = 1 }}, {{ major = 2 }});
        const SOURCE_ARRAY: bool = [Version {{ major = 1 }}] != [Version {{ major = 2 }}];

        const func versions_ordered(pos left: Version, pos right: Version) -> bool
        {{
            let first: Version? = left;
            let second: Version? = right;

            return first < second;
        }}
    "#
    ));

    assert_boolean_constants(
        &compilation,
        &[
            ("ORDERED", true),
            ("ABSENT", false),
            ("PRESENT", true),
            ("LISTED", true),
            ("LONGER", true),
            ("PAIR", true),
            ("TUPLE", false),
            ("SOURCE", true),
            ("SOURCE_ARRAY", true),
        ],
    );
}

#[test]
fn not_equal_is_the_opposite_of_equals_in_constants() {
    let compilation = compilation(
        r#"
        module app;

        struct Code
        {
            value: u32;
        }

        impl Code(Equatable<Code>)
        {
            const func equals(pos rhs: &Code) -> bool
            {
                return self.value == rhs.value;
            }
        }

        const DIFFERENT: bool = Code { value = 1 } != Code { value = 2 };
        const SAME: bool = Code { value = 1 } != Code { value = 1 };
    "#,
    );

    assert_boolean_constants(&compilation, &[("DIFFERENT", true), ("SAME", false)]);
}

#[test]
fn a_type_form_comparison_is_not_const_when_a_part_is_not() {
    let errors = source_errors(
        r#"
        module app;

        struct Loose
        {
            value: u32;
        }

        impl Loose(Equatable<Loose>)
        {
            func equals(pos rhs: &Loose) -> bool
            {
                return self.value == rhs.value;
            }
        }

        const func alike(pos left: Loose, pos right: Loose) -> bool
        {
            let first: Loose? = left;
            let second: Loose? = right;

            return first == second;
        }
    "#,
    );

    assert_eq!(
        errors.iter().map(|(_, text)| text.as_str()).collect::<Vec<_>>(),
        ["first == second"],
        "{errors:#?}"
    );
}

#[test]
fn type_form_comparisons_promise_what_their_parts_promise() {
    // Whether a function that promises `properties` may compare two values of `ty` with `operator`.
    let promised = |ty: &str, operator: &str, properties: &str| {
        let source = format!(
            r#"{VERSIONS}
            struct Loose
            {{
                value: u32;
            }}

            impl Loose(Equatable<Loose>)
            {{
                func equals(pos rhs: &Loose) -> bool
                {{
                    return self.value == rhs.value;
                }}
            }}

            func compare(pos left: {ty}, pos right: {ty}) -> bool executes({properties})
            {{
                return left {operator} right;
            }}
        "#
        );

        let errors = source_errors(&source);

        assert!(
            errors
                .iter()
                .all(|(kind, _)| *kind == DiagnosticKind::CheckingExecutionGuaranteeNotProven),
            "{errors:#?}"
        );

        errors.is_empty()
    };

    assert!(promised("u32?", "==", "pure, total"));
    assert!(promised("[u32; 2]", "<", "pure, total"));
    assert!(promised("&Version?", "==", "total"));
    assert!(promised("[Version?; 2]", "!=", "total"));
    assert!(!promised("Loose", "==", "total"));
    assert!(!promised("Loose?", "==", "total"));
    assert!(!promised("[Loose; 2]", "==", "total"));
    assert!(promised("(u32, bool)", "<", "pure, total"));
    assert!(promised("(u32, Version?)", "==", "total"));
    assert!(!promised("(u32, Loose)", "==", "total"));
}

#[test]
fn relational_operators_test_the_ordering_and_are_false_without_one() {
    let compilation = compilation(&format!(
        r#"{VERSIONS}
        const LESS: [bool; 5] = versions({{ major = 1 }}, {{ major = 2 }});
        const EQUAL: [bool; 5] = versions({{ major = 2 }}, {{ major = 2 }});
        const GREATER: [bool; 5] = versions({{ major = 3 }}, {{ major = 2 }});
        const NONE: [bool; 4] = unordered({{}}, {{}});
        const BOOLEAN: [bool; 4] = [false < true, false <= true, false > true, false >= true];
    "#
    ));

    assert_boolean_array_constants(
        &compilation,
        &[
            ("LESS", &[true, true, false, false, true]),
            ("EQUAL", &[false, true, false, true, false]),
            ("GREATER", &[false, false, true, true, true]),
            ("NONE", &[false, false, false, false]),
            ("BOOLEAN", &[true, true, false, false]),
        ],
    );
}

#[test]
fn a_type_whose_values_cannot_all_be_ordered_gets_a_hint() {
    // Whether a call that needs a total order, with `argument` as its type, says to use a type that has one.
    let hinted = |argument: &str| {
        let compilation = compilation(&format!(
            r#"{VERSIONS}
            struct Plain
            {{
            }}

            func sort<T>() with(T: TotalOrder<T>) {{}}
            func fails() {{ sort<{argument}>(); }}
        "#
        ));

        let selection = compilation
            .check_diagnostics()
            .by_kind(DiagnosticKind::CheckingNoApplicableCandidate)
            .next()
            .unwrap_or_else(|| panic!("`sort<{argument}>()` needs a total order"));

        selection
            .notes()
            .iter()
            .any(|note| note.kind() == DiagnosticNoteKind::MeetTraitRefinement)
    };

    assert!(hinted("r64"));
    assert!(hinted("Unordered"));
    assert!(hinted("r32?"));
    assert!(!hinted("Plain"));
}

#[test]
fn generic_comparisons_test_the_ordering_that_compare_returns() {
    let compilation = compilation(
        r#"
        module app;

        func before<T>(pos left: T, pos right: T) -> bool
            with(T: Comparable<T>, disposable<T>())
        {
            return left < right;
        }
        "#,
    );

    assert!(
        !compilation.check_diagnostics().has_errors(),
        "{:?}",
        compilation.check_diagnostics()
    );

    let lowered = compilation
        .lowered_unit(source_function_body_key(&compilation, "before"))
        .expect("a generic comparison lowers");

    let mir = crate::test_support::lowered_mir(&lowered);
    let values = compilation.semantic_value_store().expect("semantic values publish");

    let results = mir
        .operations()
        .iter()
        .filter_map(|operation| match operation.kind() {
            bray_ir::MirOperationKind::Call(call) if call.trait_dispatch().is_some() => Some(call.result()),
            _ => None,
        })
        .collect::<Vec<_>>();

    // The call returns `Ordering?`. The operator's `bool` comes from testing that result.
    let [bray_bound_tree::BoundCallResult::Immediate(result)] = results.as_slice() else {
        panic!("a generic comparison makes one dispatched call, got {results:?}");
    };

    assert!(
        matches!(values.type_data(*result), bray_symbols::TypeData::Nullable(_)),
        "{:?}",
        values.type_data(*result)
    );
}

#[test]
fn trait_views_and_callables_have_no_comparison() {
    // Whether comparing two values of `ty` with `operator` says that the type has no equality or order.
    let hinted = |ty: &str, operator: &str| {
        let compilation = compilation(&format!(
            r#"
            module app;

            trait Shape
            {{
            }}

            func compare(pos left: {ty}, pos right: {ty}) -> bool
            {{
                return left {operator} right;
            }}
        "#
        ));

        let diagnostics = compilation.check_diagnostics();

        assert_goal_state_diagnostic_kind(diagnostics, DiagnosticKind::CheckingNoApplicableCandidate);

        diagnostics
            .by_kind(DiagnosticKind::CheckingNoApplicableCandidate)
            .all(|selection| {
                selection
                    .notes()
                    .iter()
                    .any(|note| note.kind() == DiagnosticNoteKind::CompareWhatViewOrCallableGives)
            })
    };

    assert!(hinted("&view Shape", "=="));
    assert!(hinted("&view Shape", "<"));
    assert!(hinted("func() -> u32", "!="));
    assert!(hinted("&func() -> u32", "=="));
}

#[test]
fn constants_reverse_an_ordering() {
    let compilation = ordering_constants(&[
        ("LESS", "is_greater(Ordering.Less.reverse())"),
        ("EQUAL", "is_equal(Ordering.Equal.reverse())"),
        ("GREATER", "is_less(Ordering.Greater.reverse())"),
    ]);

    assert_boolean_constants(&compilation, &[("LESS", true), ("EQUAL", true), ("GREATER", true)]);
}

#[test]
fn constants_replace_only_an_equal_ordering_with_the_next_one() {
    let compilation = ordering_constants(&[
        ("LESS", "is_less(Ordering.Less.then(Ordering.Greater))"),
        ("EQUAL", "is_greater(Ordering.Equal.then(Ordering.Greater))"),
        ("GREATER", "is_greater(Ordering.Greater.then(Ordering.Less))"),
    ]);

    assert_boolean_constants(&compilation, &[("LESS", true), ("EQUAL", true), ("GREATER", true)]);
}

/// Compiles boolean constants that can call `is_less`, `is_equal` and `is_greater`.
fn ordering_constants(constants: &[(&str, &str)]) -> Compilation {
    let mut source = String::from("module app;\n");

    for (name, variant) in [
        ("is_less", "Less"),
        ("is_equal", "Equal"),
        ("is_greater", "Greater"),
    ] {
        source.push_str(&format!(
            "const func {name}(pos value: Ordering) -> bool\n{{\n    return match value {{ case Ordering.{variant} {{ \
             yield true; }} case _ {{ yield false; }} }};\n}}\n"
        ));
    }

    for (name, value) in constants {
        source.push_str(&format!("const {name}: bool = {value};\n"));
    }

    compilation(&source)
}

fn assert_boolean_constants(compilation: &Compilation, expected: &[(&str, bool)]) {
    assert!(
        compilation.check_diagnostics().is_empty(),
        "{:#?}",
        compilation.check_diagnostics()
    );

    for &(name, expected) in expected {
        let value = source_constant_value(compilation, name);

        assert!(
            matches!(value.kind(), ConstantValueKind::Boolean(value) if *value == expected),
            "{name}: {value:?}"
        );
    }
}

fn assert_boolean_array_constants(compilation: &Compilation, expected: &[(&str, &[bool])]) {
    assert!(
        compilation.check_diagnostics().is_empty(),
        "{:#?}",
        compilation.check_diagnostics()
    );

    let values = compilation.semantic_value_store().expect("the value store is available");

    for &(name, expected) in expected {
        let value = source_constant_value(compilation, name);

        let ConstantValueKind::Array(elements) = value.kind() else {
            panic!("{name}: {value:?}");
        };

        let actual = elements
            .iter()
            .map(|element| matches!(values.constant_value_data(*element).kind(), ConstantValueKind::Boolean(true)))
            .collect::<Vec<_>>();

        assert_eq!(actual, expected, "{name}");
    }
}

#[test]
fn a_total_order_always_returns_an_ordering() {
    let source = r#"
        module app;

        func total<T>(pos left: &T, pos right: &T) -> Ordering with(T: TotalOrder<T>)
        {
            return left.compare(right);
        }

        func partial<T>(pos left: &T, pos right: &T) -> Ordering with(T: Comparable<T>)
        {
            return if let ?found = left.compare(right)
            {
                yield found;
            };
        }
    "#;

    let errors = source_errors(source);

    assert!(
        matches!(
            errors.as_slice(),
            [(DiagnosticKind::CheckingElseBodyRequired, text)] if text.starts_with("if let ?found")
        ),
        "{errors:#?}"
    );

    assert_goal_state_diagnostic_kind(
        compilation(source).check_diagnostics(),
        DiagnosticKind::CheckingElseBodyRequired,
    );
}

#[test]
fn a_comparison_read_as_generic_arguments_suggests_parentheses() {
    let source = r#"
        module app;

        func either(pos a: i64, pos b: bool, pos c: bool, pos d: i64) -> bool
        {
            return a < b || c > (d);
        }
    "#;

    let compilation = compilation(source);
    let diagnostics = compilation.check_diagnostics();

    assert_goal_state_diagnostic_kind(diagnostics, DiagnosticKind::CheckingNoApplicableCandidate);

    let selection = diagnostics
        .by_kind(DiagnosticKind::CheckingNoApplicableCandidate)
        .next()
        .expect("the call of a local value has no candidate");

    assert!(
        selection
            .notes()
            .iter()
            .any(|note| note.kind() == DiagnosticNoteKind::ParenthesizeComparison),
        "{selection:?}"
    );
}

#[test]
fn a_comparison_through_a_local_borrow_is_about_the_borrowed_value() {
    let compilation = compilation(
        "
        module app;
        func needs_one(pos value: &i32) requires(value.* == 1) {}
        func shared(pos value: i32) { let lent = &value; if lent == 1 { needs_one(lent); } }
        func direct(pos value: i32) { let lent = &value; if lent == 1 { needs_one(&value); } }
        ",
    );

    let diagnostics = compilation.check_diagnostics();

    assert!(!diagnostics.has_errors(), "{diagnostics:?}");
}

#[test]
fn a_write_through_a_local_borrow_ends_what_a_comparison_said() {
    let compilation = compilation(
        "
        module app;
        func needs_three(pos value: i32) requires(value == 3) {}
        func test(pos start: i32)
        {
            let mut value = start;
            let lent = &mut value;
            if lent == 1 { lent.* = 2; if lent != 1 { needs_three(4); } }
        }
        ",
    );

    let diagnostics = compilation.check_diagnostics();

    assert_eq!(
        diagnostics.by_kind(DiagnosticKind::CheckingRequirementNotProven).count(),
        1,
        "{diagnostics:?}"
    );
}
