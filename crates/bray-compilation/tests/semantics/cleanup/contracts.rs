//! What the finalizers and destructors that cleanup runs require and promise.

use bray_diagnostics::DiagnosticKind;
use bray_testing::assert_goal_state_diagnostic_kind;

use crate::support::fixtures::source_errors;
use crate::test_support::compilation;

const DECLARATIONS: &str = r#"
    trusted module app;

    using core.atomic;

    struct Mark {}

    trusted predicate live(value: &Mark);
    trusted predicate open(number: u32);

    struct Guard
        requires(trusted live(&self.mark))
    {
        mark: Mark;
        mut count: u32;

        trusted destruct() requires(trusted live(&self.mark)) {}
    }

    struct File
        requires(trusted open(self.number))
    {
        number: u32;

        trusted destruct() requires(trusted open(self.number)) {}
    }

    trusted func lock() -> Guard
        ensures(trusted live(&result.mark))
    {
        return { mark = {}, count = 0 };
    }

    @link(name = "native")
    @symbol(name = "create")
    extern trusted func create() -> File ensures(trusted open(result.number));
    @link(name = "native")
    @symbol(name = "opaque")
    extern func opaque();

    func release(pos guard: Guard) requires(trusted live(&guard.mark)) {}
    func need(pos guard: &Guard) requires(trusted live(&guard.mark)) {}
    func close(pos file: File) requires(trusted open(file.number)) {}
    func write(pos number: u32) requires(trusted open(number)) {}
    func holds(pos value: bool) requires(value) {}
"#;

/// Checks declarations and expects one error of a kind for each of these texts, in source order. The source that an
/// error names contains its text. For a cleanup, that source is the block whose values end.
fn assert_unproven_as(kind: DiagnosticKind, body: &str, expected: &[&str]) {
    assert_errors(kind, DECLARATIONS, body, expected);
}

fn assert_errors(kind: DiagnosticKind, declarations: &str, body: &str, expected: &[&str]) {
    let errors = source_errors(&format!("{declarations}{body}"));

    let matches = errors.len() == expected.len()
        && errors
            .iter()
            .zip(expected)
            .all(|((found, source), text)| *found == kind && source.contains(text));

    assert!(matches, "{body}\nexpected {expected:#?}, found {errors:#?}");
}

/// Does the same for trusted conditions that nothing establishes.
fn assert_unproven(body: &str, expected: &[&str]) {
    assert_unproven_as(DiagnosticKind::CheckingTrustedObligationNotProven, body, expected);
}

#[test]
fn a_value_that_ends_needs_what_its_destructor_requires() {
    assert_unproven(
        r#"
            func held() { let guard = lock(); opaque(); }
            func used() { let mut guard = lock(); guard.count += 1; trusted need(&guard); }
            func replaced() { let mut guard = lock(); guard = lock(); }
            func forged() { let made: Guard = { mark = {}, count = 1 }; }
            func replaced_by_forged() { let mut other = lock(); other = { mark = {}, count = 2 }; }
        "#,
        &["{ mark = {}, count = 1 }", "{ mark = {}, count = 2 }"],
    );
}

#[test]
fn a_value_inside_another_one_ends_with_it() {
    assert_unproven(
        r#"
            struct Pair { left: Guard; right: Guard; }
            union Slot { Full(pos guard: Guard); Empty; }

            const func mark_of(pos guard: &(Guard?)) -> &Mark
                requires(guard matches ?_)
                executes(pure, total)
            {
                match guard
                {
                    case ?held { return &held.mark; }
                    case none { panic("no guard"); }
                }
            }

            @link(name = "native")
            @symbol(name = "try_lock")
            extern trusted func try_lock() -> Guard?
                ensures(result matches none || trusted live(mark_of(&result)));

            func in_struct() { let pair = Pair { left = lock(), right = lock() }; opaque(); }
            func in_tuple() { let pair = (lock(), 1); opaque(); }
            func in_array() { let pair = [lock(), lock()]; opaque(); }
            func in_nullable() { let maybe: Guard? = lock(); opaque(); }
            func in_union() { let slot = Slot.Full(lock()); opaque(); }
            func tried() { let maybe = try_lock(); opaque(); }
            func tried_and_used() { match try_lock() { case ?held { trusted need(&held); } case none { opaque(); } } }
            func tried_and_moved() { let maybe = try_lock(); match maybe { case ?held { trusted release(held); } case none { opaque(); } } }
            func absent() { let maybe: Guard? = none; opaque(); }
            func half_forged() { let half = Pair { left = lock(), right = { mark = {}, count = 0 } }; }
        "#,
        &["{ mark = {}, count = 0 }"],
    );
}

#[test]
fn a_value_in_a_box_ends_with_the_box() {
    let fixture = repository_text!("xtask/fixtures/native-execution/guarded-part-cleanup.bray");

    let (declarations, _) = fixture.split_once("func main").expect("the fixture has a main function");

    assert_errors(
        DiagnosticKind::CheckingTrustedObligationNotProven,
        declarations,
        r#"
            struct Mark {}

            trusted predicate live(value: &Mark);

            struct Held
                requires(trusted live(&self.mark))
            {
                mark: Mark;
                mut count: u32;

                trusted destruct() requires(trusted live(&self.mark)) {}
            }

            struct App { held: box[InlineStorage<Held>] Held; mut ticks: u32; }

            trusted func lock() -> Held ensures(trusted live(&result.mark)) { return { mark = {}, count = 0 }; }

            @link(name = "native")
            @symbol(name = "opaque")
            extern func opaque();
            @link(name = "native")
            @symbol(name = "how_many")
            extern func how_many() -> usize;

            func release(pos held: Held) requires(trusted live(&held.mark)) {}
            func need(pos held: &Held) requires(trusted live(&held.mark)) {}
            func look(pos kept: &box[InlineStorage<Held>] Held) {}

            func held() { let kept = box[InlineStorage<Held>](lock()); opaque(); }
            func lent() { let kept = box[InlineStorage<Held>](lock()); look(&kept); opaque(); }
            func used() { let kept = box[InlineStorage<Held>](lock()); match &kept { case box(inner) { trusted need(&inner); } } }
            func emptied() { let kept = box[InlineStorage<Held>](lock()); let box(inner) = kept; opaque(); trusted release(inner); }
            func replaced() { let mut kept = box[InlineStorage<Held>](lock()); kept = box[InlineStorage<Held>](lock()); }
            func in_struct() { let mut app = App { held = box[InlineStorage<Held>](lock()), ticks = 0 }; app.ticks += 1; }
            func waiting() { let both = (box[InlineStorage<Held>](lock()), how_many()); }

            func nested()
            {
                let kept = box[InlineStorage<box[InlineStorage<Held>] Held>](box[InlineStorage<Held>](lock()));
                opaque();
            }

            func moved_on_some_paths(pos flag: bool)
            {
                let kept = box[InlineStorage<Held>](lock());

                if flag { let moved = kept; }

                opaque();
            }

            func forged_after_emptying()
            {
                let mut kept = box[InlineStorage<Held>](lock());
                let box(inner) = kept;

                trusted release(inner);
                kept = box[InlineStorage<Held>](Held { mark = {}, count = 0 });
            }
        "#,
        // The new value goes into the box, and it also ends when making the storage of the box fails. One error says so.
        &["{ mark = {}, count = 0 }"],
    );
}

#[test]
fn a_value_moved_on_some_paths_keeps_its_condition_on_the_others() {
    assert_unproven(
        r#"
            func in_one_branch(pos flag: bool) { let guard = lock(); if flag { trusted release(guard); } opaque(); }

            func one_of_two(pos flag: bool)
            {
                let first = lock();
                let second = lock();

                if flag { trusted release(first); } else { trusted release(second); }

                opaque();
            }

            func replaced(pos flag: bool)
            {
                let mut guard = lock();

                if flag { trusted release(guard); guard = lock(); }

                trusted need(&guard);
            }

            func in_a_loop(pos count: u32)
            {
                let guard = lock();
                let mut index: u32 = 0;

                while index < count { index += 1; if index == 3 { trusted release(guard); break; } }
            }

            func forged_in_one_branch(pos flag: bool)
            {
                let mut mixed = lock();

                if flag { trusted release(mixed); mixed = { mark = {}, count = 0 }; }
            }
        "#,
        &["{ mark = {}, count = 0 }"],
    );
}

#[test]
fn a_number_is_worth_nothing_after_its_owner_ended() {
    assert_unproven(
        r#"
            func before() { let file = create(); let number = file.number; trusted write(number); }

            func after()
            {
                let file = create();
                let closed = file.number;

                trusted close(file);
                trusted write(closed);
            }

            func after_some_paths(pos flag: bool)
            {
                let file = create();
                let uncertain = file.number;

                if flag { trusted close(file); }

                trusted write(uncertain);
            }

            func after_scope()
            {
                let mut ended: u32 = 0;

                { let file = create(); ended = file.number; }

                trusted write(ended);
            }
        "#,
        &["write(closed)", "write(uncertain)", "write(ended)"],
    );
}

#[test]
fn a_destructor_relies_on_what_the_types_of_its_fields_require() {
    assert_unproven(
        r#"
            struct Stated { guard: Guard; destruct() requires(trusted live(&self.guard.mark)) { opaque(); } }
            struct Unstated { inner: Guard; destruct() {} }
            struct Plain { guard: Guard; }

            func plain() { let value = Plain { guard = lock() }; opaque(); }
            func stated() { let value = Stated { guard = lock() }; opaque(); }
        "#,
        &[],
    );
}

#[test]
fn a_promise_of_a_cleanup_call_counts_for_the_code_after_it() {
    assert_unproven(
        r#"
            struct Restores
            {
                mark: &Mark;

                trusted destruct() ensures(trusted live(self.mark)) {}
            }

            func observe(pos mark: &Mark) requires(trusted live(mark)) {}

            func restored()
            {
                let mut first = Mark {};

                { let restores = Restores { mark = &first }; }

                trusted observe(&first);
            }

            func another()
            {
                let mut second = Mark {};
                let mut third = Mark {};

                { let restores = Restores { mark = &second }; }

                trusted observe(&third);
            }
        "#,
        &["observe(&third)"],
    );
}

#[test]
fn a_promise_of_each_guard_in_an_array_counts_for_the_code_after_them() {
    assert_unproven_as(
        DiagnosticKind::CheckingRequirementNotProven,
        r#"
            struct Reset
            {
                value: &mut u32;

                destruct() ensures(self.value.* == 7) { self.value.* = 7; }
            }

            func need_seven(pos value: u32) requires(value == 7) {}

            func guarded()
            {
                let mut first: u32 = 0;
                let mut second: u32 = 0;
                let mut third: u32 = 0;

                { let guards = [Reset { value = &mut first }, Reset { value = &mut second }]; }

                need_seven(first);
                need_seven(second);
                need_seven(third);
            }
        "#,
        &["need_seven(third)"],
    );
}

#[test]
fn a_finalizer_keeps_its_promise_about_the_value() {
    assert_unproven_as(
        DiagnosticKind::CheckingPostconditionNotProven,
        r#"
            struct Job
            {
                mut complete: bool;

                finalize() ensures(self.complete) executes(total) { self.complete = true; }
            }

            struct Idle
            {
                mut started: bool;

                finalize() ensures(self.started) executes(total) {}
            }

            func caller() { let job = Job { complete = false }; }
        "#,
        &["self.started"],
    );
}

#[test]
fn a_value_keeps_its_condition_while_the_body_waits() {
    assert_unproven(
        r#"
            @link(name = "native")
            @symbol(name = "suspend")
            extern async func suspend();

            async func look(pos guard: &Guard)
                requires(trusted live(&guard.mark))
            {
                await suspend();
                trusted need(guard);
            }

            async func held() { let guard = lock(); await suspend(); }

            async func lent_later()
            {
                let mut guard = lock();

                await suspend();
                guard.count += 1;

                let count = &mut guard.count;

                count.* += 1;
            }

            async func shared_with_a_task()
            {
                let guard = lock();
                let task = trusted look(&guard).start();

                try await task.join();
                trusted need(&guard);
            }
        "#,
        &[],
    );
}

#[test]
fn a_shared_borrow_does_not_let_a_call_change_its_owner() {
    assert_unproven(
        r#"
            struct Queue { head: core.atomic.Atomic<DataPointer<u32>>; }

            struct QueueGuard
                requires(trusted live(&self.mark))
            {
                mark: Mark;
                queue: &mut Queue;

                trusted destruct() requires(trusted live(&self.mark)) {}

                trusted mut func get() -> &mut Queue
                    requires(trusted live(&self.mark))
                    ensures(trusted live(&self.mark))
                    executes(pure, total)
                {
                    return self.queue;
                }
            }

            trusted func lock_queue(pos queue: &mut Queue) -> QueueGuard
                ensures(trusted live(&result.mark))
            {
                return { mark = {}, queue = queue };
            }

            func give(pos pointer: DataPointer<u32>) {}

            func pointers(pos queue: &mut Queue, pos cell: &core.atomic.Atomic<DataPointer<u32>>)
            {
                let mut guard = lock_queue(queue);
                let list = trusted guard.get();
                let head = core.atomic.load<DataPointer<u32>, 0>(&list.head);

                give(head);
                core.atomic.store<DataPointer<u32>, 0>(cell, head);
            }
        "#,
        &[],
    );
}

#[test]
fn one_value_is_reported_once_however_the_body_ends() {
    assert_unproven(
        r#"
            func ways(pos count: u32) -> u32
            {
                let forged: Guard = { mark = {}, count = 1 };

                if count == 1 { return 1; }
                if count == 2 { return 2; }

                opaque();

                return 3;
            }

            func reaches_the_end(pos count: u32)
            {
                let other: Guard = { mark = {}, count = 2 };

                if count == 1 { return; }

                opaque();
            }
        "#,
        &["{ mark = {}, count = 1 }", "{ mark = {}, count = 2 }"],
    );
}

#[test]
fn a_caller_sees_what_the_new_owner_of_its_borrow_writes() {
    assert_unproven_as(
        DiagnosticKind::CheckingPostconditionNotProven,
        r#"
            struct Door { mut shut: bool; mut count: u32; }
            struct Opener { door: &mut Door; destruct() { self.door.shut = false; } }

            func change(pos door: &mut Door) {}

            func written(pos first: &mut Door) requires(first.shut) ensures(first.shut)
            {
                let other = first;

                other.shut = false;
            }

            func given(pos second: &mut Door) requires(second.shut) ensures(second.shut)
            {
                let other = second;

                change(other);
            }

            func on_one_path(pos third: &mut Door, pos flag: bool) requires(third.shut) ensures(third.shut)
            {
                if flag { let other = third; change(other); }
            }

            func in_a_struct(pos fourth: &mut Door) ensures(fourth.shut)
            {
                fourth.shut = true;

                let opener = Opener { door = fourth };
            }

            func another(pos door: &mut Door, pos next: &mut Door) requires(door.shut) ensures(door.shut)
            {
                let other = next;

                other.shut = false;
                change(other);
            }
        "#,
        &["first.shut", "second.shut", "third.shut", "fourth.shut"],
    );
}

#[test]
fn a_caller_sees_what_the_destructor_of_its_value_writes() {
    assert_unproven_as(
        DiagnosticKind::CheckingPostconditionNotProven,
        r#"
            struct Door { mut shut: bool; }

            struct Opens
            {
                opened: &mut Door;

                destruct() { self.opened.shut = false; }
                consume func finish() requires(self.opened.shut) ensures(self.opened.shut) {}
            }

            struct Leaves
            {
                door: &mut Door;

                destruct() executes(pure, total) {}
                consume func finish() requires(self.door.shut) ensures(self.door.shut) {}
            }

            struct Simple
            {
                door: &mut Door;

                consume func finish() requires(self.door.shut) ensures(self.door.shut) {}
            }
        "#,
        &["self.opened.shut"],
    );
}

#[test]
fn a_promise_about_a_struct_with_a_syntax_error_reports_that_error() {
    let errors = source_errors(
        r#"
            trusted module app;

            struct Mark {}

            trusted predicate live(value: &Mark);

            struct Guard { mark: Mark; mut uses: u32; }

            @link(name = "native")
            @symbol(name = "create")
            extern trusted func create() -> Guard ensures(trusted live(&result.mark));

            trusted func lock() -> Guard ensures(trusted live(&result.mark)) { return create(); }
        "#,
    );

    assert!(!errors.is_empty(), "`uses` can't name a field");
}

#[test]
fn a_finalizer_that_names_its_writes_keeps_what_it_promises_about_them() {
    let declarations = r#"
        struct Slot { mut number: u32; }

        struct Declared
        {
            slot: &mut Slot;

            trusted finalize() ensures(trusted open(self.slot.number)) writes(self.slot.number)
            {
                self.slot.number = 1;
            }
        }

        struct Undeclared
        {
            slot: &mut Slot;

            trusted finalize() ensures(trusted open(self.slot.number)) { self.slot.number = 1; }
        }

        func declared()
        {
            let mut slot: Slot = { number = 0 };
            { let ended: Declared = { slot = &mut slot }; }
            trusted write(slot.number);
        }

        func undeclared()
        {
            let mut slot: Slot = { number = 0 };
            { let ended: Undeclared = { slot = &mut slot }; }
            trusted write(slot.number + 0);
        }
    "#;

    assert_unproven(declarations, &["write(slot.number + 0)"]);
}

#[test]
fn a_raw_pointer_that_a_finalizer_stores_may_lead_into_the_ended_value() {
    let declarations = r#"
        using core.memory;

        struct Slot { mut pointer: DataPointer<u32>; }

        struct Stored
        {
            slot: &mut Slot;
            backing: &u32;

            trusted finalize()
                ensures(trusted core.memory.valid_read<u32>(pointer = self.slot.pointer, count = 1))
                writes(self.slot.pointer)
            {
                self.slot.pointer = core.memory.address_of<u32>(self.backing);
            }
        }

        func observe(pos pointer: DataPointer<u32>)
            requires(trusted core.memory.valid_read<u32>(pointer = pointer, count = 1)) {}

        func stored(pos backing: &u32)
        {
            let mut slot: Slot = { pointer = core.memory.null<u32>() };
            { let ended: Stored = { slot = &mut slot, backing = backing }; }
            trusted observe(slot.pointer);
        }
    "#;

    assert_unproven(declarations, &["observe(slot.pointer)"]);
}

#[test]
fn a_finalizer_that_replaces_what_a_part_requires_has_to_vouch_for_it() {
    assert_unproven(
        r#"
            struct Child
                requires(trusted live(self.target))
            {
                mut target: &Mark;

                trusted destruct() requires(trusted live(self.target)) {}
            }

            struct Vouching
            {
                mut child: Child;
                replacement: &Mark;

                trusted finalize() ensures(trusted live(self.child.target)) { self.child.target = self.replacement; }
            }

            struct Silent
            {
                mut child: Child;
                replacement: &Mark;

                finalize() { self.child.target = self.replacement; }
            }
        "#,
        &["self.child.target = self.replacement"],
    );
}

/// The value stays in place after its finalizer, but it ends right after it.
#[test]
fn the_error_of_a_finalizer_keeps_no_borrow_of_the_value_without_a_clause() {
    for (clause, error, valid) in [
        ("", "&self.flag", false),
        ("borrows()", "&self.flag", false),
        ("borrows(&self.flag)", "&self.flag", true),
        ("", "self.other", true),
        ("borrows()", "self.other", false),
    ] {
        let source = format!(
            r#"
            module app;

            struct Incident {{ flag: &bool; }}

            struct Owner
            {{
                flag: bool;
                other: &bool;

                finalize() -> Result<unit, Incident> {clause} {{ return Error({{ flag = {error} }}); }}
            }}
            "#
        );

        let application = compilation(&source);
        let diagnostics = application.check_diagnostics();

        if valid {
            assert!(!diagnostics.has_errors(), "{clause} {error}: {diagnostics:#?}");
        } else {
            assert_goal_state_diagnostic_kind(diagnostics, DiagnosticKind::CheckingUndeclaredResultBorrow);
        }
    }
}
