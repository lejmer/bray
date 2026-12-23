use bray_diagnostics::DiagnosticKind;

use crate::broken_requirements::located_errors;

const HEADER: &str = r#"
trusted module std.test;

using core.memory;
using std.memory;

struct Node
{
    id: u32;

    destruct() {}
}

struct Holder
{
    node: Node;
}

struct Generic<T>
{
    value: T;
}

union Choice
{
    Empty;
    Full(node: Node);
}

struct Token
{
    id: u32;
    tag: (bool, [u8; 4]);
}

union Plain
{
    Empty;
    Full(value: u32);
}

func make() -> Node
{
    return { id = 1 };
}

func other() {}

trusted func typed<T>(pos pointer: DataPointer<u8>) -> DataPointer<T>
    ensures(
        trusted core.memory.valid_write<T>(pointer = result, count = 1),
        trusted core.memory.aligned_for<T>(pointer = result),
    )
    executes(pure, total)
    uses(layout_reinterpret)
{
    return trusted std.memory.reinterpret<T, u8>(pointer);
}

trusted func resolve(pos pointer: DataPointer<u8>, pos count: usize)
    ensures(trusted core.memory.cleanup_resolved(pointer = pointer, count = count))
    executes(pure, total) {}

trusted func fill(pos pointer: DataPointer<u8>)
    requires(trusted core.memory.owned_allocation(pointer = pointer, bytes = 64, align = 8))
    ensures(trusted core.memory.owned_allocation(pointer = pointer, bytes = 64, align = 8))
    uses(raw_memory, unchecked_init)
{
    trusted core.memory.write<Node>(typed<Node>(pointer), make());
}

trusted func separate(pos source: DataPointer<Node>, pos destination: DataPointer<Node>)
    ensures(
        trusted core.memory.valid_read(pointer = source, count = 1),
        trusted core.memory.initialized_range_as<Node>(pointer = source, count = 1),
        trusted core.memory.non_overlapping(left = source, left_count = 1, right = destination, right_count = 1),
    )
    executes(pure, total) {}

trusted func readable(pos pointer: DataPointer<Node>)
    ensures(trusted core.memory.valid_read(pointer = pointer, count = 1))
    executes(pure, total) {}
"#;

const FREE: &str = "core.memory.deallocate(memory, bytes = 64, align = 8)";

/// Returns the errors of a function that allocates 64 bytes, does something with them and frees them.
fn errors_after(inputs: &str, statements: &str) -> Vec<(DiagnosticKind, String)> {
    located_errors(&format!(
        "{HEADER}
        trusted func f({inputs}) uses(manual_alloc, raw_memory, unchecked_init) {{
            let memory = trusted core.memory.allocate(bytes = 64, align = 8);
            let mut plain: u32 = 0;
            trusted core.memory.write<u32>(typed<u32>(memory), plain);
            {statements}
            trusted {FREE};
        }}"
    ))
}

/// Returns the errors of a function that gets a raw allocation.
fn errors_with_owner(function: &str) -> Vec<(DiagnosticKind, String)> {
    located_errors(&format!("{HEADER}{function}"))
}

fn unproven(source: &str) -> [(DiagnosticKind, String); 1] {
    [(DiagnosticKind::CheckingTrustedObligationNotProven, source.to_owned())]
}

#[test]
fn memory_without_a_value_that_needs_cleanup_can_be_freed() {
    let statements = [
        "",
        "other();",
        "trusted core.memory.write<Token>(typed<Token>(memory), { id = 1, tag = (true, [0; 4]) });",
        "trusted core.memory.write<Plain>(typed<Plain>(memory), Plain.Full(value = 1));",
        "trusted core.memory.write<Generic<u32>>(typed<Generic<u32>>(memory), { value = 1 });",
        "trusted core.memory.write<DataPointer<u8>>(typed<DataPointer<u8>>(memory), memory);",
    ];

    for statements in statements {
        assert_eq!(errors_after("", statements), [], "{statements}");
    }
}

#[test]
fn memory_that_holds_a_value_that_needs_cleanup_cannot_be_freed() {
    let cases = [
        ("", "trusted core.memory.write<Node>(typed<Node>(memory), make());"),
        (
            "",
            "trusted core.memory.write<Holder>(typed<Holder>(memory), { node = make() });",
        ),
        (
            "",
            "trusted core.memory.write<Choice>(typed<Choice>(memory), Choice.Full(node = make()));",
        ),
        (
            "nodes: [Node; 2]",
            "trusted core.memory.write<[Node; 2]>(typed<[Node; 2]>(memory), nodes);",
        ),
        ("node: Node?", "trusted core.memory.write<Node?>(typed<Node?>(memory), node);"),
        (
            "node: Generic<Node>",
            "trusted core.memory.write<Generic<Node>>(typed<Generic<Node>>(memory), node);",
        ),
        ("", "trusted fill(memory);"),
        (
            "nodes: DataPointer<Node>",
            "let destination = typed<Node>(memory);
             separate(nodes, destination);
             trusted core.memory.copy<Node>(nodes, destination, count = 1);",
        ),
        (
            "is_used: bool",
            "if is_used { trusted core.memory.write<Node>(typed<Node>(memory), make()); }",
        ),
    ];

    for (inputs, statements) in cases {
        assert_eq!(errors_after(inputs, statements), unproven(FREE), "{statements}");
    }
}

#[test]
fn a_generic_value_may_need_cleanup() {
    let source = format!(
        "trusted func f<T>(value: T) uses(manual_alloc, raw_memory, unchecked_init) {{
            let memory = trusted core.memory.allocate(bytes = 64, align = 8);
            trusted core.memory.write<T>(typed<T>(memory), value);
            trusted {FREE};
        }}"
    );

    assert_eq!(errors_with_owner(&source), unproven(FREE));
}

#[test]
fn trusted_code_states_when_the_cleanup_is_resolved() {
    let moved_out = "
        let node = typed<Node>(memory);
        trusted core.memory.write<Node>(node, make());
        readable(node);
        let moved = trusted core.memory.read<Node>(node);";

    assert_eq!(errors_after("", moved_out), unproven(FREE));
    assert_eq!(errors_after("", &format!("{moved_out} resolve(memory, 64);")), []);

    // A statement about less memory, or from before the value was stored, isn't enough.
    assert_eq!(errors_after("", &format!("{moved_out} resolve(memory, 32);")), unproven(FREE));

    assert_eq!(
        errors_after(
            "",
            "resolve(memory, 64); trusted core.memory.write<Node>(typed<Node>(memory), make());"
        ),
        unproven(FREE)
    );
}

#[test]
fn a_value_in_another_allocation_does_not_matter() {
    let other = "
        let second = trusted core.memory.allocate(bytes = 64, align = 8);
        trusted core.memory.write<Node>(typed<Node>(second), make());";

    assert_eq!(errors_after("", other), []);
}

#[test]
fn a_raw_allocation_never_frees_a_value_that_needs_cleanup() {
    let written = "core.memory.write<Node>(typed<Node>(allocation.pointer.address), make())";
    let write = format!("trusted {written};");

    let freed = format!(
        "trusted func f(allocation: std.memory.RawAllocation) uses(manual_alloc, raw_memory, unchecked_init) {{
            {write}
            trusted std.memory.deallocate(allocation);
        }}"
    );

    assert_eq!(errors_with_owner(&freed), unproven(written));

    let dropped = format!("{{ {write} }}");

    let function =
        format!("trusted func f(allocation: std.memory.RawAllocation) uses(raw_memory, unchecked_init) {dropped}");

    assert_eq!(errors_with_owner(&function), unproven(written));

    let resolved = format!(
        "trusted func f(allocation: std.memory.RawAllocation) uses(manual_alloc, raw_memory, unchecked_init) {{
            {write}
            resolve(allocation.pointer.address, allocation.bytes);
            trusted std.memory.deallocate(allocation);
        }}"
    );

    assert_eq!(errors_with_owner(&resolved), []);

    let plain = "trusted func f(allocation: std.memory.RawAllocation)
        uses(manual_alloc, raw_memory, unchecked_init)
    {
        trusted core.memory.write<u32>(typed<u32>(allocation.pointer.address), 1);
        trusted std.memory.deallocate(allocation);
    }";

    assert_eq!(errors_with_owner(plain), []);
}

const BLOCK: &str = "struct Block { memory: std.memory.RawAllocation; count: u32; }";

/// Returns the errors of a function that stores values which own raw allocations.
fn errors_storing_owners(inputs: &str, statements: &str) -> Vec<(DiagnosticKind, String)> {
    located_errors(&format!(
        "{HEADER}{BLOCK}trusted func f({inputs}) uses(raw_memory, unchecked_init) {{ {statements} }}"
    ))
}

#[test]
fn a_raw_allocation_never_lies_in_its_own_memory() {
    let cases = [
        (
            "memory: std.memory.RawAllocation",
            "let pointer = typed<std.memory.RawAllocation>(memory.pointer.address);",
            "core.memory.write<std.memory.RawAllocation>(pointer, memory)",
        ),
        (
            "memory: std.memory.RawAllocation",
            "let pointer = typed<Block>(memory.pointer.address); let block: Block = { memory = memory, count = 1 };",
            "core.memory.write<Block>(pointer, block)",
        ),
        (
            "block: Block",
            "let pointer = typed<Block>(block.memory.pointer.address);",
            "core.memory.write<Block>(pointer, block)",
        ),
    ];

    for (inputs, before, write) in cases {
        let statements = format!("{before} trusted {write};");

        assert_eq!(errors_storing_owners(inputs, &statements), unproven(write), "{statements}");
    }
}

#[test]
fn a_raw_allocation_can_lie_in_other_memory() {
    let cases = [
        (
            "memory: std.memory.RawAllocation, other: std.memory.RawAllocation",
            "let pointer = typed<std.memory.RawAllocation>(other.pointer.address);
            trusted core.memory.write<std.memory.RawAllocation>(pointer, memory);
            resolve(other.pointer.address, other.bytes);",
        ),
        (
            "memory: std.memory.RawAllocation, pointer: DataPointer<u8>",
            "trusted core.memory.write<std.memory.RawAllocation>(typed<std.memory.RawAllocation>(pointer), memory);",
        ),
        (
            "memory: std.memory.RawAllocation",
            "trusted core.memory.write<u32>(typed<u32>(memory.pointer.address), 1);",
        ),
    ];

    for (inputs, statements) in cases {
        assert_eq!(errors_storing_owners(inputs, statements), [], "{statements}");
    }
}
