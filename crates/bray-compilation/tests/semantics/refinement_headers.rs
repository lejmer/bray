use bray_diagnostics::DiagnosticKind;
use bray_testing::assert_goal_state_diagnostic_kind;

use crate::support::fixtures::source_errors;
use crate::test_support::compilation;

const UNRESOLVED: DiagnosticKind = DiagnosticKind::BindingUnresolvedName;
const UNMET: DiagnosticKind = DiagnosticKind::CheckingGenericTypeConstraintUnsatisfied;
const ARGUMENTS: DiagnosticKind = DiagnosticKind::BindingGenericArgumentCountMismatch;

/// Checks the errors of declarations, with the source that each one is about.
#[track_caller]
fn assert_errors(source: &str, expected: &[(DiagnosticKind, &str)]) {
    let expected = expected
        .iter()
        .map(|(kind, text)| (*kind, (*text).to_owned()))
        .collect::<Vec<_>>();

    assert_eq!(source_errors(&format!("module app;\n{source}")), expected, "{source}");
}

#[test]
fn a_refinement_reports_the_errors_of_the_application_that_it_names() {
    for (application, expected) in [
        ("Sized<i32>", None),
        ("missing", Some((UNRESOLVED, "missing"))),
        ("Sized<missing>", Some((UNRESOLVED, "missing"))),
        ("Sized", Some((ARGUMENTS, "Sized"))),
        ("Sized<i32, i32>", Some((ARGUMENTS, "Sized"))),
        ("Counted<3>", None),
        ("Counted<missing>", Some((UNRESOLVED, "missing"))),
        ("Counted<missing + 1>", Some((UNRESOLVED, "missing"))),
        (
            "Counted<1 / 0>",
            Some((DiagnosticKind::CheckingConstantDivisionByZero, "1 / 0")),
        ),
    ] {
        assert_errors(
            &format!("trait Sized<P> {{}} trait Counted<const N: i32> {{}} trait Small = {application} {{}}"),
            expected.as_slice(),
        );
    }
}

#[test]
fn a_refinement_meets_the_constraints_of_the_trait_that_it_refines() {
    for (refinement, expected) in [
        ("trait Small = Sized<Unit> {}", None),
        ("trait Small<Q> with(Q: Known) = Sized<Q> {}", None),
        ("trait Small<const N: i32> with(N > 2) = Counted<N> {}", None),
        ("trait Small = Counted<3> {}", None),
        ("trait Small = Sized<i32> {}", Some((UNMET, "Sized<i32>"))),
        ("trait Small<Q> = Sized<Q> {}", Some((UNMET, "Sized<Q>"))),
        ("trait Small = Counted<1> {}", Some((UNMET, "Counted<1>"))),
    ] {
        assert_errors(
            &format!(
                "trait Known {{}} struct Unit {{}} impl Unit(Known) {{}}
                trait Sized<P> with(P: Known) {{}} trait Counted<const N: i32> with(N > 2) {{}} {refinement}"
            ),
            expected.as_slice(),
        );
    }
}

#[test]
fn a_refinement_cannot_constrain_self() {
    let constrains = DiagnosticKind::CheckingRefinementConstrainsSelf;

    for (constraint, location) in [
        ("Q: Known", None),
        ("Self: Known", Some("with(Self: Known)")),
        ("Self: Copyable", Some("with(Self: Copyable)")),
        ("transferable<Self>()", Some("transferable<Self>()")),
        (
            "Q: Known, Self: Known, Self: Copyable",
            Some("with(Q: Known, Self: Known, Self: Copyable)"),
        ),
    ] {
        let expected = location.map(|location| (constrains, location));

        assert_errors(
            &format!("trait Known {{}} trait Sized {{}} trait Small<Q> with({constraint}) = Sized {{}}"),
            expected.as_slice(),
        );
    }

    assert_goal_state_diagnostic_kind(
        compilation("module app; trait Known {} trait Sized {} trait Small with(Self: Known) = Sized {}")
            .check_diagnostics(),
        DiagnosticKind::CheckingRefinementConstrainsSelf,
    );
}

#[test]
fn a_refinement_can_call_the_members_that_it_leaves_as_they_are() {
    let declarations = |condition: &str| {
        format!(
            "trait Shelf<P>
            {{
                const func size() -> i32 executes(total, pure);

                const func same(pos value: P) -> P executes(total, pure);

                func take(pos n: i32) -> i32;
            }}

            trait CheckedShelf<Q> = Shelf<Q>
            {{
                func take(pos n: i32) -> i32 requires(assert({condition}));
            }}"
        )
    };

    assert_errors(&declarations("n < self.size()"), &[]);

    assert_errors(&declarations("n < self.missing()"), &[(UNRESOLVED, "self.missing")]);
}

#[test]
fn a_present_result_follows_the_declared_types() {
    // The type argument is optional, so the trait's own `P` says nothing about a present value.
    assert_errors(
        "trait Same<P> { func same(pos value: P) -> P { return value; } }

        trait Present = Same<i32?> { func same(pos value: i32?) -> i32? ensures(result matches ?_); }

        struct Line {} impl Line(Same<i32?>) {}

        func present<S>(pos same: &S) with(S: Present) {}

        func check(pos line: &Line) { present(line); }",
        &[(DiagnosticKind::CheckingNoApplicableCandidate, "present(line)")],
    );

    let not_proven = DiagnosticKind::CheckingPostconditionNotProven;

    for (declared, expected) in [
        ("i32", None),
        ("i32?", Some((not_proven, "func found() -> i32? { return missing(); }"))),
    ] {
        assert_errors(
            &format!(
                "trait Found {{ func found() -> Self? ensures(result matches ?_); }}

                impl i32(Found) {{ func found() -> {declared} {{ return missing(); }} }}

                func missing() -> {declared} {{ return missing(); }}"
            ),
            expected.as_slice(),
        );
    }

    // The value is the optional subject itself, which is what `Self?` holds when it is present.
    assert_errors(
        "trait Found { func found() -> Self? ensures(result matches ?_); }

        impl i32?(Found) { func found() -> i32? { return none; } }",
        &[],
    );
}

#[test]
fn a_call_through_a_view_leaves_the_error_in_a_condition_to_its_declaration() {
    assert_errors(
        "trait Shelf
        {
            func size() -> i32;

            func take(pos n: i32) -> i32 requires(assert(n < self.size()));
        }

        trait CheckedShelf = Shelf
        {
            func take(pos n: i32) -> i32 requires(assert(n < self.size())) executes(total);
        }

        func through_view(pos shelf: &view Shelf) -> i32 { return shelf.take(1); }

        func through_refined_view(pos shelf: &view CheckedShelf) -> i32 { return shelf.take(1); }",
        &[
            (DiagnosticKind::CheckingInvalidConstantExpression, "self.size()"),
            (DiagnosticKind::CheckingInvalidConstantExpression, "self.size()"),
        ],
    );
}
