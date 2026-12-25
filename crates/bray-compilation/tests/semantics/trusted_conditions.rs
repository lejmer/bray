use bray_testing::assert_goal_state_diagnostic_kind;

use crate::support::fixtures::source_errors;
use crate::test_support::{CLEANUP_TAKEOVER_SOURCE, compilation};
use bray_diagnostics::{DiagnosticKind, DiagnosticRelatedLocationKind, SeverityKind};

const DECLARATIONS: &str = r#"
trusted module app;

using core.memory;
using core.target;
using core.atomic;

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
pub(super) fn assert_unproven(body: &str, expected: &[(&str, &[&str])]) {
    let source = format!("{DECLARATIONS}{body}");
    let application = compilation(&source);
    let diagnostics = application.check_diagnostics();

    let text = |span: bray_source::SourceSpan| {
        application
            .text_span(span)
            .range()
            .slice_str(&source)
            .expect("the span lies in the source")
    };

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

            (application.text_span(span).start().bytes(), text(span), ends)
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
    writable(pointer);
    trusted core.memory.write<u8>(pointer, 1);

    return trusted core.memory.read<u8>(pointer);
}

trusted func never_written(pos pointer: DataPointer<u8>) -> u8 uses(raw_memory)
{
    writable(pointer);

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

    writable(pointer);
    trusted core.memory.write<Payload>(pointer, { value = 1 });

    let first = trusted core.memory.read<Payload>(alias);
    let second = trusted core.memory.read<Payload>(pointer);
}

trusted func written_again(pos pointer: DataPointer<Payload>) uses(raw_memory, unchecked_init)
{
    let alias = pointer;

    writable(pointer);
    trusted core.memory.write<Payload>(pointer, { value = 1 });

    let first = trusted core.memory.read<Payload>(alias);

    trusted core.memory.write<Payload>(alias, { value = 2 });

    let second = trusted core.memory.read<Payload>(pointer);
}

trusted func copied(pos pointer: DataPointer<u8>) -> u8 uses(raw_memory, unchecked_init)
{
    writable(pointer);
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
    let pointer = trusted core.memory.allocate(bytes = 1, align = 1);
    let alias = pointer;

    if core.memory.is_null<u8>(pointer) { return; }

    writable(pointer);
    trusted core.memory.deallocate(pointer = alias, bytes = 1, align = 1);
    trusted core.memory.write<u8>(pointer, 1);
}

trusted func on_each_path(pos condition: bool) uses(manual_alloc, raw_memory, unchecked_init)
{
    let pointer = trusted core.memory.allocate(bytes = 1, align = 1);

    if core.memory.is_null<u8>(pointer) { return; }

    writable(pointer);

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
        trusted core.memory.cleanup_resolved(pointer = left, count = 8),
        trusted core.memory.cleanup_resolved(pointer = right, count = 8),
        trusted core.memory.valid_write<u8>(pointer = left, count = 1),
        trusted core.memory.aligned_for<u8>(pointer = left),
    )
    ensures(
        !condition || !trusted core.memory.owned_allocation(pointer = left, bytes = 8, align = 8),
        !condition || !trusted core.memory.cleanup_resolved(pointer = left, count = 8),
        !condition || !trusted core.memory.valid_write<u8>(pointer = left, count = 1),
        condition || !trusted core.memory.owned_allocation(pointer = right, bytes = 8, align = 8),
        condition || !trusted core.memory.cleanup_resolved(pointer = right, count = 8),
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

    writable(pointer);
    trusted core.memory.write<Payload>(pointer, { value = 1 });
    rewrite(&mut other);
    reads(&other);

    let moved = trusted core.memory.read<Payload>(pointer);
}

trusted func handed_over(pos pointer: DataPointer<Payload>) uses(raw_memory, unchecked_init)
{
    writable(pointer);
    trusted core.memory.write<Payload>(pointer, { value = 1 });
    receives(pointer);

    let again = trusted core.memory.read<Payload>(pointer);
}
"#,
        &[("core.memory.read<Payload>(pointer)", &["receives(pointer)"])],
    );
}

#[test]
fn a_condition_about_a_borrowed_input_covers_the_memory_its_pointers_reach() {
    assert_unproven(
        r#"
struct Holder { pointer: DataPointer<Payload>; }

trusted predicate filled(holder: &Holder);

func needs(pos holder: &Holder) requires(trusted filled(holder = holder)) {}

trusted func overwrites(pos holder: &Holder)
    requires(trusted filled(holder = holder))
    ensures(!trusted filled(holder = holder))
    uses(raw_memory, unchecked_init)
{
    writable(holder.pointer);
    trusted core.memory.write<Payload>(holder.pointer, { value = 2 });
    trusted needs(holder);
}

@link(name = "native")
@symbol(name = "scribble")
extern trusted func scribble(pos pointer: DataPointer<Payload>);

trusted func hands_over(pos holder: &Holder)
    requires(trusted filled(holder = holder))
    ensures(!trusted filled(holder = holder))
{
    scribble(holder.pointer);
    trusted needs(holder);
}

trusted func keeps(pos holder: &Holder) requires(trusted filled(holder = holder))
{
    unrelated();
    trusted needs(holder);
}
"#,
        &[
            ("needs(holder)", &["core.memory.write<Payload>(holder.pointer, { value = 2 })"]),
            ("needs(holder)", &["scribble(holder.pointer)"]),
        ],
    );
}

#[test]
fn a_chosen_pointer_needs_evidence_for_each_choice() {
    assert_unproven(
        r#"
trusted func both(pos condition: bool, pos left: DataPointer<u8>, pos right: DataPointer<u8>)
    uses(raw_memory, unchecked_init)
{
    writable(left);
    writable(right);

    let pointer = if condition { yield left; } else { yield right; };

    trusted core.memory.write<u8>(pointer, 1);
}

trusted func only_one(pos condition: bool, pos left: DataPointer<u8>, pos right: DataPointer<u8>)
    uses(raw_memory, unchecked_init)
{
    writable(left);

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

    writable(start);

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

    writable(start);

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
    let mut owner = open();

    owner.current = core.memory.null<u16>();
    unrelated();
    trusted advance(&mut owner);
    trusted advance(&mut owner);
}

trusted func replaced()
{
    let mut owner = open();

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

trusted func needs_one_epoch(pos pointer: DataPointer<u8>)
    requires(trusted core.memory.epoch_current<u8>(pointer = pointer, count = 1))
{
}

trusted func shorter_state(pos pointer: DataPointer<u8>)
    requires(trusted core.memory.epoch_current<u8>(pointer = pointer, count = 4))
{
    trusted needs_one_epoch(pointer);
}

trusted func longer(pos pointer: DataPointer<u8>)
{
    writable(pointer);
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
        trusted core.memory.cleanup_resolved(pointer = core.memory.byte_address<T>(pointer), count = bytes),
    )
    ensures(
        !trusted core.memory.owned_allocation(
            pointer = core.memory.byte_address<T>(pointer),
            bytes = bytes,
            align = 8,
        ),
        !trusted core.memory.cleanup_resolved(pointer = core.memory.byte_address<T>(pointer), count = bytes),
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
        trusted core.memory.cleanup_resolved(pointer = core.memory.byte_address<T>(pointer), count = 64),
    )
    ensures(
        !trusted core.memory.owned_allocation(
            pointer = core.memory.byte_address<T>(pointer),
            bytes = 64,
            align = 8,
        ),
        !trusted core.memory.cleanup_resolved(pointer = core.memory.byte_address<T>(pointer), count = 64),
    )
{
    trusted release<T>(pointer, 64);
    trusted release<T>(pointer, bytes = 64);
}
"#,
        &[("release<T>(pointer, bytes = 64)", &["release<T>(pointer, 64)"])],
    );
}

/// A value that carries evidence, and code that asks for the evidence of one value.
const CARRIERS: &str = r#"
struct Permit { id: u8; seal: Marker; }

trusted predicate good(id: u8);

trusted func seal() -> Marker ensures(trusted live(owner = &result)) { return Marker {}; }
trusted func permission() -> Permit ensures(trusted good(id = result.id)) { return { id = 1, seal = Marker {} }; }
trusted func approve(pos id: u8) ensures(trusted good(id)) {}

func inspect(pos marker: &Marker) requires(trusted live(owner = marker)) {}
func use_id(pos id: u8) requires(trusted good(id)) {}
func discard(pos permit: Permit) {}
"#;

#[test]
fn evidence_about_a_value_moves_with_it() {
    assert_unproven(
        &format!(
            r#"{CARRIERS}
struct Holder {{ marker: Marker; count: u32; }}
union Choice {{ Value(pos value: Marker); Empty; }}

func variables() {{ let marker = seal(); let moved = marker; trusted inspect(&moved); }}
func parameters(pos marker: Marker) requires(trusted live(owner = &marker)) {{ let moved = marker; trusted inspect(&moved); }}
func tuples() {{ let pair = (1, seal()); trusted inspect(&pair.1); let moved = pair.1; trusted inspect(&moved); }}

func fields()
{{
    let holder: Holder = {{ marker = seal(), count = 1 }};

    trusted inspect(&holder.marker);

    let moved = holder.marker;

    trusted inspect(&moved);
}}

func yielded() {{ let moved = {{ let marker = seal(); trusted inspect(&marker); yield marker; }}; trusted inspect(&moved); }}

func caught()
{{
    let sealed = catch {{ yield seal(); }};

    match consume sealed {{ case Ok(marker) {{ trusted inspect(&marker); }} case Error(_) {{}} }}
}}

func elements() {{ let [left, right] = [seal(), seal()]; trusted inspect(&left); trusted inspect(&right); }}

func variants()
{{
    let choice: Choice = .Value(seal());

    match consume choice {{ case .Value(marker) {{ trusted inspect(&marker); }} case .Empty {{}} }}
}}

func replaced() {{ let mut marker = seal(); marker = Marker {{}}; trusted inspect(&marker); }}
"#
        ),
        &[("inspect(&marker)", &[])],
    );
}

#[test]
fn equal_contents_are_not_the_same_owner() {
    assert_unproven(
        &format!(
            r#"{CARRIERS}
func markers() {{ let sealed = seal(); let other = Marker {{}}; trusted inspect(&other); trusted inspect(&sealed); }}

trusted predicate ready(value: &u8);
func wait(pos value: &u8) requires(trusted ready(value)) {{}}

func scalars(pos first: u8, pos second: u8)
    requires(first == second, trusted ready(&first))
{{
    trusted wait(&second);
    trusted wait(&first);
}}
"#
        ),
        &[("inspect(&other)", &[]), ("wait(&second)", &[])],
    );
}

#[test]
fn a_copied_part_has_its_evidence_while_its_owner_is_whole() {
    assert_unproven(
        &format!(
            r#"{CARRIERS}
func kept() {{ let permit = permission(); let id = permit.id; trusted use_id(id); discard(permit); }}

func moved()
{{
    let permit = permission();
    let id = permit.id;
    let second = permit;

    trusted use_id(id);
    trusted use_id(second.id);
}}

func discarded()
{{
    let permit = permission();
    let id = permit.id;

    discard(permit);
    trusted use_id(id);
}}

func out_of_scope() {{ let late = {{ let permit = permission(); yield permit.id; }}; trusted use_id(late); }}

func replaced()
{{
    let mut permit = permission();

    permit = {{ id = 1, seal = Marker {{}} }};
    trusted use_id(permit.id);
}}

func without_owner() {{ let id: u8 = 1; approve(id); trusted use_id(id); trusted use_id(1); }}
"#
        ),
        &[
            ("use_id(id)", &["discard(permit)"]),
            ("use_id(late)", &[]),
            ("use_id(permit.id)", &[]),
        ],
    );
}

#[test]
fn evidence_from_one_path_holds_where_execution_took_that_path() {
    assert_unproven(
        &format!(
            r#"{CARRIERS}
func every_path(pos condition: bool)
{{
    let marker = if condition {{ yield seal(); }} else {{ yield seal(); }};

    trusted inspect(&marker);
}}

func chosen(pos condition: bool)
{{
    let left = seal();
    let right = seal();
    let marker = if condition {{ yield left; }} else {{ yield right; }};

    trusted inspect(&marker);
}}

func exchanged(pos condition: bool)
{{
    let mut permit = permission();
    let other = permission();

    if condition {{ permit = other; }}

    trusted use_id(permit.id);
}}

func present(pos condition: bool)
{{
    let marker: Marker? = if condition {{ yield seal(); }} else {{ yield none; }};

    unrelated();

    match consume marker {{ case ?sealed {{ trusted inspect(&sealed); }} case none {{}} }}
}}

func later(pos condition: bool)
{{
    let marker = if condition {{ yield seal(); }} else {{ yield Marker {{}}; }};

    if condition {{ trusted inspect(&marker); }} else {{ trusted inspect((&marker)); }}
}}
"#
        ),
        &[("inspect((&marker))", &[])],
    );
}

#[test]
fn evidence_that_one_path_renews_holds_after_the_paths_meet() {
    assert_unproven(
        &format!(
            r#"{CARRIERS}
trusted func renew(pos marker: &mut Marker) -> u32
    requires(trusted live(owner = &marker.*))
    ensures(trusted live(owner = &marker.*))
{{
    return 1;
}}

func touch(pos marker: &mut Marker) -> u32 {{ return 2; }}

func renewed(pos condition: bool)
{{
    let mut marker = seal();
    let status: u32 = if condition {{ yield trusted renew(&mut marker); }} else {{ yield 0; }};

    trusted inspect(&marker);
}}

func ended(pos condition: bool)
{{
    let mut marker = seal();
    let status: u32 = if condition {{ yield touch(&mut marker); }} else {{ yield trusted renew(&mut marker); }};

    trusted inspect((&marker));
}}
"#
        ),
        &[("inspect((&marker))", &["touch(&mut marker)"])],
    );
}

#[test]
fn a_call_keeps_no_pointer_to_what_it_is_only_lent() {
    assert_unproven(
        r#"struct Owner { pointer: DataPointer<u8>; }

struct Link { pointer: DataPointer<Owner>; }

trusted predicate valid(owner: &Owner);

trusted func acquire() -> Owner
    ensures(trusted valid(owner = &result))
{
    return { pointer = core.memory.null<u8>() };
}

trusted func prepare(pos owner: &mut Owner)
    requires(trusted valid(owner = &owner.*))
    ensures(trusted valid(owner = &owner.*))
{
}

trusted func inspect(pos owner: &Owner, pos other: &mut Owner)
    requires(trusted valid(owner = owner))
    ensures(trusted valid(owner = owner))
{
}

trusted func take(pos from: &mut Link) -> Owner
    ensures(trusted valid(owner = &result))
    borrows()
{
    return { pointer = core.memory.null<u8>() };
}

trusted func finish(pos owner: Owner) requires(trusted valid(owner = &owner)) {}

trusted func close(pos owner: &Owner, pos other: Owner) requires(trusted valid(owner = owner)) {}

trusted func moved()
{
    let mut owner = acquire();

    trusted prepare(&mut owner);
    trusted finish(owner);
}

trusted func beside(pos owner: &Owner) requires(trusted valid(owner = owner))
{
    let mut other = acquire();

    trusted inspect(owner, &mut other);
    trusted close(owner, other);
}

trusted func taken(pos pointer: DataPointer<Owner>, pos flag: bool)
{
    let owner = if flag
    {
        let mut link: Link = { pointer = pointer };

        yield take(&mut link);
    }
    else
    {
        yield acquire();
    };

    trusted finish(owner);
}
"#,
        &[],
    );
}

#[test]
fn a_call_that_may_keep_a_pointer_to_what_it_is_lent_keeps_it_borrowed() {
    // The result holds a raw pointer and the declaration lists nothing, so it may point into the link.
    let source = format!(
        r#"{DECLARATIONS}
struct Owner {{ pointer: DataPointer<u8>; }}

struct Link {{ pointer: DataPointer<Owner>; }}

trusted func peek(pos from: &mut Link) -> Owner
{{
    return {{ pointer = core.memory.null<u8>() }};
}}

trusted func acquire() -> Owner
{{
    return {{ pointer = core.memory.null<u8>() }};
}}

trusted func finish(pos owner: Owner) {{}}

trusted func viewed(pos pointer: DataPointer<Owner>, pos flag: bool)
{{
    let owner = if flag
    {{
        let mut link: Link = {{ pointer = pointer }};

        yield peek(&mut link);
    }}
    else
    {{
        yield acquire();
    }};

    trusted finish(owner);
}}
"#
    );

    assert_goal_state_diagnostic_kind(
        compilation(&source).check_diagnostics(),
        DiagnosticKind::CheckingEscapingStorageDependency,
    );
}

#[test]
fn a_loop_keeps_evidence_that_every_round_establishes() {
    assert_unproven(
        &format!(
            r#"{CARRIERS}
func renewed(pos count: usize)
{{
    let mut marker = seal();
    let mut index: usize = 0;

    while index < count {{ trusted inspect(&marker); marker = seal(); index += 1; }}

    trusted inspect(&marker);
}}

func untouched(pos count: usize)
{{
    let marker = seal();
    let mut index: usize = 0;

    while index < count {{ trusted inspect(&marker); index += 1; }}

    let moved = marker;

    trusted inspect(&moved);
}}

func lost(pos count: usize)
{{
    let mut last = seal();
    let mut index: usize = 0;

    while index < count {{ trusted inspect(&last); last = Marker {{}}; index += 1; }}
}}
"#
        ),
        &[("inspect(&last)", &[])],
    );
}

#[test]
fn a_loop_keeps_a_condition_whose_ordinary_part_some_rounds_change() {
    assert_unproven(
        r#"
trusted func start(pos marker: &mut Marker) ensures(trusted live(owner = &marker.*)) {}
trusted func stop(pos marker: &mut Marker) requires(trusted live(owner = &marker.*)) {}

struct Holder requires(!self.active || trusted live(owner = &self.marker)) { mut active: bool; mut marker: Marker; }

func alternating(pos holder: &mut Holder, times: usize)
{
    let mut index: usize = 0;

    while index < times
    {
        if holder.active { holder.active = false; trusted stop(&mut holder.marker); }
        else { start(&mut holder.marker); holder.active = true; }

        index += 1;
    }
}

func stopped_without_a_test(pos holder: &mut Holder, times: usize)
{
    let mut index: usize = 0;

    while index < times
    {
        holder.active = false;
        trusted stop(&mut holder.marker);
        index += 1;
    }
}
"#,
        &[("stop(&mut holder.marker)", &["stop(&mut holder.marker)"])],
    );
}

#[test]
fn a_missing_condition_is_reported_where_the_body_first_needs_it() {
    assert_unproven(
        &format!(
            r#"{CARRIERS}
func twice() {{ let marker = Marker {{}}; trusted inspect(&marker); trusted inspect((&marker)); }}

func on_one_path(pos condition: bool)
{{
    let other = Marker {{}};

    if condition {{ trusted inspect(&other); }}

    trusted inspect((&other));
}}
"#
        ),
        &[
            ("inspect(&marker)", &[]),
            ("inspect(&other)", &[]),
            ("inspect((&other))", &[]),
        ],
    );
}

#[test]
fn a_pointer_to_a_variable_keeps_it_borrowed_after_its_scope() {
    let source = format!(
        r#"{DECLARATIONS}
trusted func caller() -> u8 uses(raw_memory, unchecked_init)
{{
    let mut pointer = core.memory.null<u8>();

    {{
        let mut value: u8 = 1;

        pointer = core.memory.address_of_mut<u8>(&mut value);
        trusted core.memory.write<u8>(pointer, 2);
    }};

    return trusted core.memory.read<u8>(pointer);
}}
"#
    );

    assert_goal_state_diagnostic_kind(
        compilation(&source).check_diagnostics(),
        DiagnosticKind::CheckingEscapingStorageDependency,
    );
}

#[test]
fn evidence_reaches_through_stored_references() {
    assert_unproven(
        &format!(
            r#"{CARRIERS}
struct View {{ mut marker: &Marker; mut count: u32; }}

func passed(pos viewer: &View) requires(trusted live(owner = viewer.marker)) {{ trusted inspect(viewer.marker); }}

func written(pos viewer: &mut View) requires(trusted live(owner = viewer.marker))
{{
    viewer.count = 1;
    trusted inspect(viewer.marker);
}}

func copied(pos viewer: &mut View) requires(trusted live(owner = viewer.marker))
{{
    let marker = viewer.marker;

    trusted inspect(marker);
}}

func other(pos first: &View, pos second: &View) requires(trusted live(owner = first.marker))
{{
    trusted inspect(second.marker);
}}
"#
        ),
        &[("inspect(second.marker)", &[])],
    );
}

#[test]
fn evidence_about_a_range_covers_a_shorter_one_in_an_alternative() {
    assert_unproven(
        r#"
trusted func fill(pos pointer: DataPointer<u8>, count: usize)
    requires(count == 0 || trusted core.memory.valid_write<u8>(pointer = pointer, count = count))
{
}

func shorter(pos pointer: DataPointer<u8>, extent: usize, count: usize)
    requires(count <= extent, trusted core.memory.valid_write<u8>(pointer = pointer, count = extent))
{
    trusted fill(pointer, count = count);
}

func longer(pos pointer: DataPointer<u8>, extent: usize, count: usize)
    requires(count >= extent, trusted core.memory.valid_write<u8>(pointer = pointer, count = extent))
{
    trusted fill(pointer, count = count + 0);
}
"#,
        &[("fill(pointer, count = count + 0)", &[])],
    );
}

/// A value with two parts of one type, and `const` functions that return borrows.
const ACCESSORS: &str = r#"
struct Owner { mark: Marker; other: Marker; mut first: bool; }
struct View { mark: &Marker; count: u32; }
union Choice { First(pos value: Marker); Second(pos value: Marker); }

trusted func fresh() -> Owner
    ensures(trusted live(owner = &result.mark))
{
    return { mark = Marker {}, other = Marker {}, first = true };
}

trusted func seal() -> Marker ensures(trusted live(owner = &result)) { return Marker {}; }

func inspect(pos marker: &Marker) requires(trusted live(owner = marker)) {}

const func unchanged(pos owner: &Owner) -> &Owner executes(pure, total) { return owner; }
const func marker(pos owner: &Owner) -> &Marker executes(pure, total) { return &owner.mark; }
const func other(pos owner: &Owner) -> &Marker executes(pure, total) { return &owner.other; }
const func later(pos left: &Owner, pos right: &Owner) -> &Owner executes(pure, total) { return right; }
const func nested(pos owner: &Owner) -> &Marker executes(pure, total) { return marker(unchanged(owner)); }

const func chosen(pos owner: &Owner) -> &Marker executes(pure, total)
{
    let found = if owner.first { yield marker(owner); } else { yield &owner.other; };

    return found;
}

const func present(pos owner: &Owner, pos has: bool) -> (&Marker)? executes(pure, total)
{
    if has { return &owner.mark; }

    return none;
}

const func either(pos owner: &Owner, pos last: bool) -> &Marker executes(pure, total)
{
    let found = if last { yield &owner.other; } else { yield &owner.mark; };

    return found;
}

const func viewed(pos owner: &Owner) -> View executes(pure, total) { return { mark = &owner.mark, count = 1 }; }

const func inside(pos choice: &Choice) -> &Marker executes(pure, total)
{
    match choice { case .First(value) { return &value; } case .Second(value) { return &value; } }
}
"#;

#[test]
fn evidence_reaches_through_a_borrow_that_a_const_function_returns() {
    assert_unproven(
        &format!(
            r#"{ACCESSORS}
func direct() {{ let owner = fresh(); trusted inspect(marker(&owner)); trusted inspect(nested(&owner)); }}
func stored() {{ let owner = fresh(); let found = marker(&owner); trusted inspect(found); }}
func right_input() {{ let first = fresh(); let second = fresh(); trusted inspect(marker(later(&first, &second))); }}
func under_a_condition() {{ let owner = fresh(); if owner.first {{ trusted inspect(chosen(&owner)); }} }}
func in_a_view() {{ let owner = fresh(); let seen = viewed(&owner); trusted inspect(seen.mark); }}
func in_a_union() {{ let choice = Choice.First(seal()); trusted inspect(inside(&choice)); }}

func when_present(pos has: bool)
{{
    let owner = fresh();

    match present(&owner, has) {{ case ?found {{ trusted inspect(found); }} case none {{}} }}
}}

func required(pos owner: &Owner)
    requires(trusted live(owner = marker(owner)))
{{
    trusted inspect(marker(owner));
    trusted inspect(nested(owner));
    trusted inspect(&owner.mark);
}}

func required_choice(pos choice: &Choice)
    requires(trusted live(owner = inside(choice)))
{{
    match choice {{ case .First(value) {{ trusted inspect(&value); }} case .Second(value) {{ trusted inspect(&value); }} }}
}}

func required_with_a_flag(pos owner: &Owner, pos last: bool)
    requires(trusted live(owner = either(owner, last)))
{{
    trusted inspect(either(owner, last));
}}

func omitted(pos owner: &Owner, pos found: &Marker = marker(owner)) requires(trusted live(owner = found)) {{}}
func default_value() {{ let owner = fresh(); trusted omitted(&owner); }}
"#
        ),
        &[],
    );
}

#[test]
fn a_const_function_gives_no_evidence_about_another_value() {
    assert_unproven(
        &format!(
            r#"{ACCESSORS}
func another_part() {{ let owner = fresh(); trusted inspect(other(&owner)); }}

func another_input()
{{
    let first = fresh();
    let second = Owner {{ mark = Marker {{}}, other = Marker {{}}, first = true }};

    trusted inspect(marker(later(&first, &second)));
}}

func another_flag(pos owner: &Owner, pos last: bool, pos unrelated: bool)
    requires(trusted live(owner = either(owner, last)))
{{
    trusted inspect(either(owner, unrelated));
}}

func unknown_condition() {{ let owner = fresh(); trusted inspect(chosen(&owner)); }}

func changed()
{{
    let mut owner = fresh();

    owner.first = true;
    trusted inspect(chosen(&owner));
    owner.first = false;
    trusted inspect(chosen(&(owner)));
}}

func replaced()
{{
    let mut owner = fresh();
    owner = {{ mark = Marker {{}}, other = Marker {{}}, first = true }};

    trusted inspect(nested(&owner));
}}

trusted predicate counted(count: &u32);
trusted func count(pos seen: &View) ensures(trusted counted(count = &seen.count)) {{}}
func use_count(pos count: &u32) requires(trusted counted(count)) {{}}

func built_twice()
{{
    let owner = fresh();
    let one = viewed(&owner);
    let two = viewed(&owner);

    count(&one);
    trusted use_count(&one.count);
    trusted use_count(&two.count);
}}
"#
        ),
        &[
            ("inspect(other(&owner))", &[]),
            ("inspect(marker(later(&first, &second)))", &[]),
            ("inspect(either(owner, unrelated))", &[]),
            ("inspect(chosen(&owner))", &[]),
            ("inspect(chosen(&(owner)))", &[]),
            ("inspect(nested(&owner))", &[]),
            ("use_count(&two.count)", &[]),
        ],
    );
}

#[test]
fn a_promise_can_depend_on_what_held_before_a_call_took_the_value() {
    assert_unproven(
        r#"
struct Owner { mark: Marker; }

trusted predicate ready(mark: &Marker);
trusted func admit() -> Owner ensures(trusted live(owner = &result.mark)) { return { mark = Marker {} }; }
func inspect(pos owner: &Owner) requires(trusted live(owner = &owner.mark)) {}
func start(pos owner: &Owner) requires(trusted ready(mark = &owner.mark)) {}

trusted func pass(pos owner: Owner, pos started: bool) -> Owner
    when(trusted live(owner = &owner.mark))
    {
        ensures(trusted live(owner = &result.mark))
        when(started) { ensures(trusted ready(mark = &result.mark)) }
    }
{
    return owner;
}

func kept()
{
    let owner = admit();
    let passed = pass(pass(owner, false), true);

    trusted inspect(&passed);
    trusted start(&passed);
}

func not_started()
{
    let passed = pass(admit(), false);

    trusted inspect(&passed);
    trusted start(&(passed));
}

func never_admitted(pos owner: Owner)
{
    let passed = pass(owner, true);

    trusted inspect(&(passed));
}
"#,
        &[("start(&(passed))", &[]), ("inspect(&(passed))", &[])],
    );
}

#[test]
fn a_foreign_callable_leads_to_no_memory() {
    assert_unproven(
        r#"
callable Foreign = @abi(c) func(pos context: usize);
callable Local = func(pos context: usize);
struct Signal { context: usize; call: Foreign; }
struct Job { context: usize; call: Local; }

trusted predicate signal_owned(signal: &Signal);
trusted predicate job_owned(job: &Job);
func pass_signal(pos signal: &Signal) {}
func pass_job(pos job: &Job) {}
func use_signal(pos signal: &Signal) requires(trusted signal_owned(signal = signal)) {}
func use_job(pos job: &Job) requires(trusted job_owned(job = job)) {}

func keep_signal(pos signal: &Signal) requires(trusted signal_owned(signal = signal)) { pass_signal(signal); trusted use_signal(signal); }
func keep_job(pos job: &Job) requires(trusted job_owned(job = job)) { pass_job(job); trusted use_job(job); }
"#,
        &[("use_job(job)", &["pass_job(job)"])],
    );
}

#[test]
fn a_lent_part_leaves_the_evidence_about_the_other_parts() {
    assert_unproven(
        r#"
struct Cursor { mut pointer: DataPointer<u8>; }
struct Producer { identity: Marker; pointer: DataPointer<u8>; }
struct Owner { mut parent: Cursor; mut producer: Producer; }
struct Invocation { records: DataPointer<u64>; mut status: u32; }

trusted predicate selected(cursor: &Cursor);
predicate pending(owner: &Owner) = selected(cursor = &owner.parent) && live(owner = &owner.producer.identity);

const func producer(pos owner: &Producer) -> &Producer { return owner; }

trusted func inspect(pos cursor: &mut Cursor, pos value: &Producer)
    requires(trusted selected(cursor = &cursor.*))
    ensures(trusted selected(cursor = &cursor.*))
{
}

trusted func prepare(pos cursor: &mut Cursor, pos records: &mut u64) -> Invocation
    requires(trusted selected(cursor = &cursor.*))
    ensures(trusted selected(cursor = &cursor.*))
    borrows(records)
{
    return { records = core.memory.null<u64>(), status = 0 };
}

trusted func admit(pos cursor: &mut Cursor, pos invocation: &mut Invocation)
    requires(trusted selected(cursor = &cursor.*))
    ensures(trusted selected(cursor = &cursor.*))
{
}

func take(pos owner: Owner) requires(trusted pending(owner = &owner)) {}

func inspected(pos mut owner: Owner) requires(trusted pending(owner = &owner))
{
    trusted inspect(&mut owner.parent, producer(&owner.producer));
    trusted take(owner);
}

func admitted(pos mut owner: Owner) requires(trusted pending(owner = &owner))
{
    let mut records: u64 = 0;
    let mut invocation = trusted prepare(&mut owner.parent, &mut records);

    trusted admit(&mut owner.parent, &mut invocation);
    trusted take(owner);
}
"#,
        &[],
    );
}

#[test]
fn making_a_pointer_changes_nothing() {
    assert_unproven(
        r#"
struct Shared { mut value: u32; }

trusted predicate seen(value: u32);
func use_value(pos value: u32) requires(trusted seen(value = value)) {}

func pointers(pos pointer: DataPointer<u16>, pos owner: &Shared)
    requires(trusted seen(value = owner.value))
{
    _ = core.memory.null<u8>();
    _ = core.memory.offset<u16>(pointer, elements = 1);
    _ = core.memory.byte_address<u16>(pointer);
    trusted use_value(owner.value);
}
"#,
        &[],
    );
}

#[test]
fn a_place_is_exposed_only_after_its_pointer_reaches_other_code() {
    assert_unproven(
        r#"
struct Shared { mut value: u32; }

trusted predicate seen(value: u32);
func use_value(pos value: u32) requires(trusted seen(value = value)) {}
func keep(pos pointer: DataPointer<u32>) {}

func before(pos owner: &mut Shared) requires(trusted seen(value = owner.value))
{
    unrelated();
    trusted use_value(owner.value);
    keep(core.memory.address_of_mut<u32>(&mut owner.value));
}

func after(pos owner: &mut Shared) requires(trusted seen(value = owner.value))
{
    keep(core.memory.address_of_mut<u32>(&mut owner.value));
    unrelated();
    trusted use_value((owner.value));
}

func around(pos owner: &mut Shared, pos again: bool) requires(trusted seen(value = owner.value))
{
    let mut repeat = again;

    while repeat
    {
        unrelated();
        keep(core.memory.address_of_mut<u32>(&mut owner.value));
        repeat = false;
    }

    trusted use_value(((owner.value)));
}
"#,
        &[
            ("use_value((owner.value))", &[]),
            ("use_value(((owner.value)))", &[]),
        ],
    );
}

#[test]
fn a_postcondition_names_what_ended_its_evidence() {
    assert_unproven(
        r#"
func renewed(pos owner: &mut Block)
    requires(trusted live(owner = &owner.identity))
    ensures(trusted live(owner = &owner.identity))
{
    trusted advance(owner);
}

func touch(pos owner: &mut Block) {}

func touched(pos owner: &mut Block)
    requires(trusted live(owner = &owner.identity))
    ensures(trusted live(owner = &owner.identity))
{
    unrelated();
    touch(owner);
}
"#,
        &[("trusted live(owner = &owner.identity)", &["touch(owner)"])],
    );
}

#[test]
fn a_loop_that_changes_one_field_keeps_conditions_about_the_others() {
    assert_unproven(
        r#"
struct Guarded
{
    identity: Marker;
    state: core.atomic.Atomic<u32>;

    trusted func visit()
        requires(trusted live(owner = &self.identity))
        ensures(trusted live(owner = &self.identity))
    {
    }
}

struct Holder
{
    guarded: Guarded;
    counter: core.atomic.Atomic<u32>;

    const func marker() -> &Marker
        executes(pure, total)
    {
        return &self.guarded.identity;
    }

    func wait()
        requires(trusted live(owner = self.marker()))
        ensures(trusted live(owner = self.marker()))
    {
        trusted self.guarded.visit();

        while core.atomic.load<u32, 1>(&self.counter) == 0
        {
        }
    }
}
"#,
        &[],
    );
}

#[test]
fn storing_a_value_without_cleanup_needs_evidence_that_something_else_ends_it() {
    let unproven = [DiagnosticKind::CheckingTrustedObligationNotProven];

    for (code, expected) in [
        (
            "func lose(pos value: Held) { _ = trusted core.memory.uninit_from<Held>(value); }",
            &unproven[..],
        ),
        (
            "func lose(pos storage: &mut Uninit<Held>, pos value: Held) { _ = trusted core.memory.uninit_write<Held>(storage, value); }",
            &unproven,
        ),
        (
            "static Stored: Uninit<Held> = trusted core.memory.uninit_from<Held>({ number = 3 });",
            &unproven,
        ),
        (
            "trusted func keep(pos value: Held) -> Uninit<Held> { return kept<Held>(value); }",
            &[],
        ),
        ("static Stored: Uninit<Held> = kept<Held>({ number = 3 });", &[]),
    ] {
        let source = format!(
            "trusted module app;\nusing core.memory;\n{CLEANUP_TAKEOVER_SOURCE}\nstruct Held {{ number: u32; destruct() {{}} }}\n{code}\n"
        );

        let reported = source_errors(&source).into_iter().map(|(kind, _)| kind).collect::<Vec<_>>();

        assert_eq!(reported, expected, "{code}");
    }
}

#[test]
fn a_constant_uses_the_trusted_evidence_of_the_functions_that_it_calls() {
    for (code, expected) in [
        ("const VALUE: u32 = vouched(3);", &[][..]),
        (
            "const VALUE: u32 = trusted wrap(3);",
            &[DiagnosticKind::CheckingConstantCallRequirementNotProven],
        ),
    ] {
        let source = format!(
            "
            trusted module app;

            trusted predicate known(value: u32);

            trusted const func know(pos value: u32)
                ensures(trusted known(value = value))
                executes(pure, total) {{}}

            trusted const func wrap(pos value: u32) -> u32
                requires(trusted known(value = value))
            {{
                return value;
            }}

            trusted const func vouched(pos value: u32) -> u32
            {{
                know(value);

                return trusted wrap(value);
            }}

            {code}
            "
        );

        let reported = source_errors(&source).into_iter().map(|(kind, _)| kind).collect::<Vec<_>>();

        assert_eq!(reported, expected, "{code}");
    }
}
