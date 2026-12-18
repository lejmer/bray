use crate::test_support::compilation;
use bray_diagnostics::{DiagnosticKind, DiagnosticNoteKind, SeverityKind};

/// Returns each error of a source, with the hints that it gives.
fn errors(body: &str) -> Vec<(DiagnosticKind, Vec<DiagnosticNoteKind>)> {
    let source = format!("module app;\nstruct Lease {{ mut value: u32; }}\n{body}\n");

    compilation(&source)
        .check_diagnostics()
        .iter()
        .filter(|diagnostic| diagnostic.severity() == SeverityKind::Error)
        .map(|diagnostic| (diagnostic.kind(), diagnostic.notes().iter().map(|note| note.kind()).collect()))
        .collect()
}

#[test]
fn assigning_a_binding_that_holds_a_borrow_replaces_the_borrow() {
    for body in [
        "func pick(pos mut selected: &Lease, pos other: &Lease) { selected = other; }",
        "func pick(pos mut selected: &mut Lease, pos other: &mut Lease) { selected = other; selected.value = 1; }",
        "func pick(pos first: &mut Lease, pos other: &mut Lease) { let mut selected = first; selected = other; }",
        "func write(pos lease: &mut Lease, pos other: Lease) { lease.* = other; }",
        "func write(pos lease: &mut Lease) { lease.value = 1; }",
    ] {
        assert_eq!(errors(body), [], "{body}");
    }
}

#[test]
fn a_binding_that_holds_a_borrow_changes_only_when_it_is_mutable() {
    let replaced = (
        DiagnosticKind::CheckingMissingMutationAuthority,
        vec![DiagnosticNoteKind::WriteThroughBorrow],
    );

    assert_eq!(
        errors("func pick(pos lease: &mut Lease, pos other: &mut Lease) { lease = other; }"),
        std::slice::from_ref(&replaced)
    );

    // A value of the borrowed type is a sign that the code meant to write through the borrow.
    assert_eq!(
        errors("func write(pos lease: &mut Lease, pos other: Lease) { lease = other; }"),
        [
            (DiagnosticKind::CheckingIncompatibleExpressionType, vec![]),
            replaced
        ]
    );
}
