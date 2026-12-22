use bray_diagnostics::DiagnosticKind;

use crate::raw_memory_refinements::std_memory_diagnostics;

const HEADER: &str = r#"
trusted module std.test;

using core.memory;
using std.memory;
using internal std.memory;

struct Node
{
    id: u32;

    destruct() {}
}

// A value that leads to a node without owning its memory.
struct Kept
    requires(
        trusted core.memory.valid_read<Node>(pointer = self.address, count = 1),
        trusted core.memory.valid_write<Node>(pointer = self.address, count = 1),
        trusted core.memory.aligned_for<Node>(pointer = self.address),
        trusted core.memory.initialized_as<Node>(pointer = self.address),
    )
{
    address: DataPointer<Node>;
}

// The same with a destructor, which uses the value where it ends.
struct Ending
    requires(
        trusted core.memory.valid_read<Node>(pointer = self.address, count = 1),
        trusted core.memory.aligned_for<Node>(pointer = self.address),
        trusted core.memory.initialized_as<Node>(pointer = self.address),
    )
{
    address: DataPointer<Node>;

    destruct() {}
}

// A value that owns the memory of its nodes only when it says so.
struct Maybe
    requires(
        !self.is_owner || trusted core.memory.owned_allocation(
            pointer = core.memory.byte_address<Node>(self.address),
            bytes = 4,
            align = 4,
        ),
        trusted core.memory.initialized_range_as<Node>(pointer = self.address, count = self.length),
    )
{
    address: DataPointer<Node>;
    is_owner: bool;
    length: usize;
}

trusted predicate live(id: usize);

struct Resource
    requires(trusted live(self.id))
{
    id: usize;
}

trusted func release(pos resource: &Resource)
    requires(trusted live(resource.id))
    ensures(!trusted live(resource.id))
    executes(pure, total) {}

trusted func get() -> Kept
{
    panic("no value");
}

func make() -> Node
{
    return { id = 1 };
}

func may_fail() {}

func use_kept(pos kept: &Kept) executes(pure, total) {}

func use_maybe(pos maybe: &Maybe) executes(pure, total) {}

func use_buffer(pos buffer: &std.memory.RawBuffer<Node>) executes(pure, total) {}

trusted func bytes(pos pointer: DataPointer<Node>) -> DataPointer<u32>
    ensures(
        trusted core.memory.valid_write<u32>(pointer = result, count = 1),
        trusted core.memory.aligned_for<u32>(pointer = result),
    )
    executes(pure, total)
    uses(layout_reinterpret)
{
    return trusted std.memory.reinterpret<u32, Node>(pointer);
}
"#;

/// Returns the kind and the source of each error in some functions after the header.
fn errors(functions: &str) -> Vec<(DiagnosticKind, String)> {
    let source = format!("{HEADER}{functions}");

    std_memory_diagnostics(&source)
        .iter()
        .filter(|diagnostic| diagnostic.severity() == bray_diagnostics::SeverityKind::Error)
        .map(|diagnostic| {
            let span = diagnostic.primary_span().expect("the error has a source");
            let text = span.range().slice_str(&source).expect("the error lies in the test source");

            (diagnostic.kind(), text.to_owned())
        })
        .collect()
}

/// Asserts that each function breaks what the type of a value requires, and reports the source that relies on it.
fn assert_broken(functions: &[(&str, &str)]) {
    for (function, source) in functions {
        assert_eq!(
            errors(function),
            [(DiagnosticKind::CheckingTrustedObligationNotProven, (*source).to_owned())],
            "{function}"
        );
    }
}

fn assert_accepted(functions: &[&str]) {
    for function in functions {
        assert_eq!(errors(function), [], "{function}");
    }
}

#[test]
fn a_value_that_moved_out_through_a_pointer_cannot_move_out_again() {
    let move_twice = "
        let first = trusted core.memory.read<Node>(kept.address);
        let second = trusted core.memory.read<Node>(kept.address);
        trusted core.memory.write<Node>(kept.address, first);
    }";

    assert_broken(&[
        (
            &format!("trusted func f(kept: Kept) uses(raw_memory, unchecked_init) {{ {move_twice}"),
            "core.memory.read<Node>(kept.address)",
        ),
        (
            &format!("trusted func f(kept: &mut Kept) uses(raw_memory, unchecked_init) {{ {move_twice}"),
            "core.memory.read<Node>(kept.address)",
        ),
        (
            &format!("trusted func f() uses(raw_memory, unchecked_init) {{ let kept = get(); {move_twice}"),
            "core.memory.read<Node>(kept.address)",
        ),
    ]);
}

#[test]
fn a_value_is_not_usable_while_its_memory_is_broken() {
    assert_broken(&[
        (
            "trusted func f(kept: Kept) uses(raw_memory, unchecked_init) {
                let node = trusted core.memory.read<Node>(kept.address);
                use_kept(&kept);
                trusted core.memory.write<Node>(kept.address, node);
            }",
            "&kept",
        ),
        (
            "trusted func f(kept: Kept) uses(raw_memory, unchecked_init) {
                trusted core.memory.write<u32>(bytes(kept.address), 7);
                use_kept(&kept);
                trusted core.memory.write<Node>(kept.address, make());
            }",
            "&kept",
        ),
        (
            "trusted func f(maybe: Maybe, node: &mut Node) uses(raw_memory, unchecked_init) {
                let moved = trusted core.memory.read<Node>(std.memory.address_of_mut<Node>(node));
                use_maybe(&maybe);
                trusted core.memory.write<Node>(std.memory.address_of_mut<Node>(node), moved);
            }",
            "&maybe",
        ),
    ]);
}

#[test]
fn a_value_ends_or_returns_to_its_caller_only_with_what_its_type_requires() {
    assert_broken(&[
        (
            "trusted func f(kept: Ending) uses(raw_memory) { let node = trusted core.memory.read<Node>(kept.address); }",
            "{ let node = trusted core.memory.read<Node>(kept.address); }",
        ),
        (
            "trusted func f(kept: &mut Kept) uses(raw_memory) { let node = trusted core.memory.read<Node>(kept.address); }",
            "{ let node = trusted core.memory.read<Node>(kept.address); }",
        ),
        (
            "trusted func f(kept: &mut Kept) uses(raw_memory, unchecked_init) {
                let node = trusted core.memory.read<Node>(kept.address);
                may_fail();
                trusted core.memory.write<Node>(kept.address, node);
            }",
            "may_fail()",
        ),
        (
            "trusted func f(buffer: std.memory.RawBuffer<Node>) uses(raw_memory, unchecked_init) { trusted core.memory.write<u32>(bytes(buffer.pointer.address), 7); }",
            "{ trusted core.memory.write<u32>(bytes(buffer.pointer.address), 7); }",
        ),
    ]);
}

#[test]
fn an_input_that_the_body_replaces_has_what_its_type_requires_before() {
    let found = errors(
        "trusted func f(mut kept: &mut Kept, other: &mut Kept) uses(raw_memory) {
            let node = trusted core.memory.read<Node>(kept.address);
            kept = other;
        }",
    );

    assert!(
        found.contains(&(DiagnosticKind::CheckingTrustedObligationNotProven, "kept = other".to_owned())),
        "{found:?}"
    );
}

#[test]
fn a_call_that_denies_what_a_type_requires_breaks_it() {
    assert_broken(&[
        (
            "trusted func f(resource: Resource) { trusted release(&resource); }",
            "{ trusted release(&resource); }",
        ),
        (
            "trusted func f(resource: Resource) -> Resource {
                trusted release(&resource);
                trusted release(&resource);
                panic(\"released twice\");
            }",
            "&resource",
        ),
    ]);
}

#[test]
fn a_value_is_usable_again_once_its_memory_is_restored() {
    assert_accepted(&[
        "trusted func f(kept: &mut Kept) uses(raw_memory, unchecked_init) {
            let node = trusted core.memory.read<Node>(kept.address);
            trusted core.memory.write<Node>(kept.address, node);
            use_kept(&kept.*);
        }",
        "trusted func f() uses(raw_memory, unchecked_init) {
            let kept = get();
            let node = trusted core.memory.read<Node>(kept.address);
            trusted core.memory.write<Node>(kept.address, node);
            may_fail();
            use_kept(&kept);
        }",
        "trusted func f(buffer: &mut std.memory.RawBuffer<Node>)
            requires(buffer.initialized > 1)
            uses(raw_memory, unchecked_init)
        {
            let nodes: &mut [Node] = trusted std.memory.initialized_slice_mut<Node>(buffer);
            let first = trusted core.memory.read<Node>(std.memory.address_of_mut<Node>(&mut nodes[0]));
            let second = trusted core.memory.read<Node>(std.memory.address_of_mut<Node>(&mut nodes[1]));

            trusted core.memory.write<Node>(std.memory.address_of_mut<Node>(&mut nodes[0]), second);
            trusted core.memory.write<Node>(std.memory.address_of_mut<Node>(&mut nodes[1]), first);

            let authorize = trusted lambda(pos pointer: DataPointer<Node>, pos count: usize)
                ensures(trusted core.memory.initialized_range_as<Node>(pointer = pointer, count = count))
                executes(pure, total) {};

            authorize(buffer.pointer.address, buffer.initialized);
        }",
    ]);
}

#[test]
fn memory_that_a_value_owns_stays_apart_from_what_the_body_borrows_or_stores_itself() {
    assert_accepted(&[
        "trusted func f(buffer: std.memory.RawBuffer<Node>, node: &mut Node) uses(raw_memory, unchecked_init) {
            let moved = trusted core.memory.read<Node>(std.memory.address_of_mut<Node>(node));
            use_buffer(&buffer);
            trusted core.memory.write<Node>(std.memory.address_of_mut<Node>(node), moved);
        }",
        "trusted func filled(pos address: DataPointer<u32>) -> (std.memory.RawBuffer<Node>)? { return none; }
        trusted func f() uses(raw_memory, unchecked_init) {
            let mut count: u32 = 0;
            let buffer: (std.memory.RawBuffer<Node>)? = filled(std.memory.address_of_mut<u32>(&mut count));
            trusted core.memory.write<u32>(std.memory.address_of_mut<u32>(&mut count), 1);

            match buffer
            {
                case ?owned { use_buffer(&owned); }
                case none {}
            }
        }",
    ]);
}

#[test]
fn storage_for_a_value_stays_valid_when_the_value_moves_out() {
    assert_accepted(&[
        "trusted func f(buffer: &mut std.memory.RawBuffer<Uninit<Node>>) -> Node
            requires(buffer.initialized > 0)
            uses(raw_memory)
        {
            let slots: &mut [Uninit<Node>] = trusted std.memory.initialized_slice_mut<Uninit<Node>>(buffer);
            let pointer = std.memory.uninit_pointer_mut<Node>(&mut slots[0]);

            let authorize = trusted lambda(pos pointer: DataPointer<Node>)
                ensures(
                    trusted core.memory.valid_read<Node>(pointer = pointer, count = 1),
                    trusted core.memory.aligned_for<Node>(pointer = pointer),
                    trusted core.memory.initialized_as<Node>(pointer = pointer),
                )
                executes(pure, total) {};

            authorize(pointer);

            return trusted core.memory.read<Node>(pointer);
        }",
    ]);
}

#[test]
fn a_destructor_may_break_what_its_own_type_requires_but_not_what_its_fields_require() {
    assert_accepted(&["struct Owner
        requires(
            trusted core.memory.valid_read<Node>(pointer = self.address, count = 1),
            trusted core.memory.aligned_for<Node>(pointer = self.address),
            trusted core.memory.initialized_as<Node>(pointer = self.address),
        )
    {
        address: DataPointer<Node>;
        other: Node;

        trusted destruct() uses(raw_memory)
        {
            let node = trusted core.memory.read<Node>(self.address);
        }
    }"]);

    let destructor = "trusted destruct() uses(raw_memory)
        {
            let node = trusted core.memory.read<Node>(self.inner.address);
        }";

    assert_broken(&[(&format!("struct Outer {{ inner: Ending; {destructor} }}"), destructor)]);
}
