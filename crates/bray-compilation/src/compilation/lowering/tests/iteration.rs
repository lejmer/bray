use bray_ir::{MirBinaryOperator, MirOperationKind, MirStorageKind, MirStoreKind, MirTerminatorKind, MirUnit};

use super::support::lowered_mir;
use crate::test_support::compilation;

fn assert_lowered(source: &str, check: impl FnOnce(&MirUnit)) {
    let compilation = compilation(&format!("module app;\n{source}"));

    assert!(
        compilation.check_diagnostics().is_empty(),
        "{source}\n{:#?}",
        compilation.check_diagnostics()
    );

    let lowered = crate::test_support::source_function_lowering(&compilation, "visit");

    assert!(lowered.diagnostics().is_empty(), "{source}\n{lowered:#?}");

    check(lowered_mir(&lowered));
}

fn calls(mir: &MirUnit) -> usize {
    mir.operations()
        .iter()
        .filter(|operation| matches!(operation.kind(), MirOperationKind::Call(_)))
        .count()
}

fn comparisons(mir: &MirUnit) -> usize {
    mir.operations()
        .iter()
        .filter(|operation| {
            matches!(
                operation.kind(),
                MirOperationKind::Binary { operator: MirBinaryOperator::LessThan, .. }
            )
        })
        .count()
}

#[test]
fn loops_over_arrays_and_slices_make_no_calls() {
    for source in [
        "func visit(pos values: &[i32]) -> i32
        {
            let mut total: i32 = 0;

            for value in values.* { total |= value.*; }

            return total;
        }",
        "func visit(pos values: [i32; 4]) -> i32
        {
            let mut total: i32 = 0;

            for value in values { total |= value.*; }

            return total;
        }",
        "func visit(pos values: &mut [i32]) { for value in mut values.* { value.* = 0; } }",
        "func visit(pos values: [i32; 4]) -> i32
        {
            let mut total: i32 = 0;

            for value in move values { total |= value; }

            return total;
        }",
        "func visit<T>(pos values: &[T]) -> usize
        {
            let mut count: usize = 0;

            for _ in values.* { count |= 1; }

            return count;
        }",
        "func visit(pos values: &[[i32; 2]]) -> i32
        {
            let mut total: i32 = 0;

            for row in values.*
            {
                for value in row.* { total |= value.*; }
            }

            return total;
        }",
        "async func visit() -> i32
        {
            let values: [i32; 3] = [1, 2, 3];
            let mut total: i32 = 0;

            for value in values { total |= value.*; }

            return total;
        }",
    ] {
        assert_lowered(source, |mir| {
            assert_eq!(calls(mir), 0, "{source}\n{mir:#?}");
            assert_ne!(comparisons(mir), 0, "{source}\n{mir:#?}");
        });
    }
}

#[test]
fn a_loop_in_place_can_wait_for_other_work() {
    let source = "async func step(pos value: i32) -> i32 { return value; }

        async func visit() -> i32
        {
            let values: [i32; 3] = [1, 2, 3];
            let mut total: i32 = 0;

            for value in values { total |= await step(value.*); }

            return total;
        }";

    assert_lowered(source, |mir| {
        assert_eq!(comparisons(mir), 1, "{mir:#?}");

        assert!(
            mir.blocks()
                .iter()
                .any(|block| matches!(block.terminator().kind(), MirTerminatorKind::Suspend { .. })),
            "{mir:#?}"
        );

        assert!(mir.frame_descriptor().is_some(), "{mir:#?}");
    });
}

#[test]
fn values_from_before_a_step_in_place_are_kept_for_what_follows_it() {
    let source = "func visit(pos values: &[i32], pos count: usize) -> bool
        {
            let mut cursor = values.iterate();
            let steps = (count | 1, cursor.next(), cursor.next());

            return steps.0 == 1;
        }";

    assert_lowered(source, |mir| {
        assert_eq!(calls(mir), 0, "{mir:#?}");
        assert_eq!(comparisons(mir), 2, "{mir:#?}");

        // What the first element of the tuple computes is kept until the tuple exists.
        assert!(
            mir.operations().iter().any(|operation| matches!(
                operation.kind(),
                MirOperationKind::Store { kind: MirStoreKind::Initialize, destination, .. }
                    if mir.storage(destination.storage()).is_some_and(|storage| *storage.kind() == MirStorageKind::Temporary)
            )),
            "{mir:#?}"
        );
    });
}

#[test]
fn counting_what_a_cursor_over_an_array_or_a_slice_still_gives_makes_no_call() {
    for source in [
        "func visit(pos values: &[i32]) -> usize
        {
            let cursor = values.iterate();

            return cursor.remaining();
        }",
        "func visit(pos values: &mut [i32]) -> usize
        {
            let cursor = values.iterate();

            return cursor.remaining();
        }",
        "func visit(pos values: [i32; 4]) -> usize
        {
            let cursor = values.iterate();

            return cursor.remaining();
        }",
    ] {
        assert_lowered(source, |mir| assert_eq!(calls(mir), 0, "{source}\n{mir:#?}"));
    }
}

#[test]
fn an_iteration_without_a_yield_is_reported_beside_a_value_that_ends_in_it() {
    let compilation = compilation(
        r#"
        module app;

        struct Owner
        {
            mut count: usize;

            destruct()
            {
                self.count = 0;
            }
        }

        func visit(pos values: [Owner; 2]) -> [usize; 2]
        {
            return [
                each value in move values
                {
                    let owner = Owner { count = 1 };
                }
            ];
        }
    "#,
    );

    let kinds = compilation
        .check_diagnostics()
        .iter()
        .map(|diagnostic| diagnostic.kind())
        .collect::<Vec<_>>();

    assert_eq!(
        kinds,
        [bray_diagnostics::DiagnosticKind::CheckingArrayGeneratorCardinalityNotProvable]
    );
}
