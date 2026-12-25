//! Borrows that lead outside the program.

use bray_diagnostics::{DiagnosticKind, DiagnosticNoteKind};
use bray_testing::assert_goal_state_diagnostic_kind;

use crate::support::fixtures::source_errors;
use crate::test_support::compilation;

const DECLARATIONS: &str = r#"
    trusted module app;

    struct Holder { mut item: &u32; }
    struct Deep { mut holder: &mut Holder; }

    @layout(c)
    struct Handle { mut holder: &mut Holder; }

    @link(name = "native") @symbol(name = "foreign") @abi(c)
    extern trusted func foreign() -> Handle uses(foreign_call);
    @link(name = "native")
    @symbol(name = "named")
    extern func named() -> &mut Holder borrows(external);
    @link(name = "native")
    @symbol(name = "fixed")
    extern func fixed() -> &u32;
    @link(name = "native")
    @symbol(name = "unborrowed")
    extern func unborrowed() -> &mut Holder;

    static NUMBER: u32 = 3;
"#;

const UNNAMED: Option<DiagnosticKind> = Some(DiagnosticKind::CheckingUnnamedExternalInResult);
const STORED_IN_INPUT: Option<DiagnosticKind> = Some(DiagnosticKind::CheckingStoredExternalBorrow);
const STORED_OUTSIDE: Option<DiagnosticKind> = Some(DiagnosticKind::CheckingInputBorrowStoredOutside);

/// Checks a program against the kind of its only error, or as valid without one. The native library is missing.
fn assert_checked(source: &str, error: Option<DiagnosticKind>) {
    let mut errors = source_errors(&format!("{DECLARATIONS}{source}"));

    errors.retain(|(kind, _)| *kind != DiagnosticKind::CheckingUnavailableNativeLinkInput);

    assert_eq!(
        errors.iter().map(|(kind, _)| *kind).collect::<Vec<_>>(),
        Vec::from_iter(error),
        "{source}: {errors:?}"
    );
}

#[test]
fn a_result_names_the_external_storage_that_can_change_through_it() {
    for (function, error) in [
        ("func pass() -> &mut Holder { return named(); }", UNNAMED),
        // A foreign declaration has the entry without a clause.
        (
            "trusted func pass() -> Handle uses(foreign_call) { return trusted foreign(); }",
            UNNAMED,
        ),
        (
            "trusted func pass() -> Handle borrows(external) uses(foreign_call) { return trusted foreign(); }",
            None,
        ),
        ("func pass() -> &mut Holder borrows() { return named(); }", UNNAMED),
        ("func pass() -> Deep { return { holder = named() }; }", UNNAMED),
        (
            "func pass(pos given: &mut Holder) -> &mut Holder borrows(given) { return named(); }",
            UNNAMED,
        ),
        (
            "struct Registry { id: usize; }
            impl Registry { func entry() -> &mut Holder { return named(); } }",
            UNNAMED,
        ),
        ("func pass() -> &mut Holder borrows(external) { return named(); }", None),
        ("func pass() -> Deep borrows(external) { return { holder = named() }; }", None),
        // Nothing can change through these results.
        ("func pass() -> &u32 { return fixed(); }", None),
        ("func pass() -> &u32 { return named().item; }", None),
        // A Bray declaration without the entry promises that code changes nothing outside the program through the result.
        ("func pass() -> &mut Holder { return unborrowed(); }", None),
    ] {
        assert_checked(function, error);
    }
}

#[test]
fn borrows_of_inputs_and_of_storage_outside_the_program_stay_apart() {
    for (function, error) in [
        ("func keep(pos item: &u32) { named().item = item; }", STORED_OUTSIDE),
        (
            "func keep(pos item: &u32) { let holder = named(); holder.item = item; }",
            STORED_OUTSIDE,
        ),
        (
            "func keep(pos given: &mut Holder) { named().item = given.item; }",
            STORED_OUTSIDE,
        ),
        ("func keep(pos given: Holder) { named().item = given.item; }", STORED_OUTSIDE),
        (
            "func keep() { let number: u32 = 5; named().item = &number; }",
            Some(DiagnosticKind::CheckingEscapingStorageDependency),
        ),
        ("func keep() { named().item = &NUMBER; }", None),
        ("func keep() { named().item = fixed(); }", None),
        ("func keep(pos deep: &mut Deep) { deep.holder = named(); }", STORED_IN_INPUT),
        (
            "func keep(pos deep: &mut Deep) { deep.* = { holder = named() }; }",
            STORED_IN_INPUT,
        ),
        ("func keep(pos holder: &mut Holder) { holder.item = named().item; }", None),
        (
            "func keep(pos holder: &mut Holder) { let mut own: Deep = { holder = holder }; own.holder = named(); }",
            None,
        ),
    ] {
        assert_checked(function, error);
    }
}

#[test]
fn a_new_value_without_the_entry_can_store_borrows_of_local_variables() {
    assert_checked(
        "struct Slot { mut holder: (&mut Holder)?; }
        impl Slot { mut func set(pos lent: Deep) { self.holder = lent.holder; } }
        func empty() -> Slot { return { holder = none }; }
        func run()
        {
            let number: u32 = 1;
            let mut holder: Holder = { item = &number };
            let mut slot = empty();

            slot.set({ holder = &mut holder });
        }",
        None,
    );
}

#[test]
fn a_trait_member_and_a_function_type_name_external_storage() {
    for (declarations, error) in [
        (
            "trait Source { func holder() -> &mut Holder; }
            struct Outside {}
            impl OutsideSource = Outside(Source) { func holder() -> &mut Holder { return named(); } }",
            UNNAMED,
        ),
        (
            "trait Source { func holder() -> &mut Holder borrows(external); }
            struct Outside {}
            impl OutsideSource = Outside(Source) { func holder() -> &mut Holder { return named(); } }",
            None,
        ),
        (
            "func pass() -> &mut Holder borrows(external) { return named(); }
            func run() { let code: func() -> &mut Holder borrows(external) = pass; }",
            None,
        ),
        (
            "func pass() -> &mut Holder borrows(external) { return named(); }
            func run() { let code: func() -> &mut Holder = pass; }",
            Some(DiagnosticKind::CheckingIncompatibleExpressionType),
        ),
    ] {
        assert_checked(declarations, error);
    }
}

#[test]
fn the_help_says_how_to_keep_the_borrow_valid() {
    for (function, kind, expected) in [
        (
            "func pass() -> &mut Holder { return named(); }",
            DiagnosticKind::CheckingUnnamedExternalInResult,
            DiagnosticNoteKind::NameExternalInBorrows,
        ),
        (
            "func keep(pos deep: &mut Deep) { deep.holder = named(); }",
            DiagnosticKind::CheckingStoredExternalBorrow,
            DiagnosticNoteKind::ReturnExternalBorrow,
        ),
        (
            "func keep(pos item: &u32) { named().item = item; }",
            DiagnosticKind::CheckingInputBorrowStoredOutside,
            DiagnosticNoteKind::StoreValueWithoutBorrows,
        ),
    ] {
        let application = compilation(&format!("{DECLARATIONS}{function}"));

        let diagnostics = application.check_diagnostics();

        assert_goal_state_diagnostic_kind(diagnostics, kind);

        let notes = diagnostics
            .iter()
            .filter(|diagnostic| diagnostic.kind() == kind)
            .flat_map(|diagnostic| diagnostic.notes())
            .map(|note| note.kind())
            .collect::<Vec<_>>();

        assert_eq!(notes, [expected], "{function}");
    }
}
