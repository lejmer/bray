//! A consuming method copies a copyable receiver and moves every other one.

use bray_diagnostics::DiagnosticKind;

use crate::support::fixtures::source_errors;

const DECLARATIONS: &str = r"
    module app;

    @parts(Copyable)
    struct Point
    {
        mut x: i32;

        consume func taken() -> i32 { return self.x; }

        consume mut func moved() -> Point { self.x = 0; return self; }

        func twice() -> i32 { return self.taken() ^ self.taken(); }
    }

    struct Ticket
    {
        mut number: i32;

        consume func taken() -> i32 { return self.number; }

        consume mut func renumbered() -> Ticket { self.number = 0; return self; }
    }

    struct Pair
    {
        point: Point;
        ticket: Ticket;
    }

    trait Taken { consume func value() -> i32; }

    impl Point(Taken) { consume func value() -> i32 { return self.x; } }
    impl Ticket(Taken) { consume func value() -> i32 { return self.number; } }
";

fn kinds(function: &str) -> Vec<DiagnosticKind> {
    source_errors(&format!("{DECLARATIONS}\n{function}"))
        .into_iter()
        .map(|(kind, _)| kind)
        .collect()
}

#[test]
fn a_consuming_method_copies_a_copyable_receiver() {
    for function in [
        "func run(pos point: Point) -> i32 { let first = point.taken(); return first ^ point.taken() ^ point.x; }",
        "func run(pos point: Point) -> Point { _ = point.moved(); return point; }",
        "func run(pos point: &Point) -> i32 { return point.taken() ^ point.moved().x; }",
        "func run(pos point: & &Point) -> i32 { return point.taken() ^ point.taken(); }",
        "func run(pos point: &mut Point) -> i32 { _ = point.moved(); return point.taken(); }",
        "func run(pos point: & box Point) -> i32 { return point.taken() ^ point.taken(); }",
        "func run(pos point: box Point) -> i32 { return point.taken() ^ point.taken(); }",
        "func run(pos pair: &Pair) -> i32 { return pair.point.taken() ^ pair.point.taken(); }",
        "func run(pos points: &[Point; 2]) -> i32 { return points[0].taken() ^ points[0].taken(); }",
        "func run<T>(pos value: &T) -> i32 with(T: Taken, T: Copyable) { return value.value() ^ value.value(); }",
        "func run<T>(pos value: T) -> i32 with(T: Taken, T: Copyable) { return value.value() ^ value.value(); }",
    ] {
        assert_eq!(kinds(function), [], "{function}");
    }
}

#[test]
fn a_consuming_method_moves_every_other_receiver() {
    use DiagnosticKind::{CheckingNoApplicableCandidate, CheckingUseOfMovedStorage};

    for (function, expected) in [
        (
            "func run(pos ticket: Ticket) -> i32 { let first = ticket.taken(); return first ^ ticket.taken(); }",
            CheckingUseOfMovedStorage,
        ),
        (
            "func run<T>(pos value: T) -> i32 with(T: Taken) { let first = value.value(); return first ^ value.value(); }",
            CheckingUseOfMovedStorage,
        ),
        (
            "func run(pos ticket: &Ticket) -> i32 { return ticket.taken(); }",
            CheckingNoApplicableCandidate,
        ),
        (
            "func run(pos ticket: &mut Ticket) -> Ticket { return ticket.renumbered(); }",
            CheckingNoApplicableCandidate,
        ),
        (
            "func run(pos ticket: & box Ticket) -> i32 { return ticket.taken(); }",
            CheckingNoApplicableCandidate,
        ),
        (
            "func run<T>(pos value: &T) -> i32 with(T: Taken) { return value.value(); }",
            CheckingNoApplicableCandidate,
        ),
    ] {
        assert_eq!(kinds(function), [expected], "{function}");
    }
}

#[test]
fn a_copied_receiver_must_still_hold_a_value() {
    assert_eq!(
        kinds("func run() -> i32 { let point: Point; return point.taken(); }"),
        [DiagnosticKind::CheckingUseOfUninitializedStorage]
    );

    assert_eq!(
        kinds("func run(mut point: Point) -> i32 { let changing = &mut point; let taken = point.taken(); changing.x = 1; return taken; }"),
        [DiagnosticKind::CheckingConflictingBorrow]
    );
}
