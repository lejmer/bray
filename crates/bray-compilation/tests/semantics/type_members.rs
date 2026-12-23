//! Type members of inherent implementations in written types.

use bray_diagnostics::{DiagnosticArg, DiagnosticKind, SeverityKind};

use crate::test_support::compilation;

const TYPES: &str = "module app;
    trait Shown { func show(); }
    struct Hidden { id: u32; }
    struct BufferCursor<T> { value: T; next: usize; }
    struct Buffer<T> { value: T; }
    impl Buffer<T> { type Cursor = BufferCursor<T>; type Nested = Buffer<BufferCursor<T>>; type Whole = Self; type Wholes = [Self; 2]; }
    struct Grid<T, const N: usize> { value: T; }
    impl Grid<T, N> { type Row = [T; N]; }
    struct Bytes<T> { value: T; }
    impl Bytes<u8> { type Text = string; }
    struct Listed<T> { value: T; }
    impl Listed<T> with(T: Shown) { type Line = u32; type Whole = Self; const LIMIT: u32 = 8; func length() -> u32 { return 1; } static func limit() -> u32 { return 8; } construct made(pos value: T) -> Self { return { value = value }; } }
    struct Plain {}
    impl Plain { type Id = u32; func count() -> u32 { return 1; } }";

/// Returns the kind of each error in a module with [`TYPES`] and `declarations`, with its arguments.
fn errors(declarations: &str) -> Vec<(DiagnosticKind, Vec<DiagnosticArg>)> {
    compilation(&format!("{TYPES}\n{declarations}"))
        .check_diagnostics()
        .iter()
        .filter(|diagnostic| diagnostic.severity() == SeverityKind::Error)
        .map(|diagnostic| (diagnostic.kind(), diagnostic.args().to_vec()))
        .collect()
}

fn error_kinds(declarations: &str) -> Vec<DiagnosticKind> {
    errors(declarations).into_iter().map(|(kind, _)| kind).collect()
}

#[test]
fn a_type_member_is_its_declared_type_for_the_written_arguments() {
    for declarations in [
        "func f(pos cursor: Buffer<u8>.Cursor) -> BufferCursor<u8> { return cursor; }",
        "func f<T>(pos cursor: Buffer<T>.Cursor) -> BufferCursor<T> { return cursor; }",
        "func f(pos cursor: &Buffer<u8>.Cursor?) -> &BufferCursor<u8>? { return cursor; }",
        "func f(pos cursor: Buffer<u8>.Nested.Cursor) -> BufferCursor<BufferCursor<u8>> { return cursor; }",
        "func f(pos whole: Buffer<u8>.Whole) -> Buffer<u8> { return whole; }",
        "func f(pos wholes: Buffer<u8>.Wholes) -> [Buffer<u8>; 2] { return wholes; }",
        "func f(pos row: Grid<u8, 4>.Row) -> [u8; 4] { return row; }",
        "func f<const N: usize>(pos row: Grid<u8, N>.Row) -> [u8; N] { return row; }",
        "func f(pos text: Bytes<u8>.Text) -> string { return text; }",
        "func f(pos id: Plain.Id) -> u32 { return id; }",
        "func f() -> u32 { let id: Plain.Id = 1; return id; }",
        "struct Reader { cursor: Buffer<u8>.Cursor; } func f(pos reader: Reader) -> BufferCursor<u8> { return reader.cursor; }",
    ] {
        assert_eq!(errors(declarations), [], "{declarations}");
    }
}

#[test]
fn a_type_member_can_be_reached_through_self() {
    let declarations = "struct Tree<T> { value: T; }
        impl Tree<T> { type Item = T; func take(pos item: Self.Item) -> T { return item; } }";

    assert_eq!(errors(declarations), []);
}

#[test]
fn self_in_a_member_is_the_type_that_names_it() {
    let declarations = "struct Pair<T> { value: T; }
        impl Pair<T> { type Whole = Self; const NONE: Self? = none; }
        func f() -> Pair<u8> { return Pair<u8>.Whole { value = 1 }; }
        func g() -> Pair<u8>? { return Pair<u8>.NONE; }";

    assert_eq!(errors(declarations), []);
}

#[test]
fn a_type_without_the_member_is_reported() {
    let unresolved = DiagnosticKind::BindingUnresolvedName;

    for (declarations, kind) in [
        ("func f(pos cursor: Buffer<u8>.Missing) {}", unresolved),
        ("func f(pos cursor: (&Buffer<u8>).Cursor) {}", unresolved),
        ("func f<T>(pos cursor: T?.Cursor) {}", unresolved),
        ("func f(pos count: Self.Id) {}", DiagnosticKind::BindingSelfOutsideType),
        ("func f(pos count: Plain.count) {}", DiagnosticKind::BindingWrongNameKind),
        (
            "func f(pos cursor: Buffer.Cursor) {}",
            DiagnosticKind::BindingGenericArgumentCountMismatch,
        ),
        (
            "impl Hidden { type Loop = Buffer<Hidden.Loop>.Cursor; }",
            DiagnosticKind::BindingCyclicTypeDefinition,
        ),
        // The members of a type depend on what each implementation is for.
        ("impl Plain.Id { func shown() {} }", DiagnosticKind::BindingCyclicTypeDefinition),
    ] {
        assert_eq!(error_kinds(declarations), [kind], "{declarations}");
    }
}

#[test]
fn a_type_member_needs_an_implementation_that_applies_to_the_type() {
    for declarations in [
        "func f(pos text: Bytes<u32>.Text) {}",
        "func f(pos line: Listed<Hidden>.Line) {}",
        "func f(pos lines: [Listed<Hidden>.Line; 2]) {}",
        "func f() { let line: Listed<Hidden>.Line = 1; }",
        "struct Page { line: Listed<Hidden>.Line; }",
    ] {
        assert_eq!(
            error_kinds(declarations),
            [DiagnosticKind::CheckingInapplicableMember],
            "{declarations}"
        );

        bray_testing::assert_goal_state_diagnostic_kind(
            compilation(&format!("{TYPES}\n{declarations}")).check_diagnostics(),
            DiagnosticKind::CheckingInapplicableMember,
        );
    }

    let shown = "impl HiddenShown = Hidden(Shown) { func show() {} }";

    assert_eq!(errors(&format!("{shown} func f(pos line: Listed<Hidden>.Line) {{}}")), []);
}

#[test]
fn a_member_needs_an_implementation_that_applies_where_it_is_used() {
    let shown = "impl HiddenShown = Hidden(Shown) { func show() {} }";

    for used in [
        "func f(pos listed: Listed<Hidden>) -> u32 { return listed.length(); }",
        "func f() -> u32 { return Listed<Hidden>.limit(); }",
        "func f() -> u32 { return Listed<Hidden>.LIMIT; }",
        "func f(pos value: Hidden) -> Listed<Hidden> { return Listed<Hidden>.made(value); }",
        "func f() -> Listed<Hidden>.Whole { return Listed<Hidden>.Whole { value = Hidden { id = 1 } }; }",
    ] {
        assert!(
            error_kinds(used).contains(&DiagnosticKind::CheckingInapplicableMember),
            "{used}"
        );

        assert_eq!(errors(&format!("{shown} {used}")), [], "{used}");
    }

    for constraint in ["", " with(T: Shown)"] {
        for used in [
            "func f<T>(pos listed: &Listed<T>) -> u32{with} { return listed.length(); }",
            "func f<T>(pos line: Listed<T>.Line){with} {}",
            "func f<T>(){with} { let line: Listed<T>.Line = 1; }",
            "struct Page<T>{with} { line: Listed<T>.Line; }",
        ] {
            let used = used.replace("{with}", constraint);

            let reported = error_kinds(&used).contains(&DiagnosticKind::CheckingInapplicableMember);

            assert_eq!(reported, constraint.is_empty(), "{used}");
        }
    }
}

#[test]
fn a_primary_constructor_needs_an_implementation_that_applies() {
    let declarations = "struct Kept<T> { value: T; }
        impl Kept<T> with(T: Shown) { construct(pos value: T) -> Self { return { value = value }; } }
        func f(pos value: Hidden) -> Kept<Hidden> { return Kept<Hidden>(value); }";

    let shown = "impl HiddenShown = Hidden(Shown) { func show() {} }";

    assert!(error_kinds(declarations).contains(&DiagnosticKind::CheckingNoApplicableCandidate));
    assert_eq!(errors(&format!("{declarations} {shown}")), []);
}
