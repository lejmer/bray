use bray_diagnostics::DiagnosticKind;

use crate::support::fixtures::source_errors;

const HEADER: &str = r#"
trusted module app;
using core.memory;
using core.target;

struct Node
{
    mut id: u32;
    mut other: u32;

    destruct() {}
}

struct Holder
{
    pointer: DataPointer<Node>;
}

/// Its destructor can write through the pointer.
struct Guard
{
    pointer: DataPointer<Node>;

    destruct() {}
}

func make() -> Node ensures(result.id == 1) { return { id = 1, other = 0 }; }

func need(pos value: u32) requires(value == 1) {}

func unrelated() {}
"#;

/// Asserts that the errors of a module are exactly the calls whose requirement the body can't prove.
fn assert_unproven(body: &str, calls: &[&str]) {
    let expected = calls
        .iter()
        .map(|call| (DiagnosticKind::CheckingRequirementNotProven, (*call).to_owned()))
        .collect::<Vec<_>>();

    assert_eq!(source_errors(&format!("{HEADER}{body}")), expected);
}

#[test]
fn a_call_changes_no_local_whose_raw_pointer_stays_in_the_body() {
    assert_unproven(
        r#"
func kept()
{
    let mut node = make();
    let holder: Holder = { pointer = core.memory.address_of_mut<Node>(&mut node) };

    unrelated();
    need(node.id);
}

trusted func other_field_written() uses(raw_memory, unchecked_init)
{
    let mut node = make();
    let pointer = core.memory.address_of_mut<u32>(&mut node.other);

    trusted core.memory.write<u32>(pointer, 2);
    unrelated();
    need(node.id);
}
"#,
        &[],
    );
}

#[test]
fn a_call_can_change_a_local_after_other_code_got_its_raw_pointer() {
    assert_unproven(
        r#"
func borrow_holder(pos holder: &Holder) {}

func keep(pos pointer: DataPointer<Node>) {}

func in_a_borrowed_struct()
{
    let mut lent = make();
    let holder: Holder = { pointer = core.memory.address_of_mut<Node>(&mut lent) };

    borrow_holder(&holder);
    unrelated();
    need(lent.id);
}

func chosen_by_a_branch(pos first: bool)
{
    let mut left = make();
    let mut right = make();

    let pointer = if first
    {
        yield core.memory.address_of_mut<Node>(&mut left);
    }
    else
    {
        yield core.memory.address_of_mut<Node>(&mut right);
    };

    keep(pointer);
    need(left.id);
}

func in_an_ended_value()
{
    let mut guarded = make();

    {
        let guard: Guard = { pointer = core.memory.address_of_mut<Node>(&mut guarded) };
    }

    need(guarded.id);
}

trusted func stored_in_raw_memory(pos slot: DataPointer<DataPointer<Node>>)
    requires(
        trusted core.memory.valid_write(pointer = slot, count = 1),
        trusted core.memory.aligned_for<DataPointer<Node>>(pointer = slot),
    )
    uses(raw_memory, unchecked_init)
{
    let mut stored = make();

    trusted core.memory.write<DataPointer<Node>>(slot, core.memory.address_of_mut<Node>(&mut stored));
    unrelated();
    need(stored.id);
}

trusted func by_its_address() uses(intrinsic)
{
    let mut exposed = make();

    _ = trusted core.target.expose_address<Node>(core.memory.address_of_mut<Node>(&mut exposed));
    unrelated();
    need(exposed.id);
}
"#,
        &[
            "need(lent.id)",
            "need(left.id)",
            "need(guarded.id)",
            "need(stored.id)",
            "need(exposed.id)",
        ],
    );
}

#[test]
fn a_raw_write_changes_every_place_that_its_pointer_may_address() {
    assert_unproven(
        r#"
trusted func one_of_two(pos first: bool) uses(raw_memory, unchecked_init)
{
    let mut left: u32 = 1;
    let mut right: u32 = 1;

    let pointer = if first
    {
        yield core.memory.address_of_mut<u32>(&mut left);
    }
    else
    {
        yield core.memory.address_of_mut<u32>(&mut right);
    };

    trusted core.memory.write<u32>(pointer, 2);
    need(left);
}

trusted func volatile_store() uses(raw_memory, unchecked_init)
{
    let mut device: u32 = 1;

    trusted core.target.volatile_store<u32>(core.memory.address_of_mut<u32>(&mut device), 2);
    need(device);
}

trusted func copied(pos source: DataPointer<u32>)
    requires(
        trusted core.memory.valid_read(pointer = source, count = 1),
        trusted core.memory.initialized_range_as<u32>(pointer = source, count = 1),
    )
    uses(raw_memory, unchecked_init)
{
    let mut destination: u32 = 1;

    trusted core.memory.copy_overlapping<u32>(
        source,
        core.memory.address_of_mut<u32>(&mut destination),
        count = 1,
    );
    need(destination);
}
"#,
        &["need(left)", "need(device)", "need(destination)"],
    );
}
