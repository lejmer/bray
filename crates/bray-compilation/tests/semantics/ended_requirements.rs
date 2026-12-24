use bray_diagnostics::{DiagnosticKind, DiagnosticNoteKind, DiagnosticRelatedLocationKind};
use bray_testing::assert_goal_state_diagnostic_kind;

use crate::support::fixtures::source_errors;
use crate::test_support::compilation;

/// `Node` can't be copied, so a read moves it out.
const DECLARATIONS: &str = r#"
trusted module app;

using core.memory;

struct Node
{
    id: u32;

    destruct() {}
}

struct Kept
    requires(
        trusted core.memory.valid_read<Node>(pointer = self.address, count = 1),
        trusted core.memory.valid_write<Node>(pointer = self.address, count = 1),
        trusted core.memory.aligned_for<Node>(pointer = self.address),
        trusted core.memory.initialized_as<Node>(pointer = self.address),
    )
{
    address: DataPointer<Node>;
}

struct View
{
    node: &Node;

    destruct() {}
}

struct Noisy
{
    id: u32;

    destruct()
    {
        can_panic();
    }
}

trusted predicate held(lock: &u32);

trusted func release(pos lock: &u32)
    requires(trusted held(lock = lock))
    ensures(!trusted held(lock = lock))
    executes(total)
{
}

trusted func reset(pos lock: &u32)
    ensures(!trusted held(lock = lock))
{
}

trusted func acquire(pos lock: &u32)
    ensures(trusted held(lock = lock))
    executes(total)
{
}

func can_panic() {}
"#;

/// What a function requires of a pointer to one value of `T`.
fn requires(ty: &str) -> String {
    format!(
        "requires(
            trusted core.memory.valid_read<{ty}>(pointer = pointer, count = 1),
            trusted core.memory.valid_write<{ty}>(pointer = pointer, count = 1),
            trusted core.memory.aligned_for<{ty}>(pointer = pointer),
            trusted core.memory.initialized_as<{ty}>(pointer = pointer),
        )"
    )
}

const ENDS: &str = "ensures(!trusted core.memory.initialized_as<Node>(pointer = pointer))";

/// Checks where bodies end a condition that their declaration requires without saying so.
#[track_caller]
fn assert_ended(body: &str, expected: &[&str]) {
    let source = format!("{DECLARATIONS}{body}");

    let expected = expected
        .iter()
        .map(|end| (DiagnosticKind::CheckingEndedRequirementNotStated, (*end).to_owned()))
        .collect::<Vec<_>>();

    assert_eq!(source_errors(&source), expected, "{body}");
}

/// Returns the related locations of the first error, with their source.
fn related(body: &str) -> Vec<(DiagnosticRelatedLocationKind, String)> {
    let source = format!("{DECLARATIONS}{body}");
    let application = compilation(&source);
    let diagnostics = application.check_diagnostics();
    let diagnostic = diagnostics.iter().next().expect("the body has an error");

    diagnostic
        .related_locations()
        .iter()
        .map(|related| {
            let range = application.text_span(related.span()).range();
            let text = range.slice_str(&source).expect("a location lies in the source");

            (related.kind(), text.to_owned())
        })
        .collect()
}

#[test]
fn moving_a_value_out_has_to_be_stated() {
    let requires = requires("Node");

    let take = |ensures: &str| {
        format!(
            "trusted func take(pos pointer: DataPointer<Node>) -> Node {requires} {ensures} uses(raw_memory)
            {{
                return trusted core.memory.read<Node>(pointer);
            }}"
        )
    };

    let read = "core.memory.read<Node>(pointer)";

    assert_ended(&take(""), &[read]);
    assert_ended(&take(ENDS), &[]);

    // It counts what the promise says about the memory, not with which condition.
    assert_ended(
        &take("ensures(!trusted core.memory.initialized_range_as<Node>(pointer = pointer, count = 1))"),
        &[],
    );

    // A promise about something else says nothing about the value.
    assert_ended(
        &take("ensures(trusted core.memory.aligned_for<Node>(pointer = pointer))"),
        &[read],
    );

    let application = compilation(&format!("{DECLARATIONS}{}", take("")));

    assert_goal_state_diagnostic_kind(
        application.check_diagnostics(),
        DiagnosticKind::CheckingEndedRequirementNotStated,
    );

    let diagnostics = application.check_diagnostics();
    let diagnostic = diagnostics.iter().next().expect("the body ends the condition");

    assert_eq!(diagnostic.notes()[0].kind(), DiagnosticNoteKind::StateEndOfRequirement);

    assert_eq!(
        related(&take("")),
        [(
            DiagnosticRelatedLocationKind::RequirementOrigin,
            "trusted core.memory.initialized_as<Node>(pointer = pointer)".to_owned()
        )]
    );
}

#[test]
fn a_caller_learns_that_the_value_is_gone() {
    let requires = requires("Node");

    let source = format!(
        "{DECLARATIONS}
        trusted func take(pos pointer: DataPointer<Node>) -> Node {requires} {ENDS} uses(raw_memory)
        {{
            return trusted core.memory.read<Node>(pointer);
        }}

        trusted func twice(kept: &Kept)
        {{
            let first = trusted take(kept.address);
            let second = trusted take(kept.address);
        }}"
    );

    let errors = source_errors(&source);

    assert!(
        errors.contains(&(
            DiagnosticKind::CheckingTrustedObligationNotProven,
            "take(kept.address)".to_owned()
        )),
        "{errors:?}"
    );
}

#[test]
fn a_kept_condition_needs_no_statement() {
    let node = requires("Node");
    let number = requires("u32");

    // Reading a value that can be copied leaves it there.
    assert_ended(
        &format!(
            "trusted func copy(pos pointer: DataPointer<u32>) -> u32 {number} uses(raw_memory)
            {{
                return trusted core.memory.read<u32>(pointer);
            }}"
        ),
        &[],
    );

    assert_ended(
        &format!(
            "trusted func replace(pos pointer: DataPointer<Node>, node: Node) -> Node {node} uses(raw_memory, unchecked_init)
            {{
                let old = trusted core.memory.read<Node>(pointer);
                trusted core.memory.write<Node>(pointer, node);
                return old;
            }}"
        ),
        &[],
    );
}

#[test]
fn a_condition_has_to_hold_again_on_every_path() {
    let node = requires("Node");

    let replace = |between: &str| {
        format!(
            "trusted func replace(pos pointer: DataPointer<Node>, node: Node, skip: bool) -> Node {node} uses(raw_memory, unchecked_init)
            {{
                let old = trusted core.memory.read<Node>(pointer);
                {between}
                trusted core.memory.write<Node>(pointer, node);
                return old;
            }}"
        )
    };

    let read = "core.memory.read<Node>(pointer)";

    assert_ended(&replace(""), &[]);
    assert_ended(&replace("if (skip) { return old; }"), &[read]);

    // A caller that catches a panic still has the pointer.
    let source = replace("can_panic();");

    assert_ended(&source, &[read]);

    assert_eq!(
        related(&source),
        [
            (DiagnosticRelatedLocationKind::RequirementFailure, "can_panic()".to_owned()),
            (
                DiagnosticRelatedLocationKind::RequirementOrigin,
                "trusted core.memory.initialized_as<Node>(pointer = pointer)".to_owned()
            ),
        ]
    );
}

#[test]
fn ending_through_a_call_has_to_be_stated() {
    let through = |ensures: &str, after: &str| {
        format!(
            "trusted func through(pos lock: &u32) requires(trusted held(lock = lock)) {ensures}
            {{
                trusted release(lock);
                {after}
            }}"
        )
    };

    assert_ended(&through("", ""), &["release(lock)"]);

    assert_ended(
        "trusted func through(pos lock: &u32) requires(trusted held(lock = lock)) { reset(lock); }",
        &["reset(lock)"],
    );

    assert_ended(&through("ensures(!trusted held(lock = lock))", ""), &[]);
    assert_ended(&through("", "acquire(lock);"), &[]);
}

#[test]
fn a_condition_about_a_value_that_the_body_takes_over_ends_with_it() {
    let end = |parameter: &str, node: &str| {
        format!(
            "trusted predicate live(node: &Node);

            trusted func close(pos node: &Node) ensures(!trusted live(node = node)) {{}}

            trusted func end({parameter}) requires(trusted live(node = {node}))
            {{
                close({node});
            }}"
        )
    };

    assert_ended(&end("pos node: Node", "&node"), &[]);
    assert_ended(&end("pos node: &Node", "node"), &["close(node)"]);

    // The caller still has what a borrow in the value leads to.
    assert_ended(&end("pos seen: View", "seen.node"), &["close(seen.node)"]);
}

#[test]
fn a_trusted_promise_that_the_condition_holds_is_a_statement_too() {
    let text = "requires(
            trusted core.memory.valid_read<u8>(pointer = text, count = length),
            trusted core.memory.initialized_range_as<u8>(pointer = text, count = length),
            trusted core.memory.valid_write<u64>(pointer = opened, count = 1),
            trusted core.memory.aligned_for<u64>(pointer = opened),
        )";

    let open = |ensures: &str, after: &str| {
        format!(
            "trusted func open(pos text: DataPointer<u8>, length: usize, opened: DataPointer<u64>) {text} {ensures}
                uses(raw_memory, unchecked_init)
            {{
                trusted core.memory.write<u64>(opened, 1);
                {after}
            }}"
        )
    };

    let write = "core.memory.write<u64>(opened, 1)";
    let kept = "ensures(trusted core.memory.initialized_range_as<u8>(pointer = text, count = length))";

    // The two pointers may lead to the same memory.
    assert_ended(&open("", ""), &[write]);
    assert_ended(&open(kept, ""), &[]);

    // The promise only speaks of a normal end.
    assert_ended(&open(kept, "can_panic();"), &[write]);
}

#[test]
fn a_statement_can_depend_on_the_result() {
    let requires = requires("Node");

    assert_ended(
        &format!(
            "trusted func try_take(pos pointer: DataPointer<Node>, skip: bool) -> (Node?) {requires}
                ensures(result matches none || !trusted core.memory.initialized_as<Node>(pointer = pointer))
                uses(raw_memory)
            {{
                if (skip) {{ return none; }}

                return trusted core.memory.read<Node>(pointer);
            }}"
        ),
        &[],
    );
}

#[test]
fn a_callable_type_has_to_state_the_end() {
    let requires = requires("Node");

    let source = |ensures: &str| {
        format!(
            "{DECLARATIONS}
            trusted func take(pos pointer: DataPointer<Node>) -> Node {requires} {ENDS} uses(raw_memory)
            {{
                return trusted core.memory.read<Node>(pointer);
            }}

            callable Take = trusted func(pos pointer: DataPointer<Node>) -> Node {requires} {ensures} uses(raw_memory);

            func convert() -> Take
            {{
                return take;
            }}"
        )
    };

    assert_eq!(source_errors(&source(ENDS)), []);

    let errors = compilation(&source(""))
        .check_diagnostics()
        .iter()
        .map(|diagnostic| (diagnostic.kind(), diagnostic.notes()[0].kind()))
        .collect::<Vec<_>>();

    assert_eq!(
        errors,
        [(
            DiagnosticKind::CheckingIncompatibleExpressionType,
            DiagnosticNoteKind::StateEndInCallableType
        )]
    );
}

#[test]
fn a_trait_member_has_to_state_the_end() {
    let requires = requires("Node");

    let source = |ensures: &str| {
        format!(
            "{DECLARATIONS}
            trait Taker
            {{
                trusted func take(pos pointer: DataPointer<Node>) -> Node {requires} {ensures} uses(raw_memory);
            }}

            struct Plain {{}}

            impl Plain(Taker)
            {{
                trusted func take(pos pointer: DataPointer<Node>) -> Node {requires} {ENDS} uses(raw_memory)
                {{
                    return trusted core.memory.read<Node>(pointer);
                }}
            }}"
        )
    };

    assert_eq!(source_errors(&source(ENDS)), []);

    let silent = source("");
    let application = compilation(&silent);

    let errors = application
        .check_diagnostics()
        .iter()
        .map(|diagnostic| (diagnostic.kind(), diagnostic.notes()[0].kind()))
        .collect::<Vec<_>>();

    assert_eq!(
        errors,
        [(
            DiagnosticKind::CheckingIncompatibleTraitFulfillment,
            DiagnosticNoteKind::StateEndInTrait
        )]
    );
}

#[test]
fn a_trait_member_states_an_end_that_only_it_requires() {
    let source = |ensures: &str| {
        format!(
            "{DECLARATIONS}
            trait Resettable
            {{
                trusted func reset(pos lock: &u32) requires(trusted held(lock = lock)) {ensures};
            }}

            struct Plain {{}}

            impl Plain(Resettable)
            {{
                trusted func reset(pos lock: &u32) ensures(!trusted held(lock = lock)) {{}}
            }}"
        )
    };

    let kinds = |ensures: &str| {
        source_errors(&source(ensures))
            .into_iter()
            .map(|(kind, _)| kind)
            .collect::<Vec<_>>()
    };

    assert_eq!(kinds("ensures(!trusted held(lock = lock))"), []);
    assert_eq!(kinds(""), [DiagnosticKind::CheckingIncompatibleTraitFulfillment]);
}

#[test]
fn a_vouched_promise_covers_an_exit_whose_cleanup_cannot_fail() {
    let renew = |before: &str| {
        format!(
            "trusted func renew(pos lock: &u32)
                requires(trusted held(lock = lock))
                ensures(trusted held(lock = lock))
            {{
                {before}
                trusted release(lock);
            }}"
        )
    };

    assert_ended(&renew(""), &[]);
    assert_ended(&renew("let note: string = \"kept until the end\";"), &[]);

    // The message exists only where the assertion fails, which is before the condition ends.
    assert_ended(&renew("assert(lock == 1, \"the lock has another number\");"), &[]);

    // The promise says nothing about a call that panics, and the end of this value can.
    assert_ended(&renew("let noisy: Noisy = { id = 1 };"), &["release(lock)"]);
}
