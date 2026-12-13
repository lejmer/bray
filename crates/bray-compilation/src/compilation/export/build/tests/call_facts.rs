//! An importing package reads `const` bodies and default values like the package that declares them.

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
    func reached() { let owner = {api}seal(); {api}inspect({api}marker(&owner)); }
    func first() { let owner = {api}seal(); {api}inspect({api}chosen(&owner, first = true)); }
    func second() { let owner = {api}seal(); {api}inspect({api}chosen(&owner, first = false)); }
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

            diagnostic.primary_span().expect("the error names a call").range()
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
