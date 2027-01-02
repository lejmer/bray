use bray_compilation::Compilation;
use bray_diagnostics::DiagnosticKind;
use bray_symbols::ConstantValueKind;

use super::support::fixtures::source_errors;
use crate::test_support::{compilation, source_constant_value};

#[test]
fn associated_constants_preserve_direct_and_inherent_generic_arguments() {
    let compilation = compilation(
        r#"
        module app;

        struct Buffer<const N: usize>
        {
            const VALUE: usize = N;
            const VALUES: [i32; N] = [7; N];
        }

        impl Buffer<M>
        {
            const EXTRA: usize = M + 1;
        }

        const FIRST: usize = Buffer<3>.VALUE;
        const SECOND: usize = Buffer<5>.VALUE;
        const EXTRA_RESULT: usize = Buffer<5>.EXTRA;
        const ELEMENT: i32 = Buffer<3>.VALUES[2];

        func main()
        {
            let values: [i32; Buffer<3>.VALUE] = [7; Buffer<3>.VALUE];
            let copied: [i32; 3] = Buffer<3>.VALUES;

            assert(values[2] == copied[2]);
        }
        "#,
    );

    assert_integer_constants(
        &compilation,
        &[
            ("FIRST", 3),
            ("SECOND", 5),
            ("EXTRA_RESULT", 6),
            ("ELEMENT", 7),
        ],
    );

    let lowered = crate::test_support::source_function_lowering(&compilation, "main");

    assert!(lowered.diagnostics().is_empty(), "{:#?}", lowered.diagnostics());
}

#[test]
fn associated_constants_substitute_the_enclosing_constant_call() {
    let compilation = compilation(
        r#"
        module app;

        struct Buffer<const N: usize>
        {
            const VALUE: usize = N;
        }

        const func capacity<const M: usize>() -> usize
        {
            return Buffer<M>.VALUE;
        }

        const FIRST: usize = capacity<3>();
        const SECOND: usize = capacity<5>();
        "#,
    );

    assert_integer_constants(&compilation, &[("FIRST", 3), ("SECOND", 5)]);
}

#[test]
fn associated_constants_select_trait_overrides_and_defaults() {
    let compilation = compilation(
        r#"
        module app;

        trait Capacity
        {
            const VALUE: usize = 2;
        }

        struct Small
        {
        }

        struct Large
        {
        }

        impl Small(Capacity)
        {
        }

        impl Large(Capacity)
        {
            const VALUE: usize = 5;
        }

        const FIRST: usize = Small(Capacity).VALUE;
        const SECOND: usize = Large(Capacity).VALUE;

        func main()
        {
            let values: [i32; 5] = [7; Large(Capacity).VALUE];
            let capacity: usize = Small(Capacity).VALUE;
        }
        "#,
    );

    assert_integer_constants(&compilation, &[("FIRST", 2), ("SECOND", 5)]);

    let lowered = crate::test_support::source_function_lowering(&compilation, "main");

    assert!(lowered.diagnostics().is_empty(), "{:#?}", lowered.diagnostics());
}

#[test]
fn associated_constants_defer_generic_trait_selection() {
    let compilation = compilation(
        r#"
        module app;

        trait Capacity
        {
            const VALUE: usize = 2;
        }

        struct Small
        {
        }

        struct Large
        {
        }

        impl Small(Capacity)
        {
        }

        impl Large(Capacity)
        {
            const VALUE: usize = 5;
        }

        const func capacity<T>() -> usize with(T: Capacity)
        {
            return T(Capacity).VALUE;
        }

        const FIRST: usize = capacity<Small>();
        const SECOND: usize = capacity<Large>();
    "#,
    );

    assert_integer_constants(&compilation, &[("FIRST", 2), ("SECOND", 5)]);
}

#[test]
fn associated_constants_keep_instantiations_distinct_in_conditions() {
    let compilation = compilation(
        r#"
        module app;

        struct Buffer<const N: usize>
        {
            const VALUE: usize = N;
        }

        func distinct()
            executes(total)
        {
            assert(Buffer<3>.VALUE != Buffer<5>.VALUE);
        }
    "#,
    );

    assert!(
        compilation.check_diagnostics().is_empty(),
        "{:#?}",
        compilation.check_diagnostics()
    );
}

#[test]
fn associated_constants_report_rejected_and_recovered_references() {
    for expression in [
        "Buffer<3>.MISSING",
        "Buffer<true>.VALUE",
        "buffer.VALUE",
        "Buffer<3>(Capacity).VALUE",
        "Buffer<3>(Capacity).MISSING",
        "buffer(Capacity).VALUE",
    ] {
        let source = format!(
            r#"
            module app;

            trait Capacity
            {{
                const VALUE: usize;
            }}

            struct Buffer<const N: usize>
            {{
                const VALUE: usize = N;
            }}

            func rejected(pos buffer: Buffer<3>)
            {{
                let value: usize = {expression};
            }}
        "#
        );

        let compilation = compilation(&source);

        let lowered = crate::test_support::source_function_lowering(&compilation, "rejected");

        assert!(lowered.diagnostics().has_errors(), "{expression} must be rejected");
    }
}

#[test]
fn associated_constants_in_trait_default_aggregates_use_selected_self() {
    let compilation = compilation(
        r#"
        module app;

        struct Wrapper<T>
        {
            const VALUE: usize = 3;
        }

        trait Capacity
        {
            const VALUE: usize;
            const WRAPPED: usize = Wrapper<Self>.VALUE;
            const BORROWED: usize = Wrapper<&Self>.VALUE;
            const VALUES: [i32; VALUE] = [7; VALUE];
        }

        struct Small
        {
        }

        impl Small(Capacity)
        {
            const VALUE: usize = 2;
        }

        const FIRST: i32 = Small(Capacity).VALUES[1];
        const SECOND: usize = Small(Capacity).WRAPPED;
        const THIRD: usize = Small(Capacity).BORROWED;

        func main()
        {
            let values: [i32; 2] = Small(Capacity).VALUES;
        }
    "#,
    );

    assert!(
        !compilation.check_diagnostics().has_errors(),
        "{:#?}",
        compilation.check_diagnostics()
    );

    let value = source_constant_value(&compilation, "FIRST");

    assert!(matches!(value.kind(), ConstantValueKind::Integer(value) if value.to_u64() == Some(7)));

    for name in ["SECOND", "THIRD"] {
        let value = source_constant_value(&compilation, name);

        assert!(matches!(value.kind(), ConstantValueKind::Integer(value) if value.to_u64() == Some(3)));
    }
}

#[test]
fn associated_constants_preserve_borrowed_trait_subjects() {
    let compilation = compilation(
        r#"
        module app;

        trait Capacity
        {
            const VALUE: usize;
        }

        struct Item
        {
        }

        impl Item(Capacity)
        {
            const VALUE: usize = 2;
        }

        impl &Item(Capacity)
        {
            const VALUE: usize = 5;
        }

        const func capacity<T>() -> usize with(T: Capacity)
        {
            return T(Capacity).VALUE;
        }

        const FIRST: usize = capacity<Item>();
        const SECOND: usize = capacity<&Item>();
    "#,
    );

    assert_integer_constants(&compilation, &[("FIRST", 2), ("SECOND", 5)]);
}

#[test]
fn associated_constants_select_type_form_implementation_subjects() {
    let compilation = compilation(
        r#"
        module app;

        trait Capacity
        {
            const VALUE: usize;
        }

        struct Item
        {
        }

        impl Item(Capacity)
        {
            const VALUE: usize = 2;
        }

        impl T?(Capacity)
            with(T: Capacity)
        {
            const VALUE: usize = T(Capacity).VALUE + 1;
        }

        impl (A, B)(Capacity)
            with(A: Capacity, B: Capacity)
        {
            const VALUE: usize = A(Capacity).VALUE + B(Capacity).VALUE;
        }

        impl [T; N](Capacity)
            with(T: Capacity)
        {
            const VALUE: usize = T(Capacity).VALUE * N;
        }

        impl &mut T(Capacity)
            with(T: Capacity)
        {
            const VALUE: usize = T(Capacity).VALUE + 10;
        }

        trait Project
        {
            type Target;
        }

        impl T?(Project)
        {
            type Target = T;
        }

        impl (A, B)(Project)
        {
            type Target = B;
        }

        impl &mut T(Project)
        {
            type Target = T?;
        }

        const func capacity<T>() -> usize with(T: Capacity)
        {
            return T(Capacity).VALUE;
        }

        const NULLABLE: usize = capacity<Item?>();
        const PAIR: usize = capacity<(Item, Item?)>();
        const ARRAY: usize = capacity<[Item; 4]>();
        const BORROW: usize = capacity<&mut Item?>();
        const NULLABLE_TARGET: usize = capacity<(Item?)(Project).Target>();
        const PAIR_TARGET: usize = capacity<((Item, Item?))(Project).Target>();
        const BORROW_TARGET: usize = capacity<(&mut Item)(Project).Target>();
    "#,
    );

    assert_integer_constants(
        &compilation,
        &[
            ("NULLABLE", 3),
            ("PAIR", 5),
            ("ARRAY", 8),
            ("BORROW", 13),
            ("NULLABLE_TARGET", 2),
            ("PAIR_TARGET", 3),
            ("BORROW_TARGET", 3),
        ],
    );
}

#[test]
fn associated_constants_preserve_generic_trait_arguments() {
    let compilation = compilation(
        r#"
        module app;

        trait Scale<const K: usize>
        {
            const VALUE: usize = K;
        }

        struct Buffer<const N: usize>
        {
        }

        impl Buffer<M>(Scale<M>)
        {
        }

        const func capacity<T, const K: usize>() -> usize with(T: Scale<K>)
        {
            return T(Scale<K>).VALUE;
        }

        const FIRST: usize = capacity<Buffer<3>, 3>();
        const SECOND: usize = capacity<Buffer<5>, 5>();
    "#,
    );

    assert_integer_constants(&compilation, &[("FIRST", 3), ("SECOND", 5)]);
}

#[test]
fn associated_constants_follow_type_valued_qualifiers() {
    let compilation = compilation(
        r#"
        module app;

        trait Capacity
        {
            const VALUE: usize;
        }

        trait Project
        {
            type Target;
        }

        struct Item<const N: usize>
        {
            const VALUE: usize = N;

            static const func read() -> usize
            {
                return N;
            }
        }

        impl Item<M>(Capacity)
        {
            const VALUE: usize = M;
        }

        impl &Item<M>(Capacity)
        {
            const VALUE: usize = M + 1;
        }

        struct Subjects<const N: usize>
        {
        }

        impl Subjects<M>
        {
            type Target = Item<M>;
            type Borrowed = &Item<M>;
        }

        impl Subjects<M>(Project)
        {
            type Target = Item<M>;
        }

        struct FixedSubjects
        {
        }

        impl FixedSubjects
        {
            type Target = Item<3>;
        }

        const func capacity<const N: usize>() -> usize
        {
            return Subjects<N>.Target(Capacity).VALUE;
        }

        const func projected<T>() -> usize with(T: Project, T(Project).Target: Capacity)
        {
            return T(Project).Target(Capacity).VALUE;
        }

        const FIRST: usize = Subjects<3>.Target.VALUE;
        const SECOND: usize = Subjects<5>.Target(Capacity).VALUE;
        const BORROWED: usize = Subjects<5>.Borrowed(Capacity).VALUE;
        const PROJECTED: usize = Subjects<3>(Project).Target(Capacity).VALUE;
        const GENERIC: usize = capacity<5>();
        const CALLED: usize = Subjects<5>.Target.read();

        const DEFERRED_PROJECTED: usize = projected<Subjects<3>>();

        func main()
        {
            let values: [i32; Subjects<3>.Target.VALUE] = [7; Subjects<3>.Target.VALUE];
            let observed: usize = Subjects<5>.Target(Capacity).VALUE;
            let called: usize = Subjects<5>.Target.read();
            let deferred: usize = projected<Subjects<5>>();
            let constructed = FixedSubjects.Target {};
            let borrowed = &constructed;
        }
    "#,
    );

    assert_integer_constants(
        &compilation,
        &[
            ("FIRST", 3),
            ("SECOND", 5),
            ("BORROWED", 6),
            ("PROJECTED", 3),
            ("GENERIC", 5),
            ("CALLED", 5),
        ],
    );

    let projected = source_constant_value(&compilation, "DEFERRED_PROJECTED");

    assert!(matches!(projected.kind(), ConstantValueKind::Integer(value) if value.to_u64() == Some(3)));

    let lowered = crate::test_support::source_function_lowering(&compilation, "main");

    assert!(lowered.diagnostics().is_empty(), "{:#?}", lowered.diagnostics());
}

#[test]
fn type_valued_qualifiers_reject_runtime_uses() {
    for expression in [
        "Subjects.Target",
        "subjects.Target",
        "subjects.Target.VALUE",
        "Subjects.Target.field",
    ] {
        let source = format!(
            r#"
        module app;

        struct Item
        {{
            field: usize;
            const VALUE: usize = 3;
        }}

        struct Subjects
        {{
        }}

        impl Subjects
        {{
            type Target = Item;
        }}

        func rejected(pos subjects: Subjects)
        {{
            let value: Item = {expression};
        }}
        "#
        );

        let compilation = compilation(&source);

        let lowered = crate::test_support::source_function_lowering(&compilation, "rejected");

        assert!(
            lowered
                .diagnostics()
                .by_kind(bray_diagnostics::DiagnosticKind::CheckingNoApplicableCandidate)
                .next()
                .is_some(),
            "{expression}: {:#?}",
            lowered.diagnostics()
        );
    }
}

#[test]
fn associated_constants_preserve_syntax_recovery_diagnostics() {
    let compilation = compilation(
        r#"
        module app;

        struct Buffer<const N: usize>
        {
            const VALUE: usize = N;
        }

        func main()
        {
            let value: usize = Buffer<3>.VALUE +;
        }
    "#,
    );

    assert!(compilation.check_diagnostics().has_errors());
}

#[test]
fn constant_invocations_preserve_generic_proofs_and_default_dispatch() {
    let compilation = compilation(
        r#"
        module app;

        trait First
        {
            const VALUE: usize;
        }

        trait Second
        {
            const VALUE: usize;
        }

        struct Wrapper<T>
        {
            const VALUE: usize = 5;
        }

        trait Dispatch
        {
            const VALUE: usize = 10;

            static const func read<T>(extra: usize = Wrapper<Self>.VALUE) -> usize
                with(T: First, T: Second)
            {
                return VALUE % 100 + extra % 100 + T(First).VALUE % 100 + T(Second).VALUE % 100;
            }
        }

        struct Item
        {
        }

        impl Item(First)
        {
            const VALUE: usize = 2;
        }

        impl Item(Second)
        {
            const VALUE: usize = 3;
        }

        impl Item(Dispatch)
        {
        }

        const func literal<T>() -> usize with(T: First, T: Second)
        {
            return 7;
        }

        const func nested<T>() -> usize with(T: First, T: Second)
        {
            return literal<T>();
        }

        const func supplied<T>(value: usize = literal<T>()) -> usize
            with(T: First, T: Second)
        {
            return value;
        }

        const LITERAL: usize = literal<Item>();
        const NESTED: usize = nested<Item>();
        const DEFAULT: usize = supplied<Item>();
        const DISPATCHED: usize = Item(Dispatch).read<Item>();
        "#,
    );

    assert_integer_constants(
        &compilation,
        &[
            ("LITERAL", 7),
            ("NESTED", 7),
            ("DEFAULT", 7),
            ("DISPATCHED", 20),
        ],
    );
}

#[test]
fn a_constant_that_needs_ever_larger_types_is_reported() {
    let source = "module app;
        struct Wrap<T> { value: T; }
        struct Grow<T> { value: T; }
        trait Sized { const SIZE: usize; }
        impl WrapSized = Wrap<T>(Sized) with(T: Sized) { const SIZE: usize = T(Sized).SIZE; }
        impl GrowSized = Grow<T>(Sized) { const SIZE: usize = Wrap<Grow<Wrap<T>>>(Sized).SIZE; }
        func f() -> [u8; Grow<u32>(Sized).SIZE] { panic(\"no value\"); }";

    let kinds = source_errors(source).into_iter().map(|(kind, _)| kind).collect::<Vec<_>>();

    assert_eq!(kinds, [DiagnosticKind::CheckingConstantCallDepthLimitExceeded]);
}

#[test]
fn a_trait_can_leave_out_the_value_of_an_array_constant() {
    let source = "module app;
        struct Item {}
        trait Named { const LENGTH: usize; const NAME: [u8; LENGTH]; const PAIR: ([u8; 1 + 1], i32); }
        impl ItemNamed = Item(Named)
        {
            const LENGTH: usize = 3;
            const NAME: [u8; 3] = [1; 3];
            const PAIR: ([u8; 2], i32) = ([1; 2], 1);
        }";

    assert_eq!(source_errors(source), []);
}

#[test]
fn a_constant_of_generic_code_has_its_value_where_no_parameter_decides_it() {
    for declarations in [
        // The trait names the constant, and the implementation writes its value.
        "impl FromOf = Of<T>(Table) { const N: usize = 3; func data() -> [u8; 3] { return [0; N]; } }",
        "impl FromOf = Of<T>(Table) { const N: usize = 3; func data() -> [u8; N] { return [1, 2, 3]; } }",
        "impl FromOf = Of<T>(Filled) { func data() -> [u8; 3] { return [0; 3]; } }",
        "impl FromOf = Of<T>(Filled) { const N: usize = 4; func data() -> [u8; 4] { return [0; 4]; } }",
        // One constant can lead to another, to a function and to a loop.
        "impl Of<T> { const A: usize = 2; const B: usize = A + 1; func data() -> [u8; 3] { return [0; B]; } }",
        "const func three() -> usize { return 3; }
         impl Of<T> { const N: usize = three(); func data() -> [u8; 3] { return [0; N]; } }",
        "impl Of<T> { const N: usize = 3; func data() -> Sized<3> { let sized: Sized<N> = { values = [0; 3] }; return sized; } }",
        "impl FromOf = Of<T>(Table) { const N: usize = 3; func data() -> [u8; 3] { return [0; 3]; } }
         func read<T>(of: &Of<T>) -> [u8; 3] { return of.data(); }",
    ] {
        assert_eq!(length_errors(declarations), [], "{declarations}");
    }
}

#[test]
fn a_constant_of_generic_code_has_no_value_where_a_parameter_decides_it() {
    for (declarations, expected) in [
        (
            "impl FromCount = Count<K>(Table) { const N: usize = K; func data() -> [u8; 3] { return [0; 3]; } }",
            DiagnosticKind::CheckingIncompatibleTraitFulfillment,
        ),
        (
            "impl FromOf = Of<T>(Filled) { const N: usize = 4; func data() -> [u8; 3] { return [0; 3]; } }",
            DiagnosticKind::CheckingIncompatibleTraitFulfillment,
        ),
        (
            "impl Count<K> { const N: usize = K + 1; func data() -> [u8; 3] { return [0; N]; } }",
            DiagnosticKind::CheckingIncompatibleExpressionType,
        ),
        // Another implementation of the trait can replace its default.
        (
            "func read<T>(of: &T) -> [u8; 3] with(T: Filled) { return of.data(); }",
            DiagnosticKind::CheckingIncompatibleExpressionType,
        ),
    ] {
        assert_eq!(length_errors(declarations), [expected], "{declarations}");
    }
}

/// Returns the kind of each error in `declarations` next to types and traits whose array lengths are constants.
fn length_errors(declarations: &str) -> Vec<DiagnosticKind> {
    let source = format!(
        "module app;
        trait Table {{ const N: usize; func data() -> [u8; N]; }}
        trait Filled {{ const N: usize = 3; func data() -> [u8; N]; }}
        struct Of<T> {{ value: T; }}
        struct Count<const K: usize> {{}}
        struct Sized<const L: usize> {{ values: [u8; L]; }}
        {declarations}"
    );

    source_errors(&source).into_iter().map(|(kind, _)| kind).collect()
}

#[test]
fn a_constant_in_a_clause_is_not_a_member() {
    let block = "{ const BYTES: [u8; 3] = [1; 3]; yield true; }";

    for declaration in [
        format!("impl Item with({block}) {{ const LIMIT: usize = 1; }}"),
        format!("impl ItemNamed = Item(Named) with({block}) {{ const LIMIT: usize = 1; }}"),
        format!("struct Kept<T> with({block}) {{ value: T; }}"),
        format!("trait Kept requires({block}) {{}}"),
    ] {
        let source = format!("module app; struct Item {{}} trait Named {{ const LIMIT: usize; }} {declaration}");

        assert_eq!(
            source_errors(&source),
            [(DiagnosticKind::CheckingPredicateBlockNotAllowed, block.to_owned())],
            "{declaration}"
        );
    }
}

/// Asserts that the program checks cleanly and that each named constant has its integer value.
#[track_caller]
fn assert_integer_constants(compilation: &Compilation, expected: &[(&str, u64)]) {
    assert!(
        !compilation.check_diagnostics().has_errors(),
        "{:#?}",
        compilation.check_diagnostics()
    );

    for &(name, expected) in expected {
        let value = source_constant_value(compilation, name);

        assert!(
            matches!(value.kind(), ConstantValueKind::Integer(value) if value.to_u64() == Some(expected)),
            "{name}: {value:?}"
        );
    }
}
