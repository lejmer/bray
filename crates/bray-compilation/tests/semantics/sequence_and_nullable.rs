use crate::test_support::{compilation, source_callable_body_key};
use bray_bound_tree::{CheckedMemoryOperationKind, SemanticSelection};
use bray_compiler_known::ImplementationHook;
use bray_diagnostics::DiagnosticKind;
use bray_ir::{MirBinaryOperator, MirNullableQueryKind, MirOperationKind};

use super::support::fixtures::source_errors;

#[test]
fn sequence_methods_need_a_call() {
    let compilation = compilation(
        r#"module app;

func inspect(pos slice: &[u8]) -> usize
{
    let count: usize = slice.length;
    return count;
}
"#,
    );

    assert!(
        compilation
            .check_diagnostics()
            .by_kind(bray_diagnostics::DiagnosticKind::CheckingCallRequired)
            .next()
            .is_some()
    );

    let key = source_callable_body_key(&compilation);

    let lowered = compilation.lowered_unit(key).expect("invalid source must retain diagnostics");

    assert!(lowered.diagnostics().has_errors());
    assert!(lowered.value().is_none());
}

#[test]
fn slices_and_fixed_arrays_select_and_lower_sequence_operations() {
    let compilation = compilation(
        r#"module app;

func inspect(pos slice: &[u8], pos array: [u8; 4]) -> (usize, bool, usize, bool)
    executes(pure)
{
    return (slice.length(), slice.is_empty(), array.length(), array.is_empty());
}
"#,
    );

    let key = source_callable_body_key(&compilation);

    let selections = compilation
        .semantic_selections(key.clone())
        .unwrap_or_else(|error| panic!("sequence operations must be selectable: {error:?}"));

    assert!(selections.diagnostics().is_empty(), "{:#?}", selections.diagnostics());

    let hooks = selections
        .value()
        .entries()
        .iter()
        .filter_map(|entry| match entry.selection() {
            SemanticSelection::Call(call) => call.implementation_hook(),
            _ => None,
        })
        .collect::<Vec<_>>();

    assert_eq!(
        hooks,
        [
            ImplementationHook::SequenceLength,
            ImplementationHook::SequenceIsEmpty,
            ImplementationHook::SequenceLength,
            ImplementationHook::SequenceIsEmpty,
        ]
    );

    let lowered = compilation
        .lowered_unit(key)
        .unwrap_or_else(|error| panic!("sequence operations must lower: {error:?}"));

    assert!(lowered.diagnostics().is_empty(), "{:#?}", lowered.diagnostics());

    let Some(mir) = lowered.value().as_ref().and_then(|unit| unit.mir()) else {
        panic!("sequence operations must produce MIR");
    };

    assert_eq!(
        mir.operations()
            .iter()
            .filter(|operation| matches!(
                operation.kind(),
                MirOperationKind::Memory(memory)
                    if memory.kind() == &CheckedMemoryOperationKind::SequenceLength
            ))
            .count(),
        4
    );

    assert_eq!(
        mir.operations()
            .iter()
            .filter(|operation| matches!(
                operation.kind(),
                MirOperationKind::Binary { operator: MirBinaryOperator::Equal, .. }
            ))
            .count(),
        2
    );
}

#[test]
fn nullable_values_select_and_lower_state_queries() {
    let compilation = compilation(
        r#"module app;

func inspect<T>(pos value: T?, pos borrowed: &(T?)) -> (bool, bool, bool, bool) with(disposable<T>())
{
    return (
        value.is_present(),
        value.is_absent(),
        borrowed.is_present(),
        borrowed.is_absent(),
    );
}
"#,
    );

    let key = source_callable_body_key(&compilation);

    let selections = compilation
        .semantic_selections(key.clone())
        .unwrap_or_else(|error| panic!("nullable queries must be selectable: {error:?}"));

    assert!(selections.diagnostics().is_empty(), "{:#?}", selections.diagnostics());

    let hooks = selections
        .value()
        .entries()
        .iter()
        .filter_map(|entry| match entry.selection() {
            SemanticSelection::Call(call) => call.implementation_hook(),
            _ => None,
        })
        .collect::<Vec<_>>();

    assert_eq!(
        hooks,
        [
            ImplementationHook::NullableIsPresent,
            ImplementationHook::NullableIsAbsent,
            ImplementationHook::NullableIsPresent,
            ImplementationHook::NullableIsAbsent,
        ]
    );

    let lowered = compilation
        .lowered_unit(key)
        .unwrap_or_else(|error| panic!("nullable queries must lower: {error:?}"));

    assert!(lowered.diagnostics().is_empty(), "{:#?}", lowered.diagnostics());

    let Some(mir) = lowered.value().as_ref().and_then(|unit| unit.mir()) else {
        panic!("nullable queries must produce MIR");
    };

    let queries = mir
        .operations()
        .iter()
        .filter_map(|operation| match operation.kind() {
            MirOperationKind::NullableQuery(query) => Some((query.kind(), query.operand_type(), query.nullable_type())),
            _ => None,
        })
        .collect::<Vec<_>>();

    assert_eq!(queries.len(), 4);
    assert_eq!(queries[0].0, MirNullableQueryKind::IsPresent);
    assert_eq!(queries[1].0, MirNullableQueryKind::IsAbsent);
    assert_eq!(queries[2].0, MirNullableQueryKind::IsPresent);
    assert_eq!(queries[3].0, MirNullableQueryKind::IsAbsent);

    assert!(queries.iter().all(|(_, operand, nullable)| operand != nullable));
}

#[test]
fn nullable_state_queries_are_not_available_on_non_nullable_values() {
    let compilation = compilation(
        r#"module app;

func inspect(pos value: i32) -> bool
{
    return value.is_present();
}
"#,
    );

    let lowered = compilation
        .lowered_unit(source_callable_body_key(&compilation))
        .unwrap_or_else(|error| panic!("invalid nullable query must remain checkable: {error:?}"));

    assert!(lowered.value().is_none());
    assert!(lowered.diagnostics().has_errors());
}

#[test]
fn nullable_elements_accept_present_values_and_none() {
    let program = |body: &str| {
        format!(
            "
            module app;

            struct Pair
            {{
                left: [i32?; 2];
                right: (i32?, string);
            }}

            const SLOTS: [i32?; 3] = [1, none, 3];

            const FILLED: [i32?; 2] = [7; 2];

            const MIXED: (i32?, i32) = (5, 6);

            func take(pos slots: [i32?; 2]) {{}}

            func take_text(pos slots: [string?; 2]) {{}}

            overload pick = {{ take, take_text }}

            func example(known: i32, absent: i32?, is_known: bool)
            {{
                {body}
            }}
            "
        )
    };

    for body in [
        "let slots: [i32?; 2] = [known, absent];",
        "let slots: [i32?; 2] = [absent, known];",
        "let slots: [i32?; 2] = [known, none];",
        "let slots: [i32?; 2] = [1, none];",
        "let slots: [i32?; 2] = [known; 2];",
        "let slots: [i32?; 2] = [each value in 0..2 { yield value; }];",
        "let slots: [i32?; 2] = [if is_known { yield known; } else { yield none; }, known];",
        "let pair: (i32?, i32) = (known, 1);",
        "let nested: ([i32?; 1], (i32?, i32)) = ([known], (none, 2));",
        "let rows: [[i32?; 2]; 2] = [[known, none], [2; 2]];",
        "let slots: [i32?; 2]? = [known, none];",
        "let pair: Pair = { left = [known, 2], right = (known, \"\") };",
        "take([known, none]);",
        "take([known, 2]);",
        "pick([known, none]);",
        "pick([known, known]);",
        "pick([known; 2]);",
        "pick([none, known]);",
        "take([each value in 0..2 { yield value; }]);",
        "take(if is_known { yield [known, known]; } else { yield [none, 1]; });",
        "let slots: [i32?; 2] = if is_known { yield [known, known]; } else { yield [none, 1]; };",
        "pick(if is_known { yield [known, known]; } else { yield [none, 1]; });",
    ] {
        assert_eq!(source_errors(&program(body)), [], "{body}");
    }

    for (body, text) in [
        ("let slots: [i32?; 2] = [known, \"\"];", "\"\""),
        ("let pair: (i32?, i32) = (known, absent);", "absent"),
        ("let slots: [i32??; 1] = [known];", "known"),
    ] {
        assert_eq!(
            source_errors(&program(body)),
            [(DiagnosticKind::CheckingIncompatibleExpressionType, text.to_owned())],
            "{body}"
        );
    }
}
