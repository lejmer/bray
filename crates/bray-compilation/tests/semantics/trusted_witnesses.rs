use bray_diagnostics::DiagnosticKind;

use crate::support::fixtures::source_errors;

const HEADER: &str = r#"
trusted module app;

struct Marker {}

@copy
struct Stamp
{
    id: u32;
}

struct Guard
{
    marker: Marker;
    other: Marker;
}

struct Stamped
{
    stamp: Stamp;
}

struct Outer
{
    guard: Guard;
    tag: u32;
}

trusted predicate held(marker: &Marker);
trusted predicate used(marker: &Marker);
trusted predicate opened(id: u32);
trusted predicate stamped(stamp: &Stamp);

trusted func acquire() -> Guard
    ensures(trusted held(&result.marker))
    executes(pure, total)
{
    return { marker = Marker {}, other = Marker {} };
}

trusted func stamp() -> Stamped
    ensures(trusted stamped(&result.stamp))
    executes(pure, total)
{
    return { stamp = { id = 1 } };
}

trusted func outer() -> Outer
    ensures(trusted held(&result.guard.marker))
    executes(pure, total)
{
    return { guard = { marker = Marker {}, other = Marker {} }, tag = 1 };
}

func observe(pos marker: &Marker) requires(trusted held(marker)) {}

func observe_not(pos marker: &Marker) requires(!trusted held(marker)) {}

trusted func mark(pos marker: &Marker) ensures(trusted held(marker)) executes(pure, total) {}

trusted func unmark(pos marker: &Marker) ensures(!trusted held(marker)) executes(pure, total) {}

func eat(pos marker: Marker) {}

trusted func release(pos marker: &Marker) -> bool
    ensures(!result || !trusted held(marker))
    executes(pure, total)
{
    return true;
}

trusted func is_held(pos marker: &Marker) -> bool ensures(result == trusted held(marker)) executes(pure, total)
{
    return true;
}

trusted func open(pos id: u32) ensures(trusted opened(id)) executes(pure, total) {}

trusted func close(pos id: u32) ensures(!trusted opened(id)) executes(pure, total) {}

func read(pos id: u32) requires(trusted opened(id)) {}

func change(pos marker: &mut Marker) {}
"#;

fn errors(body: &str) -> Vec<(DiagnosticKind, String)> {
    source_errors(&format!("{HEADER}{body}"))
}

/// Asserts that each body separates a guarantee from its value, and reports the source that does it.
fn assert_transferred(bodies: &[(&str, &str)]) {
    for (body, source) in bodies {
        assert_eq!(
            errors(body),
            [(DiagnosticKind::CheckingTrustedWitnessTransferNotProven, (*source).to_owned())],
            "{body}"
        );
    }
}

fn assert_accepted(bodies: &[&str]) {
    for body in bodies {
        assert_eq!(errors(body), [], "{body}");
    }
}

fn assert_not_established(bodies: &[(&str, &str)]) {
    for (body, call) in bodies {
        assert_eq!(
            errors(body),
            [(DiagnosticKind::CheckingTrustedObligationNotProven, (*call).to_owned())],
            "{body}"
        );
    }
}

#[test]
fn a_part_that_a_guarantee_speaks_of_stays_in_its_value() {
    assert_transferred(&[
        ("func f() { let guard = acquire(); let marker = guard.marker; }", "marker"),
        ("func f() { let guard = acquire(); eat(guard.marker); }", "eat(guard.marker)"),
        (
            "func f(pos c: bool) { let guard = acquire(); if c { eat(guard.marker); } }",
            "eat(guard.marker)",
        ),
        ("func f() { let whole = outer(); let marker = whole.guard.marker; }", "marker"),
        (
            "func f() { let guard = acquire(); let pair = (guard.marker, 1); }",
            "(guard.marker, 1)",
        ),
        (
            "func f(pos guard: Guard) requires(trusted held(&guard.marker)) { eat(guard.marker); }",
            "eat(guard.marker)",
        ),
    ]);

    assert_accepted(&[
        "func f() { let guard = acquire(); let other = guard.other; }",
        "func f() { let whole = outer(); let guard = whole.guard; trusted observe(&guard.marker); }",
        "func f() -> Guard { let guard = acquire(); return guard; }",
    ]);
}

#[test]
fn the_result_of_a_block_or_a_body_leaves_its_value_too() {
    assert_transferred(&[
        (
            "func f() -> Marker { let guard = acquire(); return guard.marker; }",
            "return guard.marker",
        ),
        (
            "func f() { let marker = { let guard = acquire(); yield guard.marker; }; }",
            "yield guard.marker",
        ),
        (
            "func f() -> Stamp { let whole = stamp(); return whole.stamp; }",
            "return whole.stamp",
        ),
        (
            "func f() { let copy = { let whole = stamp(); yield whole.stamp; }; }",
            "yield whole.stamp",
        ),
    ]);

    assert_accepted(&[
        "func f() { let other = { let guard = acquire(); yield guard.other; }; }",
        "func f() { let guard = { let guard = acquire(); yield guard; }; trusted observe(&guard.marker); }",
    ]);
}

#[test]
fn a_negated_trusted_requirement_needs_negated_evidence() {
    assert_accepted(&[
        "func f(pos m: &Marker) requires(!trusted held(m)) { trusted observe_not(m); }",
        "func f(pos m: &Marker) { unmark(m); trusted observe_not(m); }",
        "func f(pos m: &Marker) requires(!(trusted held(m) || trusted used(m))) { trusted observe_not(m); }",
        "func f(pos m: &Marker) requires(!(!trusted held(m))) { trusted observe(m); }",
        "func f(pos m: &Marker) requires(!trusted held(m)) ensures(!trusted held(m)) {}",
    ]);

    assert_not_established(&[
        ("func f(pos m: &Marker) { trusted observe_not(m); }", "observe_not(m)"),
        (
            "func f(pos m: &Marker) requires(!trusted held(m)) { trusted observe(m); }",
            "observe(m)",
        ),
        (
            "func f(pos m: &Marker) requires(trusted held(m)) { trusted observe_not(m); }",
            "observe_not(m)",
        ),
        (
            "func f(pos m: &Marker, pos n: &Marker) requires(!trusted held(m)) { trusted observe_not(n); }",
            "observe_not(n)",
        ),
        (
            "func f() { let mut m = Marker {}; unmark(&m); change(&mut m); trusted observe_not(&m); }",
            "observe_not(&m)",
        ),
    ]);
}

#[test]
fn a_later_statement_ends_the_evidence_that_it_contradicts() {
    assert_accepted(&[
        "func f() { let m = Marker {}; mark(&m); trusted observe(&m); unmark(&m); trusted observe_not(&m); }",
        "func f() { let m = Marker {}; unmark(&m); mark(&m); trusted observe(&m); }",
        "func f() { let m = Marker {}; if is_held(&m) { trusted observe(&m); } else { trusted observe_not(&m); } }",
        "func f() { let m = Marker {}; mark(&m); if release(&m) { trusted observe_not(&m); } }",
    ]);

    assert_not_established(&[
        (
            "func f() { let m = Marker {}; mark(&m); unmark(&m); trusted observe(&m); }",
            "observe(&m)",
        ),
        (
            "func f() { let m = Marker {}; unmark(&m); mark(&m); trusted observe_not(&m); }",
            "observe_not(&m)",
        ),
        (
            "func f(pos m: &Marker) requires(trusted held(m)) { unmark(m); trusted observe(m); }",
            "observe(m)",
        ),
        (
            "func f(pos c: bool) { let m = Marker {}; mark(&m); while c { unmark(&m); } trusted observe(&m); }",
            "observe(&m)",
        ),
        (
            "func f() { let m = Marker {}; mark(&m); if release(&m) { trusted observe(&m); } }",
            "observe(&m)",
        ),
        ("func f() { open(1); close(1); trusted read(1); }", "read(1)"),
    ]);
}

#[test]
fn a_later_statement_keeps_evidence_about_other_values() {
    assert_accepted(&[
        "func f() { let m = Marker {}; let n = Marker {}; mark(&m); mark(&n); unmark(&n); trusted observe(&m); }",
        "func f() { let guard = acquire(); unmark(&guard.other); trusted observe(&guard.marker); }",
        "func f() { open(1); close(2); trusted read(1); }",
    ]);

    // Two references, and two numbers that nothing compares, may be the same.
    assert_not_established(&[
        (
            "func f(pos m: &Marker, pos n: &Marker) requires(trusted held(m)) {
                let o: (&Marker)? = m;
                let p: (&Marker)? = n;
                match p { case ?q { unmark(q); } case none {} }
                match o { case ?q { trusted observe(q); } case none {} }
            }",
            "observe(q)",
        ),
        (
            "func f(pos m: &Marker, pos n: &Marker) requires(trusted held(m)) { unmark(n); trusted observe(m); }",
            "observe(m)",
        ),
        (
            "func f(pos a: u32, pos b: u32) { open(a); close(b); trusted read(a); }",
            "read(a)",
        ),
    ]);
}

#[test]
fn a_copy_of_a_borrow_copies_nothing_that_it_reaches() {
    assert_accepted(&[
        "func f(pos m: &Marker) -> (&Marker)? requires(trusted held(m)) { let n: (&Marker)? = m; return n; }",
        "func f(pos m: &Marker) requires(trusted held(m)) { let n: (&Marker)? = m; let o = n; let p = { yield n; }; }",
        "func f() { let m = Marker {}; mark(&m); let n: (&Marker)? = &m; let o = n; let p = { yield n; }; }",
        "func f() { let guard = acquire(); let n: (&Guard)? = &guard; let o = n; let p = { yield n; }; }",
        "func f(pos s: &Stamp) -> &Stamp requires(trusted stamped(s)) { let t = { yield s; }; return t; }",
    ]);

    assert_transferred(&[
        ("func f() { let m = stamp(); let s = m.stamp; }", "s"),
        (
            "func f(pos s: &Stamp) -> Stamp requires(trusted stamped(s)) { return s.*; }",
            "return s.*",
        ),
        (
            "func f(pos s: &Stamp) requires(trusted stamped(s)) { let t = { yield s.*; }; }",
            "yield s.*",
        ),
    ]);
}

#[test]
fn a_trusted_function_can_return_a_new_value_that_needs_a_guarantee_and_has_a_finalizer() {
    let program = |requirement: &str, is_trusted: bool, ensures: &str, body: &str| {
        let trusted = if is_trusted {
            "trusted "
        } else {
            ""
        };

        format!(
            "
            trusted module app;

            struct Handle
                requires({requirement})
            {{
                raw: u64;

                trusted predicate owned(value: &Handle);

                finalize() -> Result<unit, i32>
                {{
                    return Ok(unit);
                }}
            }}

            {trusted}func adopt(raw: u64) -> Handle
                {ensures}
            {{
                {body}
            }}
            "
        )
    };

    let owned = "trusted Handle.owned(value = &self)";
    let promise = "ensures(trusted Handle.owned(value = &result))";
    let direct = "return { raw = raw };";
    let chosen = "if raw == 0 { return { raw = 1 }; } return { raw = raw };";

    let named = "let handle: Handle = { raw = raw }; return handle;";

    for requirement in [owned, &format!("self.raw == 0 || {owned}")] {
        for body in [direct, chosen, named] {
            let source = program(requirement, true, promise, body);

            assert_eq!(source_errors(&source), [], "{requirement}: {body}");

            assert_eq!(
                source_errors(&source.replace("trusted func", "trusted async func")),
                [],
                "async {requirement}: {body}"
            );
        }

        for (is_trusted, ensures) in [(true, ""), (false, ""), (false, promise)] {
            let source = program(requirement, is_trusted, ensures, direct);

            assert_ne!(source_errors(&source), [], "{source}");
        }
    }

    // The value ends in the function, so what the function promises about its result says nothing about it.
    let kept = "let handle: Handle = { raw = raw }; panic(\"\");";

    assert_eq!(
        source_errors(&program(owned, true, promise, kept)),
        [(DiagnosticKind::CheckingTrustedObligationNotProven, "{ raw = raw }".to_owned())]
    );
}
