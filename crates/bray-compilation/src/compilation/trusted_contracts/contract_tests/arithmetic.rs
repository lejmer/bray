use bray_diagnostics::{DiagnosticKind};
use crate::test_support::{compilation};

#[test]
fn spare_capacity_bounds_prove_unsigned_sums_without_wrapping_subtraction() {
    for (ty, bounds, valid) in [
        ("u8", "initialized <= capacity", true),
        ("u8", "true", false),
        ("r64", "initialized <= capacity", false),
    ] {
        let source = format!(
            r#"
            module app;
            func append_length(initialized: {ty}, count: {ty}, capacity: {ty}) -> {ty}
                requires({bounds})
                when(true) {{ ensures(result <= capacity) }}
            {{
                let available = capacity - initialized;
                if count > available {{ panic("exceeds spare capacity"); }}
                return initialized + count;
            }}
        "#
        );

        let compilation = compilation(&source);

        assert_eq!(
            !compilation.check_diagnostics().has_errors(),
            valid,
            "{source}: {:?}",
            compilation.check_diagnostics()
        );

        if !valid {
            bray_testing::assert_goal_state_diagnostic_kind(
                compilation.check_diagnostics(),
                DiagnosticKind::CheckingPostconditionNotProven,
            );
        }
    }

    let compilation = compilation(
        r#"
        trusted module app;

        using core.memory;
        struct Header
        {
            capacity: usize;
        }
        trusted func write_unknown_storage(pos header: &mut Header, pos destination: DataPointer<u8>) -> usize
            requires(
                trusted core.memory.valid_write<u8>(pointer = destination, count = 1),
                trusted core.memory.aligned_for<u8>(pointer = destination),
            )
            when(true) { ensures(result <= header.capacity) }
            uses(raw_memory, unchecked_init)
        {
            let capacity = header.capacity;
            trusted core.memory.write<u8>(destination, 0);
            return capacity;
        }
    "#,
    );

    bray_testing::assert_goal_state_diagnostic_kind(
        compilation.check_diagnostics(),
        DiagnosticKind::CheckingPostconditionNotProven,
    );
}

#[test]
fn machine_products_retain_proven_bounds_across_boolean_joins() {
    let compound = r"
        if stride != 0 && capacity > maximum / stride
        {
            return;
        }
    ";

    let split = r"
        if stride != 0
        {
            if capacity > maximum / stride
            {
                return;
            }
        }
    ";

    for (source_value, guard, valid) in [
        ("supplied", "", false),
        ("supplied", compound, true),
        ("supplied", split, true),
        ("opaque_stride()", compound, true),
    ] {
        let source = format!(r"
            trusted module app;

            struct Owner
            {{
            }}

            trusted predicate extent(owner: &Owner, bytes: usize);

            trusted func allocate(pos bytes: usize) -> Owner
                ensures(trusted extent(owner = &result, bytes = bytes))
            {{
                return Owner
                {{
                }};
            }}

            extern const func opaque_stride() -> usize;

            func inspect(pos owner: &Owner, pos stride: usize, pos capacity: usize)
                requires(
                    stride * capacity <= 18446744073709551615,
                    trusted extent(owner = owner, bytes = stride * capacity)
                )
            {{
            }}

            trusted func caller(pos supplied: usize, pos capacity: usize)
            {{
                let stride: usize = {source_value};
                let maximum: usize = 18446744073709551615;

                {guard}

                let bytes: usize = stride * capacity;
                let owner = allocate(bytes);

                inspect(&owner, stride, capacity);
            }}
        ");

        let compilation = compilation(&source);
        let diagnostics = compilation.check_diagnostics();

        assert_eq!(!diagnostics.has_errors(), valid, "source={source_value}, guard={guard}: {diagnostics:#?}");

        assert!(diagnostics.iter().all(|diagnostic| diagnostic.kind() == DiagnosticKind::CheckingTrustedObligationNotProven),
            "the negative must reach its ownership requirement: {diagnostics:#?}");
    }
}

#[test]
fn machine_arithmetic_totality_distinguishes_wrapping_from_trapping_operations() {
    for (operator, valid) in [
        ("+", true),
        ("-", true),
        ("*", true),
        ("/", false),
        ("%", false),
        ("<<", false),
    ] {
        for body in [
            format!("return left {operator} right;"),
            format!("let mut value: u64 = left; value {operator}= right; return value;"),
        ] {
            let source = format!(
                r#"
            module app;
            func arithmetic(left: u64, right: u64) -> u64
                executes(total)
            {{
                {body}
            }}
        "#
            );

            let compilation = compilation(&source);

            assert_eq!(
                !compilation.check_diagnostics().has_errors(),
                valid,
                "{source}: {:?}",
                compilation.check_diagnostics()
            );
        }
    }
}

#[test]
fn constant_calls_count_as_their_value() {
    let unproven = |cases: &[(&str, &str)]| {
        let functions = cases.iter().enumerate().map(|(index, (left, right))| format!("
            func left{index}(value: u32) -> u32
                when(true) {{ ensures(result == {left}) }}
            {{
                return {right};
            }}

            func right{index}(value: u32) -> u32
                when(true) {{ ensures(result == {right}) }}
            {{
                return {left};
            }}
        ")).collect::<String>();

        let compilation = compilation(&format!("
            module app;

            const THREE: u32 = 3;

            const func limit() -> u32 {{ return 10; }}

            const func double(pos value: u32) -> u32 {{ return value + value; }}

            const func positive(pos value: i32) -> bool {{ return value > 0; }}

            const func select<T>(pos first: bool) -> u32 {{ return if first {{ yield 1; }} else {{ yield 2; }}; }}

            {functions}
        "));

        let diagnostics = compilation.check_diagnostics();

        assert!(diagnostics.iter().all(|diagnostic| diagnostic.kind() == DiagnosticKind::CheckingPostconditionNotProven),
            "{diagnostics:#?}");

        diagnostics.iter().count()
    };

    let proven = [
        ("limit()", "10"),
        ("double(4)", "8"),
        ("double(THREE)", "6"),
        ("double(double(4))", "16"),
        ("select<u8>(true)", "1"),
        ("limit() + double(1)", "12"),
        // A factor of 1 changes nothing.
        ("select<u8>(true) * value", "value"),
    ];

    for case in proven { assert_eq!(unproven(&[case]), 0, "{case:?}"); }

    let rejected = [("limit()", "11"), ("double(value)", "8"), ("select<u8>(false) * value", "value")];

    assert_eq!(unproven(&rejected), 2 * rejected.len());
}

#[test]
fn requirements_evaluate_calls_whose_arguments_the_caller_fills_in() {
    for (body, is_valid) in [
        ("need(7, 4);", true),
        ("need(8, 4);", false),
        ("let limit: u32 = 4; need(7, limit);", true),
        ("if value == 4 { need(7, value); }", true),
        ("if value >= 4 && value < 5 { need(7, value); }", true),
        ("if value >= 4 && value < 6 { need(7, value); }", false),
        ("if value == 3 { need(7, value + 1); }", true),
        ("need(7, 2 + 2);", true),
        ("need(15, double(4));", true),
        ("need(16, double(4));", false),
        ("if value == 4 { flagged(7, value > 3); }", true),
        ("flagged(8, value > 3);", false),
        ("named(7, 'a');", true),
        ("named(8, 'a');", false),
        // This takes more steps than constants can.
        ("counted(0, 2000000);", false),
        ("counted(0, 20);", true),
    ] {
        let compilation = compilation(&format!("
            module app;

            const func double(pos value: u32) -> u32 {{ return value + value; }}

            const func select(pos first: bool) -> u32 {{ return if first {{ yield 8; }} else {{ yield 1; }}; }}

            const func length(pos name: char) -> u32 {{ return if name == 'a' {{ yield 8; }} else {{ yield 1; }}; }}

            const func count(pos steps: u32) -> u32
            {{
                let mut result: u32 = 0;

                for step in 0..steps {{ result = result + 1; }}

                return result;
            }}

            func need(pos left: u32, pos right: u32) requires(left < double(right)) executes(total) {{}}

            func flagged(pos left: u32, pos right: bool) requires(left < select(right)) executes(total) {{}}

            func named(pos left: u32, pos right: char) requires(left < length(right)) executes(total) {{}}

            func counted(pos left: u32, pos right: u32) requires(left < count(right)) executes(total) {{}}

            func call(value: u32) executes(total) {{ {body} }}
        "));

        assert_eq!(compilation.check_diagnostics().is_empty(), is_valid, "{body}: {:#?}", compilation.check_diagnostics());
    }
}

#[test]
fn constant_calls_work_next_to_recursive_functions() {
    let kinds = |source: &str| compilation(&format!("module app; {source}")).check_diagnostics().iter()
        .map(bray_diagnostics::Diagnostic::kind).collect::<Vec<_>>();

    // The calls that aren't recursive still count as their value.
    assert_eq!(kinds("
        func small(pos value: u32) requires(value < 10) executes(total) {}

        const func two() -> u32 { return 2; }

        func count(pos value: u32)
        {
            small(two());

            if value > 0 { count(two()); }
        }
    "), []);

    for (source, expected) in [
        (
            "const func first(pos value: u32) -> u32 { return first(0); }",
            &[DiagnosticKind::CheckingCircularExecutionGuarantee][..],
        ),
        (
            "const func first() -> u32 { return second(); } const func second() -> u32 { return first(); }",
            &[DiagnosticKind::CheckingCircularExecutionGuarantee; 2],
        ),
        (
            "const func first() -> u32 ensures(result < second()) { return 1; } const func second() -> u32 { return first(); }",
            &[DiagnosticKind::CheckingRecursiveCondition],
        ),
    ] {
        assert_eq!(kinds(source), expected, "{source}");
    }
}
