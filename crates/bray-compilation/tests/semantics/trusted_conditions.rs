use crate::test_support::compilation;
use bray_diagnostics::{DiagnosticKind, DiagnosticRelatedLocationKind, SeverityKind};

const DECLARATIONS: &str = r#"
trusted module app;

using core.memory;

struct Payload { mut value: u8; }

struct Marker {}

struct Block
{
    identity: Marker;
    mut current: DataPointer<u16>;
}

trusted predicate live(owner: &Marker);

trusted func open() -> Block
    ensures(trusted live(owner = &result.identity))
{
    return { identity = Marker {}, current = core.memory.null<u16>() };
}

trusted func advance(pos owner: &mut Block)
    requires(trusted live(owner = &owner.identity))
    ensures(trusted live(owner = &owner.identity))
{
    owner.current = core.memory.null<u16>();
}

trusted func writable<T>(pos pointer: DataPointer<T>)
    ensures(
        trusted core.memory.valid_read<T>(pointer = pointer, count = 1),
        trusted core.memory.valid_write<T>(pointer = pointer, count = 1),
        trusted core.memory.aligned_for<T>(pointer = pointer),
    )
    executes(pure, total)
{
}

func unrelated() {}
"#;

/// Checks which calls in a source have an unproven trusted condition. Each call comes with the operations that ended the
/// evidence for it.
fn assert_unproven(body: &str, expected: &[(&str, &[&str])]) {
    let source = format!("{DECLARATIONS}{body}");
    let application = compilation(&source);
    let diagnostics = application.check_diagnostics();

    let text = |span: bray_source::SourceSpan| span.range().slice_str(&source).expect("the span lies in the source");

    let mut unproven = diagnostics
        .iter()
        .filter(|diagnostic| diagnostic.severity() == SeverityKind::Error)
        .map(|diagnostic| {
            assert_eq!(
                diagnostic.kind(),
                DiagnosticKind::CheckingTrustedObligationNotProven,
                "{body}: {diagnostics:#?}"
            );

            let span = diagnostic.primary_span().expect("the error names a call");

            let ends = diagnostic
                .related_locations()
                .iter()
                .filter(|related| related.kind() == DiagnosticRelatedLocationKind::TrustedEvidenceEnd)
                .map(|related| text(related.span()))
                .collect::<Vec<_>>();

            (span.range().start().bytes(), text(span), ends)
        })
        .collect::<Vec<_>>();

    unproven.sort_unstable();

    // A call can have several unproven conditions.
    unproven.dedup();

    let unproven = unproven
        .iter()
        .map(|(_, call, ends)| (*call, ends.as_slice()))
        .collect::<Vec<_>>();

    assert_eq!(unproven, expected, "{body}");
}

#[test]
fn a_read_needs_memory_that_holds_a_value() {
    assert_unproven(
        r#"
trusted func nothing_known(pos pointer: DataPointer<u8>) -> u8 uses(raw_memory)
{
    return trusted core.memory.read<u8>(pointer);
}

trusted func written(pos pointer: DataPointer<u8>) -> u8 uses(raw_memory, unchecked_init)
{
    trusted writable(pointer);
    trusted core.memory.write<u8>(pointer, 1);

    return trusted core.memory.read<u8>(pointer);
}

trusted func never_written(pos pointer: DataPointer<u8>) -> u8 uses(raw_memory)
{
    trusted writable(pointer);

    return trusted core.memory.read<u8>(pointer);
}
"#,
        &[
            ("core.memory.read<u8>(pointer)", &[]),
            ("core.memory.read<u8>(pointer)", &[]),
        ],
    );
}

#[test]
fn moving_a_value_out_ends_its_initialization_for_every_alias() {
    assert_unproven(
        r#"
trusted func twice(pos pointer: DataPointer<Payload>) uses(raw_memory, unchecked_init)
{
    let alias = pointer;

    trusted writable(pointer);
    trusted core.memory.write<Payload>(pointer, { value = 1 });

    let first = trusted core.memory.read<Payload>(alias);
    let second = trusted core.memory.read<Payload>(pointer);
}

trusted func written_again(pos pointer: DataPointer<Payload>) uses(raw_memory, unchecked_init)
{
    let alias = pointer;

    trusted writable(pointer);
    trusted core.memory.write<Payload>(pointer, { value = 1 });

    let first = trusted core.memory.read<Payload>(alias);

    trusted core.memory.write<Payload>(alias, { value = 2 });

    let second = trusted core.memory.read<Payload>(pointer);
}

trusted func copied(pos pointer: DataPointer<u8>) -> u8 uses(raw_memory, unchecked_init)
{
    trusted writable(pointer);
    trusted core.memory.write<u8>(pointer, 1);

    let first = trusted core.memory.read<u8>(pointer);

    return trusted core.memory.read<u8>(pointer);
}
"#,
        &[("core.memory.read<Payload>(pointer)", &["core.memory.read<Payload>(alias)"])],
    );
}

#[test]
fn deallocation_ends_everything_known_about_the_memory() {
    assert_unproven(
        r#"
trusted func through_an_alias() uses(manual_alloc, raw_memory, unchecked_init)
{
    let pointer = core.memory.allocate(bytes = 1, align = 1);
    let alias = pointer;

    if core.memory.is_null<u8>(pointer) { return; }

    trusted writable(pointer);
    trusted core.memory.deallocate(pointer = alias, bytes = 1, align = 1);
    trusted core.memory.write<u8>(pointer, 1);
}

trusted func on_each_path(pos condition: bool) uses(manual_alloc, raw_memory, unchecked_init)
{
    let pointer = core.memory.allocate(bytes = 1, align = 1);

    if core.memory.is_null<u8>(pointer) { return; }

    trusted writable(pointer);

    if condition
    {
        trusted core.memory.deallocate(pointer, bytes = 1, align = 1);
    }
    else
    {
        trusted core.memory.deallocate(pointer = pointer, bytes = 1, align = 1);
    }

    trusted core.memory.write<u8>(pointer, 2);
}

trusted func through_a_choice(pos left: DataPointer<u8>, pos right: DataPointer<u8>, pos condition: bool)
    requires(
        trusted core.memory.owned_allocation(pointer = left, bytes = 8, align = 8),
        trusted core.memory.owned_allocation(pointer = right, bytes = 8, align = 8),
        trusted core.memory.valid_write<u8>(pointer = left, count = 1),
        trusted core.memory.aligned_for<u8>(pointer = left),
    )
    uses(manual_alloc, raw_memory, unchecked_init)
{
    let pointer = if condition { yield left; } else { yield right; };

    trusted core.memory.deallocate(pointer, bytes = 8, align = 8);
    trusted core.memory.write<u8>(left, 3);
}
"#,
        &[
            (
                "core.memory.write<u8>(pointer, 1)",
                &["core.memory.deallocate(pointer = alias, bytes = 1, align = 1)"],
            ),
            (
                "core.memory.write<u8>(pointer, 2)",
                &[
                    "core.memory.deallocate(pointer, bytes = 1, align = 1)",
                    "core.memory.deallocate(pointer = pointer, bytes = 1, align = 1)",
                ],
            ),
            (
                "core.memory.write<u8>(left, 3)",
                &["core.memory.deallocate(pointer, bytes = 8, align = 8)"],
            ),
        ],
    );
}

#[test]
fn other_code_changes_only_what_it_can_reach() {
    assert_unproven(
        r#"
func rewrite(pos payload: &mut Payload) { payload.value = 2; }
func reads(pos payload: &Payload) {}
func receives(pos pointer: DataPointer<Payload>) {}

trusted func separate(pos pointer: DataPointer<Payload>) uses(raw_memory, unchecked_init)
{
    let mut other: Payload = { value = 1 };

    trusted writable(pointer);
    trusted core.memory.write<Payload>(pointer, { value = 1 });
    rewrite(&mut other);
    reads(&other);

    let moved = trusted core.memory.read<Payload>(pointer);
}

trusted func handed_over(pos pointer: DataPointer<Payload>) uses(raw_memory, unchecked_init)
{
    trusted writable(pointer);
    trusted core.memory.write<Payload>(pointer, { value = 1 });
    receives(pointer);

    let again = trusted core.memory.read<Payload>(pointer);
}
"#,
        &[("core.memory.read<Payload>(pointer)", &["receives(pointer)"])],
    );
}

#[test]
fn a_chosen_pointer_needs_evidence_for_each_choice() {
    assert_unproven(
        r#"
trusted func both(pos condition: bool, pos left: DataPointer<u8>, pos right: DataPointer<u8>)
    uses(raw_memory, unchecked_init)
{
    trusted writable(left);
    trusted writable(right);

    let pointer = if condition { yield left; } else { yield right; };

    trusted core.memory.write<u8>(pointer, 1);
}

trusted func only_one(pos condition: bool, pos left: DataPointer<u8>, pos right: DataPointer<u8>)
    uses(raw_memory, unchecked_init)
{
    trusted writable(left);

    let pointer = if condition { yield left; } else { yield right; };

    trusted core.memory.write<u8>(pointer, 2);
}
"#,
        &[("core.memory.write<u8>(pointer, 2)", &[])],
    );
}

#[test]
fn evidence_in_a_loop_belongs_to_the_value_of_that_round() {
    assert_unproven(
        r#"
trusted func same_pointer(pos start: DataPointer<u8>, pos count: usize) uses(raw_memory, unchecked_init)
{
    let mut index: usize = 0;

    trusted writable(start);

    while index < count
    {
        trusted core.memory.write<u8>(start, 1);
        index += 1;
    }
}

trusted func next_pointer(pos start: DataPointer<u8>, pos count: usize) uses(raw_memory, unchecked_init)
{
    let mut pointer = start;
    let mut index: usize = 0;

    trusted writable(start);

    while index < count
    {
        trusted core.memory.write<u8>(pointer, 2);
        pointer = core.memory.offset<u8>(pointer, elements = 1);
        index += 1;
    }
}
"#,
        &[("core.memory.write<u8>(pointer, 2)", &[])],
    );
}

#[test]
fn conditions_about_a_field_stay_while_other_fields_change() {
    assert_unproven(
        r#"
trusted func keeps()
{
    let mut owner = trusted open();

    owner.current = core.memory.null<u16>();
    unrelated();
    trusted advance(&mut owner);
    trusted advance(&mut owner);
}

trusted func replaced()
{
    let mut owner = trusted open();

    owner = { identity = Marker {}, current = core.memory.null<u16>() };
    trusted advance(&mut owner);
}
"#,
        &[("advance(&mut owner)", &[])],
    );
}

#[test]
fn a_smaller_count_follows_from_a_larger_one() {
    assert_unproven(
        r#"
trusted func shorter(pos pointer: DataPointer<u8>) -> u8
    requires(
        trusted core.memory.valid_read<u8>(pointer = pointer, count = 4),
        trusted core.memory.initialized_as<u8>(pointer = pointer),
        trusted core.memory.aligned_for<u8>(pointer = pointer),
    )
    uses(raw_memory)
{
    return trusted core.memory.read<u8>(pointer);
}

trusted func needs_four(pos pointer: DataPointer<u8>)
    requires(trusted core.memory.valid_read<u8>(pointer = pointer, count = 4))
{
}

trusted func longer(pos pointer: DataPointer<u8>)
{
    trusted writable(pointer);
    trusted needs_four(pointer);
}
"#,
        &[("needs_four(pointer)", &[])],
    );
}

#[test]
fn a_byte_address_is_the_same_memory_as_its_pointer() {
    assert_unproven(
        r#"
trusted func release<T>(pos pointer: DataPointer<T>, pos bytes: usize)
    requires(
        trusted core.memory.owned_allocation(
            pointer = core.memory.byte_address<T>(pointer),
            bytes = bytes,
            align = 8,
        ),
    )
    uses(manual_alloc)
{
    trusted core.memory.deallocate(core.memory.byte_address<T>(pointer), bytes = bytes, align = 8);
}

trusted func release_twice<T>(pos pointer: DataPointer<T>)
    requires(
        trusted core.memory.owned_allocation(
            pointer = core.memory.byte_address<T>(pointer),
            bytes = 64,
            align = 8,
        ),
    )
{
    trusted release<T>(pointer, 64);
    trusted release<T>(pointer, bytes = 64);
}
"#,
        &[("release<T>(pointer, bytes = 64)", &["release<T>(pointer, 64)"])],
    );
}
