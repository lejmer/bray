use bray_diagnostics::DiagnosticKind;

use super::support::fixtures::source_errors;

const HELPERS: &str = r#"
    module app;

    struct State { mut count: u32; }
    struct Machine { mut state: State; mut spare: State; }
    struct Window { mut state: &State; mut size: u32; }

    func need_same(pos left: &State, pos right: &State)
        requires(same(left.*, right.*))
    {
    }

    func current(pos machine: &Machine) -> &State
        borrows(&machine.state)
        ensures(same(result.*, machine.state))
    {
        return &machine.state;
    }

    func some_state(pos machine: &Machine) -> &State
        borrows(machine)
    {
        return &machine.state;
    }
"#;

/// Checks a function and compares what it reports.
fn assert_errors(body: &str, expected: &[(DiagnosticKind, &str)]) {
    let errors = source_errors(&format!("{HELPERS}{body}"));

    let errors = errors.iter().map(|(kind, text)| (*kind, text.as_str())).collect::<Vec<_>>();

    assert_eq!(errors, expected, "{body}");
}

#[test]
fn places_that_are_the_same_storage_are_known_to_be() {
    for body in [
        // Two borrows of one place.
        r#"
            func borrowed_twice(pos machine: &Machine)
            {
                need_same(&machine.state, &machine.state);
            }
        "#,
        // The promise of a call, in either direction.
        r#"
            func promised(pos machine: &Machine)
            {
                need_same(current(machine), &machine.state);
                need_same(&machine.state, current(machine));
            }
        "#,
        // A chain of promises.
        r#"
            func chain(pos machine: &Machine)
            {
                let first = current(machine);
                let second = current(machine);

                need_same(first, second);
            }
        "#,
        // The caller promises it.
        r#"
            func required(pos left: &State, pos right: &State)
                requires(same(right.*, left.*))
            {
                need_same(left, right);
            }
        "#,
        // Every path leads to it.
        r#"
            func on_each_path(pos machine: &Machine, flag: bool)
            {
                let state = if flag { yield current(machine); } else { yield &machine.state; };

                need_same(state, &machine.state);
            }
        "#,
        // A write into a place leaves it where it is.
        r#"
            func written(mut machine: Machine)
            {
                machine.state = { count = 1 };
                machine.state.count = 2;

                need_same(current(&machine), &machine.state);
            }
        "#,
        // The parts of one place are the same places too, and so is an element at one position.
        r#"
            func part(pos left: &Machine, pos right: &Machine)
                requires(same(left.*, right.*))
            {
                need_same(&left.state, &right.state);
            }

            func element(pos states: &[State], index: usize)
                requires(index < states.length())
            {
                need_same(&states[index], &states[index]);
            }
        "#,
        // What a reference in a value reaches.
        r#"
            func viewed(pos machine: &Machine)
            {
                let window: Window = { state = &machine.state, size = 1 };

                need_same(window.state, &machine.state);
            }
        "#,
        // One storage has one value.
        r#"
            func contents(pos left: &State, pos right: &State)
                requires(same(left.*, right.*))
                ensures(left.count == right.count)
            {
            }
        "#,
        // A predicate gives the relation a name.
        r#"
            predicate is_current(state: &State, machine: &Machine) = same(state.*, machine.state);

            func named(pos machine: &Machine) -> &State
                borrows(&machine.state)
                ensures(is_current(result, machine))
            {
                return current(machine);
            }

            func use_named(pos machine: &Machine)
            {
                need_same(named(machine), &machine.state);
            }
        "#,
    ] {
        assert_errors(body, &[]);
    }
}

#[test]
fn equal_values_are_not_the_same_storage() {
    let unproven = DiagnosticKind::CheckingRequirementNotProven;

    for (body, call) in [
        (
            r#"
                func parts(pos machine: &Machine)
                {
                    need_same(&machine.state, &machine.spare);
                }
            "#,
            "need_same(&machine.state, &machine.spare)",
        ),
        (
            r#"
                func copies()
                {
                    let left: State = { count = 1 };
                    let right: State = { count = 1 };

                    need_same(&left, &right);
                }
            "#,
            "need_same(&left, &right)",
        ),
        (
            r#"
                func equal(pos left: &State, pos right: &State)
                    requires(left.count == right.count)
                {
                    need_same(left, right);
                }
            "#,
            "need_same(left, right)",
        ),
        (
            r#"
                func unstated(pos machine: &Machine)
                {
                    need_same(some_state(machine), &machine.state);
                }
            "#,
            "need_same(some_state(machine), &machine.state)",
        ),
        (
            r#"
                func on_one_path(pos machine: &Machine, flag: bool)
                {
                    let state = if flag { yield current(machine); } else { yield &machine.spare; };

                    need_same(state, &machine.state);
                }
            "#,
            "need_same(state, &machine.state)",
        ),
        (
            r#"
                func turned(pos machine: &Machine)
                {
                    let mut window: Window = { state = &machine.state, size = 1 };

                    window.state = &machine.spare;

                    need_same(window.state, &machine.state);
                }
            "#,
            "need_same(window.state, &machine.state)",
        ),
        (
            r#"
                func turned_whole(pos machine: &Machine)
                {
                    let mut window: Window = { state = &machine.state, size = 1 };

                    window = { state = &machine.spare, size = 1 };

                    need_same(window.state, &machine.state);
                }
            "#,
            "need_same(window.state, &machine.state)",
        ),
        (
            r#"
                func turned_in_a_loop(pos machine: &Machine, count: u32)
                {
                    let mut state = &machine.state;

                    for step in 0..count {
                        need_same(state, &machine.state);

                        state = &machine.spare;
                    }
                }
            "#,
            "need_same(state, &machine.state)",
        ),
        (
            r#"
                func elements(pos states: &[State], left: usize, right: usize)
                    requires(left < states.length() && right < states.length())
                {
                    need_same(&states[left], &states[right]);
                }
            "#,
            "need_same(&states[left], &states[right])",
        ),
    ] {
        assert_errors(body, &[(unproven, call)]);
    }
}

#[test]
fn the_body_of_a_const_function_tells_which_place_it_returns() {
    let unproven = DiagnosticKind::CheckingRequirementNotProven;

    let functions = r#"
        const func state_of(pos machine: &Machine) -> &State borrows(machine) { return &machine.state; }

        const func outer_state_of(pos machine: &Machine) -> &State borrows(machine) { return state_of(machine); }

        const func chosen(pos machine: &Machine, flag: bool) -> &State
            borrows(machine)
        {
            if flag { return &machine.state; }

            return &machine.spare;
        }

        const func size_of(pos window: &Window) -> u32 { return window.size; }

        func need_same_size(pos left: &u32, pos right: &u32) requires(same(left.*, right.*)) {}
    "#;

    for (body, wrong) in [
        ("need_same(state_of(machine), &machine.state);", None),
        ("need_same(outer_state_of(machine), &machine.state);", None),
        (
            "need_same(state_of(machine), &machine.spare);",
            Some("need_same(state_of(machine), &machine.spare)"),
        ),
        (
            "need_same(chosen(machine, flag = flag), &machine.state);",
            Some("need_same(chosen(machine, flag = flag), &machine.state)"),
        ),
        // The function returns a copy, which has storage of its own.
        (
            "let size = size_of(&window); need_same_size(&size, &window.size);",
            Some("need_same_size(&size, &window.size)"),
        ),
    ] {
        let expected = wrong.map(|call| (unproven, call));

        assert_errors(
            &format!("{functions} func use_it(pos machine: &Machine, pos window: Window, flag: bool) {{ {body} }}"),
            expected.as_slice(),
        );
    }
}

#[test]
fn a_reference_is_not_the_place_that_it_reaches() {
    let unproven = DiagnosticKind::CheckingRequirementNotProven;

    // Both references reach the same place, and each lies in its own storage.
    assert_errors(
        r#"
            func need_same_value<T>(pos left: &T, pos right: &T)
                requires(same(left.*, right.*))
            {
            }

            func references(pos state: &State)
            {
                let left = state;
                let right = state;

                need_same_value(&left, &right);
            }
        "#,
        &[(unproven, "need_same_value(&left, &right)")],
    );

    // Two copies of one number are two places, also as parameters that a call gets by value.
    assert_errors(
        r#"
            func need_same_number(pos left: u32, pos right: u32)
                requires(same(left, right))
            {
            }

            func numbers(number: u32)
            {
                need_same_number(number, number);
            }
        "#,
        &[(unproven, "need_same_number(number, number)")],
    );
}

#[test]
fn a_body_proves_the_storage_that_it_promises() {
    let unproven = DiagnosticKind::CheckingPostconditionNotProven;

    assert_errors(
        r#"
            func wrong(pos machine: &Machine) -> &State
                borrows(machine)
                ensures(same(result.*, machine.state))
            {
                return &machine.spare;
            }
        "#,
        &[(unproven, "same(result.*, machine.state)")],
    );
}

#[test]
fn trusted_code_cannot_vouch_for_storage() {
    let source = r#"
        trusted module app;

        struct State { mut count: u32; }

        trusted predicate ready(state: &State);

        trusted func wrong(pos left: &State, pos right: &State)
            ensures(same(left.*, right.*))
            ensures(trusted(ready(left)) && same(left.*, right.*))
        {
        }
    "#;

    let errors = source_errors(source);

    let errors = errors.iter().map(|(kind, text)| (*kind, text.as_str())).collect::<Vec<_>>();

    assert!(
        errors.contains(&(DiagnosticKind::CheckingPostconditionNotProven, "same(left.*, right.*)")),
        "{errors:#?}"
    );

    assert!(
        errors
            .iter()
            .any(|(_, text)| *text == "trusted(ready(left)) && same(left.*, right.*)"),
        "{errors:#?}"
    );
}

#[test]
fn a_check_at_run_time_cannot_decide_storage() {
    assert_errors(
        r#"
            func checked(pos left: &State, pos right: &State)
                requires(assert(same(left.*, right.*)))
            {
            }
        "#,
        &[(
            DiagnosticKind::CheckingContractAssertionNotCheckable,
            "assert(same(left.*, right.*))",
        )],
    );
}

#[test]
fn constant_evaluation_keeps_storage_requirements() {
    let source = |second: &str| {
        format!(
            r#"
                const func count_of(pos left: &State, pos right: &State) -> u32
                    requires(same(left.*, right.*))
                {{
                    return left.count + right.count;
                }}

                const func twice() -> u32
                {{
                    let state: State = {{ count = 2 }};
                    let other: State = {{ count = 2 }};

                    return count_of(&state, &{second});
                }}

                const TWICE: u32 = twice();
            "#
        )
    };

    assert_errors(
        &format!(
            "{} func need_four<const N: u32>() with(N == 4) {{}} func counted() {{ need_four<TWICE>(); }}",
            source("state")
        ),
        &[],
    );

    assert_errors(
        &source("other"),
        &[(DiagnosticKind::CheckingRequirementNotProven, "count_of(&state, &other)")],
    );
}

#[test]
fn a_condition_can_mix_storage_with_trusted_facts() {
    let source = |second: &str| {
        format!(
            r#"
                trusted module app;

                struct State {{ mut count: u32; }}

                trusted predicate ready(state: &State);

                trusted func prepare(pos state: &State)
                    ensures(trusted ready(state))
                {{
                }}

                func start(pos left: &State, pos right: &State)
                    requires(trusted ready(left) && same(left.*, right.*))
                {{
                }}

                func run(pos state: &State, pos other: &State)
                {{
                    prepare(state);

                    trusted start(state, {second});
                }}
            "#
        )
    };

    assert_eq!(source_errors(&source("state")), []);
    assert_eq!(source_errors(&source("other")).len(), 1);
}

const PAIRS: &str = r#"
    struct Pair
        requires(same(self.left.*, self.right.*))
    {
        mut left: &State;
        mut right: &State;
    }

    struct Pairs { mut first: Pair; mut second: Pair; }

    struct Link
        requires(!self.is_linked || same(self.left.*, self.right.*))
    {
        mut is_linked: bool;
        mut left: &State;
        mut right: &State;
    }

    struct Own<T>
        requires(same(self.left.*, self.right.*))
    {
        mut left: &T;
        mut right: &T;
    }

    func fill(pos pair: &mut Pair) {}
"#;

#[test]
fn a_value_is_only_made_or_changed_when_its_places_are_the_storage_that_its_type_requires() {
    let error = DiagnosticKind::CheckingRequirementNotProven;

    for (body, wrong) in [
        ("let made: Pair = { left = state, right = state };", None),
        (
            "let made: Pair = { left = state, right = other };",
            Some("{ left = state, right = other }"),
        ),
        ("pair.left = given.left; pair.right = given.right;", None),
        ("pair.left = given.left;", Some("pair.left = given.left")),
        ("pair.* = { left = given.left, right = given.right };", None),
        (
            "pair.* = { left = given.left, right = state };",
            Some("{ left = given.left, right = state }"),
        ),
        // The rest of a condition decides whether the places matter.
        ("let link: Link = { is_linked = false, left = state, right = other };", None),
        ("let link: Link = { is_linked = true, left = state, right = state };", None),
        (
            "let link: Link = { is_linked = true, left = state, right = other };",
            Some("{ is_linked = true, left = state, right = other }"),
        ),
        ("let own: Own<State> = { left = state, right = state };", None),
        (
            "let own: Own<State> = { left = state, right = other };",
            Some("{ left = state, right = other }"),
        ),
    ] {
        let expected = wrong.map(|text| (error, text));

        assert_errors(
            &format!(
                "{PAIRS} func change(pos state: &State, pos other: &State, pos pair: &mut Pair, pos given: Pair) {{ {body} }}"
            ),
            expected.as_slice(),
        );
    }
}

#[test]
fn a_received_value_tells_that_its_places_are_the_storage_that_its_type_requires() {
    let error = DiagnosticKind::CheckingRequirementNotProven;

    for (input, body, wrong) in [
        ("pair: &Pair", "need_same(pair.left, pair.right);", None),
        ("pair: Pair", "need_same(pair.left, pair.right);", None),
        ("own: Own<State>", "need_same(own.left, own.right);", None),
        ("pairs: &Pairs", "need_same(pairs.first.left, pairs.first.right);", None),
        (
            "pairs: &Pairs",
            "need_same(pairs.first.left, pairs.second.right);",
            Some("need_same(pairs.first.left, pairs.second.right)"),
        ),
        // Another function that changes the value keeps to its type too.
        ("pair: &mut Pair", "fill(pair); need_same(pair.left, pair.right);", None),
        (
            "pair: &mut Pair",
            "let left = pair.left; fill(pair); need_same(left, pair.right);",
            Some("need_same(left, pair.right)"),
        ),
    ] {
        let expected = wrong.map(|call| (error, call));

        assert_errors(&format!("{PAIRS} func read(pos {input}) {{ {body} }}"), expected.as_slice());
    }
}
