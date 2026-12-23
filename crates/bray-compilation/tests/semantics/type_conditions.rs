//! Type conditions: what is true of a type because of its parts.

use bray_diagnostics::{DiagnosticKind, SeverityKind};

use crate::test_support::compilation;

const CONDITIONS: &str = "
    func send<T>(pos value: T) with(transferable<T>(), disposable<T>()) {}
    func keep<T>(pos value: T) with(self_contained<T>(), disposable<T>()) {}
    func drop<T>(pos value: T) with(disposable<T>()) {}
    struct Plain { id: u64; name: string; }
    struct Raw { address: DataPointer<u8>; }
    struct Holder { item: &Plain; }
    struct Window requires(main_thread_execution()) { id: u32; }
    struct Report { id: u32; finalize() -> Result<unit, bool> { return Ok(unit); } }";

/// Returns the kind of each error in a module with [`CONDITIONS`] and `declarations`, with the line of its first label,
/// counted from the first line of `declarations`, in source order.
fn errors(declarations: &str) -> Vec<(DiagnosticKind, isize)> {
    let source = format!("module app;\nusing core.memory;{CONDITIONS}\n{declarations}");
    let first = isize::try_from(source.matches('\n').count() - declarations.matches('\n').count()).expect("fits");
    let compilation = compilation(&source);

    compilation
        .check_diagnostics()
        .iter()
        // A call that no candidate accepts also leaves its type unknown.
        .filter(|diagnostic| {
            diagnostic.severity() == SeverityKind::Error
                && diagnostic.kind() != DiagnosticKind::CheckingCannotInferExpressionType
        })
        .map(|diagnostic| {
            let span = diagnostic.primary_span().expect("an error points at the source");
            let start = usize::try_from(compilation.text_span(span).start().bytes()).expect("a source offset fits");

            let line = isize::try_from(source[..start].matches('\n').count()).expect("fits");

            (start, diagnostic.kind(), line + 1 - first)
        })
        .collect::<std::collections::BTreeSet<_>>()
        .into_iter()
        .map(|(_, kind, line)| (kind, line))
        .collect()
}

/// Checks that the only errors are calls whose arguments don't satisfy a condition, on these lines.
fn assert_unsatisfied_calls(declarations: &str, lines: &[isize]) {
    let expected = lines
        .iter()
        .map(|line| (DiagnosticKind::CheckingTypeConditionNotSatisfied, *line))
        .collect::<Vec<_>>();

    assert_eq!(errors(declarations), expected, "{declarations}");
}

#[test]
fn a_type_condition_follows_from_the_parts_of_a_type() {
    let declarations = "func check(
            pos number: u32,
            pos plain: Plain,
            pos raw: Raw,
            pos address: DataPointer<u8>,
            pos pair: (u32, Plain),
            pos list: [Plain; 2],
            pos maybe: Raw?,
            pos boxed: box Plain,
            pos window: Window,
        ) {
            send(number);
            send(plain);
            send(raw);
            send(address);
            send(pair);
            send(list);
            send(maybe);
            send(boxed);
            send(window);
        }";

    assert_unsatisfied_calls(declarations, &[14, 15, 18, 20]);
}

#[test]
fn threads_can_share_a_value_when_a_shared_borrow_of_it_is_transferable() {
    let declarations =
        "func check(pos plain: &Plain, pos raw: &Raw, pos changed: &mut Plain, pos raw_changed: &mut Raw) {
            send(plain);
            send(raw);
            send(changed);
            send(raw_changed);
        }";

    assert_unsatisfied_calls(declarations, &[3, 5]);
}

#[test]
fn a_self_contained_value_holds_no_borrow() {
    let declarations = "func check(pos plain: Plain, pos borrowed: &Plain, pos holder: Holder, pos raw: Raw) {
            keep(plain);
            keep(borrowed);
            keep(holder);
            keep(raw);
        }";

    assert_unsatisfied_calls(declarations, &[3, 4, 5]);
}

#[test]
fn a_disposable_value_has_no_finalizer_that_can_fail() {
    let declarations =
        "func check(pos plain: Plain, pos report: Report, pos reports: [Report; 1], pos borrowed: &Report) {
            drop(plain);
            drop(report);
            drop(reports);
            drop(borrowed);
        }";

    assert_unsatisfied_calls(declarations, &[3, 4]);
}

#[test]
fn a_value_is_disposable_when_its_finalizer_has_nothing_to_do_for_every_value() {
    let declarations = "struct Ready<const READY: bool> { async finalize() when(READY) { executes(pure, total) } {} }
        struct Few<const N: usize> { async finalize() when(N < 3) { executes(pure, total) } {} }
        struct Open { ready: bool; async finalize() when(self.ready) { executes(pure, total) } {} }
        struct Sure
        {
            finalize() -> Result<unit, bool> executes(pure, total) ensures(result matches Ok(_)) { return Ok(unit); }
        }
        struct Unsure { finalize() -> Result<unit, bool> executes(pure, total) { return Ok(unit); } }
        struct Busy { finalize() -> Result<unit, bool> ensures(result matches Ok(_)) { return Ok(unit); } }
        func ready(pos value: Ready<true>) { drop(value); }
        func waiting(pos value: Ready<false>) { drop(value); }
        func few(pos value: Few<2>) { drop(value); }
        func many(pos value: Few<3>) { drop(value); }
        func open(pos value: Open) { drop(value); }
        func sure(pos value: Sure) { drop(value); }
        func unsure(pos value: Unsure) { drop(value); }
        func busy(pos value: Busy) { drop(value); }
        func generic<const READY: bool>(pos value: Ready<READY>) { drop(value); }";

    assert_unsatisfied_calls(declarations, &[11, 13, 14, 16, 17, 18]);
}

#[test]
fn a_call_names_the_type_condition_that_its_argument_misses() {
    let source =
        format!("module app;\nusing core.memory;{CONDITIONS}\nfunc check(pos holder: Holder) {{ keep(holder); }}");

    let application = compilation(&source);

    let diagnostic = application
        .check_diagnostics()
        .iter()
        .find(|diagnostic| diagnostic.kind() == DiagnosticKind::CheckingTypeConditionNotSatisfied)
        .expect("the call reports the condition");

    let rendered = bray_messages::DiagnosticRenderer::english().render(diagnostic);

    assert_eq!(rendered.message(), "app.Holder doesn't satisfy 'self_contained'");

    assert_eq!(
        rendered.notes().iter().map(|note| note.message()).collect::<Vec<_>>(),
        [
            "The called declaration states this condition in its `with(...)` clause. Pass a value of a type that \
             satisfies it. In generic code, state the condition for your own type parameters, as in \
             `with(transferable<T>())`."
        ]
    );
}

#[test]
fn a_condition_about_a_type_parameter_holds_where_a_with_clause_states_it() {
    let declarations = "struct Pair<T> { first: T; second: T; }
        func stated<T>(pos value: T) with(transferable<T>(), disposable<T>()) { send(value); }
        func missing<T>(pos value: T) { send(value); }
        func follows<T>(pos value: Pair<T>) with(transferable<T>(), disposable<T>()) { send(value); }
        func borrowed<T>(pos value: &T) with(transferable<T>()) { send(value); }
        func shared<T>(pos value: &T) with(transferable<&T>()) { send(value); }
        func other<T>(pos value: T) with(self_contained<T>(), disposable<T>()) { send(value); }";

    assert_unsatisfied_calls(declarations, &[3, 7]);
}

#[test]
fn a_copyable_type_parameter_is_disposable() {
    let declarations = "func passes<T>(pos value: T) with(T: Copyable) { drop(value); }
        func ends<T>(pos value: T) with(T: Copyable) { let kept: T = value; }
        func ends_open<T>(pos value: T) { let kept: T = value; }";

    assert_eq!(errors(declarations), [(DiagnosticKind::CheckingUnresolvedFinalization, 3)]);
}

#[test]
fn a_struct_or_union_that_states_a_condition_about_itself_is_checked_against_its_parts() {
    let declarations = "struct Order with(transferable<Self>()) { id: u64; lines: [Plain; 4]; }
        struct Pointing with(transferable<Self>()) { id: u64; address: DataPointer<u8>; }
        struct Open<T> with(transferable<Self>()) { value: T; }
        struct Stated<T> with(transferable<T>(), transferable<Self>()) { value: T; }
        struct Node with(self_contained<Self>()) { value: u32; next: box Node?; }
        union Shape with(self_contained<Self>()) { Square(pos side: u32); Held(pos item: &Plain); }
        struct Watched with(transferable<Self>()) requires(main_thread_execution()) { id: u32; }
        func check(pos order: Order) { send(order); }";

    assert_eq!(
        errors(declarations),
        [
            (DiagnosticKind::CheckingTypeConditionFieldNotSatisfied, 2),
            (DiagnosticKind::CheckingTypeConditionFieldNotSatisfied, 3),
            (DiagnosticKind::CheckingTypeConditionFieldNotSatisfied, 6),
            (DiagnosticKind::CheckingTypeConditionNotSatisfied, 7),
        ]
    );

    let source = format!("module app;\nusing core.memory;{CONDITIONS}\n{declarations}");
    let application = compilation(&source);

    bray_testing::assert_goal_state_diagnostic_kind(
        application.check_diagnostics(),
        DiagnosticKind::CheckingTypeConditionFieldNotSatisfied,
    );

    bray_testing::assert_goal_state_diagnostic_kind(
        application.check_diagnostics(),
        DiagnosticKind::CheckingTypeConditionNotSatisfied,
    );
}

#[test]
fn every_type_that_implements_a_trait_satisfies_what_the_trait_states_about_itself() {
    let declarations = "trait Job with(transferable<Self>()) { func run(); }
        trait Work { func run(); }
        impl plain_job = Plain(Job) { func run() {} }
        impl raw_job = Raw(Job) { func run() {} }
        impl raw_work = Raw(Work) { func run() {} }
        func start(pos job: box view Job, pos task: box view Work) {
            send(job);
            send(task);
        }";

    assert_eq!(
        errors(declarations),
        [
            (DiagnosticKind::CheckingTypeConditionNotSatisfied, 4),
            (DiagnosticKind::CheckingTypeConditionNotSatisfied, 8),
        ]
    );
}

#[test]
fn a_type_condition_is_only_a_whole_item_of_a_with_clause() {
    let declarations = "func required<T>(pos value: T) requires(transferable<T>()) {}
        func nested<T>(pos value: &T) with(transferable<T>() || self_contained<T>()) {}";

    assert_eq!(
        errors(declarations),
        [
            (DiagnosticKind::CheckingIncompatibleCandidate, 1),
            (DiagnosticKind::CheckingIncompatibleCandidate, 2),
            (DiagnosticKind::CheckingIncompatibleCandidate, 2),
        ]
    );
}

#[test]
fn a_written_generic_type_meets_the_with_clauses_of_its_declaration() {
    let declarations = "struct Kept<T> with(self_contained<T>()) { value: T; }
        trait Shown { func show(); }
        struct Listed<T> with(T: Shown) { value: T; }
        struct Outer { kept: Kept<&u32>; listed: Listed<u32>; }
        func parameter(pos kept: Kept<&u32>, pos listed: Listed<u32>) {}
        func returned(pos kept: [Kept<&u32>; 1]) -> Kept<u32> { return { value = 1 }; }
        func open<T>(pos kept: &Kept<T>) {}
        func local(pos number: &u32) {
            let kept: Kept<&u32>? = none;
            let built = Kept { value = number };
        }";

    let unmet = DiagnosticKind::CheckingGenericTypeConstraintUnsatisfied;

    assert_eq!(
        errors(declarations),
        [
            (unmet, 4),
            (unmet, 4),
            (unmet, 5),
            (unmet, 5),
            (unmet, 6),
            (unmet, 7),
            (unmet, 9),
            (DiagnosticKind::CheckingIncompatibleExpressionType, 10),
        ]
    );
}

#[test]
fn memory_field_types_take_their_conditions_from_what_they_point_to() {
    let declarations = "func check(
            pos owned: core.memory.OwnedPointer<Plain>,
            pos owned_raw: core.memory.OwnedPointer<Raw>,
            pos owned_holder: core.memory.OwnedPointer<Holder>,
            pos shared: core.memory.SharedPointer<Plain>,
            pos guarded: core.memory.Guarded<Plain>,
            pos guarded_raw: &core.memory.Guarded<Raw>,
        ) {
            send(owned);
            send(owned_raw);
            send(&owned);
            send(shared);
            send(&guarded);
            send(guarded_raw);
            keep(owned);
            keep(owned_holder);
            keep(shared);
            drop(owned);
            drop(guarded);
        }";

    assert_unsatisfied_calls(declarations, &[10, 14, 16]);
}

#[test]
fn an_owner_of_memory_is_disposable_only_when_what_it_holds_is() {
    let declarations = "func check(
            pos owned: core.memory.OwnedPointer<Report>,
            pos owner: core.memory.SharedOwner<Report>,
            pos guarded: core.memory.Guarded<Report>,
            pos uninit: Uninit<Report>,
            pos shared: core.memory.SharedPointer<Report>,
        ) {
            drop(owned);
            drop(owner);
            drop(guarded);
            drop(uninit);
            drop(shared);
        }";

    assert_unsatisfied_calls(declarations, &[8, 9, 10, 11]);
}

#[test]
fn guarded_storage_holds_its_value_and_gives_its_address() {
    let declarations = "const START: core.memory.Guarded<u32> = core.memory.guarded<u32>(1);
        func address(pos storage: &core.memory.Guarded<Plain>) -> DataPointer<Plain> {
            return core.memory.guarded_address(storage);
        }
        func store(pos plain: Plain) -> core.memory.Guarded<Plain> {
            return core.memory.guarded(plain);
        }";

    assert_eq!(errors(declarations), []);
}

#[test]
fn a_with_clause_that_always_holds_accepts_every_type() {
    let declarations = "struct Always<T> with(true) { value: T; }
        func make(pos number: &u32) -> Always<&u32> { return { value = number }; }";

    assert_eq!(errors(declarations), []);
}

#[test]
fn a_null_address_meets_the_requirement_of_each_pointer_type() {
    let declarations = "func owned() -> core.memory.OwnedPointer<u32> { return { address = core.memory.null<u32>() }; }
        func shared() -> core.memory.SharedPointer<u32> { return { address = core.memory.null<u32>() }; }
        func owner() -> core.memory.SharedOwner<u32> { return { address = core.memory.null<u32>() }; }
        func other(pos address: DataPointer<u32>) -> core.memory.OwnedPointer<u32> { return { address = address }; }";

    assert_eq!(errors(declarations), [(DiagnosticKind::CheckingTrustedObligationNotProven, 4)]);
}

#[test]
fn a_type_whose_parts_grow_without_end_is_reported_where_it_is_declared() {
    let declarations = "struct Node<T> { value: T; next: (box Node<(T,)>)?; }
        func check(pos node: Node<u32>) { send(node); }";

    assert_eq!(errors(declarations), [(DiagnosticKind::CheckingGrowingType, 1)]);
}

#[test]
fn a_type_condition_sees_the_type_that_an_implementation_gives_a_type_member() {
    let declarations = "trait Source { type Input; }
        struct Step<T> with(T: Source) { value: T(Source).Input; }
        impl PlainSource = Plain(Source) { type Input = u32; }
        impl RawSource = Raw(Source) { type Input = DataPointer<u8>; }
        func check(pos plain: Step<Plain>, pos raw: Step<Raw>)
        {
            send(plain);
            send(raw);
        }";

    assert_unsatisfied_calls(declarations, &[8]);
}

#[test]
fn a_shared_owner_of_uninitialized_storage_can_hold_a_trait_view() {
    let declarations = "trait Job with(self_contained<Self>()) { func run(); }
        struct Slot with(self_contained<Self>())
        {
            job: core.memory.SharedOwner<core.memory.Guarded<Uninit<box[Heap] view Job>>>;
        }";

    assert_eq!(
        errors(declarations),
        [(DiagnosticKind::CheckingTypeConditionFieldNotSatisfied, 2)]
    );
}
