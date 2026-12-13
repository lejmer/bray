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

/// Returns the source of each call with an unproven requirement.
fn unproven_calls(checked: &Compilation, source: &str) -> Vec<String> {
    let diagnostics = checked.check_diagnostics();

    let mut unproven = diagnostics
        .iter()
        .map(|diagnostic| {
            assert_eq!(
                diagnostic.kind(),
                DiagnosticKind::CheckingRequirementNotProven,
                "{diagnostics:#?}"
            );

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
    let provider = compilation(PROVIDER);

    assert!(provider.check_diagnostics().is_empty(), "{:#?}", provider.check_diagnostics());

    let calls = [
        "{api}small({api}twice(value))",
        "{api}small(gauge.fixed())",
        "{api}small({api}cap_of<{api}High>())",
        "{api}within<{api}High>(6)",
        "{api}earlier(value = value)",
        "{api}small(options.limit)",
    ];

    let local = format!("{PROVIDER}{}", CONSUMER.replace("{api}", ""));

    let importing = format!(
        "module app;\nusing example.package.api;\nusing example.package.api.LowLimit;\nusing example.package.api.HighLimit;\n{}",
        CONSUMER.replace("{api}", "example.package.api.")
    );

    assert_eq!(
        unproven_calls(&compilation(&local), &local),
        calls.map(|call| call.replace("{api}", ""))
    );

    assert_eq!(
        unproven_calls(&execution_consumer(&provider, &importing), &importing),
        calls.map(|call| call.replace("{api}", "example.package.api."))
    );
}
