use bray_diagnostics::{DiagnosticKind, DiagnosticNote, DiagnosticNoteKind};
use bray_symbols::ConstantValueKind;
use bray_testing::assert_goal_state_diagnostic_kind;

use crate::support::fixtures::source_errors;
use crate::test_support::{compilation, diagnostic_kinds, source_constant_value};

/// A trait of an ordinary module, and how a type gets it from its parts.
const SUM: &str = r#"
    module app;

    trait Sink
    {
        mut func add(pos value: u32);
    }

    trait Summed<S>
    {
        func add_to(pos sink: &mut S);
    }

    impl NumberSummed = u32(Summed<S>) with(S: Sink)
    {
        func add_to(pos sink: &mut S)
        {
            sink.add(self);
        }
    }

    impl BorrowSummed = &T(Summed<S>) with(S: Sink, T: Summed<S>)
    {
        func add_to(pos sink: &mut S)
        {
            (self.*)(Summed<S>).add_to(sink);
        }
    }

    impl BoxSummed = box T(Summed<S>) with(S: Sink, T: Summed<S>)
    {
        func add_to(pos sink: &mut S)
        {
            (self.*)(Summed<S>).add_to(sink);
        }
    }

    @parts
    impl SummedParts = T(Summed<S>) with(S: Sink)
    {
        func add_to(pos sink: &mut S)
        {
            for part in parts self
            {
                part.add_to(sink);
            }
        }
    }

    struct Total
    {
        mut value: u32;
    }

    impl TotalSink = Total(Sink)
    {
        mut func add(pos value: u32)
        {
            self.value += value;
        }
    }

    func add<T>(pos value: &T, pos total: &mut Total) with(T: Summed<Total>)
    {
        value.add_to(total);
    }
"#;

fn errors(source: &str) -> Vec<(DiagnosticKind, String)> {
    source_errors(&format!("{SUM}\n{source}"))
}

#[test]
fn a_type_gets_a_trait_from_its_parts() {
    assert_eq!(errors(""), []);

    assert_eq!(
        errors(
            r#"
            @parts(Summed)
            struct Pair
            {
                left: u32;
                right: u32;
            }

            @parts(Summed)
            struct Empty
            {
            }

            @parts(Summed)
            union Amount
            {
                Nothing;
                One(pos value: u32);
                Both(pos pair: Pair, rest: u32);
            }

            @parts(Summed)
            union Tree
            {
                Leaf(pos value: u32);
                Node(pos left: box Tree, pos right: box Tree);
            }

            @parts(Summed)
            struct Holder<T>
            {
                value: T;
                borrowed: &u32;
            }

            func sum(pos pair: &Pair, pos empty: &Empty, pos amount: &Amount, pos tree: &Tree, pos total: &mut Total)
            {
                add(pair, &mut total.*);
                add(empty, &mut total.*);
                add(amount, &mut total.*);
                add(tree, &mut total.*);
                pair(Summed<Total>).add_to(total);
            }

            func sum_tuple<T>(pos pair: &(Pair, (T, u32)), pos total: &mut Total) with(T: Summed<Total>)
            {
                add(pair, total);
            }

            func sum_holder(pos holder: &Holder<Amount>, pos total: &mut Total)
            {
                add(holder, total);
            }

            func sum_any<T>(pos holder: &Holder<T>, pos total: &mut Total) with(T: Summed<Total>)
            {
                add(holder, total);
            }
            "#
        ),
        []
    );
}

#[test]
fn every_part_needs_the_trait_of_a_marked_implementation() {
    assert_eq!(
        errors("@parts(Summed) struct Named { name: string; count: u32; }"),
        [(DiagnosticKind::CheckingPartLacksTrait, "Summed".to_owned())]
    );

    assert_eq!(
        errors(
            r#"
            @parts(Summed)
            struct Holder<T>
            {
                value: T;
            }

            func sum(pos holder: &Holder<string>, pos total: &mut Total)
            {
                add(holder, total);
            }
            "#
        )
        .len(),
        1
    );

    // The parts of a type that doesn't ask for the trait say nothing about it.
    assert_eq!(
        errors("struct Pair { left: u32; } func sum(pos pair: &Pair, pos total: &mut Total) { add(pair, total); }")
            .len(),
        1
    );
}

#[test]
fn a_type_has_to_meet_the_other_constraints_of_a_marked_implementation() {
    let uses = |declaration: &str| {
        errors(&format!(
            r#"
            struct Silent {{}}

            {declaration}

            func run(pos value: &Subject, pos silent: &mut Silent)
            {{
                value(Summed<Silent>).add_to(silent);
            }}
            "#
        ))
        .len()
    };

    // No argument decides a part of these types, and `Silent` still is no sink.
    assert_eq!(uses("@parts(Summed) struct Subject { left: u32; right: u32; }"), 1);
    assert_eq!(uses("@parts(Summed) struct Subject {}"), 1);
    assert_eq!(uses("@parts(Summed) union Subject { None; Some(pos value: u32); }"), 1);

    let compares = |parts: &str| {
        source_errors(&format!(
            r#"
            module app;

            trait Unchanged
            {{
                func is_unchanged(other: &Self) -> bool;
            }}

            impl NumberUnchanged = u32(Unchanged)
            {{
                func is_unchanged(other: &u32) -> bool {{ return self == other.*; }}
            }}

            @parts
            impl UnchangedParts = T(Unchanged)
                with(T: Equatable<T>)
            {{
                func is_unchanged(other: &T) -> bool {{ return self == other.*; }}
            }}

            @parts({parts})
            struct Pair
            {{
                left: u32;
                right: u32;
            }}

            func run(pos pair: &Pair) -> bool
            {{
                return pair.is_unchanged(other = pair);
            }}
            "#
        ))
    };

    assert_eq!(compares("Equatable, Unchanged"), []);
    assert_ne!(compares("Unchanged"), []);
}

#[test]
fn a_loop_over_the_parts_needs_a_marked_implementation() {
    let misplaced = |text: &str| [(DiagnosticKind::BindingMisplacedParts, text.to_owned())];

    assert_eq!(
        errors(
            "impl TotalSummed = Total(Summed<S>) with(S: Sink) { func add_to(pos sink: &mut S) { for part in parts self {} } }"
        ),
        misplaced("parts self")
    );

    assert_eq!(
        errors("trait Empty { func run(); } @parts impl EmptyParts = T(Empty) { func run() { for part in parts self.x {} } }").last(),
        misplaced("parts self.x").last()
    );

    // The word is an ordinary name everywhere else.
    assert_eq!(
        errors("func f(pos parts: [u32; 3]) -> usize { for part in parts {} return parts.length(); }"),
        []
    );

    assert_goal_state_diagnostic_kind(
        compilation("module app; trait Empty { func run(); } @parts impl EmptyParts = T(Empty) { func run() { for part in parts self.x {} } }").check_diagnostics(),
        DiagnosticKind::BindingMisplacedParts,
    );
}

#[test]
fn a_loop_over_the_parts_is_not_inside_another_one() {
    assert_eq!(
        errors(
            r#"
            trait Twice { func twice() -> u32; }

            @parts
            impl TwiceParts = T(Twice)
            {
                func twice() -> u32
                {
                    for part in parts self { for other in parts self { _ = other.twice(); } }
                    for part in parts self { _ = part.twice(); }

                    return 0;
                }
            }
            "#
        ),
        [(DiagnosticKind::BindingNestedParts, "parts self".to_owned())]
    );

    assert_goal_state_diagnostic_kind(
        compilation("module app; trait Empty { func run(); } @parts impl EmptyParts = T(Empty) { func run() { for part in parts self { for other in parts self {} } } }").check_diagnostics(),
        DiagnosticKind::BindingNestedParts,
    );
}

#[test]
fn a_marked_implementation_is_for_every_type() {
    assert_eq!(
        errors("trait Empty { func run(); } @parts impl EmptyParts = Total(Empty) { func run() {} }"),
        [(DiagnosticKind::CheckingPartsImplementationSubject, "Total".to_owned())]
    );

    assert_eq!(
        errors("trait Empty { func run(); } @parts impl EmptyParts = &T(Empty) { func run() {} }"),
        [(DiagnosticKind::CheckingPartsImplementationSubject, "&T".to_owned())]
    );

    assert_ne!(
        errors(
            "trait Same<T> { func run(pos other: &T); } @parts impl SameParts = T(Same<Self>) { func run(pos other: &T) {} }"
        ),
        []
    );

    assert_ne!(errors("@parts impl TotalParts = Total { func run() {} }"), []);

    assert_goal_state_diagnostic_kind(
        compilation("module app; trait Empty { func run(); } @parts impl EmptyParts = &T(Empty) { func run() {} }")
            .check_diagnostics(),
        DiagnosticKind::CheckingPartsImplementationSubject,
    );
}

#[test]
fn a_trait_has_one_marked_implementation() {
    assert_eq!(
        errors(
            r#"
            trait Empty { func run(); }

            @parts
            impl EmptyParts = T(Empty) { func run() {} }

            @parts
            impl OtherParts = T(Empty) { func run() {} }
            "#
        )
        .into_iter()
        .map(|(kind, _)| kind)
        .collect::<Vec<_>>(),
        // Each of the two gets the error.
        [DiagnosticKind::CheckingOverlappingImplementation; 2]
    );
}

#[test]
fn a_part_stays_in_its_loop() {
    let leaving = |body: &str| {
        errors(&format!(
            r#"
            trait Counted {{ func count() -> u32; }}

            @parts
            impl CountedParts = T(Counted)
            {{
                func count() -> u32
                {{
                    {body}
                }}
            }}
            "#
        ))
    };

    let error = |text: &str| [(DiagnosticKind::CheckingPartLeavesLoop, text.to_owned())];

    assert_eq!(
        leaving(
            r#"
            let found = for part in parts self { if part.count() == 0 { break part; } };

            return 0;
            "#
        ),
        error("for part in parts self { if part.count() == 0 { break part; } }")
    );

    assert_eq!(
        leaving(
            r#"
            let mut total: u32 = 0;

            for part in parts self
            {
                let kept = part;

                total += kept.count();
            }

            return total;
            "#
        ),
        []
    );

    assert_goal_state_diagnostic_kind(
        compilation("module app; trait Empty { func run(); } @parts impl EmptyParts = T(Empty) { func run() { let found = for part in parts self { break part; }; } }").check_diagnostics(),
        DiagnosticKind::CheckingPartLeavesLoop,
    );
}

/// A trait whose implementations end, and how a type gets it from its parts.
const SIZE: &str = r#"
    module app;

    trait Size
    {
        func size() -> u32 executes(total);
    }

    impl NumberSize = u32(Size)
    {
        func size() -> u32 executes(total)
        {
            return 4;
        }
    }

    impl BoxSize = box T(Size) with(T: Size)
    {
        func size() -> u32 executes(total)
        {
            return (self.*).size();
        }
    }

    @parts
    impl SizeParts = T(Size)
    {
        func size() -> u32 executes(total)
        {
            let mut largest: u32 = 0;

            for part in parts self
            {
                let size = part.size();

                if size > largest
                {
                    largest = size;
                }
            }

            return largest;
        }
    }
"#;

#[test]
fn a_marked_implementation_ends_when_its_parts_do() {
    let errors = |source: &str| source_errors(&format!("{SIZE}\n{source}"));

    assert_eq!(
        errors(
            r#"
            @parts(Size)
            union Tree
            {
                Leaf(pos value: u32);
                Node(pos left: box Tree, pos right: box Tree);
            }

            @parts(Size)
            struct Pair
            {
                left: Tree;
                right: u32;
            }

            func size_of(pos pair: &Pair) -> u32 executes(total)
            {
                return pair.size();
            }
            "#
        ),
        []
    );

    // The size of a handle is the size of a loop, which is the size of its handle.
    assert_ne!(
        errors(
            r#"
            struct Handle {}

            @parts(Size)
            struct Loop
            {
                count: u32;
                handle: Handle;
            }

            impl HandleSize = Handle(Size)
            {
                func size() -> u32 executes(total)
                {
                    let whole = Loop { count = 1, handle = Handle {} };

                    return whole.size();
                }
            }
            "#
        ),
        []
    );
}

#[test]
fn a_using_declaration_for_a_directive_is_used() {
    let warnings = |usings: &str| {
        let compilation = compilation(&format!(
            r#"
            module shapes
            {{
                trait Counted {{ func count() -> u32; }}

                impl NumberCounted = u32(Counted) {{ func count() -> u32 {{ return 1; }} }}

                @parts
                impl CountedParts = T(Counted)
                {{
                    func count() -> u32
                    {{
                        let mut total: u32 = 0;

                        for part in parts self {{ total += part.count(); }}

                        return total;
                    }}
                }}
            }}

            module app
            {{
                {usings}

                @parts(shapes.Counted)
                struct Pair {{ left: u32; right: u32; }}
            }}
            "#
        ));

        diagnostic_kinds(compilation.check_diagnostics())
    };

    assert_eq!(warnings("using shapes.Counted;"), []);
    assert_eq!(warnings("using shapes;"), []);
}

#[test]
fn a_comparison_of_the_parts_that_leads_back_does_not_end() {
    assert_ne!(
        source_errors(
            r#"
            module app;

            struct Handle {}

            @parts(Equatable)
            struct Loop
            {
                count: u32;
                handle: Handle;
            }

            func compare<T>(pos left: &T, pos right: &T) -> bool
                with(T: Equatable<T>)
                executes(total)
            {
                return left.* == right.*;
            }

            impl HandleEquatable = Handle(Equatable<Handle>)
            {
                func equals(rhs: &Handle) -> bool executes(total)
                {
                    let left = Loop { count = 1, handle = Handle {} };
                    let right = Loop { count = 1, handle = Handle {} };

                    return compare(&left, &right);
                }
            }
            "#
        ),
        []
    );
}

#[test]
fn a_constant_uses_a_marked_implementation() {
    let compilation = compilation(
        r#"
        module app;

        trait Size
        {
            const func size() -> u32;
        }

        impl NumberSize = u32(Size)
        {
            const func size() -> u32 { return self; }
        }

        impl FlagSize = bool(Size)
        {
            const func size() -> u32 { return 100; }
        }

        @parts
        impl SizeParts = T(Size)
        {
            const func size() -> u32
            {
                let mut total: u32 = 0;

                for part in parts self
                {
                    total = total % 1000 * 2 + part.size() % 1000;
                }

                return total;
            }
        }

        @parts(Size)
        struct Pair
        {
            left: u32;
            flag: bool;
            right: u32;
        }

        @parts(Size)
        union Choice
        {
            Empty;
            Filled(pos pair: Pair, rest: u32);
        }

        const PAIR: u32 = (Pair { left = 1, flag = true, right = 3 }).size();
        const EMPTY: u32 = Choice.Empty.size();
        const FILLED: u32 = Choice.Filled(Pair { left = 1, flag = true, right = 3 }, rest = 5).size();
        "#,
    );

    assert_eq!(diagnostic_kinds(compilation.check_diagnostics()), []);

    let values = ["PAIR", "EMPTY", "FILLED"].map(|name| match source_constant_value(&compilation, name).kind() {
        ConstantValueKind::Integer(value) => value.to_u64(),
        value => panic!("{name} is an integer, not {value:?}"),
    });

    // 1 * 2 * 2 + 100 * 2 + 3 and 207 * 2 + 5
    assert_eq!(values, [Some(207), Some(0), Some(419)]);
}

#[test]
fn a_constant_knows_which_variant_a_union_has() {
    let compilation = compilation(
        r#"
        module app;

        using core;

        union Delivery
        {
            Pending;
            Sent(at: u32);
        }

        struct Parcel
        {
            weight: u32;
        }

        @layout(c, tag = none)
        union Native
        {
            Whole(value: u32);
            Half(value: u16);
        }

        const func index_of<T>(pos value: &T) -> u32
        {
            return match core.variant_index(value)
            {
                case ?index { yield index; }
                case none { yield 100; }
            };
        }

        const PENDING: u32 = index_of(&Delivery.Pending);
        const SENT: u32 = index_of(&Delivery.Sent(at = 7));
        const PARCEL: u32 = index_of(&Parcel { weight = 1 });
        const NATIVE: u32 = index_of(&Native.Half(value = 1));
        const BORROWED: u32 = index_of(&(&Delivery.Sent(at = 7)));
        "#,
    );

    assert_eq!(diagnostic_kinds(compilation.check_diagnostics()), []);

    let values = ["PENDING", "SENT", "PARCEL", "NATIVE", "BORROWED"].map(|name| {
        match source_constant_value(&compilation, name).kind() {
            ConstantValueKind::Integer(value) => value.to_u64(),
            value => panic!("{name} is an integer, not {value:?}"),
        }
    });

    assert_eq!(values, [Some(0), Some(1), Some(100), Some(100), Some(1)]);
}

#[test]
fn a_constant_does_not_know_which_variant_a_static_has() {
    let compilation = compilation(
        r#"
        module app;

        using core;

        union Delivery
        {
            Pending;
            Sent(at: u32);
        }

        static LAST: Delivery = Delivery.Sent(at = 3);
        static INDEX: u32? = core.variant_index(&LAST);
        "#,
    );

    assert_eq!(
        diagnostic_kinds(compilation.check_diagnostics()),
        [DiagnosticKind::CheckingInvalidConstantExpression]
    );
}

#[test]
fn a_constant_knows_the_names_of_a_value() {
    let compilation = compilation(
        r#"
        module app;

        using core;

        union Shape
        {
            Circle(pos radius: u32);
            Box(width: u32, height: u32);
        }

        struct Holder<T>
        {
            value: T;
        }

        @layout(c, tag = none)
        union Native
        {
            Whole(value: u32);
        }

        static STORED: Holder<u32> = Holder { value = 1 };

        const SHAPE: string? = core.type_name(&Shape.Circle(1));
        const BOX: string? = core.variant_name(&Shape.Box(width = 1, height = 2));
        const HEIGHT: string? = core.part_name(&Shape.Box(width = 1, height = 2), index = 1);
        const HOLDER: string? = core.type_name(&Holder<u8> { value = 1 });
        const ORDER: string? = core.variant_name(&Ordering.Greater);
        const NATIVE: string? = core.type_name(&Native.Whole(value = 1));

        static OF_STATIC: string? = core.type_name(&STORED);

        const RADIUS: string? = core.part_name(&Shape.Circle(1), index = 0);
        const BEHIND: string? = core.part_name(&Shape.Circle(1), index = 1);
        const ELEMENT: string? = core.part_name(&(1, 2), index = 0);
        const PAIR: string? = core.type_name(&(1, 2));
        const NUMBER: string? = core.type_name(&3);
        const STRUCT: string? = core.variant_name(&Holder<u8> { value = 1 });
        const WHOLE: string? = core.variant_name(&Native.Whole(value = 1));
        const VALUE: string? = core.part_name(&Native.Whole(value = 1), index = 0);
        "#,
    );

    assert_eq!(diagnostic_kinds(compilation.check_diagnostics()), []);

    let values = compilation.semantic_value_store().expect("the compilation has its values");

    for (constant, expected) in [
        ("SHAPE", "Shape"),
        ("BOX", "Box"),
        ("HEIGHT", "height"),
        ("HOLDER", "Holder"),
        ("ORDER", "Greater"),
        ("NATIVE", "Native"),
        ("NUMBER", "i32"),
    ] {
        let value = source_constant_value(&compilation, constant);

        let ConstantValueKind::NullablePresent(text) = value.kind() else {
            panic!("{constant} is {expected}, not {value:?}");
        };

        assert!(
            matches!(values.constant_value_data(*text).kind(), ConstantValueKind::String(text) if &**text == expected),
            "{constant} is {expected}"
        );
    }

    for constant in [
        "RADIUS", "BEHIND", "ELEMENT", "PAIR", "STRUCT", "WHOLE", "VALUE",
    ] {
        let value = source_constant_value(&compilation, constant);

        assert!(
            matches!(value.kind(), ConstantValueKind::NullableAbsent),
            "{constant} is none, not {value:?}"
        );
    }
}

/// A trait that makes another value, and how a type gets it from its parts.
const TWIN: &str = r#"
    module app;

    using core;

    trait Twin
    {
        func twin() -> Self;
    }

    impl NumberTwin = u32(Twin) { func twin() -> u32 { return self; } }
    impl BoxTwin = box T(Twin) with(T: Twin) { func twin() -> box T { return box((self.*)(Twin).twin()); } }

    @parts
    impl TwinParts = T(Twin)
    {
        func twin() -> T { return T { each part in parts self { yield part.twin(); } }; }
    }
"#;

#[test]
fn a_value_is_constructed_from_its_parts() {
    assert_eq!(
        source_errors(&format!(
            r#"{TWIN}
            @parts(Twin) struct Empty {{}}
            @parts(Twin) struct Pair {{ left: u32; internal right: box u32; }}
            @parts(Twin) struct Holder<T> {{ value: T; }}
            @parts(Twin) union Tree {{ Nothing; Leaf(pos value: u32); Node(pos left: box Tree, pos right: box Tree); }}

            func twins(pos pair: &Pair, pos tree: &Tree, pos held: &Holder<Tree>) -> (Pair, Tree, Holder<Tree>)
            {{
                return (pair.twin(), tree.twin(), held.twin());
            }}
            "#
        )),
        []
    );
}

/// Returns the errors of a member that makes another value of the type `T` from its parts.
fn twin_errors(body: &str) -> Vec<(DiagnosticKind, String)> {
    source_errors(&twin_source(body))
}

/// Returns a program with a member that makes another value of the type `T` from its parts.
fn twin_source(body: &str) -> String {
    format!(
        r#"
        module app;

        using core;

        struct Problem {{}}
        struct Other {{}}

        trait Twin {{ func twin() -> Self; func other() -> Result<Self, Problem>; }}

        @parts
        impl TwinParts = T(Twin)
        {{
            func twin() -> T {{ return T {{ each part in parts self {{ yield part.twin(); }} }}; }}
            func other() -> Result<T, Problem> {{ {body} }}
        }}
        "#
    )
}

#[test]
fn every_part_gets_one_value() {
    let source = |rounds: &str| {
        twin_source(&format!(
            "let made = T {{ each part in parts self {{ {rounds} }} }}; return .Ok(made);"
        ))
    };

    for valid in [
        "yield part.twin();",
        "yield try part.other();",
        "yield if true { yield part.twin(); } else { return .Error(Problem {}); };",
        "yield part.twin(); continue;",
        "if true { return .Error(Problem {}); } yield part.twin();",
    ] {
        assert_eq!(source_errors(&source(valid)), [], "{valid}");
    }

    for invalid in [
        "if true {}",
        "yield part.twin(); yield part.twin();",
        "yield part.twin(); yield part.twin(); return .Error(Problem {});",
        "if true { continue; } yield part.twin();",
        "continue; ",
        "yield part.twin(); break;",
    ] {
        assert_goal_state_diagnostic_kind(
            compilation(&source(invalid)).check_diagnostics(),
            DiagnosticKind::CheckingPartValueNotProvable,
        );
    }
}

#[test]
fn a_construction_can_end_early_where_its_parts_can_end() {
    let source = |condition: &str| {
        format!(
            "
            module app;

            trait Twin {{ func twin() -> Self?; }}

            @parts
            impl TwinParts = T(Twin) {condition}
            {{
                func twin() -> T? {{ return T {{ each part in parts self {{ yield part.twin()?; }} }}; }}
            }}
            "
        )
    };

    let compilation = compilation(&source(""));
    let errors = compilation.check_diagnostics();

    assert_goal_state_diagnostic_kind(errors, DiagnosticKind::CheckingUnresolvedFinalization);

    for error in errors.by_kind(DiagnosticKind::CheckingUnresolvedFinalization) {
        let ty = format!("{:?}", error.args());

        // The values so far have no type of their own.
        assert!(!ty.contains("Tuple"), "{ty}");
    }

    // A value ends its parts, so they can end where it can.
    assert_eq!(source_errors(&source("with(disposable<T>())")), []);
    assert_eq!(source_errors(&source("with(T: Copyable)")), []);
    assert_eq!(source_errors(&source("with(disposable<Self>())")), []);
}

#[test]
fn a_part_can_end_where_its_whole_value_can() {
    let source = |condition: &str| {
        format!(
            "
            module app;

            func end<X>(pos value: X) with(disposable<X>()) {{ _ = value; }}

            trait Twin {{ func twin() -> Self; func drop_twin(); }}

            @parts
            impl TwinParts = T(Twin) {condition}
            {{
                func twin() -> T {{ return T {{ each part in parts self {{ yield part.twin(); }} }}; }}
                func drop_twin() {{ for part in parts self {{ end(part.twin()); }} }}
            }}
            "
        )
    };

    assert_eq!(source_errors(&source("with(disposable<T>())")), []);
    assert_eq!(source_errors(&source("with(disposable<Self>())")), []);

    let errors = source_errors(&source(""));

    assert!(!errors.is_empty(), "nothing says that a part can end");
}

#[test]
fn a_trait_has_one_marked_implementation_that_constructs_a_value() {
    let construction = "{ return T { each part in parts self { yield part.twin(); } }; }";
    let other = "{ return T { each part in parts self { let twin = part.twin(); yield twin; } }; }";
    let plain = "{ for part in parts self { _ = part.twin(); } return self.twin(); }";

    for [first, second] in [
        [construction, other],
        [construction, plain],
        [plain, construction],
    ] {
        let source = format!(
            "
            module app;

            trait Twin {{ func twin() -> Self; }}

            @parts impl First = T(Twin) {{ func twin() -> T {first} }}
            @parts impl Second = T(Twin) {{ func twin() -> T {second} }}
            "
        );

        assert!(
            source_errors(&source)
                .iter()
                .any(|(kind, _)| *kind == DiagnosticKind::CheckingOverlappingImplementation),
            "{source}"
        );
    }
}

#[test]
fn a_type_cannot_ask_for_a_trait_that_it_has_for_some_arguments() {
    let source = |arguments: &str| {
        format!(
            "
            module app;

            trait Turned<X> {{ func turned() -> Self; }}

            impl CopyTurned = T(Turned<{arguments}>) with(T: Copyable) {{ func turned() -> T {{ return self; }} }}

            @parts
            impl TurnedParts = T(Turned<X>)
            {{
                func turned() -> T {{ return T {{ each part in parts self {{ yield part.turned(); }} }}; }}
            }}

            @parts(Copyable, Turned) struct Empty {{}}
            "
        )
    };

    // The marked implementation is never for an argument that can't be copied.
    let limited = source("box u32").replace("T(Turned<X>)\n", "T(Turned<X>) with(X: Copyable)\n");

    assert_eq!(source_errors(&limited), []);

    for arguments in ["u32", "Y"] {
        assert_eq!(
            source_errors(&source(arguments)),
            [(DiagnosticKind::CheckingOverlappingImplementation, "Turned".to_owned())],
            "{arguments}"
        );
    }
}

#[test]
fn a_value_gets_the_type_of_its_part() {
    let errors = twin_errors("return .Ok(T { each part in parts self { yield true; } });");

    assert_eq!(
        errors,
        [(DiagnosticKind::CheckingIncompatibleExpressionType, "true".to_owned())]
    );
}

#[test]
fn a_construction_from_parts_needs_a_marked_implementation() {
    let round = "{ each part in parts self { yield part.twin(); } }";

    for misplaced in [
        format!("_ = Other {round}; return .Error(Problem {{}});"),
        "return .Ok(T { each part in [1, 2] { yield part; } });".to_owned(),
    ] {
        let kinds = twin_errors(&misplaced).into_iter().map(|(kind, _)| kind).collect::<Vec<_>>();

        assert_eq!(kinds, [DiagnosticKind::BindingConstructionWithoutParts], "{misplaced}");
    }

    let kinds = twin_errors(&format!("let other: T = {round}; return .Ok(other);"))
        .into_iter()
        .map(|(kind, _)| kind)
        .collect::<Vec<_>>();

    // Without a type it is a generator, whose source is misplaced.
    assert_eq!(kinds, [DiagnosticKind::BindingMisplacedParts]);

    assert_eq!(
        twin_errors(&format!(
            "for outer in parts self {{ return .Ok(T {round}); }} return .Error(Problem {{}});"
        ))
        .into_iter()
        .map(|(kind, _)| kind)
        .collect::<Vec<_>>(),
        [DiagnosticKind::BindingNestedParts]
    );

    let source =
        "module app; struct Pair { left: u32; } func f() -> Pair { return Pair { each i in 0..1 { yield i; } }; }";

    assert_goal_state_diagnostic_kind(
        compilation(source).check_diagnostics(),
        DiagnosticKind::BindingConstructionWithoutParts,
    );
}

#[test]
fn a_constant_is_constructed_from_its_parts() {
    let compilation = compilation(
        r#"
        module app;

        trait Next { const func next() -> Self; }

        impl NumberNext = u32(Next) { const func next() -> u32 { return self % 1000 + 1; } }

        @parts
        impl NextParts = T(Next)
        {
            const func next() -> T { return T { each part in parts self { yield part.next(); } }; }
        }

        @parts(Next) struct Ends { first: u32; last: u32; }
        @parts(Next) struct Pair { left: u32; right: Ends; }
        @parts(Next) union Choice { Empty; Filled(pos pair: Pair, rest: u32); }

        const PAIR: Pair = (Pair { left = 1, right = Ends { first = 2, last = 3 } }).next();
        const LEFT: u32 = PAIR.left;
        const LAST: u32 = PAIR.right.last;

        const func amount(pos choice: Choice) -> u32
        {
            return match choice
            {
                case Empty { yield 0; }
                case Filled(pair, rest) { yield rest % 1000 + pair.left % 1000; }
            };
        }

        const EMPTY: u32 = amount(Choice.Empty.next());
        const FILLED: u32 = amount(Choice.Filled(PAIR, rest = 5).next());
        "#,
    );

    assert_eq!(diagnostic_kinds(compilation.check_diagnostics()), []);

    let values =
        ["LEFT", "LAST", "EMPTY", "FILLED"].map(|name| match source_constant_value(&compilation, name).kind() {
            ConstantValueKind::Integer(value) => value.to_u64(),
            value => panic!("{name} is an integer, not {value:?}"),
        });

    assert_eq!(values, [Some(2), Some(4), Some(0), Some(9)]);
}

#[test]
fn a_construction_from_parts_is_for_structs_and_unions() {
    let source = r#"
        module app;

        using core;

        trait Twin { func twin() -> Self; }

        impl CopyTwin = T(Twin) with(T: Copyable) { func twin() -> T { return self; } }
        impl BoxTwin = box T(Twin) with(T: Twin) { func twin() -> box T { return box((self.*)(Twin).twin()); } }

        @parts
        impl TwinParts = T(Twin) { func twin() -> T { return T { each part in parts self { yield part.twin(); } }; } }

        @parts(Copyable) struct Point { x: u32; }
        @parts(Twin) struct Owner { point: Point; owned: box u32; }
        @parts(Twin) union Shape { Nothing; Full(pos owner: Owner, pair: (u32, u32)); }
        @parts(Twin) struct Holder<T> { value: T; }

        func twins(pos pair: &(u32, u32), pos shape: &Shape, pos held: &Holder<Point>) -> ((u32, u32), Shape, Holder<Point>)
        {
            return (pair.twin(), shape.twin(), held.twin());
        }
    "#;

    assert_eq!(source_errors(source), []);

    let errors = |more: &str| source_errors(&format!("{source}\n{more}"));
    let overlap = [(DiagnosticKind::CheckingOverlappingImplementation, "Twin".to_owned())];

    assert_eq!(errors("@parts(Copyable, Twin) struct Both { x: u32; }"), overlap);
    assert_eq!(errors("@parts(Copyable, Twin) struct Both<T> { value: T; }"), overlap);

    assert_eq!(
        errors(
            "@parts(Copyable, Twin) struct Both { x: u32; } func f(pos both: &Both) -> Both { return both.twin(); }"
        ),
        overlap
    );

    // A tuple that can't be copied has no other implementation. The one for copyable types doesn't change the help.
    let source = format!("{source}\nfunc f(pos pair: &(u32, box u32)) -> (u32, box u32) {{ return pair.twin(); }}");

    assert_eq!(
        notes(&source, DiagnosticKind::CheckingMissingViewImplementation),
        [DiagnosticNoteKind::UseStructForTuple]
    );
}

#[test]
fn an_implementation_for_a_tuple_stands_beside_a_construction_from_parts() {
    let source = "
        module app;

        trait Twin { func twin() -> Self; }

        impl NumberTwin = u32(Twin) { func twin() -> u32 { return self; } }
        impl PairTwin = (u32, bool)(Twin) { func twin() -> (u32, bool) { return self; } }

        @parts
        impl TwinParts = T(Twin) { func twin() -> T { return T { each part in parts self { yield part.twin(); } }; } }

        @parts(Twin) struct Holder { number: u32; pair: (u32, bool); }
    ";

    assert_eq!(source_errors(source), []);

    assert_eq!(
        notes(
            &format!("{source}\nfunc f(pos pair: &(u32, u32)) -> (u32, u32) {{ return pair.twin(); }}"),
            DiagnosticKind::BindingUnresolvedName
        ),
        [
            DiagnosticNoteKind::TypeWithoutMember,
            DiagnosticNoteKind::UseStructForTuple
        ]
    );

    assert_eq!(
        source_errors(&format!("{source}\n@parts(Twin) struct Other {{ pair: (u32, u32); }}")),
        [(DiagnosticKind::CheckingPartLacksTrait, "Twin".to_owned())]
    );
}

/// Returns the notes of each error of `kind` in a source.
fn notes(source: &str, kind: DiagnosticKind) -> Vec<DiagnosticNoteKind> {
    compilation(source)
        .check_diagnostics()
        .by_kind(kind)
        .flat_map(|error| error.notes().iter().map(DiagnosticNote::kind))
        .collect()
}
