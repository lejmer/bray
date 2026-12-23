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

trusted func resolve(pos pointer: DataPointer<u8>)
    ensures(trusted core.memory.cleanup_resolved<u8>(pointer = pointer, count = 8))
    executes(pure, total)
{
}

trusted func fill(pos pointer: DataPointer<u8>)
    requires(trusted core.memory.valid_write<u8>(pointer = pointer, count = 8))
{
}

func receives(pos pointer: DataPointer<u8>) {}

trusted func kept() uses(manual_alloc)
{
    let region = take_region();

    unrelated();
    resolve(region.pointer);
    trusted core.memory.deallocate(region.pointer, bytes = 8, align = 8);
}

trusted func known_elsewhere()
{
    let region = take_region();

    unrelated();
    trusted fill(region.other);
}

trusted func given_away()
{
    let region = take_region();

    receives(region.pointer);
    unrelated();
    trusted fill(region.pointer);
}

trusted func owned_only_sometimes(pos is_owned: bool)
{
    let pointer = maybe_owned(is_owned);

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
    writable(pointer);

    let address = trusted core.target.expose_address<u8>(pointer);

    trusted core.memory.write<u8>(pointer, 1);
}

trusted func exposed(pos pointer: DataPointer<u8>) uses(intrinsic, raw_memory, unchecked_init)
{
    writable(pointer);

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

#[test]
fn a_contract_marks_each_trusted_predicate_that_it_calls() {
    let source = r#"
        trusted module app;

        struct Marker {}
        struct Held requires(sealed(marker = &self.marker)) { marker: Marker; }

        trusted predicate sealed(marker: &Marker);
        predicate wrapped(marker: &Marker) = sealed(marker);

        func marked(pos marker: &Marker) requires(trusted sealed(marker), trusted wrapped(marker)) {}
        func main_thread() requires(main_thread_execution()) {}
        func required(pos marker: &Marker) requires(sealed(marker)) {}
        func nested(pos marker: &Marker) requires(true && sealed(marker)) {}
        trusted func made() -> Marker ensures(sealed(marker = &result)) { return Marker {}; }
        trusted func guarded(pos marker: &Marker) -> Marker when(sealed(marker)) { ensures(trusted sealed(marker = &result)) } { return Marker {}; }
    "#;

    let compilation = crate::test_support::compilation(source);

    let unmarked = compilation
        .check_diagnostics()
        .iter()
        .map(|diagnostic| {
            assert_eq!(
                diagnostic.kind(),
                bray_diagnostics::DiagnosticKind::CheckingTrustedPredicateNotMarked
            );

            compilation
                .text_span(diagnostic.primary_span().expect("the error points at the call"))
                .range()
                .slice_str(source)
                .expect("the call lies in the source")
                .to_owned()
        })
        .collect::<Vec<_>>();

    assert_eq!(
        unmarked,
        [
            "sealed(marker)",
            "sealed(marker)",
            "sealed(marker = &result)",
            "sealed(marker)",
            "sealed(marker = &self.marker)"
        ]
    );
}

#[test]
fn code_that_gets_a_shared_borrow_can_change_atomic_and_guarded_storage() {
    let source = r#"
trusted module app;

using core.atomic;
using core.memory;

struct Counter { value: core.atomic.Atomic<u32>; plain: u32; }
struct Lock { value: core.memory.Guarded<u32>; }

trusted predicate settled(counter: &core.atomic.Atomic<u32>);
trusted predicate fixed(value: &u32);
trusted predicate held(value: &core.memory.Guarded<u32>);

func needs(pos counter: &core.atomic.Atomic<u32>) writes() requires(trusted settled(counter = counter)) {}
func needs_fixed(pos value: &u32) writes() requires(trusted fixed(value = value)) {}
func needs_held(pos value: &core.memory.Guarded<u32>) writes() requires(trusted held(value = value)) {}
func needs_plain(pos counter: &Counter) writes() requires(counter.plain > 3) {}
func share(pos counter: &core.atomic.Atomic<u32>) {}
func share_whole(pos counter: &Counter) {}
func share_lock(pos lock: &Lock) {}
func look(pos counter: &core.atomic.Atomic<u32>) writes() {}
trusted func mark(pos counter: &core.atomic.Atomic<u32>) ensures(trusted settled(counter = counter)) {}

func stored(pos counter: &core.atomic.Atomic<u32>) requires(trusted settled(counter = counter))
{
    look(counter);
    trusted needs(counter);
    core.atomic.store<u32, 0>(counter, 1);
    trusted needs(counter);
}

func shared(pos counter: &core.atomic.Atomic<u32>) requires(trusted settled(counter = counter))
{
    share(counter);
    trusted needs(counter);
}

func whole(pos counter: &Counter)
    requires(trusted settled(counter = &counter.value), trusted fixed(value = &counter.plain), counter.plain > 3)
{
    share_whole(counter);
    trusted needs_fixed(&counter.plain);
    needs_plain(counter);
    trusted needs(&counter.value);
}

func local(pos plain: u32) requires(plain > 3)
{
    let counter = Counter { value = core.atomic.initialize<u32>(0), plain = plain };
    mark(&counter.value);
    share_whole(&counter);
    needs_plain(&counter);
    trusted needs(&counter.value);
}

func guarded(pos lock: &Lock) requires(trusted held(value = &lock.value))
{
    share_lock(lock);
    trusted needs_held(&lock.value);
}

struct Marker {}
trusted predicate ready(marker: &Marker);
func needs_ready(pos marker: &Marker) writes() requires(trusted ready(marker = marker)) {}

trusted predicate admitted(marker: &Marker);

const func held_marker<T>(pos guard: &(TicketGuard<T>?)) -> &Marker
    requires(guard matches ?_)
    executes(pure, total)
{
    match guard
    {
        case ?taken { return &taken.acquisition; }
        case none { panic("missing acquisition"); }
    }
}

struct TicketGuard<T>
    requires(trusted admitted(marker = &self.acquisition))
{
    ticketed: &Ticketed<T>;
    acquisition: Marker;

    trusted destruct()
        ensures(trusted ready(marker = &self.ticketed.instance))
        executes(total)
    {
        _ = core.atomic.fetch_add<u32, 3>(&self.ticketed.tickets, 1);
        core.atomic.notify_all<u32>(&self.ticketed.tickets);
    }
}

struct Ticketed<T>
    requires(trusted ready(marker = &self.instance))
{
    instance: Marker;
    tickets: core.atomic.Atomic<u32>;
    value: core.memory.Guarded<T>;

    trusted func try_lock() -> TicketGuard<T>?
        requires(trusted ready(marker = &self.instance))
        ensures(
            trusted ready(marker = &self.instance),
            result matches none || trusted admitted(marker = held_marker<T>(&result)),
        )
    {
        let observed = core.atomic.load<u32, 1>(&self.tickets);

        if observed > 3
        {
            return none;
        }

        let (_, won) = core.atomic.compare_exchange<u32, 3, 1>(&self.tickets, expected = observed, desired = 1);

        if !won
        {
            return none;
        }

        let guard: TicketGuard<T> = { acquisition = Marker {}, ticketed = &self };

        return guard;
    }

    func take()
    {
        core.atomic.store<u32, 0>(&self.tickets, 1);
        share(&self.tickets);
        trusted needs_ready(&self.instance);
    }
}

func ticketed(pos ticketed: &Ticketed<u32>)
{
    core.atomic.store<u32, 0>(&ticketed.tickets, 1);
    share(&ticketed.tickets);
    trusted needs_ready(&ticketed.instance);
}
"#;

    let compilation = crate::test_support::compilation(source);

    let text = |span: bray_source::SourceSpan| {
        compilation
            .text_span(span)
            .range()
            .slice_str(source)
            .expect("the span lies in the source")
    };

    let unproven = compilation
        .check_diagnostics()
        .iter()
        .map(|diagnostic| {
            assert_eq!(
                diagnostic.kind(),
                bray_diagnostics::DiagnosticKind::CheckingTrustedObligationNotProven
            );

            let ends = diagnostic
                .related_locations()
                .iter()
                .filter(|related| related.kind() == bray_diagnostics::DiagnosticRelatedLocationKind::TrustedEvidenceEnd)
                .map(|related| text(related.span()))
                .collect::<Vec<_>>();

            (text(diagnostic.primary_span().expect("the error names a call")), ends)
        })
        .collect::<Vec<_>>();

    assert_eq!(
        unproven,
        [
            ("needs(counter)", vec!["core.atomic.store<u32, 0>(counter, 1)"]),
            ("needs(counter)", vec!["share(counter)"]),
            ("needs(&counter.value)", vec!["share_whole(counter)"]),
            ("needs(&counter.value)", vec!["share_whole(&counter)"]),
            ("needs_held(&lock.value)", vec!["share_lock(lock)"]),
        ]
    );
}
