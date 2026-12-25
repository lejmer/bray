//! Types that contain ever larger versions of themselves are rejected where they are declared.

use bray_diagnostics::{DiagnosticKind, DiagnosticLabelKind, DiagnosticNoteKind};

use crate::test_support::compilation;

fn growing_sources(declarations: &str) -> Vec<String> {
    let source = format!("module app;\n{declarations}");
    let application = compilation(&source);

    application
        .check_diagnostics()
        .iter()
        .map(|diagnostic| {
            assert_eq!(
                diagnostic.kind(),
                DiagnosticKind::CheckingGrowingType,
                "{declarations}: {diagnostic:?}"
            );

            let range = application
                .text_span(diagnostic.primary_span().expect("a growing type has a source"))
                .range();

            let [start, end] = [range.start(), range.end()]
                .map(|offset| usize::try_from(offset.bytes()).expect("a source offset fits in usize"));

            source[start..end].to_owned()
        })
        .collect()
}

#[test]
fn growing_types_are_reported_once_with_a_way_out() {
    let application = compilation(
        r#"
        module app;

        struct Node<T>
        {
            next: (box Node<(T,)>)?;
        }

        func discard<T>(pos value: T) with(disposable<T>()) {}

        func main()
        {
            let node: Node<i32> =
            {
                next = none
            };

            discard<Node<i32>>(node);
        }
        "#,
    );

    let diagnostics = application.check_diagnostics();

    bray_testing::assert_goal_state_diagnostic_kind(diagnostics, DiagnosticKind::CheckingGrowingType);

    let [growing] = diagnostics.iter().collect::<Vec<_>>()[..] else {
        panic!("only the declaration of a growing type must be reported: {diagnostics:?}");
    };

    assert_eq!(growing.labels()[0].kind(), DiagnosticLabelKind::GrowingType);

    assert_eq!(growing.notes()[0].kind(), DiagnosticNoteKind::ContainSameOrSmallerTypes);
}

#[test]
fn types_that_own_a_larger_version_of_themselves_are_reported() {
    for declaration in [
        "struct Node<T> { next: box Node<(T,)>; }",
        "struct Node<T> { next: (i32, [(box Node<T?>); 2])?; }",
        "struct Node<T> { next: box Node<box T>; }",
        "struct Node<T> { next: box Node<&T>; }",
        "struct Node<T> { next: box Node<func(value: T)>; }",
        "struct Node<T> { next: box Node<Self>; }",
        "struct Node<T> { next: Result<(box Node<(T,)>,), i32>?; }",
        "struct Node<T> { next: Uninit<box Node<(T,)>>?; }",
        "union Node<T> { Leaf(value: T); Branch(next: box Node<(T,)>); }",
        // The arguments change places, and one of them grows on the way.
        "struct Node<T, U> { next: box Node<U, (T,)>; }",
        // The first argument doesn't contain the earlier one, but the second one grows.
        "struct Node<T, U> { next: box Node<box U, (U,)>; }",
        "struct Holder<T> { value: box T; }\nstruct Node<T> { next: Holder<Node<(T,)>>; }",
    ] {
        assert_eq!(growing_sources(declaration).len(), 1, "{declaration}");
    }
}

/// Only the declaration that writes the larger argument can stop the types from growing.
#[test]
fn growth_through_several_types_is_reported_where_an_argument_grows() {
    let sources = growing_sources(
        "struct First<T> { value: T; second: box Second<T>; }\n\
         struct Second<T> { third: box Third<(T, T)>; }\n\
         struct Third<T> { first: (box First<T>)?; }\n\
         func main(pos first: First<i32>) {}",
    );

    let [source] = &sources[..] else {
        panic!("only one member makes the types grow: {sources:?}");
    };

    assert!(source.contains("Third<(T, T)>"), "{source}");
}

#[test]
fn types_that_stop_growing_are_accepted() {
    for declaration in [
        "struct Node<T> { value: T; next: (box Node<T>)?; }",
        "struct Node<T> { next: (box Node<(i32,)>)?; }",
        "struct Node<T, U> { next: (box Node<U, T>)?; }",
        "struct Node<T, U> { next: (box Node<(U,), i32>)?; }",
        // Neither a borrow nor a function value owns the larger version.
        "struct Node<T> { next: DataPointer<Node<(T,)>>; }",
        "struct Node<T> { next: func(node: &Node<(T,)>); }",
        "struct Pointer<T> { target: DataPointer<T>; }\nstruct Node<T> { next: Pointer<Node<(T,)>>; }",
        // The types grow, but no type leads back to an earlier one.
        "struct First<T> { second: box Second<(T,)>; }\nstruct Second<T> { value: box (T, T); }",
        "struct Link<T> { target: box T; }\nstruct Node<T> { next: Link<Link<(T,)>>; rest: (box Node<T>)?; }",
    ] {
        let sources = growing_sources(declaration);

        assert!(sources.is_empty(), "{declaration}: {sources:?}");
    }
}

/// A type that contains itself directly can't be laid out at all, so its fields get no second error.
#[test]
fn growing_types_without_indirection_get_one_error() {
    let application =
        compilation("module app;\nstruct Node<T> { next: Node<(T,)>; }\nfunc main(pos node: &Node<i32>) {}");

    bray_testing::assert_goal_state_diagnostic_kind(
        application.check_diagnostics(),
        DiagnosticKind::CheckingRecursiveTypeRepresentation,
    );

    assert_eq!(
        application.check_diagnostics().len(),
        1,
        "{:?}",
        application.check_diagnostics()
    );
}

/// The computed argument contains the earlier one twice, so following every occurrence would never end.
#[test]
fn a_type_that_doubles_its_constant_argument_is_accepted() {
    let sources = growing_sources("struct Node<const N: usize> { next: (box Node<N + N>)?; }");

    assert!(sources.is_empty(), "{sources:?}");
}

#[test]
fn a_part_whose_constant_argument_has_no_value_is_the_only_error_of_a_use() {
    for argument in ["N + N", "N * 2", "N - 1"] {
        let application = compilation(&format!(
            "module app;
             struct Node<const N: usize> {{ next: (box Node<{argument}>)?; }}
             func discard(pos node: Node<1>) {{}}"
        ));

        let diagnostics = application.check_diagnostics();

        bray_testing::assert_goal_state_diagnostic_kind(
            diagnostics,
            DiagnosticKind::CheckingConstantValueNotRepresentable,
        );

        assert_eq!(diagnostics.len(), 1, "{argument}: {diagnostics:?}");
    }
}
