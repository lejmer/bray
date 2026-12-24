use bray_diagnostics::DiagnosticKind;

use crate::support::fixtures::source_errors;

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
fn a_condition_that_calls_a_trait_function_means_the_function_of_the_type() {
    let implementation = |promise: &str| {
        format!(
            "trait Source
            {{
                const func low() -> i32 executes(total, pure);
                func apply(pos n: i32) -> i32 requires(n > self.low());
            }}

            trait Raised = Source
            {{
                func apply(pos n: i32) -> i32 requires(n > self.low()) ensures(result > self.low());
            }}

            struct Value {{}}

            impl Value(Source)
            {{
                const func low() -> i32 executes(total, pure) {{ return 2; }}
                func apply(pos n: i32) -> i32 requires(n > self.low()) ensures({promise}) {{ return self.apply(n); }}
            }}

            struct Wrapper<X> {{ inner: X; }}

            impl Wrapper<X>(Source) with(X: Source)
            {{
                const func low() -> i32 executes(total, pure) {{ return self.inner.low(); }}
                func apply(pos n: i32) -> i32 requires(n > self.low()) ensures(result > self.low()) {{ return n; }}
            }}

            func raised<S>(pos source: &S) with(S: Raised) {{}}
            func value(pos source: &Value) {{ raised(source); }}
            func wrapped<X>(pos source: &Wrapper<X>) with(X: Source) {{ raised(source); }}"
        )
    };

    assert_errors(&implementation("result > self.low()"), &[]);

    assert_errors(
        &implementation("result > 1"),
        &[(DiagnosticKind::CheckingNoApplicableCandidate, "raised(source)")],
    );
}

#[test]
fn a_restated_member_can_assert_a_condition_and_keep_the_promises_of_the_trait_member() {
    let refinement = |member: &str, restated: &str| {
        format!(
            "predicate open<S>(source: &S) = false;
            trait Source {{ {member} }}
            trait Asserting = Source {{ {restated} }}"
        )
    };

    for (member, restated) in [
        (
            "mut func at(pos n: &i32) -> &i32 borrows(&mut self);",
            "mut func at(pos n: &i32) -> &i32 requires(assert(open(&self)), assert(n > 0));",
        ),
        (
            "func at(pos n: i32) -> i32 executes(total) ensures(result > n);",
            "func at(pos n: i32) -> i32 requires(assert(n > 0)) executes(total) ensures(result > n);",
        ),
    ] {
        assert_errors(&refinement(member, restated), &[]);
    }

    for (member, restated, kind) in [
        (
            "func at(pos n: i32) -> i32 executes(total);",
            "func at(pos n: i32) -> i32 requires(assert(n > 0));",
            DiagnosticKind::CheckingExecutionGuaranteeNotProven,
        ),
        (
            "func at(pos n: &i32, pos m: &i32) -> &i32 borrows(&n);",
            "func at(pos n: &i32, pos m: &i32) -> &i32 requires(assert(n > 0)) borrows(&n, &m);",
            DiagnosticKind::CheckingIncompatibleTraitFulfillment,
        ),
    ] {
        assert_errors(&refinement(member, restated), &[(kind, restated)]);
    }
}

#[test]
fn a_restated_member_requires_what_the_trait_member_does() {
    let source = |calls: &str| {
        format!(
            "trait Source {{ func at(pos n: i32) -> i32 requires(n > 0); }}
            trait Positive = Source {{ func at(pos n: i32) -> i32 ensures(result > 0); }}
            struct Value {{}}
            impl Value(Source) {{ func at(pos n: i32) -> i32 ensures(result > 0) {{ return n; }} }}
            struct Other {{}}
            impl Other(Source) {{ func at(pos n: i32) -> i32 requires(n > 0) ensures(result > 0) {{ return n; }} }}
            {calls}"
        )
    };

    assert_errors(
        &source(
            "func through<S>(pos source: &S, pos n: i32) -> i32 with(S: Positive) requires(n > 0)
            {
                return source.at(n);
            }

            func viewed(pos source: &view Positive, pos n: i32) -> i32 requires(n > 0) { return source.at(n); }
            func both(pos value: &Value, pos other: &Other) -> i32 { return through(value, 1) + viewed(&other.*, 1); }",
        ),
        &[],
    );

    assert_errors(
        &source(
            "func through<S>(pos source: &S, pos n: i32) -> i32 with(S: Positive) { return source.at(n); }
            func viewed(pos source: &view Positive, pos n: i32) -> i32 { return source.at(n + 0); }",
        ),
        &[
            (DiagnosticKind::CheckingRequirementNotProven, "source.at(n)"),
            (DiagnosticKind::CheckingRequirementNotProven, "source.at(n + 0)"),
        ],
    );
}

#[test]
fn a_restated_member_can_not_add_a_requirement() {
    for requirement in ["", "requires(n > 0)", "requires(assert(n > 5))"] {
        assert_errors(
            &format!(
                "trait Source {{ func at(pos n: i32) -> i32 {requirement}; }}
                trait Limited = Source {{ func at(pos n: i32) -> i32 requires(n > 5); }}"
            ),
            &[(
                DiagnosticKind::CheckingIncompatibleTraitFulfillment,
                "func at(pos n: i32) -> i32 requires(n > 5);",
            )],
        );
    }
}

#[test]
fn a_member_without_the_inputs_of_the_trait_member_takes_on_none_of_its_requirements() {
    let source = |declarations: &str| {
        format!(
            "trait Source {{ func at(pos n: i32, pos k: i32) -> i32 requires(assert(n > k)); }}
            {declarations}"
        )
    };

    for member in [
        "func at(pos n: i32) -> i32",
        "static func at(pos n: i32, pos k: i32) -> i32",
        "func at(pos n: i32, pos k: bool) -> i32",
    ] {
        let arguments = if member.contains("bool") {
            "1, true"
        } else {
            "1"
        };

        let restated = format!("{member};");

        assert_eq!(
            source_errors(&format!(
                "module app;\n{}",
                source(&format!(
                    "trait Restated = Source {{ {restated} }}
                    func through<S>(pos source: &S) with(S: Restated) {{ _ = source.at({arguments}); }}"
                ))
            ))[0],
            (DiagnosticKind::CheckingIncompatibleTraitFulfillment, restated)
        );

        let fulfilled = format!("{member} {{ return 1; }}");

        assert_eq!(
            source_errors(&format!(
                "module app;\n{}",
                source(&format!(
                    "struct Value {{}}
                    impl Value(Source) {{ {fulfilled} }}
                    func direct(pos value: &Value) {{ _ = value.at({arguments}); }}"
                ))
            ))[0],
            (DiagnosticKind::CheckingIncompatibleTraitFulfillment, fulfilled)
        );
    }
}

#[test]
fn a_type_that_asserts_more_than_a_refinement_does_not_meet_it() {
    assert_errors(
        "trait Source { func at(pos n: i32) -> i32; }
        trait Positive = Source { func at(pos n: i32) -> i32 ensures(result > 0); }
        struct Value {}
        impl Value(Source) { func at(pos n: i32) -> i32 requires(assert(n > 0)) ensures(result > 0) { return n; } }
        func positive<S>(pos source: &S) with(S: Positive) {}
        func value(pos source: &Value) { positive(source); }",
        &[(DiagnosticKind::CheckingNoApplicableCandidate, "positive(source)")],
    );
}

#[test]
fn a_call_follows_every_refinement_that_a_constraint_states() {
    let source = |body: &str| {
        format!(
            "trait Source {{ const func at(pos n: i32) -> i32; }}
            trait Positive = Source {{ const func at(pos n: i32) -> i32 requires(assert(n > 0)) ensures(result > 0); }}
            trait Small = Source {{ const func at(pos n: i32) -> i32 requires(assert(n < 5)) ensures(result < 100); }}
            func between(pos n: i32) -> i32 requires(n > 0, n < 100) {{ return n; }}
            {body}"
        )
    };

    assert_errors(
        &source(
            "func both<S>(pos source: &S, pos n: i32) -> i32 with(S: Positive, S: Small)
            {
                return between(source.at(n));
            }",
        ),
        &[],
    );

    // A body that also runs at compile time checks nothing, so it has to prove what each refinement asserts.
    assert_errors(
        &source(
            "const func proven<S>(pos source: &S, pos n: i32) -> i32 with(S: Positive, S: Small) requires(n > 0, n < 5)
            {
                return source.at(n);
            }",
        ),
        &[],
    );

    assert_errors(
        &source(
            "const func both<S>(pos source: &S, pos n: i32) -> i32 with(S: Positive, S: Small)
            {
                return source.at(n);
            }",
        ),
        &[
            (DiagnosticKind::CheckingRequirementNotProven, "source.at(n)"),
            (DiagnosticKind::CheckingRequirementNotProven, "source.at(n)"),
        ],
    );
}

#[test]
fn a_caller_does_not_rely_on_a_guarded_refinement_whose_condition_the_call_leaves_unchecked() {
    let source = |requirement: &str| {
        format!(
            "trait Source {{ func at(pos n: i32) -> i32; }}
            trait Positive = Source {{ func at(pos n: i32) -> i32 {requirement} ensures(result > 0); }}
            func through<S>(pos source: &S, pos n: i32) -> i32 with(S: Source)
                when(S: Positive) {{ ensures(result > 0) }} {{ return source.at(n); }}"
        )
    };

    assert_errors(&source(""), &[]);

    assert_errors(
        &source("requires(assert(n > 0))"),
        &[(DiagnosticKind::CheckingPostconditionNotProven, "result > 0")],
    );
}

#[test]
fn the_check_of_a_condition_stores_no_borrow_in_a_boxed_view() {
    assert_errors(
        "trait Source {}
        struct Value {}
        impl Value(Source) {}
        struct Holder { size: i32; source: box view Source; }
        func take(pos holder: &Holder, pos n: i32) -> i32 requires(assert(holder.size > n)) { return n; }

        func run(pos n: i32) -> i32
        {
            let holder: Holder = { size = 4, source = box(Value {}) };

            return take(&holder, n);
        }",
        &[],
    );
}
