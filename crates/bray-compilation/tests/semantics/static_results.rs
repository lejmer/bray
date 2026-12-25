//! Results and stored borrows through which code can change a static.

use bray_diagnostics::{DiagnosticArgName, DiagnosticKind, DiagnosticNoteKind};
use bray_testing::assert_goal_state_diagnostic_kind;

use crate::test_support::compilation;

const DECLARATIONS: &str = r#"
    module app;

    using core.atomic;
    using core.memory;

    struct Hits { count: core.atomic.Atomic<usize>; name: u32; }
    struct Holder { count: &core.atomic.Atomic<usize>; }

    struct Table { entries: DataPointer<u8>; }

    static COUNT: core.atomic.Atomic<usize> = core.atomic.initialize<usize>(0);
    static OTHER: core.atomic.Atomic<usize> = core.atomic.initialize<usize>(0);
    static NAMES: [u32; 3] = [1, 2, 3];
    static HITS: Hits = { count = core.atomic.initialize<usize>(0), name = 3 };
    static STORED: &core.atomic.Atomic<usize> = &COUNT;

    @link(name = "native")
    @symbol(name = "address")
    extern func address(pos count: &core.atomic.Atomic<usize>) -> DataPointer<core.atomic.Atomic<usize>>;
    @link(name = "native")
    @symbol(name = "table")
    extern func table(pos hits: &Hits) -> &Table;
    @link(name = "native")
    @symbol(name = "copied_table")
    extern func copied_table(pos hits: &Hits) -> Table borrows(&hits);
    func store(pos count: &core.atomic.Atomic<usize>) writes(count) { core.atomic.store<usize, 0>(count, 1); }
    func count() -> &core.atomic.Atomic<usize> borrows(&COUNT) writes() { return &COUNT; }
    func hits() -> &Hits borrows(&HITS) writes() { return &HITS; }
"#;

const UNNAMED: Option<DiagnosticKind> = Some(DiagnosticKind::CheckingUnnamedStaticInResult);

/// Checks a program against the kind of its errors, or as valid without one.
fn assert_checked(source: &str, error: Option<DiagnosticKind>) {
    let application = compilation(&format!("{DECLARATIONS}{source}"));
    let diagnostics = application.check_diagnostics();

    match error {
        Some(kind) => {
            assert!(diagnostics.has_errors(), "{source}: no error");
            assert_goal_state_diagnostic_kind(diagnostics, kind);
        }
        None => assert!(!diagnostics.has_errors(), "{source}: {diagnostics:#?}"),
    }
}

#[test]
fn a_result_names_the_static_that_can_change_through_it() {
    for (declaration, error) in [
        ("&core.atomic.Atomic<usize> { return &COUNT; }", UNNAMED),
        ("&core.atomic.Atomic<usize> borrows(&OTHER) { return &COUNT; }", UNNAMED),
        ("&core.atomic.Atomic<usize> borrows(COUNT) { return &COUNT; }", UNNAMED),
        ("&core.atomic.Atomic<usize> borrows(&COUNT) { return &COUNT; }", None),
        ("&Hits borrows(&HITS.count) { return &HITS; }", UNNAMED),
        ("&core.atomic.Atomic<usize> borrows(&HITS.count) { return &HITS.count; }", None),
        ("&core.atomic.Atomic<usize> borrows(&HITS) { return &HITS.count; }", None),
        ("Holder { return { count = &COUNT }; }", UNNAMED),
        ("Holder borrows(&COUNT) { return { count = &COUNT }; }", None),
        ("&core.atomic.Atomic<usize> { return STORED; }", UNNAMED),
        ("&core.atomic.Atomic<usize> borrows(STORED) { return STORED; }", None),
    ] {
        assert_checked(&format!("func result() -> {declaration}"), error);
    }
}

/// A clause group limits the result only where its condition holds. A lambda and a raw pointer follow the same rule.
#[test]
fn every_way_to_a_static_names_it() {
    for (program, error) in [
        (
            "func result(pos flag: bool) -> &core.atomic.Atomic<usize> borrows(&COUNT) when(flag) { borrows() } { return &COUNT; }",
            UNNAMED,
        ),
        (
            "func result(pos flag: bool) -> &core.atomic.Atomic<usize> borrows(&COUNT) when(flag) { borrows(&COUNT) } { return &COUNT; }",
            None,
        ),
        (
            "func result<T>() -> &core.atomic.Atomic<usize> borrows(&COUNT) when(T: Copyable) { borrows() } { return &COUNT; }",
            UNNAMED,
        ),
        (
            "func result<T>() -> &core.atomic.Atomic<usize> borrows(&COUNT, &OTHER) when(T: Copyable) { borrows(&COUNT) } { return &COUNT; }",
            None,
        ),
        (
            "func run() { let get = lambda() -> &core.atomic.Atomic<usize> { return &COUNT; }; _ = get(); }",
            UNNAMED,
        ),
        (
            "func run() { let get = lambda() -> &core.atomic.Atomic<usize> borrows(&COUNT) { return &COUNT; }; _ = get(); }",
            None,
        ),
        (
            "func result() -> DataPointer<core.atomic.Atomic<usize>> { return address(&COUNT); }",
            UNNAMED,
        ),
        (
            "func result() -> DataPointer<core.atomic.Atomic<usize>> borrows(&COUNT) { return address(&COUNT); }",
            None,
        ),
        ("func result() -> Table { return copied_table(&HITS); }", UNNAMED),
        (
            "static TYPED<T>: core.atomic.Atomic<usize> = core.atomic.initialize<usize>(0); func result<T>() -> &core.atomic.Atomic<usize> borrows(&TYPED<i32>) { return &TYPED<T>; }",
            UNNAMED,
        ),
    ] {
        assert_checked(program, error);
    }
}

/// A mutable borrow changes what it leads to, whatever its type is. An owner that leaves the static takes its memory with it.
#[test]
fn a_result_from_guarded_storage_names_the_static_that_it_changes() {
    let declarations = r#"
        using core.memory;

        struct Entry { memory: core.memory.SharedOwner<u8>; }
        struct Kept { memory: core.memory.SharedPointer<core.atomic.Atomic<u8>>; }
        struct Guard { storage: &core.memory.Guarded<(Kept?)>; }

        static ENTRY: core.memory.Guarded<(Entry?)> = core.memory.guarded<(Entry?)>(none);

        static KEPT: core.memory.Guarded<(Kept?)> = core.memory.guarded<(Kept?)>(none);

        func lock() -> Guard borrows(&KEPT) { return { storage = &KEPT }; }
        @link(name = "native")
        @symbol(name = "kept")
        extern func kept(pos guard: &mut Guard) -> &mut (Kept?) borrows(guard.storage);
        @link(name = "native")
        @symbol(name = "take_kept")
        extern func take_kept(pos kept: &mut (Kept?)) -> Kept? borrows(kept.*);
        @link(name = "native")
        @symbol(name = "reach")
        extern func reach(pos entry: &core.memory.Guarded<(Entry?)>) -> &mut (Entry?) borrows(&entry);
        @link(name = "native")
        @symbol(name = "take")
        extern func take(pos entry: &mut (Entry?)) -> Entry? borrows(entry.*);
    "#;

    for (declaration, error) in [
        ("&mut (Entry?) { return reach(&ENTRY); }", UNNAMED),
        ("&mut (Entry?) borrows(&ENTRY) { return reach(&ENTRY); }", None),
        ("Entry? { return take(reach(&ENTRY)); }", None),
        ("bool { return reach(&ENTRY) matches ?_; }", None),
        ("Kept? { let mut guard = lock(); return take_kept(kept(&mut guard)); }", UNNAMED),
        (
            "Kept? borrows(KEPT) { let mut guard = lock(); return take_kept(kept(&mut guard)); }",
            None,
        ),
    ] {
        assert_checked(&format!("{declarations} func result() -> {declaration}"), error);
    }
}

#[test]
fn a_result_names_no_static_that_stays_as_it_is() {
    for declaration in [
        "&[u32; 3] { return &NAMES; }",
        "&[u32; 3] borrows() { return &NAMES; }",
        "&u32 { return &HITS.name; }",
        "&u32 { return &hits().name; }",
        "&Table { return table(&HITS); }",
        "usize { return core.atomic.load<usize, 0>(&COUNT); }",
    ] {
        assert_checked(&format!("func result() -> {declaration}"), None);
    }
}

#[test]
fn the_help_says_which_entry_to_write() {
    for (result, name, kind) in [
        ("&COUNT", "COUNT", DiagnosticNoteKind::NameStaticInBorrows),
        ("&HITS.count", "HITS", DiagnosticNoteKind::NameStaticInBorrows),
        ("STORED", "STORED", DiagnosticNoteKind::NameStaticContentsInBorrows),
    ] {
        let application = compilation(&format!(
            "{DECLARATIONS} func result() -> &core.atomic.Atomic<usize> {{ return {result}; }}"
        ));

        let diagnostics = application.check_diagnostics();

        assert_goal_state_diagnostic_kind(diagnostics, DiagnosticKind::CheckingUnnamedStaticInResult);

        let note = &diagnostics.iter().next().expect("the result is an error").notes()[0];

        assert_eq!(note.kind(), kind);
        assert_eq!(note.args()[0].name(), DiagnosticArgName::ReferencedName);
        assert!(format!("{:?}", note.args()[0]).contains(&format!("\"{name}\"")), "{note:?}");
    }
}

/// The caller knows that such a result leads to the static, so it can't change the static in secret.
#[test]
fn a_caller_knows_which_static_a_result_leads_to() {
    for (program, error) in [
        (
            "func change() writes() { store(count()); }",
            Some(DiagnosticKind::CheckingWriteSetExceeded),
        ),
        ("func change() writes(COUNT) { store(count()); }", None),
        ("func result() -> &core.atomic.Atomic<usize> { return count(); }", UNNAMED),
        (
            "func result() -> &core.atomic.Atomic<usize> borrows(&COUNT) { return count(); }",
            None,
        ),
        ("func result() -> &core.atomic.Atomic<usize> { return &hits().count; }", UNNAMED),
        ("async func result() -> &core.atomic.Atomic<usize> { return &COUNT; }", UNNAMED),
    ] {
        assert_checked(program, error);
    }
}

#[test]
fn a_caller_knows_which_static_a_default_leads_to() {
    let declarations = r#"
        struct Counter { count: &core.atomic.Atomic<usize> = &COUNT; }

        func change(pos count: &core.atomic.Atomic<usize> = &COUNT) writes(count) { store(count); }
    "#;

    for (program, error) in [
        (
            "func caller() writes() { change(); }",
            Some(DiagnosticKind::CheckingWriteSetExceeded),
        ),
        ("func caller() writes(COUNT) { change(); }", None),
        ("func result() -> Counter { return {}; }", UNNAMED),
        ("func result() -> Counter borrows(&COUNT) { return {}; }", None),
    ] {
        assert_checked(&format!("{declarations}{program}"), error);
    }
}

/// A call through the trait relies on the trait's declaration, whatever the implementation says.
#[test]
fn an_implementation_leads_only_to_statics_that_the_trait_names() {
    for (required, provided, error) in [
        ("", "", UNNAMED),
        ("", "borrows(&COUNT)", UNNAMED),
        ("borrows(&COUNT)", "", None),
        ("borrows(&COUNT)", "borrows(&COUNT)", None),
        ("borrows(&COUNT)", "borrows()", UNNAMED),
    ] {
        assert_checked(
            &format!(
                r#"
                trait Counter {{ func get() -> &core.atomic.Atomic<usize> {required}; }}

                struct Counted {{}}

                impl Counted(Counter) {{ func get() -> &core.atomic.Atomic<usize> {provided} {{ return &COUNT; }} }}
                "#
            ),
            error,
        );
    }
}

#[test]
fn a_callable_type_names_the_statics_that_its_values_lead_to() {
    for (program, valid) in [
        (
            "callable Getter = func() -> &core.atomic.Atomic<usize>; func take() { let get: Getter = count; }",
            false,
        ),
        (
            "callable Getter = func() -> &core.atomic.Atomic<usize> borrows(&OTHER); func take() { let get: Getter = count; }",
            false,
        ),
        (
            "callable Getter = func() -> &core.atomic.Atomic<usize> borrows(&COUNT); func take() { let get: Getter = count; }",
            true,
        ),
        (
            r#"
            callable Getter = func() -> &[u32; 3];

            func names() -> &[u32; 3] borrows(&NAMES) { return &NAMES; }
            func take() { let get: Getter = names; }
            "#,
            true,
        ),
    ] {
        assert_checked(program, (!valid).then_some(DiagnosticKind::CheckingIncompatibleExpressionType));
    }
}

/// No clause says that an input leads to a static after the call, so the call can't make it so.
#[test]
fn an_input_takes_in_no_borrow_that_changes_a_static() {
    let declarations = r#"
        struct Slot { mut count: &core.atomic.Atomic<usize>; }
        struct Deep { mut slot: &mut Slot; }
        struct Address { mut address: DataPointer<core.atomic.Atomic<usize>>; }
        struct Code { run: @abi(c) func(); }
        struct Links { mut code: core.memory.SharedPointer<Code>; mut hits: core.atomic.Atomic<usize>; }
        struct Shared { mut hits: core.memory.SharedPointer<core.atomic.Atomic<usize>>; }
        struct Rows { mut address: core.memory.OwnedPointer<u32>; mut count: usize; }
        struct Names { mut name: &u32; mut names: &[u32; 3]; mut table: &Table; }

        union Choice { Nothing; Count(pos count: &core.atomic.Atomic<usize>); }

        @link(name = "native")
        @symbol(name = "counter_slot")
        extern func counter_slot(pos count: &core.atomic.Atomic<usize>) -> &mut Slot borrows(&count);
        @link(name = "native")
        @symbol(name = "slot_of")
        extern func slot_of(pos hits: &Hits) -> &mut Slot borrows(&hits);
        @link(name = "native")
        @symbol(name = "rows_of")
        extern func rows_of(pos hits: &Hits) -> &mut Rows? borrows(&hits);
        @link(name = "native")
        @symbol(name = "links_of")
        extern func links_of(pos hits: &Hits) -> &mut Links borrows(&hits);
        @link(name = "native")
        @symbol(name = "shared_of")
        extern func shared_of(pos hits: &Hits) -> &mut Shared borrows(&hits);
        @link(name = "native")
        @symbol(name = "swap")
        extern func swap<T>(pos left: &mut T, pos right: &mut T) writes(left, right);

        func put(pos slot: &mut Slot, holder: Holder) { slot.count = holder.count; }
    "#;

    let stored = Some(DiagnosticKind::CheckingStoredStaticBorrow);

    for (program, error) in [
        ("func fill(pos slot: &mut Slot) { slot.count = &COUNT; }", stored),
        ("func fill(pos slot: &mut Slot) { slot.count = &HITS.count; }", stored),
        ("func fill(pos slot: &mut Slot) { slot.count = STORED; }", stored),
        ("func fill(pos slot: &mut Slot) { slot.count = count(); }", stored),
        ("func fill(pos slot: &mut Slot) { slot.* = { count = &COUNT }; }", stored),
        (
            "func fill(pos slot: &mut Slot) { let place = &mut slot.count; place.* = &COUNT; }",
            stored,
        ),
        (
            "func fill(pos slot: &mut Slot) { put(slot, holder = { count = &COUNT }); }",
            stored,
        ),
        ("func fill(pos deep: Deep) { deep.slot.count = &COUNT; }", stored),
        ("func fill(pos deep: &mut Deep) { deep.slot = slot_of(&HITS); }", stored),
        ("func fill(pos kept: &mut Address) { kept.address = address(&COUNT); }", stored),
        (
            "func fill(pos choice: &mut Choice) { choice.* = Choice.Count(&COUNT); }",
            stored,
        ),
        (
            "func fill(pos slot: &mut Slot, flag: bool) { if flag { slot.count = &COUNT; } }",
            stored,
        ),
        ("async func fill(pos slot: &mut Slot) { slot.count = &COUNT; }", stored),
        (
            "func run(pos slot: &mut Slot) { let fill = lambda(pos target: &mut Slot) { target.count = &COUNT; }; fill(slot); }",
            stored,
        ),
        (
            "func fill(pos slot: &mut Slot) { let mut own: Slot = { count = &COUNT }; own.count = &OTHER; }",
            None,
        ),
        (
            "func fill(pos slot: &mut Slot, other: Holder) { slot.count = other.count; }",
            None,
        ),
        ("func fill(pos names: &mut Names) { names.names = &NAMES; }", None),
        ("func fill(pos names: &mut Names) { names.name = &HITS.name; }", None),
        ("func fill(pos names: &mut Names) { names.table = table(&HITS); }", None),
        ("func fill() { let slot = slot_of(&HITS); slot.count = &COUNT; }", None),
        (
            "func fill(pos slot: &mut Slot) { swap<Slot>(counter_slot(&HITS.count), slot); }",
            stored,
        ),
        // The slot has no place for a borrow of the whole static, so its declaration rules out that it holds one.
        ("func fill(pos slot: &mut Slot) { swap<Slot>(slot_of(&HITS), slot); }", None),
        (
            "func fill(pos shared: &mut Shared) { swap<Shared>(shared_of(&HITS), shared); }",
            None,
        ),
        // Nothing changes behind the address of shared memory, unless its own type allows it.
        (
            "func fill(pos links: &mut Links) { swap<Links>(links_of(&HITS), links); }",
            None,
        ),
        // An owned buffer takes its memory with it, and no borrow of the static fits in it.
        ("func fill(pos rows: &mut Rows?) { swap<Rows?>(rows_of(&HITS), rows); }", None),
    ] {
        assert_checked(&format!("{declarations}{program}"), error);
    }
}

#[test]
fn the_help_for_a_stored_borrow_names_the_static() {
    let application = compilation(&format!(
        "{DECLARATIONS} func fill(pos holder: &mut Holder) {{ holder.* = {{ count = &COUNT }}; }}"
    ));

    let diagnostics = application.check_diagnostics();

    assert_goal_state_diagnostic_kind(diagnostics, DiagnosticKind::CheckingStoredStaticBorrow);

    let note = &diagnostics.iter().next().expect("the store is an error").notes()[0];

    assert_eq!(note.kind(), DiagnosticNoteKind::ReturnStaticBorrow);
    assert!(format!("{:?}", note.args()[0]).contains("\"COUNT\""), "{note:?}");
}
