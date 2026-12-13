use crate::call_requirements::unproven_calls;
use bray_diagnostics::DiagnosticKind;

const DECLARATIONS: &str = r#"
    module app;

    struct Pair { first: u32; second: u32; }

    func small(pos value: u32) requires(value <= 10) {}
    func positive(pos value: u32) requires(value > 0) {}
    func at_least(pos value: i32, floor: i32) requires(value >= floor) {}

    const func twice(pos value: u32) -> u32
        requires(value < 100)
    {
        return value * 2;
    }
"#;

fn assert_unproven(body: &str, expected: &[&str]) {
    assert_eq!(unproven_calls(&format!("{DECLARATIONS}{body}"), &[]), expected, "{body}");
}

#[test]
fn a_caller_knows_what_the_body_of_a_const_function_returns() {
    assert_unproven(
        r#"
            const func through(pos value: u32) -> u32
                requires(value < 100)
            {
                return twice(value);
            }

            const func max(pos a: i32, pos b: i32) -> i32
            {
                if a >= b { return a; }
                return b;
            }

            const func clamp(pos value: u32) -> u32
            {
                let mut held = value;
                if held > 10 { held = 10; }
                return held;
            }

            const func count_up(limit: u32) -> u32
            {
                let mut index: u32 = 0;
                while index < limit { index = index + 1; }
                return index;
            }

            func proven(value: u32, a: i32, b: i32)
                requires(value <= 5)
            {
                small(twice(value));
                small(through(value));
                small(clamp(value + 50));
                at_least(max(a, b), floor = a);
                at_least(max(a, b), floor = b);
                if count_up(limit = value) < value { small(50); }
            }

            func high(value: u32) requires(value < 50) { small(twice(value)); }
            func unrelated(a: i32, b: i32) { at_least(max(a, b), floor = 0); }
            func reached(limit: u32) requires(limit < 5) { small(count_up(limit = limit)); }
        "#,
        &[
            "small(twice(value))",
            "at_least(max(a, b), floor = 0)",
            "small(count_up(limit = limit))",
        ],
    );
}

#[test]
fn a_caller_knows_the_parts_of_what_a_const_function_builds() {
    assert_unproven(
        r#"
            const func pair(pos value: u32) -> Pair { return Pair { first = value, second = 7 }; }

            const func find(pos value: u32) -> u32?
            {
                if value > 5 { return value; }
                return none;
            }

            func parts(value: u32)
            {
                small(pair(value).second);
                let made = pair(3);
                small(made.first);
                small(made.second);
                if let ?found = find(value) { positive(found); positive(value); }
                small(pair(value).first);
            }
        "#,
        &["small(pair(value).first)"],
    );
}

#[test]
fn a_condition_means_what_the_const_functions_in_it_return() {
    assert_unproven(
        r#"
            const func is_small(pos value: u32) -> bool { return value <= 10 && value > 2; }

            func guarded(value: u32)
            {
                if is_small(value) { small(value); positive(value); }
            }

            func required(value: u32)
                requires(value >= 100 || twice(value) < 20)
            {
                if value < 100 { small(value); }
            }

            func promised(value: u32) -> u32
                requires(value < 5)
                ensures(result == twice(value))
            {
                return value * 2;
            }

            // The call in the condition gives a result only where its own requirement holds.
            func outside(value: u32)
                requires(value >= 100 || twice(value) < 20)
            {
                small(value);
            }
        "#,
        &["small(value)"],
    );
}

#[test]
fn a_call_to_a_const_function_changes_what_its_body_changes() {
    let source = format!(
        r#"{DECLARATIONS}
            struct Counter
            {{
                mut count: u32;
                limit: u32;

                const mut func step() -> u32
                    requires(self.count < 1000)
                {{
                    self.count = self.count + 1;
                    return self.count;
                }}
            }}

            func steps(pos counter: &mut Counter)
                requires(counter.count < 3)
            {{
                small(counter.step());
                small(counter.step());
                small(counter.count);
                positive(counter.count);
                small(counter.limit);
            }}

            func run_mutating(pos counter: &mut Counter, run: const func(pos counter: &mut Counter))
                requires(counter.count < 3)
            {{
                run(counter);
                small(counter.count);
            }}

            func run_reading(run: const func(pos counter: &Counter))
            {{
                let counter = Counter {{ count = 5, limit = 5 }};
                run(&counter);
                small(counter.count + counter.limit);
            }}
        "#
    );

    // The method changes storage that it doesn't own, which its promise to be `pure` doesn't allow yet.
    assert_eq!(
        unproven_calls(&source, &[DiagnosticKind::CheckingExecutionGuaranteeNotProven]),
        ["small(counter.limit)", "small(counter.count)"]
    );
}

#[test]
fn a_member_means_the_body_that_its_type_selects() {
    assert_unproven(
        r#"
            trait Limit
            {
                const func limit() -> u32;
                const func double() -> u32 { return 6; }
                const func fixed() -> u32 ensures(result <= 10);
            }

            struct Inherits { size: u32; }
            struct Replaces { size: u32; }

            impl Inherits(Limit)
            {
                const func limit() -> u32 { return 8; }
                const func fixed() -> u32 ensures(result <= 10) { return 4; }
            }

            impl Replaces(Limit)
            {
                const func limit() -> u32 { return self.size; }
                const func double() -> u32 { return 60; }
                const func fixed() -> u32 ensures(result <= 10) { return 9; }
            }

            const func pick<T>(pos flag: bool, left: T, right: T) -> T
                with(T: Copyable)
            {
                if flag { return left; }
                return right;
            }

            func concrete(inherits: &Inherits, replaces: &Replaces, flag: bool, value: u32)
                requires(replaces.size < 5, value < 4)
            {
                small(inherits.limit());
                small(inherits.double());
                small(replaces.limit());
                small(pick(flag, left = value, right = 8));
            }

            func replaced(replaces: &Replaces) { small(replaces.double()); }

            func generic<T>(value: &T)
                with(T: Limit)
            {
                small(value.fixed());
                small(value.double());
            }
        "#,
        &["small(replaces.double())", "small(value.double())"],
    );
}

#[test]
fn a_body_that_calls_itself_again_is_read_once() {
    let source = format!(
        r#"{DECLARATIONS}
            const func even(pos value: u32) -> bool
            {{
                if value == 0 {{ return true; }}
                return odd(value - 1);
            }}

            const func odd(pos value: u32) -> bool
            {{
                if value == 0 {{ return false; }}
                return even(value - 1);
            }}

            const func grow<T>(value: T, count: u32) -> u32
                with(T: Copyable)
            {{
                if count == 0 {{ return 3; }}
                return grow(value = (value, value), count = count - 1);
            }}

            func base_cases(value: u32)
            {{
                if odd(value) {{ positive(value); }}
                if odd(0) {{ positive(0); }}
                small(grow(value = value, count = 0));
            }}

            func second_round(value: u32) {{ if odd(value) {{ positive(value - 1); }} }}
            func growing(value: u32) {{ small(grow(value = value, count = value)); }}
        "#
    );

    let others = [
        DiagnosticKind::CheckingCircularExecutionGuarantee,
        DiagnosticKind::CheckingExecutionProofDepthExceeded,
    ];

    assert_eq!(
        unproven_calls(&source, &others),
        [
            "positive(value - 1)",
            "small(grow(value = value, count = value))"
        ]
    );
}

#[test]
fn a_caller_knows_the_value_of_an_argument_that_it_omits() {
    assert_unproven(
        r#"
            struct Options { size: u32 = 4; limit: u32 = 90; }

            struct Holder<T>
            {
                value: T;
                size: u32;

                func put(extra: u32 = self.size, total: u32 = extra) requires(total <= 10) {}
            }

            func literal(value: u32, limit: u32 = 9) requires(limit <= 10) {}
            func earlier(value: u32, limit: u32 = value) requires(limit <= 10) {}
            func wrong(value: u32, limit: u32 = 11) requires(limit <= 10) {}

            const func within(pos value: u32, limit: u32 = 10) -> bool { return value <= limit; }
            const func inner(pos value: u32) -> bool { return within(value); }

            func proven(value: u32, holder: &Holder<bool>)
                requires(value < 5, holder.size < 3)
            {
                literal(value = value);
                earlier(value = value);
                holder.put();

                let options = Options {};
                small(options.size);
            }

            func in_a_const_body(value: u32) { if inner(value) { small(value); } }

            func high(value: u32) { earlier(value = value); }
            func method(holder: &Holder<bool>) { holder.put(); }
            func field() { let options = Options {}; small(options.limit); }
            func always_wrong(value: u32) { wrong(value = value); }
        "#,
        &[
            "earlier(value = value)",
            "holder.put()",
            "small(options.limit)",
            "wrong(value = value)",
        ],
    );
}

#[test]
fn defaults_that_need_each_other_end_the_search() {
    assert_unproven(
        r#"
            func first(value: u32 = second()) -> u32 { return value; }
            func second(value: u32 = first()) -> u32 { return value; }
            func starts() { small(first()); }
        "#,
        &["small(first())"],
    );
}
