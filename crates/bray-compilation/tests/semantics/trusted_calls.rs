use super::trusted_conditions::assert_unproven;

#[test]
fn memory_that_a_call_gave_to_its_owner_stays_valid_while_other_code_runs() {
    assert_unproven(
        r#"
struct Region { pointer: DataPointer<u8>; other: DataPointer<u8>; }

trusted func take_region() -> Region
    ensures(
        trusted core.memory.owned_allocation(pointer = result.pointer, bytes = 8, align = 8),
        trusted core.memory.valid_write<u8>(pointer = result.pointer, count = 8),
        trusted core.memory.valid_write<u8>(pointer = result.other, count = 8),
    )
{
    return { pointer = core.memory.null<u8>(), other = core.memory.null<u8>() };
}

trusted func maybe_owned(pos is_owned: bool) -> DataPointer<u8>
    ensures(
        !is_owned || trusted core.memory.owned_allocation(pointer = result, bytes = 8, align = 8),
        trusted core.memory.valid_write<u8>(pointer = result, count = 8),
    )
{
    return core.memory.null<u8>();
}

trusted func fill(pos pointer: DataPointer<u8>)
    requires(trusted core.memory.valid_write<u8>(pointer = pointer, count = 8))
{
}

func receives(pos pointer: DataPointer<u8>) {}

trusted func kept() uses(manual_alloc)
{
    let region = trusted take_region();

    unrelated();
    trusted core.memory.deallocate(region.pointer, bytes = 8, align = 8);
}

trusted func known_elsewhere()
{
    let region = trusted take_region();

    unrelated();
    trusted fill(region.other);
}

trusted func given_away()
{
    let region = trusted take_region();

    receives(region.pointer);
    unrelated();
    trusted fill(region.pointer);
}

trusted func owned_only_sometimes(pos is_owned: bool)
{
    let pointer = trusted maybe_owned(is_owned);

    unrelated();
    trusted fill(pointer);
}
"#,
        &[
            ("fill(region.other)", &["unrelated()"]),
            ("fill(region.pointer)", &["receives(region.pointer)"]),
            ("fill(pointer)", &["unrelated()"]),
        ],
    );
}

#[test]
fn an_omitted_argument_ends_evidence_only_when_its_default_can_change_something() {
    assert_unproven(
        r#"
struct Cursor { mut current: DataPointer<u8>; }

trusted predicate selected(cursor: &Cursor);

func fresh() -> bool { return true; }

trusted func step(pos cursor: &mut Cursor, root: bool = false)
    requires(trusted selected(cursor = &cursor.*))
    ensures(trusted selected(cursor = &cursor.*))
{
}

trusted func step_with_code(pos cursor: &mut Cursor, root: bool = fresh())
    requires(trusted selected(cursor = &cursor.*))
{
}

trusted func steps(pos cursor: &mut Cursor)
    requires(trusted selected(cursor = &cursor.*))
{
    trusted step(cursor);
    trusted step(cursor);
    trusted step_with_code(cursor);
}
"#,
        &[("step_with_code(cursor)", &["step_with_code(cursor)"])],
    );
}

#[test]
fn a_const_function_changes_nothing_through_a_shared_borrow() {
    assert_unproven(
        r#"
struct Cursor { mut current: DataPointer<u8>; mut count: usize; }

trusted predicate selected(cursor: &Cursor);

const func count(pos cursor: &Cursor) -> usize { return cursor.count; }
const func restart(pos cursor: &mut Cursor) { cursor.count = 0; }
func total_count(pos cursor: &Cursor) -> usize { return cursor.count; }
trusted func use_cursor(pos cursor: &Cursor) requires(trusted selected(cursor = cursor)) {}

trusted func looked_at(pos cursor: &mut Cursor) requires(trusted selected(cursor = &cursor.*))
{
    let found = count(&cursor.*);

    trusted use_cursor(&cursor.*);
}

trusted func changed(pos cursor: &mut Cursor) requires(trusted selected(cursor = &cursor.*))
{
    restart(cursor);
    trusted use_cursor(&cursor.*);
}

trusted func given_to_runtime_code(pos cursor: &mut Cursor) requires(trusted selected(cursor = &cursor.*))
{
    let found = total_count(&cursor.*);

    trusted use_cursor(&(cursor.*));
}
"#,
        &[
            ("use_cursor(&cursor.*)", &["restart(cursor)"]),
            ("use_cursor(&(cursor.*))", &["total_count(&cursor.*)"]),
        ],
    );
}

#[test]
fn looking_at_an_address_changes_nothing_but_lets_other_code_find_the_memory() {
    assert_unproven(
        r#"
trusted func compared(pos pointer: DataPointer<u8>) uses(intrinsic, raw_memory, unchecked_init)
{
    trusted writable(pointer);

    let address = trusted core.target.expose_address<u8>(pointer);

    trusted core.memory.write<u8>(pointer, 1);
}

trusted func exposed(pos pointer: DataPointer<u8>) uses(intrinsic, raw_memory, unchecked_init)
{
    trusted writable(pointer);

    let address = trusted core.target.expose_address<u8>(pointer);

    unrelated();
    trusted core.memory.write<u8>(pointer, 2);
}
"#,
        &[("core.memory.write<u8>(pointer, 2)", &["unrelated()"])],
    );
}

#[test]
fn a_predicate_body_checks_the_trusted_requirements_of_its_calls() {
    assert_unproven(
        r#"
trusted predicate counted(count: &usize);

struct Cursor requires(trusted counted(count = &self.count)) { count: usize; }

trusted predicate selected(cursor: &Cursor);

trusted const func selected_count(pos cursor: &Cursor) -> usize
    requires(trusted selected(cursor = cursor))
{
    return cursor.count;
}

predicate unchecked(cursor: &Cursor) = selected_count(cursor) > 0;
"#,
        &[("selected_count(cursor)", &[])],
    );
}
