//! An importing package reads `const` bodies, default values and the initializers of statics like the package that
//! declares them.

use bray_diagnostics::DiagnosticKind;

use super::fixtures::{compilation, execution_consumer};
use crate::Compilation;

const PROVIDER: &str = r#"
    module api;

    struct Options { size: u32 = 4; limit: u32 = 90; }

    struct Gauge
    {
        size: u32;

        const func current() -> u32 { return self.size; }
        const func fixed() -> u32 { return 60; }
    }

    const CAP: u32 = 10;

    const func capped(pos value: u32) -> u32
    {
        if value > CAP { return CAP; }
        return value;
    }

    const func clamp(pos value: u32) -> u32 { return capped(value); }

    const func twice(pos value: u32) -> u32
        requires(value < 100)
    {
        return value * 2;
    }

    const func pick<T>(pos flag: bool, left: T, right: T) -> T
        with(T: Copyable)
    {
        if flag { return left; }
        return right;
    }

    trait Limit { const SIZE: u32 = 2; static const func cap() -> u32 { return 4; } }
    struct Low {}
    struct High {}
    impl LowLimit = Low(Limit) { const SIZE: u32 = 6; static const func cap() -> u32 { return 5; } }
    impl HighLimit = High(Limit) { static const func cap() -> u32 { return 400; } }

    const func cap_of<T>() -> u32
        with(T: Limit)
    {
        return T.cap();
    }

    func size_of_it<T>() -> u32 ensures(result <= T.SIZE) with(T: Limit) { return T.SIZE; }
    func within<T>(pos value: u32) requires(value <= T.SIZE) with(T: Limit) {}
    func at_most<const N: u32>(pos value: u32) requires(value <= N) {}

    func small(pos value: u32) requires(value <= 10) {}
    func earlier(value: u32, limit: u32 = value, cap: u32 = CAP) requires(limit <= cap) {}
"#;

const CONSUMER: &str = r#"
    func proven(value: u32, flag: bool, gauge: &{api}Gauge)
        requires(value < 5, gauge.size < 5)
    {
        {api}small({api}clamp(value + 50));
        {api}small({api}twice(value));
        {api}small({api}pick(flag, left = value, right = 8));
        {api}small(gauge.current());
        {api}small({api}cap_of<{api}Low>());
        {api}earlier(value = value);
        {api}small({api}size_of_it<{api}Low>());
        {api}within<{api}Low>(6);
        {api}within<{api}High>(2);
        {api}at_most<5>(5);

        let options = {api}Options {};
        {api}small(options.size);
    }

    func high(value: u32) requires(value < 50) { {api}small({api}twice(value)); }
    func fixed(gauge: &{api}Gauge) { {api}small(gauge.fixed()); }
    func selected() { {api}small({api}cap_of<{api}High>()); }
    func generic<T>(value: u32) requires(value <= T.SIZE) with(T: {api}Limit) { {api}within<T>(value); }
    func constant() { {api}within<{api}High>(6); }
    func omitted(value: u32) { {api}earlier(value = value); }
    func field() { let options = {api}Options {}; {api}small(options.limit); }
"#;

const OWNERS: &str = r#"
    trusted module api;

    struct Marker {}
    struct Owner { mark: Marker; other: Marker; }

    trusted predicate sealed(marker: &Marker);

    trusted func seal() -> Owner
        ensures(trusted sealed(marker = &result.mark))
    {
        return { mark = Marker {}, other = Marker {} };
    }

    const func marker(pos owner: &Owner) -> &Marker executes(pure, total) { return &owner.mark; }

    const func chosen(pos owner: &Owner, first: bool) -> &Marker executes(pure, total)
    {
        if first { return marker(owner); }
        return &owner.other;
    }

    func inspect(pos marker: &Marker) requires(trusted sealed(marker)) {}
"#;

const OWNER_CONSUMER: &str = r#"
    func reached() { let owner = {api}seal(); trusted {api}inspect({api}marker(&owner)); }
    func first() { let owner = {api}seal(); trusted {api}inspect({api}chosen(&owner, first = true)); }
    func second() { let owner = {api}seal(); trusted {api}inspect({api}chosen(&owner, first = false)); }
"#;

const STATICS: &str = r#"
    module api;

    struct Limits { low: u32; high: u32; size: u32 = 4; }

    const CAP: u32 = 10;

    const func up_to(pos high: u32) -> Limits { return { low = CAP, high = high }; }

    static LIMITS: Limits = { low = 3, high = 90 };
    static CALLED: Limits = up_to(7);
    static SIZED<const N: u32>: Limits = up_to(N);
    static COUNT: u32 = CAP + 80;

    func small(pos value: u32) requires(value <= 10) {}
    func at_most<const N: u32>(pos value: u32) requires(value <= N) {}
"#;

const STATICS_CONSUMER: &str = r#"
    @link(name = "native")
    @symbol(name = "change")
    extern func change();

    func read()
    {
        let limits = &{api}LIMITS;
        change();
        {api}small(limits.low);
        {api}small({api}LIMITS.size);
        {api}small({api}CALLED.low);
        {api}small({api}CALLED.high);
        {api}at_most<90>({api}COUNT);
    }

    func sized()
    {
        {api}small({api}SIZED<8>.high);
        {api}small({api}SIZED<80>.high);
    }

    func generic<const N: u32>() { {api}at_most<N>({api}SIZED<N>.high); }
    func high() { {api}small({api}LIMITS.high); }
    func count() { {api}small({api}COUNT); }
"#;

const STATIC_OWNERS: &str = r#"
    trusted module api;

    struct Marker {}
    struct Owner { mark: Marker; other: Marker; id: u32; }
    struct Holder { owner: Owner; count: u32; }
    struct Kit { owner: Owner = seal(5); }
    struct Region { start: DataPointer<u8>?; }

    trusted predicate sealed(marker: &Marker, id: u32);
    trusted predicate filled(region: &Region);

    trusted const func seal(pos id: u32) -> Owner
        ensures(trusted sealed(marker = &result.mark, id = id), result.id == id)
        executes(pure, total)
    {
        return { mark = Marker {}, other = Marker {}, id = id };
    }

    const func plain(pos id: u32) -> Owner { return { mark = Marker {}, other = Marker {}, id = id }; }

    trusted const func region() -> Region
        ensures(trusted filled(region = &result))
        executes(pure, total)
    {
        return { start = none };
    }

    static DIRECT: Owner = seal(5);
    static BLOCK: Owner = { let owner = seal(5); yield owner; };
    static CHOSEN<const N: u32>: Owner = if N > 5 { yield seal(5); } else { yield seal(5); };
    static PARTIAL<const N: u32>: Owner = if N > 5 { yield seal(5); } else { yield plain(5); };
    static HELD: Holder = { owner = seal(5), count = 2 };
    static SIZED<const N: u32>: Owner = seal(N);
    static PLAIN: Owner = plain(5);
    @thread_local static REGION: Region = region();

    func inspect(pos marker: &Marker, pos id: u32 = 5) requires(trusted sealed(marker = marker, id = id)) {}
    func inspect_all(pos owner: &Owner) requires(trusted sealed(marker = &owner.mark, id = owner.id)) {}
    func read(pos region: &Region) requires(trusted filled(region = region)) {}

    func sealed_default(owner: Owner = seal(5)) requires(trusted sealed(marker = &owner.mark, id = 5)) {}
    func earlier_default(id: u32, owner: Owner = seal(id)) requires(trusted sealed(marker = &owner.mark, id = id)) {}
    func plain_default(owner: Owner = plain(5)) requires(trusted sealed(marker = &owner.mark, id = 5)) {}
"#;

const STATIC_OWNERS_CONSUMER: &str = r#"
    @link(name = "native")
    @symbol(name = "change")
    extern func change();

    func statics()
    {
        trusted {api}inspect(&{api}DIRECT.mark);
        change();
        trusted {api}inspect(&{api}DIRECT.mark);
        trusted {api}inspect_all(&{api}DIRECT);
        trusted {api}inspect(&{api}BLOCK.mark);
        trusted {api}inspect(&{api}CHOSEN<8>.mark);
        trusted {api}inspect(&{api}HELD.owner.mark);
        trusted {api}inspect(&{api}SIZED<7>.mark, 7);
        trusted {api}inspect(&{api}SIZED<5>.mark);
    }

    func generic<const N: u32>() { trusted {api}inspect(&{api}SIZED<N>.mark, N); }
    func part() { trusted {api}inspect(&{api}DIRECT.other); }
    func partial() { trusted {api}inspect(&{api}PARTIAL<8>.mark); }
    func instance() { trusted {api}inspect(&{api}SIZED<7>.mark, 8); }
    func plain_value() { trusted {api}inspect(&{api}PLAIN.mark); }
    func memory() { trusted {api}read(&{api}REGION); }

    func defaults()
    {
        trusted {api}sealed_default();
        trusted {api}earlier_default(id = 9);

        let kit = {api}Kit {};
        trusted {api}inspect(&kit.owner.mark);
    }

    func plain_argument() { trusted {api}plain_default(); }
"#;

/// Checks which calls of a consumer have an unproven requirement, in the package of its provider and in another one.
fn assert_unproven(provider: &str, consumer: &str, usings: &str, kind: DiagnosticKind, calls: &[&str]) {
    let compiled = compilation(provider);

    assert!(compiled.check_diagnostics().is_empty(), "{:#?}", compiled.check_diagnostics());

    let local = format!("{provider}{}", consumer.replace("{api}", ""));

    let importing = format!(
        "module app;\nusing example.package.api;\n{usings}{}",
        consumer.replace("{api}", "example.package.api.")
    );

    for (checked, source, api) in [
        (compilation(&local), &local, ""),
        (execution_consumer(&compiled, &importing), &importing, "example.package.api."),
    ] {
        let calls = calls.iter().map(|call| call.replace("{api}", api)).collect::<Vec<_>>();

        assert_eq!(unproven_calls(&checked, source, kind), calls);
    }
}

/// Returns the source of each call with an unproven requirement.
fn unproven_calls(checked: &Compilation, source: &str, kind: DiagnosticKind) -> Vec<String> {
    let diagnostics = checked.check_diagnostics();

    let mut unproven = diagnostics
        .iter()
        .map(|diagnostic| {
            assert_eq!(diagnostic.kind(), kind, "{diagnostics:#?}");

            checked
                .text_span(diagnostic.primary_span().expect("the error names a call"))
                .range()
        })
        .collect::<Vec<_>>();

    unproven.sort_unstable_by_key(|range| range.start());

    unproven
        .into_iter()
        .map(|range| source[range.start().bytes() as usize..range.end().bytes() as usize].to_owned())
        .collect()
}

#[test]
fn an_importing_package_knows_const_bodies_and_default_values() {
    assert_unproven(
        PROVIDER,
        CONSUMER,
        "using example.package.api.LowLimit;\nusing example.package.api.HighLimit;\n",
        DiagnosticKind::CheckingRequirementNotProven,
        &[
            "{api}small({api}twice(value))",
            "{api}small(gauge.fixed())",
            "{api}small({api}cap_of<{api}High>())",
            "{api}within<{api}High>(6)",
            "{api}earlier(value = value)",
            "{api}small(options.limit)",
        ],
    );
}

#[test]
fn an_importing_package_knows_which_value_a_const_function_returns_a_borrow_of() {
    assert_unproven(
        OWNERS,
        OWNER_CONSUMER,
        "",
        DiagnosticKind::CheckingTrustedObligationNotProven,
        &["{api}inspect({api}chosen(&owner, first = false))"],
    );
}

#[test]
fn an_importing_package_knows_the_values_of_statics() {
    assert_unproven(
        STATICS,
        STATICS_CONSUMER,
        "",
        DiagnosticKind::CheckingRequirementNotProven,
        &[
            "{api}small({api}SIZED<80>.high)",
            "{api}small({api}LIMITS.high)",
            "{api}small({api}COUNT)",
        ],
    );
}

#[test]
fn an_importing_package_knows_the_trusted_evidence_in_statics_and_default_values() {
    assert_unproven(
        STATIC_OWNERS,
        STATIC_OWNERS_CONSUMER,
        "",
        DiagnosticKind::CheckingTrustedObligationNotProven,
        &[
            "{api}inspect(&{api}DIRECT.other)",
            "{api}inspect(&{api}PARTIAL<8>.mark)",
            "{api}inspect(&{api}SIZED<7>.mark, 8)",
            "{api}inspect(&{api}PLAIN.mark)",
            "{api}read(&{api}REGION)",
            "{api}plain_default()",
        ],
    );
}

#[test]
fn an_importing_package_knows_what_confined_and_const_functions_change() {
    let provider = r#"
        module api;

        struct Cell { mut value: i64; }

        func fill(pos cell: &mut Cell) executes(confined, total) { cell.value = 4; }
        const func set(pos cell: &mut Cell) { cell.value = 5; }
    "#;

    let consumer = r#"
        func confined(pos cell: &mut {api}Cell) executes(confined, total) { {api}fill(cell); {api}set(cell); }

        func own_value() -> i64 executes(pure, total)
        {
            let mut cell = {api}Cell { value = 1 };

            {api}set(&mut cell);

            return cell.value;
        }

        func given_value(pos cell: &mut {api}Cell) executes(pure, total) { {api}set(cell); }
    "#;

    assert_unproven(
        provider,
        consumer,
        "",
        DiagnosticKind::CheckingExecutionGuaranteeNotProven,
        &["pure"],
    );
}

#[test]
fn an_importing_package_knows_what_a_write_set_names() {
    let provider = r#"
        module api;

        struct State { mut ready: bool; }

        func change(pos state: &mut State, other: &mut State) writes(state) { state.ready = !other.ready; }
        func need(pos ready: bool) requires(ready) {}
    "#;

    let consumer = r#"
        func keeps(pos state: &mut {api}State, pos other: &mut {api}State)
            requires(state.ready, other.ready)
        {
            {api}change(state, other = other);
            {api}need(other.ready);
            {api}need(state.ready);
        }
    "#;

    assert_unproven(
        provider,
        consumer,
        "",
        DiagnosticKind::CheckingRequirementNotProven,
        &["{api}need(state.ready)"],
    );
}
