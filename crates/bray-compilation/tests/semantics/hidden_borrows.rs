use bray_diagnostics::{DiagnosticKind, DiagnosticNoteKind};
use bray_testing::assert_goal_state_diagnostic_kind;

use super::support::fixtures::source_errors;
use crate::test_support::compilation;

const DECLARATIONS: &str = r#"
    module app;

    struct Node { mut link: (&u32)?; mut value: u32; }
    struct Cell<E> { mut item: E?; }

    trait Combine { consume func combine(pos other: Self); }
    trait Copying { mut func copy_part(); }
    trait Sink<E> { mut func put(pos item: E); }
"#;

/// Checks declarations and compares the source of each borrow that they store behind a borrow that a trait hides.
fn assert_hidden(declarations: &str, expected: &[&str]) {
    let source = format!("{DECLARATIONS}{declarations}");

    let expected = expected
        .iter()
        .map(|text| (DiagnosticKind::CheckingHiddenBorrowStore, (*text).to_owned()))
        .collect::<Vec<_>>();

    assert_eq!(source_errors(&source), expected, "{declarations}");
}

#[test]
fn an_implementation_cannot_store_a_borrow_behind_one_that_its_trait_hides() {
    for (declarations, store) in [
        (
            "impl &mut Node(Combine) { consume func combine(pos other: Self) { self.link = &other.value; } }",
            "self.link = &other.value",
        ),
        // The implementation writes out what the trait calls `Self` or `T`.
        (
            "impl &mut Node(Combine) { consume func combine(pos other: &mut Node) { other.link = self.link; } }",
            "other.link = self.link",
        ),
        (
            "trait Join<T> { func join(pos a: T, pos b: T); }
             struct Joiner {}
             impl Joiner(Join<&mut Node>) { func join(pos a: &mut Node, pos b: &mut Node) { a.link = b.link; } }",
            "a.link = b.link",
        ),
        // A call that the implementation makes stores it.
        (
            "func link(pos left: &mut Node, pos right: &u32) { left.link = right; }
             struct Owner { node: &mut Node; }
             func join(pos left: Owner, pos right: Owner) { left.node.link = &right.node.value; }
             impl Owner(Combine) { consume func combine(pos other: Self) { join(self, other); } }",
            "join(self, other)",
        ),
        (
            "struct Lent<E> { cell: &mut Cell<E>; }
             impl Lent<E>(Sink<E>) with(disposable<E>()) { mut func put(pos item: E) { self.cell.item = item; } }",
            "self.cell.item = item",
        ),
        // Both borrows are inside the same input.
        (
            "struct Both<T> { from: &[T]; into: &mut [T]; }
             impl Both<T>(Copying) with(T: Copyable, disposable<T>())
             {
                 mut func copy_part()
                 {
                     if self.from.length() >= 1 && self.into.length() >= 1 { self.into[0] = self.from[0]; }
                 }
             }",
            "self.into[0] = self.from[0]",
        ),
        // Both borrows are behind the same borrow.
        (
            "struct Links { first: &mut Node; second: &mut Node; }
             impl &mut Links(Combine)
             { consume func combine(pos other: Self) { self.first.link = self.second.link; } }",
            "self.first.link = self.second.link",
        ),
        (
            "struct Links { mut own: (&u32)?; first: &mut Node; }
             impl &mut Links(Combine)
             { consume func combine(pos other: Self) { self.first.link = self.own; } }",
            "self.first.link = self.own",
        ),
        (
            "struct Links { first: &mut Node; second: &mut Node; }
             func link(pos left: &mut Node, pos right: (&u32)?) { left.link = right; }
             impl Links(Copying) { mut func copy_part() { link(self.first, self.second.link); } }",
            "link(self.first, self.second.link)",
        ),
        (
            "struct Links { first: &mut Node; second: &mut Node; }
             impl &mut Links(Combine)
             {
                 consume func combine(pos other: Self)
                 {
                     let link = self.first.link;
                     let mut links = self;

                     links = other;
                     links.first.link = link;
                 }
             }",
            "links.first.link = link",
        ),
        // After the exchange, the first borrow leads to what the second one did.
        (
            "struct Rows<T> { mut first: &mut [T]; mut second: &mut [T]; }
             func exchange<T>(pos rows: &mut Rows<T>) {}
             impl &mut Rows<T>(Combine) with(T: Copyable, disposable<T>())
             {
                 consume func combine(pos other: Self)
                 {
                     if self.first.length() >= 2
                     {
                         let moved = self.first[0];

                         exchange(self);

                         if self.first.length() >= 2 { self.first[1] = moved; }
                     }
                 }
             }",
            "self.first[1] = moved",
        ),
    ] {
        assert_hidden(declarations, &[store]);
    }
}

#[test]
fn an_implementation_can_store_what_generic_code_sees_or_what_holds_no_borrow() {
    for declarations in [
        // The value owns the storage.
        "struct Own<E> { mut last: E?; }
         impl Own<E>(Sink<E>) with(disposable<E>()) { mut func put(pos item: E) { self.last = item; } }",
        "struct Lent<E> { cell: &mut Cell<E>; }
         impl Lent<E>(Sink<E>) with(disposable<E>(), self_contained<E>())
         { mut func put(pos item: E) { self.cell.item = item; } }",
        "struct Numbers { cell: &mut Cell<u32>; }
         impl Numbers(Sink<u32>) { mut func put(pos item: u32) { self.cell.item = item; } }",
        // The values stay in the storage behind one borrow.
        "struct Window<T> { items: &mut [T]; }
         impl Window<T>(Copying) with(T: Copyable, disposable<T>())
         { mut func copy_part() { if self.items.length() >= 2 { self.items[0] = self.items[1]; } } }",
        // So they do when the value holds other borrows too.
        "struct Rows<T> { first: &mut [T]; second: &mut [T]; }
         impl Rows<T>(Copying) with(T: Copyable, disposable<T>())
         { mut func copy_part() { if self.first.length() >= 2 { self.first[0] = self.first[1]; } } }",
        "struct Rows<T> { first: &mut [T]; second: &mut [T]; }
         impl &mut Rows<T>(Combine) with(T: Copyable, disposable<T>())
         {
             consume func combine(pos other: Self)
             {
                 if self.first.length() >= 2 { self.first[0] = self.first[1]; }
                 if other.second.length() >= 2 { let moved = other.second[0]; other.second[1] = moved; }
             }
         }",
        // So they do behind a borrow that lies behind another one.
        "struct Outer { inner: &mut Pair; mut label: u32; }
         struct Pair { mut left: (&u32)?; mut right: (&u32)?; }
         impl &mut Outer(Combine) { consume func combine(pos other: Self) { self.inner.left = self.inner.right; } }",
        "struct Links { first: &mut Node; second: &mut Node; }
         impl Links(Copying)
         { mut func copy_part() { let link = self.first.link; let first = &mut self.first.*; first.link = link; } }",
        // The trait shows the borrow that the value gets behind.
        "struct Holder<E> { item: E; }
         trait Attach<E> { func attach(pos cell: &mut Cell<E>, pos holder: Holder<E>); }
         struct Attacher {}
         impl Attacher(Attach<&u32>)
         { func attach(pos cell: &mut Cell<&u32>, pos holder: Holder<&u32>) { cell.item = holder.item; } }",
        // This function doesn't implement a trait member, so its callers see its types.
        "struct Holder { node: &mut Node; other: &mut Node; }
         func link(pos holder: Holder) { holder.node.link = &holder.other.value; }",
    ] {
        assert_hidden(declarations, &[]);
    }
}

#[test]
fn the_error_suggests_what_fits_the_types_of_the_value_and_the_storage() {
    for (declarations, note) in [
        (
            "impl &mut Node(Combine) { consume func combine(pos other: Self) { self.link = &other.value; } }",
            DiagnosticNoteKind::StoreCopyOrOwnStorage,
        ),
        (
            "struct Lent<E> { cell: &mut Cell<E>; }
             impl Lent<E>(Sink<E>) with(disposable<E>()) { mut func put(pos item: E) { self.cell.item = item; } }",
            DiagnosticNoteKind::StateSelfContainedOrOwnStorage,
        ),
        // Only an item of an unknown type can take in the borrow.
        (
            "struct Pair<E> { left: &E; right: &E; }
             trait Merge<Rhs> { func merge(pos other: &Rhs); }
             impl Pair<E>(Copying) with(E: Merge<E>) { mut func copy_part() { self.left(Merge<E>).merge(self.right); } }",
            DiagnosticNoteKind::StateSelfContainedOrOwnStorage,
        ),
    ] {
        let application = compilation(&format!("{DECLARATIONS}{declarations}"));
        let diagnostics = application.check_diagnostics();

        assert_goal_state_diagnostic_kind(diagnostics, DiagnosticKind::CheckingHiddenBorrowStore);

        let notes = diagnostics
            .by_kind(DiagnosticKind::CheckingHiddenBorrowStore)
            .flat_map(|diagnostic| diagnostic.notes())
            .map(|found| found.kind())
            .collect::<Vec<_>>();

        assert_eq!(notes, [note], "{declarations}");
    }
}

#[test]
fn a_generic_call_ties_together_only_what_its_types_show() {
    const FUNCTIONS: &str = r#"
        func combine_both<T>(pos left: T, pos right: T) with(T: Combine) { left(Combine).combine(right); }
        func put_item<E>(pos cell: &mut Cell<E>, pos item: E) with(disposable<E>()) { cell.item = item; }
        func read(pos value: &u32) {}

        impl &mut Node(Combine) { consume func combine(pos other: Self) { self.value = other.value; } }
    "#;

    for (body, expected) in [
        (
            "let mut left: Node = { link = none, value = 1 };
             let mut right: Node = { link = none, value = 2 };

             combine_both<&mut Node>(&mut left, &mut right);
             right.value = 3;

             if let ?value = left.link { read(value); }",
            &[][..],
        ),
        (
            "let mut number: u32 = 1;
             let mut cell: Cell<&u32> = { item = none };

             put_item<&u32>(&mut cell, &number);
             number = 2;

             if let ?value = cell.item { read(value); }",
            &["number"],
        ),
    ] {
        let expected = expected
            .iter()
            .map(|text| (DiagnosticKind::CheckingConflictingBorrow, (*text).to_owned()))
            .collect::<Vec<_>>();

        assert_eq!(
            source_errors(&format!("{DECLARATIONS}{FUNCTIONS} func main() {{ {body} }}")),
            expected,
            "{body}"
        );
    }
}
