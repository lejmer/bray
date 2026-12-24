use bray_diagnostics::{Diagnostic, DiagnosticKind, DiagnosticRelatedLocationKind};
use bray_source::SourceSpan;

use crate::raw_memory_refinements::std_memory_compilation;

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

/// Returns the kind and the source of each error in some functions after the header, with the source of the use or the
/// failure where a value has to satisfy its type.
fn errors(functions: &str) -> Vec<(DiagnosticKind, String, Option<String>)> {
    let source = format!("{HEADER}{functions}");

    errors_with(&source, |diagnostic, slice| {
        let required_at = diagnostic
            .related_locations()
            .iter()
            .find(|related| {
                matches!(
                    related.kind(),
                    DiagnosticRelatedLocationKind::TypeRequirementUse
                        | DiagnosticRelatedLocationKind::TypeRequirementFailure
                )
            })
            .map(|related| slice(related.span()));

        (diagnostic.kind(), primary(diagnostic, slice), required_at)
    })
}

/// Returns the kind and the source of each error in a module that uses the library's memory modules.
pub(crate) fn located_errors(source: &str) -> Vec<(DiagnosticKind, String)> {
    errors_with(source, |diagnostic, slice| (diagnostic.kind(), primary(diagnostic, slice)))
}

/// Describes each error in a module that uses the library's memory modules. The second argument of `describe` returns the
/// source of a span.
fn errors_with<T>(source: &str, describe: impl Fn(&Diagnostic, &dyn Fn(SourceSpan) -> String) -> T) -> Vec<T> {
    let compilation = std_memory_compilation(source);

    let slice = |span| {
        compilation
            .text_span(span)
            .range()
            .slice_str(source)
            .expect("the error lies in the test source")
            .to_owned()
    };

    compilation
        .check_diagnostics()
        .iter()
        .filter(|diagnostic| diagnostic.severity() == bray_diagnostics::SeverityKind::Error)
        .map(|diagnostic| describe(diagnostic, &slice))
        .collect()
}

fn primary(diagnostic: &Diagnostic, slice: &dyn Fn(SourceSpan) -> String) -> String {
    slice(diagnostic.primary_span().expect("the error has a source"))
}

/// Asserts that each function breaks what the type of a value requires, and reports the source that breaks it with the
/// source where the value has to satisfy it.
fn assert_broken(functions: &[(&str, &str, &str)]) {
    for (function, change, required_at) in functions {
        assert_eq!(
            errors(function),
            [(
                DiagnosticKind::CheckingTrustedObligationNotProven,
                (*change).to_owned(),
                Some((*required_at).to_owned())
            )],
            "{function}"
        );
    }
}

/// Asserts that a function has errors about trusted conditions at exactly these places. One place can lack several.
fn assert_unproven_at(function: &str, sources: &[&str]) {
    let mut found = located_errors(&format!("{HEADER}{function}"));

    found.dedup();

    let expected = sources
        .iter()
        .map(|source| (DiagnosticKind::CheckingTrustedObligationNotProven, (*source).to_owned()))
        .collect::<Vec<_>>();

    assert_eq!(found, expected, "{function}");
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

    // The second call says itself what its pointer has to lead to.
    for function in [
        format!("trusted func f(kept: Kept) uses(raw_memory, unchecked_init) {{ {move_twice}"),
        format!("trusted func f(kept: &mut Kept) uses(raw_memory, unchecked_init) {{ {move_twice}"),
        format!("trusted func f() uses(raw_memory, unchecked_init) {{ let kept = get(); {move_twice}"),
    ] {
        assert_eq!(
            errors(&function),
            [(
                DiagnosticKind::CheckingTrustedObligationNotProven,
                "core.memory.read<Node>(kept.address)".to_owned(),
                None
            )],
            "{function}"
        );
    }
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
            "core.memory.read<Node>(kept.address)",
            "&kept",
        ),
        (
            "trusted func f(kept: Kept) uses(raw_memory, unchecked_init) {
                trusted core.memory.write<u32>(bytes(kept.address), 7);
                use_kept(&kept);
                trusted core.memory.write<Node>(kept.address, make());
            }",
            "core.memory.write<u32>(bytes(kept.address), 7)",
            "&kept",
        ),
        (
            "trusted func f(maybe: Maybe, node: &mut Node) uses(raw_memory, unchecked_init) {
                let moved = trusted core.memory.read<Node>(std.memory.address_of_mut<Node>(node));
                use_maybe(&maybe);
                trusted core.memory.write<Node>(std.memory.address_of_mut<Node>(node), moved);
            }",
            "core.memory.read<Node>(std.memory.address_of_mut<Node>(node))",
            "&maybe",
        ),
    ]);
}

#[test]
fn a_value_ends_or_returns_to_its_caller_only_with_what_its_type_requires() {
    assert_broken(&[
        (
            "trusted func f(kept: Ending) uses(raw_memory) { let node = trusted core.memory.read<Node>(kept.address); }",
            "core.memory.read<Node>(kept.address)",
            "}",
        ),
        (
            "trusted func f(kept: &mut Kept) uses(raw_memory) { let node = trusted core.memory.read<Node>(kept.address); }",
            "core.memory.read<Node>(kept.address)",
            "}",
        ),
        (
            "trusted func f(kept: &mut Kept) uses(raw_memory, unchecked_init) {
                let node = trusted core.memory.read<Node>(kept.address);
                may_fail();
                trusted core.memory.write<Node>(kept.address, node);
            }",
            "core.memory.read<Node>(kept.address)",
            "may_fail()",
        ),
        (
            "trusted func f(buffer: std.memory.RawBuffer<Node>) uses(raw_memory, unchecked_init) { trusted core.memory.write<u32>(bytes(buffer.pointer.address), 7); }",
            "core.memory.write<u32>(bytes(buffer.pointer.address), 7)",
            "}",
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

    assert_eq!(
        found,
        [(
            DiagnosticKind::CheckingTrustedObligationNotProven,
            "core.memory.read<Node>(kept.address)".to_owned(),
            Some("}".to_owned())
        )]
    );
}

#[test]
fn a_call_that_denies_what_a_type_requires_breaks_it() {
    assert_broken(&[
        (
            "trusted func f(resource: Resource) { trusted release(&resource); }",
            "release(&resource)",
            "}",
        ),
        (
            "trusted func f(resource: Resource) -> Resource {
                trusted release(&resource);
                trusted release(&resource);
                panic(\"released twice\");
            }",
            "release(&resource)",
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

    assert_broken(&[(
        &format!("struct Outer {{ inner: Ending; {destructor} }}"),
        "core.memory.read<Node>(self.inner.address)",
        "}",
    )]);
}

#[test]
fn a_value_that_moved_away_no_longer_matters() {
    let pair = "struct Pair { first: Ending; second: Ending; } func end(pos kept: Ending) {}";
    let overwrite = "trusted core.memory.write<u32>(bytes(address), 7);";

    assert_accepted(&[
        &format!(
            "{pair} trusted func f(kept: Ending) uses(raw_memory, unchecked_init) {{
                let address = kept.address;
                end(kept);
                {overwrite}
            }}"
        ),
        &format!(
            "{pair} trusted func f(pair: Pair) uses(raw_memory, unchecked_init) {{
                let address = pair.first.address;
                end(pair.first);
                end(pair.second);
                {overwrite}
            }}"
        ),
    ]);

    let sometimes = format!(
        "{{
            let address = kept.address;
            if is_ended {{ end(kept); }}
            {overwrite}
        }}"
    );

    let one_left = format!(
        "{{
            let address = pair.first.address;
            end(pair.first);
            {overwrite}
        }}"
    );

    assert_broken(&[
        (
            &format!(
                "{pair} trusted func f(kept: Ending, is_ended: bool) uses(raw_memory, unchecked_init) {sometimes}"
            ),
            "core.memory.write<u32>(bytes(address), 7)",
            "}",
        ),
        // The other value may lead to the same memory.
        (
            &format!("{pair} trusted func f(pair: Pair) uses(raw_memory, unchecked_init) {one_left}"),
            "core.memory.write<u32>(bytes(address), 7)",
            "}",
        ),
    ]);
}

#[test]
fn values_inside_other_values_count_although_the_body_does_not_name_them() {
    let overwrite = "trusted core.memory.write<u32>(bytes(address), 7);";
    let body = format!("{{ {overwrite} }}");

    let declarations = "struct Pair { first: u32; second: Ending; }
        struct Owner { id: u32; nodes: std.memory.RawBuffer<Node>; }
        struct Generic<T> { value: T; }
        union Choice { Nothing; Something(value: Ending); }
        union Chain { End; More(value: Ending, next: box[Heap] Chain); }";

    let program = |ty: &str, body: &str| {
        format!(
            "{declarations} trusted func f(value: {ty}, address: DataPointer<Node>) \
             uses(raw_memory, unchecked_init) {body}"
        )
    };

    let holders = [
        "Pair",
        "(u32, Ending)",
        "Ending?",
        "[Ending; 2]",
        "Choice",
        "Chain",
        "Generic<Ending>",
        "box[Heap] Ending",
        "[(u32, Generic<Pair?>); 2]",
        "Owner",
    ];

    let broken = holders.map(|ty| program(ty, &body));

    let write = "core.memory.write<u32>(bytes(address), 7)";

    assert_broken(&broken.each_ref().map(|source| (source.as_str(), write, "}")));

    // Storage that may be empty is valid whatever it holds.
    assert_accepted(&[
        &program("Uninit<Ending>", &body),
        &program("Generic<u32>", &body),
    ]);

    let look = "func look<T>(pos value: &T) executes(pure, total) {}";

    let borrowed = [
        "&mut Pair",
        "&mut [Ending]",
        "&mut [Ending; 2]",
        "&Ending?",
        "&mut Owner",
    ]
    .map(|ty| {
        let body = format!("{{ look(&value.*); {overwrite} }}");

        format!("{look} {}", program(ty, &body))
    });

    assert_broken(&borrowed.each_ref().map(|source| (source.as_str(), write, "}")));
}

/// Values that own the memory of a node, and evidence that memory holds a value.
const OWNERS: &str = "
    struct Owner
        requires(
            trusted core.memory.valid_read<Node>(pointer = self.address, count = 1),
            trusted core.memory.valid_write<Node>(pointer = self.address, count = 1),
            trusted core.memory.aligned_for<Node>(pointer = self.address),
            trusted core.memory.initialized_as<Node>(pointer = self.address),
            trusted core.memory.owned_allocation(
                pointer = core.memory.byte_address<Node>(self.address),
                bytes = 4,
                align = 4,
            ),
        )
    {
        address: DataPointer<Node>;
    }

    struct Slots { mut free: std.memory.RawBuffer<Uninit<Node>>; mut used: Owner; }

    trusted func look<T>(pos pointer: DataPointer<T>)
        ensures(
            trusted core.memory.valid_read<T>(pointer = pointer, count = 1),
            trusted core.memory.valid_write<T>(pointer = pointer, count = 1),
            trusted core.memory.aligned_for<T>(pointer = pointer),
            trusted core.memory.initialized_as<T>(pointer = pointer),
        )
        executes(pure, total) {}

    func use_owner(pos owner: &Owner) executes(pure, total) {}

";

#[test]
fn a_value_never_lies_in_the_memory_that_its_type_describes() {
    assert_accepted(&[
        &format!(
            "{OWNERS} trusted func f(owner: Owner, pointer: DataPointer<Owner>) uses(raw_memory, unchecked_init) {{
                look(pointer);
                trusted core.memory.write<Owner>(pointer, owner);
            }}"
        ),
        &format!(
            "{OWNERS} trusted func f(pointer: DataPointer<Owner>)
                uses(raw_memory, unchecked_init, layout_reinterpret)
            {{
                look(pointer);
                let owner = trusted core.memory.read<Owner>(pointer);
                let words = trusted std.memory.reinterpret<u32, Owner>(pointer);
                look(words);
                trusted core.memory.write<u32>(words, 7);
            }}"
        ),
    ]);
}

#[test]
fn values_that_exist_at_the_same_time_own_different_memory() {
    let program = |input: &str, address: &str, used: &str| {
        format!(
            "{OWNERS} trusted func f({input}, i: usize, j: usize) requires(i < 2, j < 2)
                uses(raw_memory, unchecked_init, layout_reinterpret)
            {{
                let address = {address};
                let words = trusted std.memory.reinterpret<u32, Node>(address);
                look(words);
                trusted core.memory.write<u32>(words, 7);
                use_owner({used});
                trusted core.memory.write<Node>(address, make());
            }}"
        )
    };

    let take = |index: &str| {
        format!(
            "{OWNERS} trusted func f(slots: &mut Slots, index: usize) -> Node
                requires(slots.free.initialized > index, slots.free.initialized > 0)
                uses(raw_memory)
            {{
                let free: &mut [Uninit<Node>] =
                    trusted std.memory.initialized_slice_mut<Uninit<Node>>(&mut slots.free);
                let pointer = std.memory.uninit_pointer_mut<Node>(&mut free[{index}]);
                look(pointer);
                return trusted core.memory.read<Node>(pointer);
            }}"
        )
    };

    assert_accepted(&[
        &program("a: Owner, b: Owner", "a.address", "&b"),
        &program("pair: (Owner, Owner)", "pair.0.address", "&pair.1"),
        &take("0"),
        &take("index"),
    ]);

    // Two shared references may lead to one value, and two indexes to one element.
    assert_unproven_at(
        &program("a: &Owner, b: &Owner", "a.address", "b"),
        &["core.memory.write<u32>(words, 7)"],
    );

    let elements = located_errors(&format!(
        "{HEADER}{}",
        program("pair: [Owner; 2]", "pair[i].address", "&pair[j]")
    ));

    assert!(
        elements.contains(&(
            DiagnosticKind::CheckingTrustedObligationNotProven,
            "core.memory.write<u32>(words, 7)".to_owned()
        )),
        "{elements:?}"
    );
}

#[test]
fn a_value_that_moved_to_another_place_still_owns_its_memory() {
    let body = "{
        let address = pair.first.address;
        let first = std.memory.replace<Owner>(&mut pair.first, get_owner());
        let second = std.memory.replace<Owner>(&mut pair.second, first);
        pair.first = second;
        let words = trusted std.memory.reinterpret<u32, Node>(address);
        look(words);
        trusted core.memory.write<u32>(words, 7);
    }";

    let source = format!(
        "{OWNERS}
        struct Pair {{ mut first: Owner; mut second: Owner; }}
        trusted func get_owner() -> Owner {{ panic(\"no owner\"); }}
        trusted func f(pair: &mut Pair) uses(raw_memory, unchecked_init, layout_reinterpret) {body}"
    );

    assert_broken(&[(&source, "core.memory.write<u32>(words, 7)", "}")]);
}

/// Memory for a pointer to a node, and calls that change only what their inputs lead to.
const CELLS: &str = "
    trusted func cell(pos memory: DataPointer<u8>) -> DataPointer<DataPointer<Node>>
        executes(pure, total)
        uses(layout_reinterpret)
    {
        return trusted std.memory.reinterpret<DataPointer<Node>, u8>(memory);
    }

    trusted const func fill(pos cell: DataPointer<DataPointer<Node>>, pos value: DataPointer<Node>) {}

    trusted const func change(pos cell: DataPointer<DataPointer<Node>>) {}
";

#[test]
fn a_value_read_back_from_memory_leads_where_it_led_before() {
    let program = |body: &str| {
        format!(
            "{OWNERS} trusted func f(kept: Kept) uses(manual_alloc, raw_memory, unchecked_init, layout_reinterpret) {{
                let address = kept.address;
                let raw = trusted core.memory.allocate(bytes = 8, align = 8);
                let memory = trusted std.memory.reinterpret<Kept, u8>(raw);
                look(memory);
                trusted core.memory.write<Kept>(memory, kept);
                let back = trusted core.memory.read<Kept>(memory);
                {body}
            }}"
        )
    };

    assert_accepted(&[
        &program("use_kept(&back); trusted core.memory.deallocate(raw, bytes = 8, align = 8);"),
        &program(
            "let node = trusted core.memory.read<Node>(back.address);
             trusted core.memory.write<Node>(back.address, node);
             use_kept(&back);",
        ),
    ]);

    assert_unproven_at(
        &program(
            "look(address);
             let first = trusted core.memory.read<Node>(address);
             let second = trusted core.memory.read<Node>(back.address);
             trusted core.memory.write<Node>(back.address, first);",
        ),
        &["core.memory.read<Node>(back.address)"],
    );
}

#[test]
fn a_call_changes_what_the_pointers_in_its_memory_lead_to() {
    let program = |stored: &str, changed: &str| {
        format!(
            "{OWNERS} {CELLS} trusted func f(node: DataPointer<Node>) uses(manual_alloc, raw_memory, unchecked_init) {{
                let first = cell(trusted core.memory.allocate(bytes = 8, align = 8));
                let second = cell(trusted core.memory.allocate(bytes = 8, align = 8));
                look(first);
                look(second);
                {stored}
                look(node);
                change({changed});
                let value = trusted core.memory.read<Node>(node);
            }}"
        )
    };

    // The node stays as it is when the call gets other memory.
    assert_accepted(&[&program(
        "trusted core.memory.write<DataPointer<Node>>(first, node);",
        "second",
    )]);

    let stores = [
        "trusted core.memory.write<DataPointer<Node>>(first, node);",
        "trusted core.memory.write<DataPointer<Node>>(second, core.memory.null<Node>());
         fill(first, node);",
        "trusted core.memory.write<DataPointer<Node>>(second, node);
         let loaded = trusted core.memory.read<DataPointer<Node>>(second);
         trusted core.memory.write<DataPointer<Node>>(first, loaded);",
    ];

    for stored in stores {
        assert_unproven_at(&program(stored, "first"), &["core.memory.read<Node>(node)"]);
    }
}

#[test]
fn memory_holds_only_what_an_earlier_store_left_there() {
    let program = |before: &str, after: &str| {
        format!(
            "{OWNERS} {CELLS} trusted func f(node: DataPointer<Node>, is_kept: bool)
                uses(manual_alloc, raw_memory, unchecked_init)
            {{
                let memory = cell(trusted core.memory.allocate(bytes = 8, align = 8));
                look(memory);
                look(node);
                {before}
                change(memory);
                let value = trusted core.memory.read<Node>(node);
                {after}
            }}"
        )
    };

    let store = "trusted core.memory.write<DataPointer<Node>>(memory, node);";

    assert_accepted(&[
        &program(
            "let mut count: u32 = 0; while count < 2 { count += 1; }",
            &format!("look(memory); {store}"),
        ),
        &program(&format!("if is_kept {{ {store} return; }}"), ""),
    ]);

    assert_unproven_at(
        &program(&format!("if is_kept {{ {store} }}"), ""),
        &["core.memory.read<Node>(node)"],
    );
}

#[test]
fn a_pointer_from_a_call_may_lead_to_memory_that_other_code_got() {
    let program = |given: &str| {
        format!(
            "{OWNERS}
            trusted func keep(pos pointer: DataPointer<Node>) {{}}
            trusted func give() -> DataPointer<Node> {{ return core.memory.null<Node>(); }}
            trusted const func change(pos pointer: DataPointer<Node>) {{}}
            trusted func f() uses(manual_alloc, raw_memory, layout_reinterpret) {{
                let raw = trusted core.memory.allocate(bytes = 4, align = 4);
                let node = trusted std.memory.reinterpret<Node, u8>(raw);
                {given}
                let other = give();
                look(node);
                change(other);
                let value = trusted core.memory.read<Node>(node);
            }}"
        )
    };

    assert_accepted(&[&program("")]);
    assert_unproven_at(&program("keep(node);"), &["core.memory.read<Node>(node)"]);
}

#[test]
fn an_input_pointer_may_lead_to_the_memory_of_another() {
    let program = |requirement: &str| {
        format!(
            "{OWNERS} trusted func f(pos first: DataPointer<Node>, pos second: DataPointer<Node>)
                requires(
                    trusted core.memory.valid_read<Node>(pointer = first, count = 1),
                    trusted core.memory.aligned_for<Node>(pointer = first),
                    trusted core.memory.initialized_as<Node>(pointer = first),
                    trusted core.memory.valid_read<Node>(pointer = second, count = 1),
                    trusted core.memory.aligned_for<Node>(pointer = second),
                    trusted core.memory.initialized_as<Node>(pointer = second),
                    {requirement}
                )
                ensures(
                    !trusted core.memory.initialized_as<Node>(pointer = first),
                    !trusted core.memory.initialized_as<Node>(pointer = second),
                )
                uses(raw_memory)
            {{
                let one = trusted core.memory.read<Node>(first);
                let two = trusted core.memory.read<Node>(second);
            }}"
        )
    };

    assert_unproven_at(&program(""), &["core.memory.read<Node>(second)"]);

    assert_accepted(&[&program(
        "trusted core.memory.non_overlapping<Node>(left = first, left_count = 1, right = second, right_count = 1)",
    )]);
}

#[test]
fn an_array_that_gave_all_of_its_elements_away_no_longer_matters() {
    let program = |ends: &str| {
        let body = format!(
            "{{
                let address = pair[0].address;
                let [first, second] = pair;
                {ends}
                trusted core.memory.write<u32>(bytes(address), 7);
            }}"
        );

        format!(
            "func end(pos kept: Ending) {{}}
             trusted func f(pair: [Ending; 2]) uses(raw_memory, unchecked_init) {body}"
        )
    };

    assert_accepted(&[&program("end(first); end(second);")]);

    assert_broken(&[(&program("end(first);"), "core.memory.write<u32>(bytes(address), 7)", "}")]);
}
