use bray_diagnostics::DiagnosticKind;
use bray_testing::assert_goal_state_diagnostic_kind;

use crate::test_support::compilation;

/// The types that the tests borrow parts of, with the offsets of their fields.
const TYPES: &str = r#"
    module app;

    @layout(stable, pack = 1)
    struct Tight
    {
        mut tag: u8;       // 0
        mut value: u32;    // 1
        mut bytes: [u8; 4]; // 5
    }

    @layout(stable, pack = 2)
    struct Half
    {
        tag: u8;    // 0
        small: u16; // 2
        large: u32; // 4
    }

    @layout(stable, pack = 1, align = 4)
    struct Aligned
    {
        first: u32;        // 0
        second: u32;       // 4
        tag: u8;           // 8
        last: u32;         // 9
        items: [Pair; 2];  // 13
    }

    @layout(stable, align = 4)
    struct Pair
    {
        left: u16;  // 0
        right: u16; // 2
    }

    @layout(stable, pack = 1, align = 4)
    struct Row
    {
        numbers: [u32; 2]; // 0
        tights: [Tight; 4]; // 8
    }

    struct Loose
    {
        tag: u8;
        value: u32;
        inner: Aligned;
    }

    @layout(stable, pack = 1)
    struct Counted<const N: usize>
    {
        tag: u8;       // 0
        values: [u32; N]; // 1
    }
"#;

#[test]
fn packed_fields_can_be_borrowed_where_their_layout_aligns_them() {
    for (parameters, result, place) in [
        ("pos source: &Tight", "u8", "source.tag"),
        ("pos source: &Tight", "[u8; 4]", "source.bytes"),
        ("pos source: &Half", "u16", "source.small"),
        ("pos source: &Aligned", "u32", "source.first"),
        ("pos source: &Aligned", "u32", "source.second"),
        ("pos source: &Loose", "u32", "source.value"),
        ("pos source: &Loose", "u32", "source.inner.second"),
        ("pos source: &Row", "u32", "source.numbers[1]"),
        ("pos source: &[Tight; 4]", "u8", "source[1].tag"),
        ("pos source: &Counted<2>", "u8", "source.tag"),
    ] {
        assert_errors(parameters, result, place, 0);
    }
}

#[test]
fn packed_fields_cannot_be_borrowed_where_their_layout_does_not_align_them() {
    for (parameters, result, place) in [
        ("pos source: &Tight", "u32", "source.value"),
        ("pos source: &Half", "u32", "source.large"),
        ("pos source: &Aligned", "u32", "source.last"),
        ("pos source: &Aligned", "u16", "source.items[0].right"),
        ("pos source: &Loose", "u32", "source.inner.last"),
        ("pos source: &Row", "u32", "source.tights[1].value"),
        ("pos source: &Counted<2>", "[u32; 2]", "source.values"),
    ] {
        assert_errors(parameters, result, place, 1);
    }
}

#[test]
fn generic_packed_fields_cannot_be_borrowed_without_a_known_alignment() {
    let source = format!(
        r#"{TYPES}
        func part<const N: usize>(pos source: &Counted<N>) -> &[u32; N] {{ return &source.values; }}
        func tag<const N: usize>(pos source: &Counted<N>) -> &u8 {{ return &source.tag; }}"#
    );

    assert_misaligned(&source, &["&source.values"]);

    assert_goal_state_diagnostic_kind(
        compilation(&source).check_diagnostics(),
        DiagnosticKind::CheckingMisalignedPackedBorrow,
    );
}

#[test]
fn implicit_borrows_of_packed_fields_need_the_alignment_too() {
    let source = format!(
        r#"{TYPES}
        func read(pos value: &u32) {{}}
        func change(pos value: &mut u32) {{ value.* = 1; }}

        func main()
        {{
            let mut source = Tight {{ tag = 1, value = 2, bytes = [0, 0, 0, 0] }};
            let mut copy = source.value;

            read(&copy);
            change(&mut copy);
            source.value = copy;
            read(&source.value);
            change(&mut source.value);
        }}"#
    );

    assert_misaligned(&source, &["&source.value", "&mut source.value"]);
}

#[test]
fn packed_fields_can_be_used_by_value() {
    let source = format!(
        r#"{TYPES}
        @layout(stable, pack = 1, tag = u8)
        union Shape
        {{
            Empty;
            Sized(size: u32);
        }}

        func assign(pos target: &mut Tight, pos source: &Tight)
        {{
            target.value = source.value;
            target.value += 1;
        }}

        func is_same(pos left: &Tight, pos right: &Tight) -> bool
        {{
            return left.value == right.value;
        }}

        func copied(pos source: Tight) -> u32
        {{
            let {{ tag = _, value, bytes = _ }} = source;

            return value;
        }}

        func size_of_shape(pos shape: Shape) -> u32
        {{
            match shape
            {{
                case .Sized(size = size) when size > 3 {{ return size; }}
                case .Sized(size = size) {{ return size + 1; }}
                case .Empty {{ return 0; }}
            }}
        }}"#
    );

    assert_misaligned(&source, &[]);
}

#[test]
fn packed_payload_components_need_the_alignment_of_their_type() {
    let source = format!(
        r#"{TYPES}
        @layout(stable, pack = 1, tag = u8)
        union Shape
        {{
            Empty;
            Sized(size: u32);
            Named(tag: u8);
        }}

        func size(pos shape: &Shape) -> &u32
        {{
            match shape
            {{
                case .Sized(..) {{ return &shape.size; }}
                case .Named(..) {{ panic("no size"); }}
                case .Empty {{ panic("no size"); }}
            }}
        }}

        func tag(pos shape: &Shape) -> &u8
        {{
            match shape
            {{
                case .Sized(..) {{ panic("no tag"); }}
                case .Named(..) {{ return &shape.tag; }}
                case .Empty {{ panic("no tag"); }}
            }}
        }}"#
    );

    assert_misaligned(&source, &["&shape.size"]);
}

/// Expects `errors` misaligned borrows in a function that returns a borrow of a place.
#[track_caller]
fn assert_errors(parameters: &str, result: &str, place: &str, errors: usize) {
    let source = format!("{TYPES}\n    func part({parameters}) -> &{result} {{ return &{place}; }}\n");
    let borrow = format!("&{place}");

    assert_misaligned(&source, &vec![borrow.as_str(); errors]);
}

/// Expects errors about misaligned borrows at these pieces of source and nothing else.
#[track_caller]
fn assert_misaligned(source: &str, places: &[&str]) {
    let compilation = compilation(source);
    let diagnostics = compilation.check_diagnostics();

    let found = diagnostics
        .errors()
        .map(|error| {
            let span = error.primary_span().expect("a borrow has a place");

            (
                error.kind(),
                compilation
                    .text_span(span)
                    .range()
                    .slice_str(source)
                    .expect("the place is in the source"),
            )
        })
        .collect::<Vec<_>>();

    let expected = places
        .iter()
        .map(|place| (DiagnosticKind::CheckingMisalignedPackedBorrow, *place))
        .collect::<Vec<_>>();

    assert_eq!(found, expected, "{source}");
}
