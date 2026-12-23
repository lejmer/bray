use crate::test_support::compilation;
use bray_diagnostics::{DiagnosticKind, SeverityKind};
use bray_messages::DiagnosticRenderer;

const HEADER: &str = "trusted module app;\nusing core.memory;\ntrusted predicate witnessed();\n";

/// What a shared borrow of `pointer.*` needs.
const SHARED: &str = "
        trusted core.memory.valid_read<u32>(pointer = pointer, count = 1),
        trusted core.memory.aligned_for<u32>(pointer = pointer),
        trusted core.memory.initialized_as<u32>(pointer = pointer),
        trusted core.memory.shared_alias_valid<u32>(pointer = pointer, count = 1),
        trusted core.memory.epoch_current<u32>(pointer = pointer, count = 1),
        trusted core.memory.synchronized_access<u32>(pointer = pointer, count = 1),
        trusted core.memory.movement_stable<u32>(pointer = pointer, count = 1),
        trusted core.memory.finalization_pending<u32>(pointer = pointer, count = 1),";

const BORROW_CONDITIONS: [&str; 8] = [
    "aligned_for<u32>(pointer)",
    "epoch_current<u32>(pointer, 1)",
    "finalization_pending<u32>(pointer, 1)",
    "initialized_as<u32>(pointer)",
    "movement_stable<u32>(pointer, 1)",
    "shared_alias_valid<u32>(pointer, 1)",
    "synchronized_access<u32>(pointer, 1)",
    "valid_read<u32>(pointer, 1)",
];

/// Checks a module and returns each error as its kind, the source it names and its message.
fn errors(body: &str) -> Vec<String> {
    let source = format!("{HEADER}{body}");
    let renderer = DiagnosticRenderer::english();
    let compilation = compilation(&source);

    compilation
        .check_diagnostics()
        .iter()
        .filter(|diagnostic| diagnostic.severity() == SeverityKind::Error)
        .map(|diagnostic| {
            let range = compilation.text_span(diagnostic.primary_span().expect("the error names source"));
            let named = &source[range.start().bytes() as usize..range.end().bytes() as usize];

            format!("{:?} `{named}`: {}", diagnostic.kind(), renderer.render(diagnostic).message())
        })
        .collect()
}

/// Asserts that the errors are exactly the requirements that the source `named` doesn't prove, in any order.
fn assert_unproven(found: Vec<String>, named: &str, requirements: &[&str]) {
    let mut found = found;

    let mut expected = requirements
        .iter()
        .map(|requirement| unproven(named, requirement))
        .collect::<Vec<_>>();

    found.sort_unstable();
    expected.sort_unstable();

    assert_eq!(found, expected);
}

fn unproven(named: &str, requirement: &str) -> String {
    format!(
        "{:?} `{named}`: cannot establish call requirement `{requirement}`",
        DiagnosticKind::CheckingTrustedObligationNotProven
    )
}

#[test]
fn reading_a_raw_place_needs_what_reading_the_pointer_needs() {
    let found = errors(
        "trusted func get(pos pointer: DataPointer<u32>) -> u32
    requires(
        trusted core.memory.valid_read<u32>(pointer = pointer, count = 1),
        trusted core.memory.aligned_for<u32>(pointer = pointer),
        trusted core.memory.initialized_as<u32>(pointer = pointer),
    )
    uses(raw_memory)
{
    return trusted pointer.*;
}

trusted func unproven(pos pointer: DataPointer<u32>) -> u32 uses(raw_memory) {
    return trusted pointer.*;
}
",
    );

    assert_unproven(
        found,
        "pointer.*",
        &[
            "initialized_as<u32>(pointer)",
            "valid_read<u32>(pointer, 1)",
            "aligned_for<u32>(pointer)",
        ],
    );
}

#[test]
fn assigning_a_raw_place_needs_what_writing_the_pointer_needs() {
    let found = errors(
        "trusted func set(pos pointer: DataPointer<u32>)
    requires(
        trusted core.memory.valid_write<u32>(pointer = pointer, count = 1),
        trusted core.memory.aligned_for<u32>(pointer = pointer),
        trusted core.memory.initialized_as<u32>(pointer = pointer),
    )
    uses(raw_memory)
{
    trusted pointer.* = 3;
}

trusted func unproven(pos pointer: DataPointer<u32>) uses(raw_memory) {
    trusted pointer.* = 3;
}
",
    );

    assert_unproven(
        found,
        "pointer.*",
        &[
            "initialized_as<u32>(pointer)",
            "aligned_for<u32>(pointer)",
            "valid_write<u32>(pointer, 1)",
        ],
    );
}

#[test]
fn borrowing_a_raw_place_needs_the_conditions_of_a_borrow() {
    let found = errors(&format!(
        "trusted func look(pos pointer: DataPointer<u32>) -> u32
    requires({SHARED}
    )
    uses(raw_memory, unchecked_alias)
{{
    let value: &u32 = trusted &pointer.*;

    return value.*;
}}

trusted func unproven(pos pointer: DataPointer<u32>) -> u32 uses(raw_memory, unchecked_alias) {{
    let value: &u32 = trusted &pointer.*;

    return value.*;
}}
"
    ));

    assert_unproven(found, "&pointer.*", &BORROW_CONDITIONS);
}

#[test]
fn an_unproven_raw_borrow_in_an_argument_is_reported() {
    for borrow in ["trusted &pointer.*", "&trusted(pointer.*)"] {
        let found = errors(&format!(
            "trusted func unproven(pos pointer: DataPointer<u32>) uses(raw_memory, unchecked_alias) {{
    _ = core.memory.address_of<u32>({borrow});
}}
"
        ));

        assert_unproven(found, borrow, &BORROW_CONDITIONS);
    }
}

#[test]
fn a_mutable_borrow_of_a_raw_place_needs_write_and_exclusive_access() {
    let found = errors(
        "trusted func bump(pos pointer: DataPointer<u32>) uses(raw_memory, unchecked_alias) {
    let value: &mut u32 = trusted &mut pointer.*;

    value.* = 4;
}
",
    );

    let exclusive = unproven("&mut pointer.*", "exclusive_alias_valid<u32>(pointer, 1)");
    let write = unproven("&mut pointer.*", "valid_write<u32>(pointer, 1)");
    let read = unproven("&mut pointer.*", "valid_read<u32>(pointer, 1)");

    assert!(
        found.contains(&exclusive) && found.contains(&write) && !found.contains(&read),
        "{found:#?}"
    );
}

#[test]
fn raw_places_need_the_raw_memory_capability_and_borrows_need_unchecked_alias() {
    let found = errors(&format!(
        "trusted func get(pos pointer: DataPointer<u32>) -> u32
    requires({SHARED}
    )
{{
    return trusted pointer.*;
}}

trusted func look(pos pointer: DataPointer<u32>) -> u32
    requires({SHARED}
    )
    uses(raw_memory)
{{
    let value: &u32 = trusted &pointer.*;

    return value.*;
}}
"
    ));

    assert_eq!(found.len(), 2, "{found:#?}");

    assert!(
        found[0].contains("raw_memory") && found[1].contains("unchecked_alias"),
        "{found:#?}"
    );
}

#[test]
fn a_borrow_of_a_raw_place_depends_on_the_root_of_the_pointer() {
    let found = errors(&format!(
        "trusted func look(pos pointer: DataPointer<u32>, pos other: DataPointer<u32>) -> u32
    requires({SHARED}
    )
    uses(raw_memory, unchecked_alias)
{{
    let mut current = pointer;
    let value: &u32 = trusted &current.*;

    current = other;

    return value.*;
}}
"
    ));

    assert_eq!(found.len(), 1, "{found:#?}");
    assert!(found[0].starts_with("CheckingConflictingBorrow `current`"), "{found:#?}");
}

#[test]
fn a_trusted_declaration_returns_a_borrow_of_a_raw_place_with_its_declared_dependency() {
    let found = errors(&format!(
        "struct Slot {{ pointer: DataPointer<u32>; }}

trusted func value(pos slot: &Slot) -> &u32
    requires({}
    )
    uses(raw_memory, unchecked_alias)
{{
    let pointer = slot.pointer;

    return trusted &pointer.*;
}}
",
        SHARED.replace("pointer = pointer", "pointer = slot.pointer")
    ));

    assert!(found.is_empty(), "{found:#?}");
}

#[test]
fn a_value_that_holds_a_borrow_of_a_raw_place_depends_only_on_what_its_declaration_says() {
    let came_in = "let pointer = owned(address);";
    let borrowed = "core.memory.address_of<u32>(trusted &pointer.*)";

    // The declaration vouches for the target of a pointer that came in, but the body's own storage ends with it. A
    // result that holds the pointer itself depends on more than the borrow of its target.
    for (setup, target, expected) in [
        (came_in, borrowed, None),
        (
            "let mut own: u32 = 1; let pointer = owned(core.memory.address_of_mut<u32>(&mut own));",
            borrowed,
            Some("CheckingEscapingStorageDependency"),
        ),
        (
            "let pointer = owned(address); let read = core.memory.address_of<u32>(trusted &pointer.*);",
            "pointer",
            Some("CheckingUndeclaredResultBorrow"),
        ),
    ] {
        let found = errors(&format!(
            "struct Shared {{ target: DataPointer<u32>; }}

trusted func shared(pos address: DataPointer<u32>) -> Shared borrows() uses(raw_memory, unchecked_alias)
{{
    let owned = trusted lambda(pos pointer: DataPointer<u32>) -> DataPointer<u32>
        ensures({}
        )
    {{
        return pointer;
    }};

    {setup}

    return {{ target = {target} }};
}}
",
            SHARED.replace("pointer = pointer", "pointer = result")
        ));

        match expected {
            None => assert!(found.is_empty(), "{found:#?}"),
            Some(expected) => {
                assert_eq!(found.len(), 1, "{found:#?}");
                assert!(found[0].starts_with(expected), "{found:#?}");
            }
        }
    }
}

#[test]
fn an_entry_for_what_a_pointer_leads_to_does_not_cover_the_pointer_itself() {
    for (entry, expected) in [
        ("pointer", None),
        ("pointer.*", Some("CheckingUndeclaredResultBorrow `return pointer`")),
    ] {
        let found = errors(&format!(
            "func unchanged(pos pointer: DataPointer<u32>) -> DataPointer<u32> borrows({entry}) {{ return pointer; }}"
        ));

        match expected {
            None => assert!(found.is_empty(), "{found:#?}"),
            Some(expected) => {
                assert_eq!(found.len(), 1, "{found:#?}");
                assert!(found[0].starts_with(expected), "{found:#?}");
            }
        }
    }
}

#[test]
fn the_declarations_behind_raw_places_cannot_be_named() {
    let found = errors(
        "trusted func look(pos pointer: DataPointer<u32>) -> &u32 uses(raw_memory, unchecked_alias) {
    return trusted core.memory.borrow_raw_place<u32>(&pointer, pointer);
}
",
    );

    assert!(
        found.first().is_some_and(|error| error.starts_with("BindingUnresolvedName")),
        "{found:#?}"
    );
}

#[test]
fn a_compound_assignment_to_a_raw_place_needs_what_reading_and_assigning_need() {
    let found = errors(
        "trusted func bump(pos pointer: DataPointer<u32>)
    requires(
        trusted core.memory.valid_read<u32>(pointer = pointer, count = 1),
        trusted core.memory.valid_write<u32>(pointer = pointer, count = 1),
        trusted core.memory.aligned_for<u32>(pointer = pointer),
        trusted core.memory.initialized_as<u32>(pointer = pointer),
    )
    uses(raw_memory)
{
    trusted pointer.* += 1;
}

trusted func unproven(pos pointer: DataPointer<u32>) uses(raw_memory) {
    trusted pointer.* += 1;
}
",
    );

    assert_unproven(
        found,
        "pointer.*",
        &[
            "initialized_as<u32>(pointer)",
            "valid_read<u32>(pointer, 1)",
            "aligned_for<u32>(pointer)",
            "valid_write<u32>(pointer, 1)",
        ],
    );
}

#[test]
fn a_field_of_a_raw_place_needs_what_the_whole_target_needs() {
    let found = errors(
        "struct Pair { left: u32; right: u32; }

trusted func left(pos pointer: DataPointer<Pair>) -> u32 uses(raw_memory) {
    return trusted pointer.*.left;
}
",
    );

    assert_unproven(
        found,
        "pointer.*",
        &[
            "valid_read<app.Pair>(pointer, 1)",
            "aligned_for<app.Pair>(pointer)",
            "initialized_as<app.Pair>(pointer)",
        ],
    );
}

#[test]
fn each_raw_place_in_a_nested_access_names_its_own_pointer() {
    let mut found = errors(
        "trusted func get(pos pointer: DataPointer<DataPointer<u32>>) -> u32 uses(raw_memory) {
    return trusted pointer.*.*;
}
",
    );

    let mut expected = [
        unproven("pointer.*", "valid_read<DataPointer<u32>>(pointer, 1)"),
        unproven("pointer.*", "aligned_for<DataPointer<u32>>(pointer)"),
        unproven("pointer.*", "initialized_as<DataPointer<u32>>(pointer)"),
        unproven("pointer.*.*", "valid_read<u32>(pointer.*, 1)"),
        unproven("pointer.*.*", "aligned_for<u32>(pointer.*)"),
        unproven("pointer.*.*", "initialized_as<u32>(pointer.*)"),
    ];

    found.sort_unstable();
    expected.sort_unstable();

    assert_eq!(found, expected);
}

#[test]
fn a_local_pointer_is_named_by_its_binding() {
    let found = errors(
        "trusted func get(pos pointer: DataPointer<u32>) -> u32 uses(raw_memory) {
    let element = pointer;

    return trusted element.*;
}
",
    );

    assert_unproven(
        found,
        "element.*",
        &[
            "valid_read<u32>(element, 1)",
            "aligned_for<u32>(element)",
            "initialized_as<u32>(element)",
        ],
    );
}

/// What reading or changing any of `count` elements from `pointer` on needs.
const ELEMENTS: &str = "
        trusted core.memory.valid_read<u32>(pointer = pointer, count = count),
        trusted core.memory.valid_write<u32>(pointer = pointer, count = count),
        trusted core.memory.aligned_for<u32>(pointer = pointer),
        trusted core.memory.initialized_range_as<u32>(pointer = pointer, count = count),";

/// What borrowing any of `count` elements from `pointer` on needs, past what reading them needs.
const SHARED_ELEMENTS: &str = "
        trusted core.memory.shared_alias_valid<u32>(pointer = pointer, count = count),
        trusted core.memory.epoch_current<u32>(pointer = pointer, count = count),
        trusted core.memory.synchronized_access<u32>(pointer = pointer, count = count),
        trusted core.memory.movement_stable<u32>(pointer = pointer, count = count),
        trusted core.memory.finalization_pending<u32>(pointer = pointer, count = count),";

#[test]
fn an_element_needs_what_the_pointer_shows_for_more_elements() {
    let found = errors(&format!(
        "trusted func get(pos pointer: DataPointer<u32>, count: usize, index: usize) -> u32
    requires(index < count, {ELEMENTS})
    uses(raw_memory)
{{
    return trusted pointer[index];
}}

trusted func set(pos pointer: DataPointer<u32>, count: usize, index: usize, value: u32)
    requires(index < count, {ELEMENTS})
    uses(raw_memory)
{{
    trusted pointer[index] = value;
    trusted pointer[index] += 1;
}}

trusted func outside(pos pointer: DataPointer<u32>, count: usize, index: usize) -> u32
    requires({ELEMENTS})
    uses(raw_memory)
{{
    return trusted pointer[index];
}}
"
    ));

    assert_unproven(
        found,
        "pointer[index]",
        &[
            "valid_read<u32>(offset(pointer, index), 1)",
            "initialized_as<u32>(offset(pointer, index))",
        ],
    );
}

#[test]
fn a_loop_reads_each_element_below_the_count() {
    let found = errors(&format!(
        "trusted func total(pos pointer: DataPointer<u32>, count: usize) -> u64
    requires({ELEMENTS})
    uses(raw_memory)
{{
    let mut sum: u64 = 0;
    let mut index: usize = 0;

    while index < count {{
        sum += trusted pointer[index] as u64;
        index += 1;
    }}

    return sum;
}}
"
    ));

    assert_eq!(found, Vec::<String>::new());
}

#[test]
fn an_element_before_the_pointer_is_not_among_its_elements() {
    let found = errors(&format!(
        "trusted func before(pos pointer: DataPointer<u32>, count: usize) -> u32
    requires(count > 1, {ELEMENTS})
    uses(raw_memory)
{{
    return trusted core.memory.offset<u32>(pointer, elements = -1)[0];
}}
"
    ));

    assert_unproven(
        found,
        "core.memory.offset<u32>(pointer, elements = -1)[0]",
        &[
            "valid_read<u32>(offset(core.memory.offset<u32>(pointer, elements = -1), 0), 1)",
            "initialized_as<u32>(offset(core.memory.offset<u32>(pointer, elements = -1), 0))",
        ],
    );
}

#[test]
fn a_range_borrow_needs_what_the_pointer_shows_for_its_elements() {
    let found = errors(&format!(
        "trusted func window(pos pointer: DataPointer<u32>, count: usize, start: usize, end: usize) -> usize
    requires(start <= end, end <= count, {ELEMENTS}{SHARED_ELEMENTS})
    uses(raw_memory, unchecked_alias)
{{
    let items = trusted &pointer[start..end];

    return items.length();
}}

trusted func unbounded(pos pointer: DataPointer<u32>, count: usize, start: usize, end: usize) -> usize
    requires(end <= count, {ELEMENTS}{SHARED_ELEMENTS})
    uses(raw_memory, unchecked_alias)
{{
    let items = trusted &pointer[start..end];

    return items.length();
}}
"
    ));

    assert_eq!(
        found,
        [format!(
            "{:?} `&pointer[start..end]`: cannot establish call requirement `(start <= end)`",
            DiagnosticKind::CheckingRequirementNotProven
        )]
    );
}

#[test]
fn a_range_borrow_names_its_bounds_where_it_falls_short() {
    let found = errors(&format!(
        "trusted func window(pos pointer: DataPointer<u32>, count: usize, start: usize, end: usize) -> usize
    requires(start <= end, {ELEMENTS}{SHARED_ELEMENTS})
    uses(raw_memory, unchecked_alias)
{{
    let items = trusted &pointer[start..end];

    return items.length();
}}
"
    ));

    assert_unproven(
        found,
        "&pointer[start..end]",
        &[
            "valid_read<u32>(offset(pointer, start), (end - start))",
            "initialized_range_as<u32>(offset(pointer, start), (end - start))",
            "shared_alias_valid<u32>(offset(pointer, start), (end - start))",
            "epoch_current<u32>(offset(pointer, start), (end - start))",
            "synchronized_access<u32>(offset(pointer, start), (end - start))",
            "movement_stable<u32>(offset(pointer, start), (end - start))",
            "finalization_pending<u32>(offset(pointer, start), (end - start))",
        ],
    );
}

#[test]
fn a_mutable_range_borrow_needs_exclusive_elements() {
    let found = errors(&format!(
        "trusted func whole(pos pointer: DataPointer<u32>, count: usize) -> usize
    requires(
        {ELEMENTS}
        trusted core.memory.exclusive_alias_valid<u32>(pointer = pointer, count = count),
        trusted core.memory.epoch_current<u32>(pointer = pointer, count = count),
        trusted core.memory.synchronized_access<u32>(pointer = pointer, count = count),
        trusted core.memory.movement_stable<u32>(pointer = pointer, count = count),
        trusted core.memory.finalization_pending<u32>(pointer = pointer, count = count),
    )
    uses(raw_memory, unchecked_alias)
{{
    let items = trusted &mut pointer[0..count];

    return items.length();
}}
"
    ));

    assert_eq!(found, Vec::<String>::new());
}

#[test]
fn a_borrow_through_a_pointer_outlives_the_pointer_variable() {
    let found = errors(&format!(
        "trusted func get(pos owner: &u32, pos pointer: DataPointer<u32>) -> &u32
    requires({SHARED}
    )
    uses(raw_memory, unchecked_alias)
{{
    {{
        let local = pointer;

        return trusted &local.*;
    }};
}}
"
    ));

    assert_eq!(found, Vec::<String>::new());
}

#[test]
fn borrowing_through_a_pointer_does_not_copy_it() {
    let found = errors(&format!(
        "trusted predicate slot(owner: &DataPointer<u32>);

trusted func get(pos owner: &DataPointer<u32>) -> &u32
    requires(trusted slot(owner = owner))
    uses(raw_memory, unchecked_alias)
{{
    let pointer = trusted core.memory.read<DataPointer<u32>>(core.memory.address_of<DataPointer<u32>>(owner));

    let permit = trusted lambda(pos owner: &DataPointer<u32>, pos pointer: DataPointer<u32>)
        requires(trusted slot(owner = owner))
        ensures({SHARED}
        )
        executes(pure, total) {{}};

    trusted permit(owner, pointer);

    return trusted &pointer.*;
}}
"
    ));

    assert_eq!(found, Vec::<String>::new());
}
