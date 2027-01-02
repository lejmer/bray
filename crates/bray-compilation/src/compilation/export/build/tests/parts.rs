use bray_diagnostics::DiagnosticKind;
use bray_symbols::ConstantValueKind;
use bray_testing::assert_goal_state_diagnostic_outcome;

use super::fixtures::{compilation, export, implementation_dependency, source_constant_value};
use crate::Compilation;

const SIZES: &str = r#"
    module sizes;

    using core;

    trait Size
    {
        const func size() -> u32;
    }

    trait Weight
    {
        const func weight() -> u32;
    }

    impl NumberSize = u32(Size)
    {
        const func size() -> u32 { return self; }
    }

    @parts
    impl SizeParts = T(Size)
    {
        const func size() -> u32
        {
            let mut total: u32 = 0;

            for part in parts self
            {
                total = total % 100_000 * 10 + part.size() % 100_000;
            }

            return total;
        }
    }

    trait Next
    {
        const func next() -> Self;
    }

    impl NumberNext = u32(Next)
    {
        const func next() -> u32 { return self % 1000 + 1; }
    }

    @parts
    impl NextParts = T(Next)
    {
        const func next() -> T
        {
            return T
            {
                each part in parts self
                {
                    yield part.next();
                }
            };
        }
    }

    trait Twin
    {
        func twin() -> Self;
    }

    impl CopyableTwin = T(Twin)
        with(T: Copyable)
    {
        func twin() -> T { return self; }
    }

    @parts
    impl TwinParts = T(Twin)
    {
        func twin() -> T { return T { each part in parts self { yield part.twin(); } }; }
    }

    @parts(Next)
    internal struct Hidden
    {
        internal amount: u32;
    }

    impl HiddenSize = Hidden(Size)
    {
        const func size() -> u32 { return self.amount % 1000 + 1; }
    }

    @parts(Size, Next)
    struct Ticket
    {
        internal number: u32;
        internal hidden: Hidden;
    }

    const func ticket(pos number: u32) -> Ticket
    {
        return { number = number, hidden = Hidden { amount = number } };
    }

    struct Plain
    {
        value: u32;
    }

    trait Label
    {
        const func label(depth: u32, of_part: bool) -> string?;
    }

    impl NumberLabel = u32(Label)
    {
        const func label(depth: u32, of_part: bool) -> string? { return none; }
    }

    @parts
    impl LabelParts = T(Label)
    {
        const func label(depth: u32, of_part: bool) -> string?
        {
            if depth > 0
            {
                for part in parts self
                {
                    return part.label(depth = depth - 1, of_part = of_part);
                }

                return none;
            }

            if of_part
            {
                return core.part_name(&self, index = 0);
            }

            if core.variant_index(&self) == none
            {
                return core.type_name(&self);
            }

            return core.variant_name(&self);
        }
    }

    @parts(Label)
    internal union HiddenState
    {
        Waiting;
        Running(since: u32);
    }

    @parts(Label)
    internal struct HiddenStep
    {
        internal state: HiddenState;
    }

    @parts(Label)
    struct Job
    {
        internal step: HiddenStep;
        id: u32;
    }

    const func running() -> Job
    {
        return { id = 1, step = HiddenStep { state = HiddenState.Running(since = 2) } };
    }
"#;

/// Returns the text of a constant.
fn text(compilation: &Compilation, name: &str) -> Option<String> {
    let value = source_constant_value(compilation, name);

    let ConstantValueKind::NullablePresent(text) = value.kind() else {
        return None;
    };

    let values = compilation.semantic_value_store().expect("the compilation has its values");

    match values.constant_value_data(*text).kind() {
        ConstantValueKind::String(text) => Some(text.to_string()),
        value => panic!("{name} is a text, not {value:?}"),
    }
}

/// Compiles a package that uses the traits and types of another one.
fn consumer(source: &str) -> Compilation {
    let provider = compilation(SIZES);

    crate::test_support::compilation_with_dependencies(
        &format!(
            "module app; using example.package.sizes; {}",
            source.replace("SIZES", "example.package.sizes")
        ),
        [implementation_dependency(export(&provider))],
    )
}

#[test]
fn a_type_gets_a_trait_of_another_package_from_its_parts() {
    let consumer = consumer(
        r#"
        @parts(SIZES.Size)
        struct Pair<T>
        {
            first: u32;
            second: T;
        }

        @parts(SIZES.Size)
        union Entry
        {
            Empty;
            Sold(ticket: SIZES.Ticket, pair: Pair<u32>);
        }

        const TICKET: u32 = SIZES.ticket(3).size();
        const PAIR: u32 = (Pair<SIZES.Ticket> { first = 2, second = SIZES.ticket(3) }).size();
        const ENTRY: u32 = Entry.Sold(ticket = SIZES.ticket(1), pair = Pair<u32> { first = 4, second = 5 }).size();
        "#,
    );

    assert_goal_state_diagnostic_outcome(consumer.check_diagnostics(), None, "a consumer of the marked implementation");

    let values = ["TICKET", "PAIR", "ENTRY"].map(|name| match source_constant_value(&consumer, name).kind() {
        ConstantValueKind::Integer(value) => value.to_u64(),
        value => panic!("{name} is an integer, not {value:?}"),
    });

    assert_eq!(values, [Some(34), Some(54), Some(165)]);
}

#[test]
fn a_type_is_constructed_by_an_implementation_of_another_package() {
    let source = r#"
        @parts(SIZES.Next)
        union Entry
        {
            Empty;
            Sold(ticket: SIZES.Ticket, count: u32);
        }

        const func sold_size(pos entry: Entry) -> u32
        {
            return match entry
            {
                case Empty { yield 0; }
                case Sold(ticket, count) { yield ticket.size() % 100_000 * 100 + count % 100; }
            };
        }

        const SIZE: u32 = sold_size(Entry.Sold(ticket = SIZES.ticket(3), count = 7).next());
    "#;

    let valid = consumer(source);

    assert_goal_state_diagnostic_outcome(valid.check_diagnostics(), None, source);

    // Each number of the ticket is one more, and the count is too.
    assert!(matches!(
        source_constant_value(&valid, "SIZE").kind(),
        ConstantValueKind::Integer(value) if value.to_u64() == Some(4508)
    ));

    for (more, expected) in [
        (
            "func next(pos pair: &(u32, u32)) -> (u32, u32) { return pair.next(); }",
            DiagnosticKind::BindingUnresolvedName,
        ),
        (
            "@parts(SIZES.Next) struct Crate { pair: (u32, u32); }",
            DiagnosticKind::CheckingPartLacksTrait,
        ),
        // The implementation for copyable types covers this one already.
        (
            "@parts(Copyable, SIZES.Twin) struct Crate { value: u32; }",
            DiagnosticKind::CheckingOverlappingImplementation,
        ),
    ] {
        assert_goal_state_diagnostic_outcome(
            consumer(&format!("{source}\n{more}")).check_diagnostics(),
            Some(expected),
            more,
        );
    }
}

#[test]
fn a_directive_names_a_trait_of_another_package() {
    let cases = [
        (
            "@parts(SIZES.Size) struct Crate { value: SIZES.Plain; }",
            DiagnosticKind::CheckingPartLacksTrait,
        ),
        (
            "@parts(SIZES.Weight) struct Crate { value: u32; }",
            DiagnosticKind::CheckingTraitNotFromParts,
        ),
        (
            "@parts impl Other = T(SIZES.Size) { const func size() -> u32 { return 0; } }",
            DiagnosticKind::CheckingOverlappingImplementation,
        ),
    ];

    for (source, expected) in cases {
        assert_goal_state_diagnostic_outcome(consumer(source).check_diagnostics(), Some(expected), source);
    }
}

#[test]
fn a_marked_implementation_of_another_package_is_brought_in() {
    let provider = compilation(SIZES);

    for (usings, expected) in [
        ("using example.package.sizes;", None),
        // The path of a trait brings in no implementation.
        (
            "using example.package.sizes.Size;",
            Some(DiagnosticKind::CheckingImplementationNotImported),
        ),
        (
            "using example.package.sizes.Size; using example.package.sizes.SizeParts; \
             using example.package.sizes.NumberSize;",
            None,
        ),
        (
            "using example.package.sizes.Size; using example.package.sizes.SizeParts;",
            Some(DiagnosticKind::CheckingImplementationNotImported),
        ),
    ] {
        let consumer = crate::test_support::compilation_with_dependencies(
            &format!("module app; {usings} @parts(example.package.sizes.Size) struct Crate {{ value: u32; }}"),
            [implementation_dependency(export(&provider))],
        );

        assert_goal_state_diagnostic_outcome(consumer.check_diagnostics(), expected, usings);
    }
}

#[test]
fn a_type_has_its_own_implementation_beside_a_marked_one() {
    let consumer = consumer(
        r#"
        struct Crate { value: u32; }

        impl CrateSize = Crate(SIZES.Size) { const func size() -> u32 { return 7; } }

        @parts(SIZES.Size)
        struct Pile { first: Crate; second: (u32, Crate); }

        const PILE: u32 = (Pile { first = Crate { value = 1 }, second = (2, Crate { value = 1 }) }).size();
        "#,
    );

    assert_goal_state_diagnostic_outcome(consumer.check_diagnostics(), None, "an implementation of the consumer");

    // The pair gives 27, which joins the seven of the first part.
    assert!(matches!(
        source_constant_value(&consumer, "PILE").kind(),
        ConstantValueKind::Integer(value) if value.to_u64() == Some(97)
    ));
}

/// The implementation of another package says which of its constraints the parameter of the trait meets. The one in this
/// package says it only where it is used.
#[test]
fn a_part_has_a_generic_implementation_of_this_package() {
    let provider = r#"
        module sends;

        trait Sink
        {
            mut func take(pos value: u32);
        }

        trait Send<Target>
            with(Target: Sink)
        {
            func send(pos target: &mut Target);
        }

        struct Doubled<Target>
            with(Target: Sink)
        {
            target: &mut Target;
        }

        impl DoubledSink = Doubled<Target>(Sink)
            with(Target: Sink)
        {
            mut func take(pos value: u32)
            {
                self.target.take(value);
                self.target.take(value);
            }
        }

        @parts
        impl SendParts = T(Send<TARGET>)
            with(Target: Sink)
        {
            func send(pos target: &mut TARGET)
            {
                for part in parts self
                {
                    part.send(&mut target.*);
                }
            }
        }
    "#;

    let source = r#"
        module app;

        using example.package.sends;

        struct Plain
        {
            value: u32;
        }

        impl PlainSend = Plain(example.package.sends.Send<Target>)
            with(Target: example.package.sends.Sink)
        {
            func send(pos target: &mut Target)
            {
                target.take(self.value);
            }
        }

        struct Silent
        {
            value: u32;
        }

        @parts(example.package.sends.Send)
        struct Crate
        {
            plain: PART;
        }
    "#;

    for target in ["Target", "Doubled<Target>"] {
        let provider = compilation(&provider.replace("TARGET", target));

        for (part, expected) in [
            ("Plain", None),
            ("Silent", Some(DiagnosticKind::CheckingPartLacksTrait)),
        ] {
            let consumer = crate::test_support::compilation_with_dependencies(
                &source.replace("PART", part),
                [implementation_dependency(export(&provider))],
            );

            assert_goal_state_diagnostic_outcome(
                consumer.check_diagnostics(),
                expected,
                format!("{part} sends to {target}"),
            );
        }
    }
}

#[test]
fn the_fields_of_a_type_of_another_package_have_names() {
    let consumer = consumer(
        r#"
        using core;

        const TYPE: string? = core.type_name(&SIZES.ticket(3));
        const NUMBER: string? = core.part_name(&SIZES.ticket(3), index = 0);
        const HIDDEN: string? = core.part_name(&SIZES.ticket(3), index = 1);
        const MISSING: string? = core.part_name(&SIZES.ticket(3), index = 2);
        const VISIBLE: string? = core.part_name(&SIZES.Plain { value = 1 }, index = 0);
        "#,
    );

    assert_goal_state_diagnostic_outcome(consumer.check_diagnostics(), None, "the names of imported fields");

    let names = ["TYPE", "NUMBER", "HIDDEN", "MISSING", "VISIBLE"].map(|name| text(&consumer, name));

    assert_eq!(
        names.each_ref().map(Option::as_deref),
        [
            Some("Ticket"),
            Some("number"),
            Some("hidden"),
            None,
            Some("value")
        ]
    );
}

#[test]
fn a_hidden_type_of_another_package_has_names() {
    let consumer = consumer(
        r#"
        const JOB: string? = SIZES.running().label(depth = 0, of_part = false);
        const STEP: string? = SIZES.running().label(depth = 1, of_part = false);
        const STEP_PART: string? = SIZES.running().label(depth = 1, of_part = true);
        const STATE: string? = SIZES.running().label(depth = 2, of_part = false);
        const STATE_PART: string? = SIZES.running().label(depth = 2, of_part = true);
        "#,
    );

    assert_goal_state_diagnostic_outcome(consumer.check_diagnostics(), None, "the names of hidden types");

    let names = ["JOB", "STEP", "STEP_PART", "STATE", "STATE_PART"].map(|name| text(&consumer, name));

    assert_eq!(
        names.each_ref().map(Option::as_deref),
        [
            Some("Job"),
            Some("HiddenStep"),
            Some("state"),
            Some("Running"),
            Some("since")
        ]
    );
}
