use bray_diagnostics::{DiagnosticKind, DiagnosticRelatedLocationKind, SeverityKind};

use crate::test_support::compilation;

const DECLARATIONS: &str = "trusted module app;
    struct Crate requires(self.used <= 10) { mut used: usize = 0; mut weight: usize = 0; mut items: [usize; 4] = [0; 4]; }
    struct Truck { mut front: Crate; mut back: Crate; }
    struct Marker {}
    trusted predicate live(owner: &Marker);
    struct Owner requires(trusted live(owner = &self.marker)) { mut marker: Marker; mut count: usize = 0; }
    trusted func reopen(pos marker: &Marker) ensures(trusted live(owner = marker)) executes(total) {}
    struct Window requires(main_thread_execution()) { mut id: u32 = 0; }
    func look_out(pos window: &Window) executes(total) {}
    struct Pair requires(trusted live(owner = &self.first) && trusted live(owner = &self.second)) {
        mut first: Marker;
        mut second: Marker;
    }
    trusted func shut(pos marker: &Marker) ensures(!trusted live(owner = marker)) executes(total) {}
    func look_at_pair(pos pair: &Pair) executes(total) {}
    trusted func open() -> Marker ensures(trusted live(owner = &result)) executes(total) { return {}; }
    trusted func close(pos owner: &Owner) ensures(!trusted live(owner = &owner.marker)) executes(total) {}
    func look(pos crate: &Crate) executes(total) {}
    func look_at(pos owner: &Owner) executes(total) {}
    func count() -> usize { return 1; }
    func total() -> usize executes(total) { return 1; }
";

const USE: DiagnosticRelatedLocationKind = DiagnosticRelatedLocationKind::TypeRequirementUse;
const FAILURE: DiagnosticRelatedLocationKind = DiagnosticRelatedLocationKind::TypeRequirementFailure;

/// Checks that a function gives one error for each of these: the source of the change that broke a type requirement, and
/// the source of the place where the value has to meet it again.
fn assert_locations(function: &str, kind: DiagnosticKind, expected: &[(&str, DiagnosticRelatedLocationKind, &str)]) {
    let source = format!("{DECLARATIONS}{function}");
    let compilation = compilation(&source);

    let text = |span| {
        compilation
            .text_span(span)
            .range()
            .slice_str(&source)
            .expect("an error lies in the source")
    };

    let found = compilation
        .check_diagnostics()
        .iter()
        .filter(|diagnostic| diagnostic.severity() == SeverityKind::Error)
        .map(|diagnostic| {
            let required_at = diagnostic
                .related_locations()
                .iter()
                .find(|related| [USE, FAILURE].contains(&related.kind()))
                .map(|related| (related.kind(), text(related.span())));

            let change = text(diagnostic.primary_span().expect("an error has a source"));

            (diagnostic.kind(), change, required_at)
        })
        .collect::<Vec<_>>();

    let expected = expected
        .iter()
        .map(|(change, place, required_at)| (kind, *change, Some((*place, *required_at))))
        .collect::<Vec<_>>();

    assert_eq!(found, expected, "{function}");
}

#[test]
fn an_error_points_at_the_change_and_at_the_next_use_of_the_value() {
    let cases = [
        // The call after the change doesn't use the value.
        (
            "func f() { let mut crate: Crate = {}; crate.used = 99; _ = count(); }",
            ("crate.used = 99", USE, "}"),
        ),
        (
            "func f() { let mut crate: Crate = {}; crate.used = 99; _ = total(); look(&crate); look(&crate); }",
            ("crate.used = 99", USE, "&crate"),
        ),
        // The requirement doesn't depend on the weight.
        (
            "func f() { let mut crate: Crate = {}; crate.used = 99; crate.weight = 5; look(&crate); }",
            ("crate.used = 99", USE, "&crate"),
        ),
        (
            "func f() { let mut crate: Crate = {}; crate.used = 99; crate.used = 98; look(&crate); }",
            ("crate.used = 98", USE, "&crate"),
        ),
        (
            "func f(pos crate: &mut Crate) { crate.used = 99; crate.weight = 5; look(&crate.*); }",
            ("crate.used = 99", USE, "&crate.*"),
        ),
        (
            "func f(pos flag: bool) { let mut crate: Crate = {}; if flag { crate.used = 99; } look(&crate); }",
            ("crate.used = 99", USE, "&crate"),
        ),
        (
            "func f() -> Crate { let mut crate: Crate = {}; crate.used = 99; return crate; }",
            ("crate.used = 99", USE, "return crate"),
        ),
        (
            "func f(pos mut truck: Truck) { truck.back.used = 99; look(&truck.front); look(&truck.back); }",
            ("truck.back.used = 99", USE, "&truck.back"),
        ),
        (
            "func f(pos crate: &mut Crate) { crate.used = 99; _ = total(); }",
            ("crate.used = 99", USE, "}"),
        ),
        // A repair on one path doesn't break anything.
        (
            "func f(pos flag: bool) { let mut crate: Crate = {}; crate.used = 99; if flag { crate.used = 5; } look(&crate); }",
            ("crate.used = 99", USE, "&crate"),
        ),
        (
            "func f(pos used: usize) {
                let mut crate: Crate = {};
                crate.used = 99;
                if used <= 10 { crate.used = used; }
                look(&crate);
            }",
            ("crate.used = 99", USE, "&crate"),
        ),
        (
            "func f(pos used: usize, pos flag: bool) {
                let mut crate: Crate = {};
                if flag { crate.used = 99; } else { crate.used = used; if used > 10 { crate.used = 10; } }
                look(&crate);
            }",
            ("crate.used = 99", USE, "&crate"),
        ),
    ];

    for (function, expected) in cases {
        assert_locations(function, DiagnosticKind::CheckingRequirementNotProven, &[expected]);
    }
}

#[test]
fn a_change_is_found_before_any_number_of_changes_to_other_parts() {
    let branches = "if flag { crate.weight = crate.weight / 2; } ".repeat(40);

    for between in [
        "let mut i: usize = 0; while i < 3 { crate.weight = i; i = i + 1; }",
        "let mut i: usize = 0; while i < 3 { crate.weight = crate.weight / 2; i = i + 1; }",
        "let mut i: usize = 0; while i < 3 { crate.items[i] = i; i = i + 1; }",
        "let mut i: usize = 0; while i < 3 { if flag { crate.items[0] = i; } else { crate.weight = i; } i = i + 1; }",
        branches.as_str(),
    ] {
        assert_locations(
            &format!(
                "func f(pos flag: bool) {{ let mut crate: Crate = {{}}; crate.used = 99; {between} look(&crate); }}"
            ),
            DiagnosticKind::CheckingRequirementNotProven,
            &[("crate.used = 99", USE, "&crate")],
        );
    }
}

#[test]
fn an_error_points_at_a_failure_that_leaves_a_borrowed_value_broken() {
    assert_locations(
        "func f(pos crate: &mut Crate) { crate.used = 99; _ = count(); crate.used = 1; }",
        DiagnosticKind::CheckingRequirementNotProven,
        &[("crate.used = 99", FAILURE, "count()")],
    );
}

#[test]
fn each_change_that_breaks_a_requirement_gives_one_error() {
    assert_locations(
        "func f() {
            let mut first: Crate = {};
            let mut second: Crate = {};
            first.used = 99;
            second.used = 99;
            look(&first);
            look(&second);
            look(&first);
        }",
        DiagnosticKind::CheckingRequirementNotProven,
        &[
            ("first.used = 99", USE, "&first"),
            ("second.used = 99", USE, "&second"),
        ],
    );
}

#[test]
fn a_requirement_that_reads_nothing_of_a_value_is_missing_where_the_value_is_made() {
    assert_locations(
        "func f() { let window: Window = { id = 1 }; _ = total(); look_out(&window); look_out(&window); }",
        DiagnosticKind::CheckingRequirementNotProven,
        &[("{ id = 1 }", USE, "&window")],
    );
}

#[test]
fn an_error_about_trusted_evidence_points_at_the_call_that_ended_it() {
    for function in [
        "func f(pos owner: Owner) { close(&owner); _ = total(); look_at(&owner); }",
        // The requirement doesn't depend on the count.
        "func f(pos mut owner: Owner) { close(&owner); owner.count = 1; look_at(&owner); }",
        // A repair on one path doesn't break anything.
        "func f(pos mut owner: Owner, pos flag: bool) {
            close(&owner);
            if flag { owner.marker = open(); }
            look_at(&owner);
        }",
    ] {
        assert_locations(
            function,
            DiagnosticKind::CheckingTrustedObligationNotProven,
            &[("close(&owner)", USE, "&owner")],
        );
    }

    for function in [
        "func f(pos mut owner: Owner) { owner.marker = {}; owner.count = 1; look_at(&owner); }",
        "func f(pos mut owner: Owner, pos flag: bool) {
            owner.marker = {};
            if flag { owner.marker = open(); }
            look_at(&owner);
        }",
        // The end of the evidence before the change is repaired.
        "func f(pos mut owner: Owner, pos flag: bool) {
            close(&owner);
            if flag { reopen(&owner.marker); } else { owner.marker = {}; }
            look_at(&owner);
        }",
        "func f(pos mut owner: Owner, pos flag: bool) {
            if flag { owner.marker = {}; } else { close(&owner); reopen(&owner.marker); }
            look_at(&owner);
        }",
    ] {
        assert_locations(
            function,
            DiagnosticKind::CheckingTrustedObligationNotProven,
            &[("owner.marker = {}", USE, "&owner")],
        );
    }

    // Evidence for one part of the requirement ends and comes back.
    for function in [
        "func f(pos mut pair: Pair) { shut(&pair.first); reopen(&pair.first); pair.second = {}; look_at_pair(&pair); }",
        "func f(pos mut pair: Pair) { pair.second = {}; shut(&pair.first); reopen(&pair.first); look_at_pair(&pair); }",
    ] {
        assert_locations(
            function,
            DiagnosticKind::CheckingTrustedObligationNotProven,
            &[("pair.second = {}", USE, "&pair")],
        );
    }
}

#[test]
fn an_error_about_a_call_names_the_call_that_denied_its_requirement() {
    let cases = [
        (
            "trusted func f(pos marker: &Marker) requires(trusted live(owner = marker)) {
                shut(marker);
                trusted needs_live(marker);
            }",
            "shut(marker)",
        ),
        // A comparison with a result can say that the condition doesn't hold.
        (
            "trusted func f(pos marker: &Marker) {
                if is_live(marker) { return; }
                reopen(marker);
                trusted needs_ended(marker);
            }",
            "reopen(marker)",
        ),
    ];

    for (function, end) in cases {
        let source = format!(
            "{DECLARATIONS}
            trusted func is_live(pos marker: &Marker) -> bool
                ensures(result == trusted live(owner = marker)) executes(total) {{ return true; }}
            trusted func needs_live(pos marker: &Marker) requires(trusted live(owner = marker)) executes(total) {{}}
            trusted func needs_ended(pos marker: &Marker) requires(!trusted live(owner = marker)) executes(total) {{}}
            {function}"
        );

        let compilation = compilation(&source);

        let text = |span| {
            compilation
                .text_span(span)
                .range()
                .slice_str(&source)
                .expect("an error lies in the source")
        };

        let [diagnostic] = compilation.check_diagnostics().iter().collect::<Vec<_>>()[..] else {
            panic!("one call has one error: {:?}", compilation.check_diagnostics());
        };

        let ends = diagnostic
            .related_locations()
            .iter()
            .filter(|related| related.kind() == DiagnosticRelatedLocationKind::TrustedEvidenceEnd)
            .map(|related| text(related.span()))
            .collect::<Vec<_>>();

        assert_eq!(
            diagnostic.kind(),
            DiagnosticKind::CheckingTrustedObligationNotProven,
            "{function}"
        );

        assert_eq!(ends, [end], "{function}");
    }
}

#[test]
fn a_change_to_an_element_gives_one_error_in_and_outside_of_loops() {
    let cases = [
        ("close(&owners[i]); look_at(&owners[i]);", "look_at(&owners[i])"),
        ("close(&owners[1]); owners[1].count = 1; look_at(&owners[1]);", "&owners[1]"),
        (
            "if flag { close(&owners[i]); } owners[i].count = 1; look_at(&owners[i]);",
            "&owners[i]",
        ),
        // Each round is about another element, and the call only happens in some rounds.
        (
            "let mut j: usize = 0;
            while j < 4 { if flag { close(&owners[j]); } owners[j].count = 1; look_at(&owners[j]); j = j + 1; }",
            "&owners[j]",
        ),
        (
            "let mut j: usize = 0; while j < 4 { if flag { close(&owners[j]); } look_at(&owners[j]); j = j + 1; }",
            "}",
        ),
    ];

    for (body, required_at) in cases {
        let start = body.find("close").expect("each body closes an element");
        let end = body[start..].find(';').expect("the call is a statement") + start;

        assert_locations(
            &format!("func f(pos owners: &mut [Owner; 4], pos flag: bool, i: usize) requires(i < 4) {{ {body} }}"),
            DiagnosticKind::CheckingTrustedObligationNotProven,
            &[(&body[start..end], USE, required_at)],
        );
    }
}
