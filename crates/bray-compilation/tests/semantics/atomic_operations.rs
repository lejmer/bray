use crate::test_support::{compilation, source_callable_body_key, source_function_body_key};
use bray_bound_tree::CheckedMemoryOperationKind;
use bray_diagnostics::DiagnosticKind;
use bray_testing::assert_goal_state_diagnostic_kind;

#[test]
fn invalid_atomic_orders_publish_structured_diagnostics_before_lowering() {
    let compilation = compilation(
        r#"module app;

using core.atomic;
func main()
{
    let storage = core.atomic.initialize<u32>(1);
    let value = core.atomic.load<u32, 2>(&storage);
}
"#,
    );

    let operations = compilation
        .memory_operations(source_callable_body_key(&compilation))
        .unwrap_or_else(|error| panic!("atomic memory operations must publish: {error:?}"));

    assert_eq!(operations.value().operations().len(), 1);

    assert_goal_state_diagnostic_kind(operations.diagnostics(), DiagnosticKind::CheckingInvalidAtomicMemoryOrder);
}

#[test]
fn target_sized_integer_fetch_uses_integer_atomic_representation() {
    let compilation = compilation(
        r#"module app;

using core.atomic;
func main()
{
    let storage = core.atomic.initialize<usize>(1);
    let previous = core.atomic.fetch_add<usize, 0>(&storage, 2);
}
"#,
    );

    let operations = compilation
        .memory_operations(source_callable_body_key(&compilation))
        .unwrap_or_else(|error| panic!("target-sized atomic operations must publish: {error:?}"));

    assert!(operations.diagnostics().is_empty(), "{:#?}", operations.diagnostics());

    assert_eq!(operations.value().operations().len(), 2);

    assert!(matches!(
        operations.value().operations()[1].kind(),
        CheckedMemoryOperationKind::AtomicFetch { kind: bray_bound_tree::AtomicFetchKind::Add, .. }
    ));
}

#[test]
fn plain_storage_representations_support_non_fetch_atomic_operations() {
    let compilation = compilation(
        r#"module app;

using core.atomic;
@copy
@layout(stable)
struct Pair
{
    low: u16;
    high: u16;
}
func main()
{
    let storage = core.atomic.initialize<Pair>(Pair { low = 1, high = 2 });
    let value = core.atomic.load<Pair, 1>(&storage);
    let prior = core.atomic.exchange<Pair, 3>(
        &storage, Pair { low = 3, high = 4 });
}
"#,
    );

    let operations = compilation
        .memory_operations(source_callable_body_key(&compilation))
        .unwrap_or_else(|error| panic!("plain-storage atomic operations must publish: {error:?}"));

    assert!(operations.diagnostics().is_empty(), "{:#?}", operations.diagnostics());

    assert_eq!(operations.value().operations().len(), 3);
}

#[test]
fn atomic_value_initialization_is_pure_but_observation_and_mutation_are_not() {
    for (operation, valid) in [
        ("return core.atomic.initialize<u32>(7);", true),
        (
            "_ = core.atomic.load<u32, 0>(existing); return core.atomic.initialize<u32>(7);",
            false,
        ),
        (
            "core.atomic.store<u32, 0>(existing, 7); return core.atomic.initialize<u32>(7);",
            false,
        ),
    ] {
        let application = compilation(&format!(
            r#"module app;

using core.atomic;

 func root(pos existing: &core.atomic.Atomic<u32>) -> core.atomic.Atomic<u32> executes(pure, total) {{ {operation} }}"#
        ));

        let diagnostics = application.check_diagnostics();

        bray_testing::assert_goal_state_diagnostic_outcome(
            diagnostics,
            (!valid).then_some(DiagnosticKind::CheckingExecutionGuaranteeNotProven),
            operation,
        );
    }
}

#[test]
fn only_known_32_bit_values_can_park_a_thread() {
    for (parameters, element, valid) in [
        ("", "u32", true),
        ("", "i32", true),
        ("", "bool", false),
        ("", "u16", false),
        ("", "u64", false),
        ("", "usize", false),
        ("", "DataPointer<u8>", false),
        ("<T>", "T", false),
    ] {
        for operation in [
            "wait<{}, 1>(word, value)",
            "notify_one<{}>(word)",
            "notify_all<{}>(word)",
        ] {
            let operation = operation.replace("{}", element);

            let compilation = compilation(&format!(
                r#"module app;

using core.atomic;

func probe{parameters}(pos word: &core.atomic.Atomic<{element}>, pos value: {element})
    with(atomic<{element}>(), disposable<{element}>())
{{
    core.atomic.{operation};
}}"#
            ));

            let operations = compilation
                .memory_operations(source_function_body_key(&compilation, "probe"))
                .unwrap_or_else(|error| panic!("atomic memory operations must publish: {error:?}"));

            bray_testing::assert_goal_state_diagnostic_outcome(
                operations.diagnostics(),
                (!valid).then_some(DiagnosticKind::CheckingTargetMemoryOperationUnavailable),
                &operation,
            );
        }
    }
}

const ATOMIC_TYPES: &str = r#"module app;

using core.atomic;

@layout(transparent) @copy struct Counter { value: u32; }
@layout(transparent) @copy struct Temperature { degrees: r32; }
@layout(transparent) @copy struct Same<T> { value: T; }
@layout(stable) @copy struct Pair { low: u16; high: u16; }
@layout(stable) @copy struct Padded { first: u8; second: u32; }
@layout(stable) @copy struct Triple { first: u8; second: u8; third: u8; }

func kept<T>(pos value: &T) with(atomic<T>()) {}
func counted<T>(pos value: &T) with(integer<T>()) {}
"#;

#[test]
fn a_type_is_atomic_when_its_representation_is() {
    for (element, is_atomic, is_integer) in [
        ("bool", true, false),
        ("i8", true, true),
        ("u64", true, true),
        ("usize", true, true),
        ("u128", false, true),
        ("r32", false, false),
        ("char", false, false),
        ("string", false, false),
        ("&u32", false, false),
        ("u32?", false, false),
        ("[u8; 4]", false, false),
        ("func(pos value: u32) -> u32", false, false),
        ("DataPointer<u8>", true, false),
        ("Counter", true, false),
        ("Temperature", false, false),
        ("Same<u32>", true, false),
        ("Same<Padded>", false, false),
        ("Pair", true, false),
        ("Padded", false, false),
        ("Triple", false, false),
    ] {
        for (callable, holds) in [("kept", is_atomic), ("counted", is_integer)] {
            let source =
                format!("{ATOMIC_TYPES}func check(pos value: &{element}) {{ {callable}<{element}>(value); }}\n");

            assert_condition(&source, holds);
        }
    }
}

#[test]
fn generic_code_states_that_its_type_is_atomic() {
    for (declaration, holds) in [
        (
            "func f<T>(pos value: T) -> core.atomic.Atomic<T> with(atomic<T>()) { return core.atomic.initialize<T>(value); }",
            true,
        ),
        ("func f<T>(pos value: &T) with(atomic<T>()) { kept<T>(value); }", true),
        (
            "func f<T>(pos value: &Same<T>) with(atomic<T>()) { kept<Same<T>>(value); }",
            true,
        ),
        ("func f<T>(pos value: &T) { kept<T>(value); }", false),
        ("func f<T>(pos value: &Same<T>) { kept<Same<T>>(value); }", false),
        ("func f<T>(pos value: &T) with(integer<T>()) { kept<T>(value); }", false),
        ("func f<T>(pos value: &T) with(atomic<T>()) { counted<T>(value); }", false),
        (
            "func f<T>(pos storage: &core.atomic.Atomic<T>, pos value: T) -> T with(atomic<T>(), integer<T>())
             { return core.atomic.fetch_add<T, 0>(storage, value); }",
            true,
        ),
        (
            "func f<T>(pos storage: &core.atomic.Atomic<T>, pos value: T) -> T with(atomic<T>(), disposable<T>())
             { return core.atomic.fetch_add<T, 0>(storage, value); }",
            false,
        ),
        (
            "func f(pos storage: &core.atomic.Atomic<Counter>, pos value: Counter) -> Counter
             { return core.atomic.fetch_add<Counter, 0>(storage, value); }",
            false,
        ),
    ] {
        assert_condition(&format!("{ATOMIC_TYPES}{declaration}\n"), holds);
    }
}

#[test]
fn atomic_storage_needs_an_atomic_type() {
    for (element, holds) in [
        ("u32", true),
        ("Counter", true),
        ("r32", false),
        ("Padded", false),
    ] {
        let source = format!("{ATOMIC_TYPES}struct Stored {{ value: core.atomic.Atomic<{element}>; }}\n");
        let application = compilation(&source);
        let diagnostics = application.check_diagnostics();

        assert_eq!(!diagnostics.has_errors(), holds, "{source}\n{diagnostics:?}");
    }
}

/// Checks that the only error, if any, is a type that doesn't satisfy a condition.
#[track_caller]
fn assert_condition(source: &str, holds: bool) {
    let application = compilation(source);

    bray_testing::assert_goal_state_diagnostic_outcome(
        application.check_diagnostics(),
        (!holds).then_some(DiagnosticKind::CheckingTypeConditionNotSatisfied),
        source,
    );
}
