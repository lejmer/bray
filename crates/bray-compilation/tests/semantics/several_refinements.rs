//! Calls and loops in generic code whose constraints state several trait refinements that restate the same member.

use bray_diagnostics::DiagnosticKind;

use crate::support::fixtures::source_errors;

/// A trait with refinements that each restate its only member in one way. `Stage` meets all of them.
const STEPS: &str = r#"
    module app;

    struct Item
    {
        mut id: i32;
    }

    trait Step
    {
        mut func step(pos other: &mut Item) -> (&Item)?;
    }

    trait TotalStep = Step
    {
        mut func step(pos other: &mut Item) -> (&Item)?
            executes(total);
    }

    trait PresentStep = Step
    {
        mut func step(pos other: &mut Item) -> &Item;
    }

    trait NarrowStep = Step
    {
        mut func step(pos other: &mut Item) -> (&Item)?
            borrows(other);
    }

    trait QuietStep = Step
    {
        mut func step(pos other: &mut Item) -> (&Item)?
            writes(self);
    }

    trait ResettingStep = Step
    {
        mut func step(pos other: &mut Item) -> (&Item)?
            ensures(other.id == 0);
    }

    trait PositiveStep = Step
    {
        mut func step(pos other: &mut Item) -> (&Item)?
            when(other.id > 0)
            {
                executes(total)
            };
    }
"#;

/// The errors of a function whose type parameter meets the refinements in `constraints`.
fn errors(constraints: &[&str], result: &str, clauses: &str, body: &str) -> Vec<(DiagnosticKind, String)> {
    let constraints = constraints
        .iter()
        .map(|refinement| format!("S: {refinement}"))
        .collect::<Vec<_>>()
        .join(", ");

    source_errors(&format!(
        "{STEPS}
        func run<S>(pos stage: &mut S, pos other: &mut Item) -> {result}
            with({constraints})
            {clauses}
        {{
            {body}
        }}"
    ))
}

/// Checks that a body relies on each of some refinements: it is valid with all of them, in any order, and not without
/// one of them.
fn assert_relies_on_each(refinements: &[&str], result: &str, clauses: &str, body: &str) {
    let reversed = refinements.iter().rev().copied().collect::<Vec<_>>();

    for all in [refinements, &reversed] {
        assert_eq!(errors(all, result, clauses, body), [], "{all:?}: {body}");
    }

    for left_out in refinements {
        let others = refinements
            .iter()
            .filter(|refinement| *refinement != left_out)
            .copied()
            .collect::<Vec<_>>();

        assert_ne!(errors(&others, result, clauses, body), [], "without {left_out}: {body}");
    }
}

#[test]
fn a_call_has_the_execution_promises_and_the_result_of_all_refinements() {
    assert_relies_on_each(
        &["TotalStep", "PresentStep"],
        "i32",
        "executes(total)",
        "return stage.step(other).id;",
    );
}

#[test]
fn a_call_has_the_guarantees_and_the_execution_promises_of_all_refinements() {
    assert_relies_on_each(
        &["ResettingStep", "TotalStep"],
        "i32",
        "ensures(result == 0) executes(total)",
        "_ = stage.step(other); return other.id;",
    );
}

#[test]
fn a_call_borrows_and_writes_only_what_all_refinements_allow() {
    assert_relies_on_each(
        &["NarrowStep", "PresentStep"],
        "&Item",
        "borrows(other)",
        "return stage.step(other);",
    );

    assert_relies_on_each(
        &["QuietStep", "PresentStep"],
        "i32",
        "writes(stage)",
        "return stage.step(other).id;",
    );
}

#[test]
fn a_call_has_the_guarded_promises_of_all_refinements() {
    let body = "return stage.step(other).id;";
    let refinements = ["PositiveStep", "PresentStep"];

    assert_relies_on_each(&refinements, "i32", "requires(other.id > 0) executes(total)", body);

    assert_eq!(
        errors(&refinements, "i32", "executes(total)", body),
        [(DiagnosticKind::CheckingExecutionGuaranteeNotProven, "total".to_owned())]
    );
}

#[test]
fn a_static_guard_adds_a_refinement_to_those_of_the_constraints() {
    let errors = |constraint: &str| {
        source_errors(&format!(
            "{STEPS}
            func run<S>(pos stage: &mut S, pos other: &mut Item) -> i32
                with(S: {constraint})
                when(S: ResettingStep)
                {{
                    executes(total)
                    ensures(result == 0)
                }}
            {{
                _ = stage.step(other);

                return other.id;
            }}"
        ))
    };

    assert_eq!(errors("TotalStep"), []);

    assert_eq!(
        errors("PresentStep"),
        [(DiagnosticKind::CheckingExecutionGuaranteeNotProven, "total".to_owned())]
    );
}

#[test]
fn a_call_has_to_meet_only_the_weakest_requirement_of_its_refinements() {
    let errors = |clauses: &str| {
        source_errors(&format!(
            "module app;

            trait Halve {{ func halve(pos value: i32) -> i32 requires(value > 0); }}
            trait OpenHalve = Halve {{ func halve(pos value: i32) -> i32; }}
            trait TotalHalve = Halve {{ func halve(pos value: i32) -> i32 requires(value > 0) executes(total); }}

            func run<H>(pos by: &H, pos value: i32) -> i32
                with(H: TotalHalve, H: OpenHalve)
                {clauses}
            {{
                return by.halve(value);
            }}"
        ))
    };

    assert_eq!(errors(""), []);
    assert_eq!(errors("requires(value > 0) executes(total)"), []);

    assert_eq!(
        errors("executes(total)"),
        [(DiagnosticKind::CheckingExecutionGuaranteeNotProven, "total".to_owned())]
    );
}

/// The errors of a loop over a source whose cursor meets the refinements in `constraints`.
fn loop_errors(constraints: &[&str]) -> Vec<(DiagnosticKind, String)> {
    let constraints = constraints
        .iter()
        .map(|refinement| format!("I(Iterable).Cursor: {refinement},"))
        .collect::<String>();

    source_errors(&format!(
        "module app;

        trait EndlessIterator = Iterator
        {{
            mut func next() -> Element;
        }}

        func first_element<I>(pos items: I) -> I(Iterable).Element?
            with(I: Iterable, {constraints} disposable<I(Iterable).Cursor>(), disposable<I(Iterable).Element>())
            ensures(result matches ?_)
        {{
            let mut first: I(Iterable).Element? = none;

            for item in move items
            {{
                first = item;

                break;
            }}

            return first;
        }}"
    ))
}

#[test]
fn a_loop_follows_all_refinements_that_its_cursor_meets() {
    for all in [
        ["IndependentIterator", "EndlessIterator"],
        ["EndlessIterator", "IndependentIterator"],
    ] {
        assert_eq!(loop_errors(&all), [], "{all:?}");
    }

    assert_eq!(
        loop_errors(&["IndependentIterator"]),
        [(DiagnosticKind::CheckingPostconditionNotProven, "result matches ?_".to_owned())]
    );

    assert_ne!(loop_errors(&["EndlessIterator"]), []);
}
