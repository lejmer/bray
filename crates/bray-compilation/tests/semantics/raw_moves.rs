use bray_diagnostics::DiagnosticKind;
use bray_testing::assert_goal_state_diagnostic_kind;

use crate::support::fixtures::source_errors;
use crate::test_support::compilation;

const HEADER: &str = r#"
trusted module app;
using core.memory;

struct Node { mut id: u32; destruct() {} }

struct Token { mut id: u32; }

struct Pair { mut first: Node; mut second: Node; }

func make() -> Node { return { id = 1 }; }

func use_node(pos node: &Node) {}

func use_token(pos token: &Token) {}

func may_fail() {}

func never_fails(pos node: &Node) executes(pure, total) {}

trusted func readable<T>(pos pointer: DataPointer<T>)
    ensures(
        trusted core.memory.valid_read(pointer = pointer, count = 1),
        trusted core.memory.valid_write(pointer = pointer, count = 1),
        trusted core.memory.aligned_for<T>(pointer = pointer),
        trusted core.memory.initialized_as<T>(pointer = pointer),
    )
    executes(pure, total) {}

trusted func take(pos pointer: DataPointer<Node>) -> Node
    requires(
        trusted core.memory.valid_read(pointer = pointer, count = 1),
        trusted core.memory.aligned_for<Node>(pointer = pointer),
        trusted core.memory.initialized_as<Node>(pointer = pointer),
    )
    ensures(!trusted core.memory.initialized_as<Node>(pointer = pointer))
    uses(raw_memory)
{
    return trusted core.memory.read<Node>(pointer);
}

trusted func exchange(pos pointer: DataPointer<Node>, pos node: Node) -> Node
    requires(
        trusted core.memory.valid_read(pointer = pointer, count = 1),
        trusted core.memory.valid_write(pointer = pointer, count = 1),
        trusted core.memory.aligned_for<Node>(pointer = pointer),
        trusted core.memory.initialized_as<Node>(pointer = pointer),
    )
    ensures(trusted core.memory.initialized_as<Node>(pointer = pointer))
    uses(raw_memory, unchecked_init)
{
    let old = trusted core.memory.read<Node>(pointer);

    trusted core.memory.write<Node>(pointer, node);

    return old;
}
"#;

fn errors(body: &str) -> Vec<(DiagnosticKind, String)> {
    source_errors(&format!("{HEADER}{body}"))
}

/// Asserts that each body has one error, which is the raw move with this source.
fn assert_unrestored(bodies: &[(&str, &str)]) {
    for (body, moved) in bodies {
        assert_eq!(
            errors(body),
            [(DiagnosticKind::CheckingUnrestoredRawMove, (*moved).to_owned())],
            "{body}"
        );
    }
}

fn assert_accepted(bodies: &[&str]) {
    for body in bodies {
        assert_eq!(errors(body), [], "{body}");
    }
}

#[test]
fn a_raw_move_that_is_never_put_back_is_reported() {
    let compilation = compilation(&format!(
        "{HEADER}{}",
        r#"
trusted func steal(pos node: &mut Node) -> Node uses(raw_memory)
{
    return trusted core.memory.read<Node>(core.memory.address_of_mut<Node>(node));
}
"#
    ));

    assert_goal_state_diagnostic_kind(compilation.check_diagnostics(), DiagnosticKind::CheckingUnrestoredRawMove);
}

#[test]
fn what_a_caller_lent_needs_its_value_back() {
    assert_unrestored(&[
        (
            r#"
trusted func shared(pos node: &Node) -> Node uses(raw_memory)
{
    return trusted core.memory.read<Node>(core.memory.address_of<Node>(node));
}
"#,
            "core.memory.read<Node>(core.memory.address_of<Node>(node))",
        ),
        (
            r#"
trusted func field(pos pair: &mut Pair) -> Node uses(raw_memory)
{
    return trusted core.memory.read<Node>(core.memory.address_of_mut<Node>(&mut pair.second));
}
"#,
            "core.memory.read<Node>(core.memory.address_of_mut<Node>(&mut pair.second))",
        ),
        (
            r#"
trusted func generic<T>(pos value: &mut T) -> T uses(raw_memory)
{
    return trusted core.memory.read<T>(core.memory.address_of_mut<T>(value));
}
"#,
            "core.memory.read<T>(core.memory.address_of_mut<T>(value))",
        ),
        (
            r#"
trusted func one_branch(pos node: &mut Node, pos restores: bool) uses(raw_memory, unchecked_init)
{
    let pointer = core.memory.address_of_mut<Node>(node);
    let old = trusted core.memory.read<Node>(pointer);

    if restores
    {
        trusted core.memory.write<Node>(pointer, old);
    }
}
"#,
            "core.memory.read<Node>(pointer)",
        ),
    ]);
}

#[test]
fn a_pointer_that_the_body_does_not_know_exactly_needs_its_value_back() {
    assert_unrestored(&[
        (
            r#"
trusted func reinterpreted() uses(raw_memory, layout_reinterpret)
{
    let mut pair: Pair = { first = make(), second = make() };
    let pointer = trusted core.memory.reinterpret<Node, Pair>(core.memory.address_of_mut<Pair>(&mut pair));

    readable<Node>(pointer);

    let moved = trusted core.memory.read<Node>(pointer);
}
"#,
            "core.memory.read<Node>(pointer)",
        ),
        (
            r#"
trusted func one_of_two(pos chooses_left: bool) uses(raw_memory)
{
    let mut left = make();
    let mut right = make();

    let pointer = if chooses_left
    {
        yield core.memory.address_of_mut<Node>(&mut left);
    }
    else
    {
        yield core.memory.address_of_mut<Node>(&mut right);
    };

    let moved = trusted core.memory.read<Node>(pointer);
}
"#,
            "core.memory.read<Node>(pointer)",
        ),
        (
            r#"
trusted func element(pos index: usize) requires(index < 2) uses(raw_memory)
{
    let mut nodes: [Node; 2] = [make(), make()];
    let moved = trusted core.memory.read<Node>(core.memory.address_of_mut<Node>(&mut nodes[index]));
}
"#,
            "core.memory.read<Node>(core.memory.address_of_mut<Node>(&mut nodes[index]))",
        ),
        (
            r#"
trusted func passed_on()
{
    let mut node = make();
    let moved = trusted take(core.memory.address_of_mut<Node>(&mut node));
}
"#,
            "take(core.memory.address_of_mut<Node>(&mut node))",
        ),
    ]);
}

#[test]
fn nothing_needs_the_value_before_it_is_back() {
    assert_unrestored(&[
        (
            r#"
trusted func failing_call(pos node: &mut Node) uses(raw_memory, unchecked_init)
{
    let pointer = core.memory.address_of_mut<Node>(node);
    let old = trusted core.memory.read<Node>(pointer);

    may_fail();
    trusted core.memory.write<Node>(pointer, old);
}
"#,
            "core.memory.read<Node>(pointer)",
        ),
        (
            // A value whose type has a destructor may fail to come into being.
            r#"
trusted func new_value(pos node: &mut Node) uses(raw_memory, unchecked_init)
{
    let pointer = core.memory.address_of_mut<Node>(node);
    let old = trusted core.memory.read<Node>(pointer);

    trusted core.memory.write<Node>(pointer, { id = 2 });
}
"#,
            "core.memory.read<Node>(pointer)",
        ),
        (
            r#"
trusted func used_first(pos tokens: &mut [Token], pos index: usize)
    requires(index < tokens.length())
    uses(raw_memory, unchecked_init)
{
    let old = trusted core.memory.read<Token>(core.memory.address_of_mut<Token>(&mut tokens[index]));

    use_token(&tokens[0]);
    trusted core.memory.write<Token>(core.memory.address_of_mut<Token>(&mut tokens[index]), old);
}
"#,
            "core.memory.read<Token>(core.memory.address_of_mut<Token>(&mut tokens[index]))",
        ),
        (
            r#"
trusted func next_round(pos tokens: &mut [Token]) requires(tokens.length() > 4) uses(raw_memory, unchecked_init)
{
    let mut index: usize = 0;

    while index < 4
    {
        let old = trusted core.memory.read<Token>(core.memory.address_of_mut<Token>(&mut tokens[index]));

        index += 1;
        trusted core.memory.write<Token>(core.memory.address_of_mut<Token>(&mut tokens[index]), old);
    }
}
"#,
            "core.memory.read<Token>(core.memory.address_of_mut<Token>(&mut tokens[index]))",
        ),
    ]);
}

#[test]
fn a_value_written_back_in_time_restores_its_storage() {
    assert_accepted(&[
        r#"
trusted func behind_a_borrow(pos pair: &mut Pair) uses(raw_memory, unchecked_init)
{
    let old = trusted core.memory.read<Node>(core.memory.address_of_mut<Node>(&mut pair.second));

    never_fails(&pair.first);
    trusted core.memory.write<Node>(core.memory.address_of_mut<Node>(&mut pair.second), old);
}
"#,
        r#"
trusted func new_value(pos node: &mut Node) -> Node uses(raw_memory, unchecked_init)
{
    let pointer = core.memory.address_of_mut<Node>(node);
    let replacement = make();
    let old = trusted core.memory.read<Node>(pointer);

    trusted core.memory.write<Node>(pointer, replacement);

    return old;
}
"#,
        r#"
trusted func one_of_two(pos chooses_left: bool) uses(raw_memory, unchecked_init)
{
    let mut left = make();
    let mut right = make();

    let pointer = if chooses_left
    {
        yield core.memory.address_of_mut<Node>(&mut left);
    }
    else
    {
        yield core.memory.address_of_mut<Node>(&mut right);
    };

    let old = trusted core.memory.read<Node>(pointer);

    trusted core.memory.write<Node>(pointer, old);
    use_node(&left);
    use_node(&right);
}
"#,
        r#"
trusted func by_a_call(pos node: &mut Node) -> Node
{
    let replacement = make();

    return trusted exchange(core.memory.address_of_mut<Node>(node), replacement);
}
"#,
    ]);
}

#[test]
fn a_swap_of_two_elements_needs_them_to_differ() {
    let swap = |requirement: &str| {
        format!(
            r#"
trusted func swap<T>(pos values: &mut [T], pos left: usize, pos right: usize)
    requires(left < values.length(), right < values.length(){requirement})
    uses(raw_memory, unchecked_init)
{{
    let first = trusted core.memory.read<T>(core.memory.address_of_mut<T>(&mut values[left]));
    let second = trusted core.memory.read<T>(core.memory.address_of_mut<T>(&mut values[right]));

    trusted core.memory.write<T>(core.memory.address_of_mut<T>(&mut values[left]), second);
    trusted core.memory.write<T>(core.memory.address_of_mut<T>(&mut values[right]), first);
}}
"#
        )
    };

    assert_accepted(&[&swap(", left != right")]);

    assert_unrestored(&[(
        &swap(""),
        "core.memory.read<T>(core.memory.address_of_mut<T>(&mut values[left]))",
    )]);
}

#[test]
fn an_index_that_can_panic_needs_the_moved_elements_back() {
    let swap = |guard: &str| {
        format!(
            r#"
trusted func swap<T>(pos values: &mut [T], pos left: usize, pos right: usize) uses(raw_memory, unchecked_init)
{{
    if left == right || {guard} {{ return; }}

    let first: T = trusted core.memory.read<T>(core.memory.address_of_mut<T>(&mut values[left]));
    let second: T = trusted core.memory.read<T>(core.memory.address_of_mut<T>(&mut values[right]));

    trusted core.memory.write<T>(core.memory.address_of_mut<T>(&mut values[left]), second);
    trusted core.memory.write<T>(core.memory.address_of_mut<T>(&mut values[right]), first);
}}
"#
        )
    };

    assert_accepted(&[&swap("left >= values.length() || right >= values.length()")]);

    // The second index can panic while the first element is away.
    assert_unrestored(&[(
        &swap("left >= values.length()"),
        "core.memory.read<T>(core.memory.address_of_mut<T>(&mut values[left]))",
    )]);
}

#[test]
fn contracts_answer_for_memory_that_only_raw_pointers_reach() {
    let take = |input: &str, pointer: &str| {
        format!(
            r#"
struct Handle<T> {{ pointer: DataPointer<T>; }}

struct Guest<T> {{ pointer: DataPointer<T>; value: &mut T; }}

trusted func borrow<T>(pos pointer: DataPointer<T>) -> &mut T
    requires(
        trusted core.memory.valid_read(pointer = pointer, count = 1),
        trusted core.memory.valid_write(pointer = pointer, count = 1),
        trusted core.memory.aligned_for<T>(pointer = pointer),
        trusted core.memory.initialized_as<T>(pointer = pointer),
        trusted core.memory.exclusive_alias_valid(pointer = pointer, count = 1),
        trusted core.memory.epoch_current(pointer = pointer, count = 1),
        trusted core.memory.synchronized_access(pointer = pointer, count = 1),
        trusted core.memory.movement_stable(pointer = pointer, count = 1),
        trusted core.memory.finalization_pending(pointer = pointer, count = 1),
    )
    borrows(pointer.*)
    uses(raw_memory, unchecked_alias)
{{
    return trusted &mut pointer.*;
}}

trusted func usable<T>(pos pointer: DataPointer<T>)
    ensures(
        trusted core.memory.valid_read(pointer = pointer, count = 1),
        trusted core.memory.valid_write(pointer = pointer, count = 1),
        trusted core.memory.aligned_for<T>(pointer = pointer),
        trusted core.memory.initialized_as<T>(pointer = pointer),
        trusted core.memory.exclusive_alias_valid(pointer = pointer, count = 1),
        trusted core.memory.epoch_current(pointer = pointer, count = 1),
        trusted core.memory.synchronized_access(pointer = pointer, count = 1),
        trusted core.memory.movement_stable(pointer = pointer, count = 1),
        trusted core.memory.finalization_pending(pointer = pointer, count = 1),
    )
    executes(pure, total) {{}}

trusted func take_out<T>(pos input: {input}) -> T uses(raw_memory)
{{
    usable<T>({pointer});

    let value = trusted borrow<T>({pointer});

    return trusted core.memory.read<T>(core.memory.address_of_mut<T>(value));
}}
"#
        )
    };

    assert_accepted(&[
        &take("DataPointer<T>", "input"),
        &take("Handle<T>", "input.pointer"),
    ]);

    // The pointer may have been made from the reference beside it.
    assert_unrestored(&[(
        &take("Guest<T>", "input.pointer"),
        "core.memory.read<T>(core.memory.address_of_mut<T>(value))",
    )]);
}
