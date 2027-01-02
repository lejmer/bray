use bray_ir::{MirOperationKind, MirTerminatorKind};
use bray_testing::assert_goal_state_diagnostic_kind;

use super::support::{lowered_mir, standard_library_part};
use crate::test_support::{compilation, source_callable_body_key, source_function_body_key};

const RESULT_PROPAGATION_LOWERING_SOURCE: &str = concat!(
    "module app;\n",
    "\n",
    "func main(pos value: Result<i32, i32>) -> Result<i32, i32>\n",
    "{\n",
    "    let unwrapped: i32 = try value;\n",
    "\n",
    "    return Ok(unwrapped);\n",
    "}\n",
);

const CONVERTED_RESULT_PROPAGATION_SOURCE: &str = concat!(
    "module app;\n",
    "\n",
    "func main(\n",
    "    pos value: Result<i32, i32>,\n",
    "    pos fallback: Result<i32, i64>,\n",
    ") -> Result<i32, i64>\n",
    "{\n",
    "    let unwrapped: i32 = try value;\n",
    "\n",
    "    return fallback;\n",
    "}\n",
);

const INCOMPATIBLE_RESULT_PROPAGATION_SOURCE: &str = r#"
module app;

func main(pos value: Result<i32, i32>) -> i32
{
    return try value;
}
"#;

const INCOMPATIBLE_NULLABLE_PROPAGATION_SOURCE: &str = r#"
module app;

func main(pos value: i32?) -> i32
{
    return value?;
}
"#;

#[test]
fn propagated_nested_scope_exit_publishes_its_cleanup_plan() {
    let compilation = standard_library_part(&[
        include_str!("../../../../../../library/core/src/order.bray"),
        include_str!("../../../../../../library/std/src/order/sequence.bray"),
        include_str!("../../../../../../library/std/src/collection/list.bray"),
        include_str!("../../../../../../library/std/src/collection/deque.bray"),
        include_str!("../../../../../../library/std/src/collection/ring.bray"),
        include_str!("../../../../../../library/std/src/iteration/count.bray"),
        r#"module app;

using std.collection;
using core.memory;

struct Probe
{
    bytes: std.collection.List<u8>;
}

func main(pos stopped: Result<unit, i32>) -> Result<unit, i32>
{
    {
        let bytes: [u8; 1] = [7];
        let mut values: std.collection.Deque<Probe> = std.collection.Deque<Probe>();

        values.push(
            {
                bytes = std.collection.List<u8>.from(&bytes[..]),
            }
        );

        try stopped;
    }

    return Ok(unit);
}
"#,
    ]);

    let lowered = compilation
        .lowered_unit(source_function_body_key(&compilation, "main"))
        .unwrap_or_else(|error| panic!("nested propagated cleanup must lower: {error:?}"));

    assert!(lowered.diagnostics().is_empty(), "{:#?}", lowered.diagnostics());

    let mir = lowered_mir(&lowered);
    let symbols = compilation.symbol_graph().expect("the fixture has checked Result variants");

    let failure_edges = mir.blocks().iter().filter_map(|block| match block.terminator().kind() {
        MirTerminatorKind::PatternBranch {
            predicate: bray_ir::MirPatternPredicate::ActiveUnionVariant(variant),
            matched,
            unmatched,
            ..
        } => match symbols.member_name((*variant).into()).map(|name| name.as_str()) {
            Some("Ok") => Some(unmatched.target()),
            Some("Error") => Some(matched.target()),
            _ => None,
        },
        _ => None,
    });

    assert!(
        propagation_destroys_local(mir, failure_edges),
        "the failed nested Result must destroy the live Deque"
    );
}

#[test]
fn nullable_propagation_from_a_nested_scope_destroys_its_locals() {
    let compilation = compilation(
        r#"module app;

struct Probe
{
    destruct() {}
}

func main(pos value: i32?) -> i32?
{
    {
        let probe: Probe = Probe {};
        let unwrapped: i32 = value?;
        let mut result: i32? = none;

        result = unwrapped;

        return result;
    }
}
"#,
    );

    let key = source_function_body_key(&compilation, "main");

    let bound = compilation
        .bound_unit(key.clone())
        .unwrap_or_else(|error| panic!("nullable unit must bind: {error:?}"));

    assert!(bound.diagnostics().is_empty(), "{:#?}", bound.diagnostics());

    let types = compilation
        .expression_types(key.clone())
        .unwrap_or_else(|error| panic!("nullable expressions must type: {error:?}"));

    assert!(types.diagnostics().is_empty(), "{:#?}", types.diagnostics());

    let patterns = compilation
        .patterns(key.clone())
        .unwrap_or_else(|error| panic!("nullable patterns must check: {error:?}"));

    assert!(patterns.diagnostics().is_empty(), "{:#?}", patterns.diagnostics());

    let storage = compilation
        .storage_plan(key.clone())
        .unwrap_or_else(|error| panic!("nullable storage must plan: {error:?}"));

    assert!(storage.diagnostics().is_empty(), "{:#?}", storage.diagnostics());

    let lowered = compilation
        .lowered_unit(key)
        .unwrap_or_else(|error| panic!("nested nullable cleanup must lower: {error:?}"));

    assert!(!lowered.diagnostics().has_errors(), "{:#?}", lowered.diagnostics());

    let mir = lowered_mir(&lowered);

    let failure_edges = mir.blocks().iter().filter_map(|block| match block.terminator().kind() {
        MirTerminatorKind::PatternBranch {
            predicate: bray_ir::MirPatternPredicate::NullablePresent,
            unmatched,
            ..
        } => Some(unmatched.target()),
        MirTerminatorKind::PatternBranch {
            predicate: bray_ir::MirPatternPredicate::NullableAbsent,
            matched,
            ..
        } => Some(matched.target()),
        _ => None,
    });

    assert!(
        propagation_destroys_local(mir, failure_edges),
        "propagating none must destroy Probe"
    );
}

fn propagation_destroys_local(
    mir: &bray_ir::MirUnit,
    failure_edges: impl Iterator<Item = bray_ir::MirBlockId>,
) -> bool {
    bray_ir::reachable_blocks(mir, failure_edges, &Default::default())
        .into_iter()
        .filter_map(|block| mir.block(block))
        .flat_map(|block| block.operations())
        .filter_map(|operation| mir.operation(*operation))
        .any(|operation| {
            let place = match operation.kind() {
                MirOperationKind::Destroy { place, .. }
                | MirOperationKind::Cleanup {
                    phase: bray_ir::MirCleanupPhase::LifecycleResolution,
                    place,
                    ..
                } => place,
                _ => return false,
            };

            place.projections().is_empty()
                && mir
                    .storage(place.storage())
                    .is_some_and(|storage| storage.kind() == &bray_ir::MirStorageKind::Local)
        })
}

#[test]
fn checked_result_propagation_lowers_success_and_error_paths() {
    let compilation = compilation(RESULT_PROPAGATION_LOWERING_SOURCE);
    let key = source_callable_body_key(&compilation);

    let result = compilation
        .lowered_unit(key)
        .unwrap_or_else(|error| panic!("result propagation MIR must be available: {error:?}"));

    let mir = lowered_mir(&result);

    assert!(mir.blocks().iter().any(|block| matches!(
        block.terminator().kind(),
        MirTerminatorKind::PatternBranch {
            predicate: bray_ir::MirPatternPredicate::ActiveUnionVariant(_),
            ..
        }
    )));

    assert!(mir.operations().iter().any(|operation| matches!(
        operation.kind(),
        MirOperationKind::PatternProjection {
            projection: bray_bound_tree::PatternProjection::ActiveUnionPayloadField { .. },
            ..
        }
    )));
}

#[test]
fn result_propagation_applies_the_checked_error_conversion() {
    let compilation = compilation(CONVERTED_RESULT_PROPAGATION_SOURCE);
    let key = source_callable_body_key(&compilation);

    let result = compilation
        .lowered_unit(key)
        .unwrap_or_else(|error| panic!("result propagation MIR must be available: {error:?}"));

    let mir = lowered_mir(&result);

    assert!(
        mir.operations()
            .iter()
            .any(|operation| matches!(operation.kind(), MirOperationKind::Convert { .. }))
    );
}

#[test]
fn result_propagation_requires_a_compatible_lexical_boundary() {
    let compilation = compilation(INCOMPATIBLE_RESULT_PROPAGATION_SOURCE);
    let key = source_callable_body_key(&compilation);

    let selections = compilation
        .semantic_selections(key.clone())
        .unwrap_or_else(|error| panic!("semantic selections must be available: {error:?}"));

    assert_goal_state_diagnostic_kind(
        selections.diagnostics(),
        bray_diagnostics::DiagnosticKind::CheckingNoCompatiblePropagationBoundary,
    );

    assert_goal_state_diagnostic_kind(
        compilation.check_diagnostics(),
        bray_diagnostics::DiagnosticKind::CheckingNoCompatiblePropagationBoundary,
    );

    let lowered = compilation
        .lowered_unit(key)
        .expect("rejected propagation retains its source diagnostic");

    assert!(lowered.value().is_none());

    assert_goal_state_diagnostic_kind(
        lowered.diagnostics(),
        bray_diagnostics::DiagnosticKind::CheckingNoCompatiblePropagationBoundary,
    );
}

#[test]
fn propagation_of_an_impossible_error_needs_no_boundary() {
    let compilation = compilation(
        r#"
module app;

func main(pos value: Result<i32, never>) -> i32
{
    return try value;
}
"#,
    );

    assert!(
        compilation.check_diagnostics().is_empty(),
        "{:?}",
        compilation.check_diagnostics()
    );

    let result = compilation
        .lowered_unit(source_callable_body_key(&compilation))
        .unwrap_or_else(|error| panic!("result propagation MIR must be available: {error:?}"));

    let blocks = lowered_mir(&result).blocks();

    let returns = blocks
        .iter()
        .filter(|block| matches!(block.terminator().kind(), MirTerminatorKind::Return { .. }));

    assert_eq!(returns.count(), 1);

    assert!(
        blocks
            .iter()
            .any(|block| matches!(block.terminator().kind(), MirTerminatorKind::Unreachable))
    );
}

#[test]
fn nullable_propagation_requires_a_nullable_lexical_boundary() {
    let compilation = compilation(INCOMPATIBLE_NULLABLE_PROPAGATION_SOURCE);
    let key = source_callable_body_key(&compilation);

    let selections = compilation
        .semantic_selections(key.clone())
        .unwrap_or_else(|error| panic!("semantic selections must be available: {error:?}"));

    assert_goal_state_diagnostic_kind(
        selections.diagnostics(),
        bray_diagnostics::DiagnosticKind::CheckingNoCompatiblePropagationBoundary,
    );

    assert_goal_state_diagnostic_kind(
        compilation.check_diagnostics(),
        bray_diagnostics::DiagnosticKind::CheckingNoCompatiblePropagationBoundary,
    );

    let lowered = compilation
        .lowered_unit(key)
        .expect("rejected propagation retains its source diagnostic");

    assert!(lowered.value().is_none());

    assert_goal_state_diagnostic_kind(
        lowered.diagnostics(),
        bray_diagnostics::DiagnosticKind::CheckingNoCompatiblePropagationBoundary,
    );
}

#[test]
fn patterns_observe_the_transferred_propagation_payload() {
    for (input, propagated, output, success, failure) in [
        (
            "Result<Choice, i32>",
            "try input",
            "Result<i32, i32>",
            "Ok(first.read() + second.read())",
            "Ok(0)",
        ),
        ("RunResult<Choice>", "try input", "i32", "first.read() + second.read()", "0"),
        ("Choice?", "input?", "i32?", "first.read() + second.read()", "none"),
    ] {
        let application = compilation(&format!(
            r#"
            module app;

            struct Value
            {{
                number: i32;

                destruct() {{}}

                func read() -> i32
                {{
                    return self.number;
                }}
            }}

            union Choice
            {{
                Pair(pos first: Value, pos second: Value);
                Empty;
            }}

            func inspect(pos input: {input}) -> {output}
            {{
                if let Pair(first, second) = {propagated}
                {{
                    return {success};
                }}

                return {failure};
            }}
        "#
        ));

        let diagnostics = application.check_diagnostics();

        assert!(diagnostics.is_empty(), "{input}: {diagnostics:?}");

        let result = crate::test_support::source_function_lowering(&application, "inspect");

        let mir = lowered_mir(&result);

        let observed = mir
            .operations()
            .iter()
            .filter_map(|operation| {
                let MirOperationKind::Borrow { place, .. } = operation.kind() else {
                    return None;
                };

                place
                    .projections()
                    .last()
                    .is_some_and(|projection| {
                        matches!(projection.kind(), bray_ir::MirProjectionKind::ActiveUnionPayloadField { .. })
                    })
                    .then_some(place)
            })
            .collect::<Vec<_>>();

        assert_eq!(observed.len(), 2, "both payload observers must be present: {mir:?}");

        let symbols = application.symbol_graph().expect("fixture exposes its selected fields");
        let subject = observed[0].storage();
        let mut names = Vec::new();

        for place in observed {
            assert_eq!(
                place.projections().len(),
                1,
                "borrow must start at the transferred Choice, not its old container: {mir:?}"
            );

            assert_eq!(place.storage(), subject);

            let bray_ir::MirProjectionKind::ActiveUnionPayloadField { variant, field } = place.projections()[0].kind()
            else {
                unreachable!("only active payload field borrows were selected");
            };

            assert_eq!(symbols.member_name((*variant).into()).map(|name| name.as_str()), Some("Pair"));

            names.push(
                symbols
                    .member_name((*field).into())
                    .expect("declared payload field has its name")
                    .as_str(),
            );
        }

        names.sort_unstable();

        assert_eq!(names, ["first", "second"]);

        assert!(
            mir.operations().iter().any(|operation| matches!(
                operation.kind(), MirOperationKind::Store { destination, .. }
                    if destination.storage() == subject && destination.projections().is_empty()
            )),
            "the observed result storage must be initialized: {mir:?}"
        );
    }
}

#[test]
fn propagation_does_not_leave_the_consumed_container_available() {
    let application = compilation(
        r#"
        module app;

        struct Value
        {
            number: i32;

            destruct() {}
        }

        func inspect(pos input: Result<Value, i32>) -> Result<Value, i32>
        {
            let extracted = try input;

            return input;
        }
    "#,
    );

    assert_goal_state_diagnostic_kind(
        application.check_diagnostics(),
        bray_diagnostics::DiagnosticKind::CheckingUseOfMovedStorage,
    );
}

#[test]
fn each_fallible_step_adds_the_same_amount_of_cleanup() {
    for (declaration, call, lifecycle) in [
        ("func make", "make()", "destruct()"),
        ("async func make", "await make()", "destruct()"),
        ("async func make", "await make()", "async finalize()"),
    ] {
        let blocks = |steps: usize| {
            let body = (0..steps)
                .map(|step| format!("let value_{step} = try {call};\n"))
                .collect::<String>();

            let run = declaration.replace("make", "run");

            let source = format!(
                r#"
                module app;
                struct Owner {{ status: u32; {lifecycle} {{ if self.status == 0 {{ panic("empty"); }} }} }}
                {declaration}() -> Result<Owner, i32> {{ return Ok({{ status = 1 }}); }}
                {run}() -> Result<i32, i32> {{ {body} return Ok(1); }}
            "#
            );

            let compilation = compilation(&source);
            let lowered = crate::test_support::source_function_lowering(&compilation, "run");

            assert!(!lowered.diagnostics().has_errors(), "{source}: {lowered:#?}");

            lowered_mir(&lowered).blocks().len()
        };

        let [few, more, many] = [8, 16, 32].map(blocks);

        assert_eq!(
            many - more,
            2 * (more - few),
            "{declaration} with {lifecycle}: {few}, {more} and {many} blocks"
        );
    }
}
