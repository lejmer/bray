//! Constructors that can run in constant evaluation, and the owners that `const` callables create.

use bray_diagnostics::{Diagnostic, DiagnosticKind, SeverityKind};

use super::support::fixtures::source_errors;
use crate::raw_memory_refinements::std_memory_diagnostics;

const DECLARATIONS: &str = r#"
    trusted module app;

    struct Pool
    {
        connections: usize;
        name: u8;

        const construct(connections: usize = 100) -> Self { return { connections = connections, name = 1 }; }

        trusted const construct named(pos name: u8) -> Self { return { connections = 2, name = name }; }

        construct at_runtime() -> Self { return { connections = 3, name = 3 }; }
    }

    struct Guard
    {
        value: i32;

        const construct(pos value: i32) -> Self { return { value = value }; }

        destruct() { panic("cleanup"); }
    }

    struct Holder<T>
    {
        value: T;

        const construct(pos value: T) -> Self { return { value = value }; }

        destruct() { panic("cleanup"); }
    }

    union Slot { Empty; Full(guard: Guard); }

    const func make(pos value: i32) -> Guard { return Guard(value); }
    const func keep(pos guard: Guard) -> Guard { return guard; }
    const func pass_on<T>(pos value: T) -> T { return value; }
"#;

fn assert_valid(declarations: &str) {
    assert_eq!(source_errors(&format!("{DECLARATIONS}{declarations}")), [], "{declarations}");
}

fn assert_kinds(declarations: &str, expected: &[DiagnosticKind]) {
    let kinds = source_errors(&format!("{DECLARATIONS}{declarations}"))
        .into_iter()
        .map(|(kind, _)| kind)
        .collect::<Vec<_>>();

    assert_eq!(kinds, expected, "{declarations}");
}

#[test]
fn a_const_constructor_runs_in_constant_evaluation() {
    for initializer in [
        "Pool().connections",
        "Pool(connections = 100).connections",
        "Pool.named(4).connections + 98",
        "{ let pool = Pool(); yield pool.connections; }",
    ] {
        assert_valid(&format!(
            "const SIZE: usize = {initializer};
            func build() -> [u8; SIZE] {{ let bytes: [u8; 100] = [0; 100]; return bytes; }}"
        ));
    }

    assert_valid("const POOL: Pool = Pool(connections = 5); static SHARED: Pool = Pool();");
}

#[test]
fn a_constructor_without_const_does_not_run_in_constant_evaluation() {
    assert_kinds(
        "const func build() -> Pool { return Pool.at_runtime(); }",
        &[DiagnosticKind::CheckingInvalidConstantExpression],
    );
}

#[test]
fn a_static_holds_an_owner_that_a_const_call_creates() {
    for initializer in [
        "Guard(1)",
        "Guard { value = 1 }",
        "make(1)",
        "keep(make(1))",
        "pass_on<Guard>(make(1))",
        "{ let guard = make(1); yield guard; }",
    ] {
        assert_valid(&format!("static SHARED: Guard = {initializer};"));
    }

    assert_valid("static SHARED: (Guard, Guard) = (make(1), Guard(2));");
    assert_valid("static SHARED: Guard? = make(1);");
    assert_valid("static SHARED: Slot = Full(guard = make(1));");
    assert_valid("static SHARED: Holder<Guard> = Holder<Guard>(make(1));");
    assert_valid("static SHARED<const N: i32>: Guard = make(N);");
}

#[test]
fn an_ordinary_constant_does_not_hold_an_owner_that_a_const_call_creates() {
    for initializer in [
        "Guard(1)",
        "make(1)",
        "keep(make(1))",
        "pass_on<Guard>(make(1))",
    ] {
        assert_kinds(
            &format!("const VALUE: Guard = {initializer};"),
            &[DiagnosticKind::CheckingNonMaterializableConstant],
        );
    }
}

#[test]
fn constant_evaluation_does_not_drop_an_owner() {
    for declarations in [
        "const func drop_one() -> i32 { let guard = make(1); return 1; }",
        "const func drop_other() -> Guard { let guard = make(1); return make(2); }",
    ] {
        assert_kinds(declarations, &[DiagnosticKind::CheckingExecutionGuaranteeNotProven]);
    }

    for declarations in [
        "static SHARED: i32 = make(1).value;",
        "static SHARED: i32 = Guard { value = 1 }.value;",
        "static SHARED: i32 = { let guard = make(1); yield 1; };",
        "static SHARED: Guard = { let guard = make(1); yield make(2); };",
        "const VALUE: i32 = make(1).value;",
        "const VALUE: i32 = { let guard = make(1); yield 1; };",
    ] {
        assert_kinds(declarations, &[DiagnosticKind::CheckingInvalidConstantExpression]);
    }
}

#[test]
fn a_const_callable_with_an_owner_in_its_result_promises_only_what_it_states() {
    // Securing the capacity for the result can fail while the program runs.
    assert_kinds(
        "func build() -> Guard executes(total) { return make(1); }",
        &[DiagnosticKind::CheckingExecutionGuaranteeNotProven],
    );

    assert_kinds(
        "const func build() -> Guard executes(total) { return Guard(1); }",
        &[DiagnosticKind::CheckingExecutionGuaranteeNotProven],
    );

    assert_valid("func build() -> Guard { return make(1); }");
    assert_valid("func build() -> Pool executes(total) { return Pool(); }");
    assert_valid("func build(pos value: i32) -> i32 executes(total) { return pass_on<i32>(value); }");
}

#[test]
fn a_default_of_a_const_callable_follows_the_same_rule() {
    assert_valid(
        "const func build(pos guard: Guard = make(1)) -> Guard { return guard; } static SHARED: Guard = build();",
    );

    assert_valid(
        "struct Boxed { guard: Guard = make(1); const construct() -> Self { return {}; } }
        static SHARED: Boxed = Boxed();",
    );
}

#[test]
fn a_fulfillment_keeps_the_promises_of_its_member() {
    let maker = "struct Maker {}";

    assert_valid(&format!(
        "{maker} trait Making {{ static func create() -> Guard; }}
        impl MakerMaking = Maker(Making) {{ static const func create() -> Guard {{ return Guard(1); }} }}"
    ));

    // Securing the capacity for the result can fail, whether or not the fulfillment is const.
    assert_kinds(
        &format!(
            "{maker} trait Making {{ static func create() -> Guard executes(total); }}
            impl MakerMaking = Maker(Making) {{ static const func create() -> Guard {{ return Guard(1); }} }}"
        ),
        &[DiagnosticKind::CheckingExecutionGuaranteeNotProven],
    );
}

#[test]
fn a_const_lambda_returns_an_owner() {
    assert_valid(
        "const func build(pos value: i32) -> Guard
        {
            let create = const lambda(pos v: i32) -> Guard { return Guard(v); };

            return create(value);
        }",
    );
}

#[test]
fn a_const_lambda_with_an_owner_in_its_result_promises_only_what_it_states() {
    // Securing the capacity for the result can fail while the program runs.
    assert_kinds(
        "func build() -> Guard executes(total)
        {
            let create = const lambda(pos v: i32) -> Guard { return Guard(v); };

            return create(1);
        }",
        &[DiagnosticKind::CheckingExecutionGuaranteeNotProven],
    );

    assert_valid(
        "func build() -> i32 executes(total)
        {
            let create = const lambda(pos v: i32) -> i32 { return v; };

            return create(1);
        }",
    );
}

#[test]
fn constant_evaluation_does_not_drop_an_owner_in_a_default() {
    let quiet = "struct Quiet
        {
            value: i32;

            const construct(pos value: i32) -> Self { return { value = value }; }

            destruct() executes(pure) { panic(\"cleanup\"); }
        }

        const func quiet(pos value: i32) -> Quiet { return Quiet(value); }

        struct Digit { value: i32 = quiet(1).value; }";

    for declaration in ["static HIDDEN: Digit = {};", "const HIDDEN: Digit = {};"] {
        assert_kinds(
            &format!("{quiet} {declaration}"),
            &[DiagnosticKind::CheckingInvalidConstantExpression],
        );
    }

    assert_valid(&format!("{quiet} func build() -> Digit {{ return {{}}; }}"));
}

#[test]
fn a_const_call_creates_an_owner_of_values_whose_type_is_a_parameter() {
    let declarations = "module std.test;

        using std.memory;

        struct Loud { value: i32; destruct() { panic(\"cleanup\"); } }

        const func empty<T>() -> std.memory.RawBuffer<T> { return std.memory.RawBuffer<T>(); }
        const func numbers() -> std.memory.RawBuffer<u32> { return empty<u32>(); }

        static NUMBERS: std.memory.RawBuffer<u32> = empty<u32>();
        static LOUD: std.memory.RawBuffer<Loud> = empty<Loud>();
        ";

    for (function, is_total) in [
        (
            "func build() -> std.memory.RawBuffer<u32> executes(total) { return empty<u32>(); }",
            true,
        ),
        (
            "func build() -> std.memory.RawBuffer<u32> executes(total) { return numbers(); }",
            true,
        ),
        // Each value in the buffer needs capacity to end, so a buffer of them secures some for itself.
        (
            "func build() -> std.memory.RawBuffer<Loud> executes(total) { return empty<Loud>(); }",
            false,
        ),
        (
            "func build<T>() -> std.memory.RawBuffer<T> executes(total) { return empty<T>(); }",
            false,
        ),
    ] {
        let kinds = std_memory_diagnostics(&format!("{declarations}{function}"))
            .iter()
            .filter(|diagnostic| diagnostic.severity() == SeverityKind::Error)
            .map(Diagnostic::kind)
            .collect::<Vec<_>>();

        let expected = if is_total {
            Vec::new()
        } else {
            vec![DiagnosticKind::CheckingExecutionGuaranteeNotProven]
        };

        assert_eq!(kinds, expected, "{function}");
    }
}

#[test]
fn a_default_can_move_an_owner_out_of_a_larger_value() {
    for default in [
        "{ let pair = (make(1), 2); yield pair.0; }",
        "{ let pair = ((make(1), 3), 2); yield (pair.0).0; }",
    ] {
        assert_valid(&format!(
            "struct Boxed {{ guard: Guard = {default}; }} static SHARED: Boxed = {{}};"
        ));

        assert_valid(&format!(
            "const func build(pos guard: Guard = {default}) -> Guard {{ return guard; }} static SHARED: Guard = build();"
        ));
    }
}

#[test]
fn a_default_can_not_leave_an_owner_in_a_larger_value() {
    for default in [
        "{ let pair = (make(1), 2); yield make(2); }",
        "{ let pair = (make(1), make(2)); yield pair.0; }",
        "{ let pair = (make(1), 2); if pair.1 == 2 { yield make(3); } yield pair.0; }",
    ] {
        assert_kinds(
            &format!("struct Boxed {{ guard: Guard = {default}; }} static SHARED: Boxed = {{}};"),
            &[DiagnosticKind::CheckingInvalidConstantExpression],
        );
    }
}

#[test]
fn a_default_can_not_take_a_part_out_of_an_owner_with_a_destructor() {
    assert_kinds(
        "struct Boxed { guard: Guard = { let holder = Holder<Guard>(make(1)); yield holder.value; }; }
        static SHARED: Boxed = {};",
        &[DiagnosticKind::CheckingIncompleteLifecycleStorage],
    );
}
