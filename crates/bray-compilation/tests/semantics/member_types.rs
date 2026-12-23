//! Whether a member of an implementation has the type that its trait asks for.

use bray_diagnostics::DiagnosticKind;

use super::support::fixtures::source_errors;

/// Returns the kind of each error in an implementation that gives `Fill<3>.fill` the type `provided` where the trait asks
/// for `required`.
fn error_kinds(required: &str, provided: &str) -> Vec<DiagnosticKind> {
    let source = format!(
        "module app;

        const SIZE: usize = 5;

        struct Buffer<T, const N: usize> {{ values: [T; N]; }}

        trait Fill<const N: usize>
        {{
            type Element;
            type List;

            func fill{required};
        }}

        struct Print {{}}

        impl Print(Fill<3>)
        {{
            type Element = bool;
            type List = [Element; 2];

            func fill{provided} {{ panic(\"never runs\"); }}
        }}"
    );

    source_errors(&source).into_iter().map(|(kind, _)| kind).collect()
}

#[test]
fn a_member_can_write_the_type_of_its_trait_in_another_way() {
    for (required, provided) in [
        ("() -> [usize; 5]", "() -> [usize; 5]"),
        ("() -> [usize; 5]", "() -> [usize; SIZE]"),
        ("() -> [usize; N]", "() -> [usize; 3]"),
        ("() -> [usize; N * 2]", "() -> [usize; 6]"),
        ("() -> ([usize; 2], bool)", "() -> ([usize; 2], bool)"),
        ("() -> [usize; 5]?", "() -> [usize; 5]"),
        ("() -> Buffer<usize, 5>", "() -> Buffer<usize, 5>"),
        ("(pos values: &[u8; 4])", "(pos values: &[u8; 4])"),
        ("(pos values: &[Self; 2])", "(pos values: &[Print; 2])"),
        (
            "<T, const M: usize>(pos values: &[T; M])",
            "<U, const K: usize>(pos values: &[U; K])",
        ),
        ("() -> [Element; 2]", "() -> [bool; 2]"),
        ("() -> (Element, bool)", "() -> (bool, Element)"),
        ("() -> List", "() -> [bool; 2]"),
    ] {
        assert_eq!(error_kinds(required, provided), [], "{required} as {provided}");
    }
}

#[test]
fn a_member_with_another_type_than_its_trait_asks_for_is_rejected() {
    for (required, provided) in [
        ("() -> [usize; 5]", "() -> [usize; 4]"),
        ("() -> [usize; 5]", "() -> [u32; 5]"),
        ("() -> [usize; N]", "() -> [usize; 5]"),
        ("() -> [Element; 2]", "() -> [u8; 2]"),
        ("(pos values: &[u8; 4])", "(pos values: &[u8; 5])"),
    ] {
        assert_eq!(
            error_kinds(required, provided),
            [DiagnosticKind::CheckingIncompatibleTraitFulfillment],
            "{required} as {provided}"
        );
    }
}

#[test]
fn a_type_member_of_another_use_of_the_trait_is_another_type() {
    let source = "module app;
        struct Bag {}
        trait Sized<const N: usize> { type Item; func item() -> Self(Sized<N>).Item; }
        impl BagSized = Bag(Sized<1>)
        {
            type Item = Bag(Sized<2>).Item;

            func item() -> u32 { return 1; }
        }";

    let kinds = source_errors(source).into_iter().map(|(kind, _)| kind).collect::<Vec<_>>();

    assert_eq!(kinds, [DiagnosticKind::CheckingIncompatibleTraitFulfillment]);
}

#[test]
fn a_generic_implementation_can_name_the_constant_that_a_length_needs() {
    for (written, expected) in [
        ("N", vec![]),
        ("Row<K>(Filled).N", vec![]),
        ("K", vec![DiagnosticKind::CheckingIncompatibleTraitFulfillment]),
    ] {
        let source = format!(
            "module app;
             struct Row<const K: usize> {{}}
             trait Filled {{ const N: usize; func bytes() -> [u8; N]; }}
             impl RowFilled = Row<K>(Filled)
             {{
                 const N: usize = K + 1;

                 func bytes() -> [u8; {written}] {{ return [0; {written}]; }}
             }}"
        );

        let kinds = source_errors(&source).into_iter().map(|(kind, _)| kind).collect::<Vec<_>>();

        assert_eq!(kinds, expected, "{written}");
    }
}
