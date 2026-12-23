//! What a `requires(...)` clause on a trait asks of the types that implement it, and what it gives to code that uses them.

use bray_diagnostics::{DiagnosticKind, DiagnosticNoteKind, SeverityKind};

use crate::test_support::compilation;

const SIZED: &str = "trait Sized requires(self.size() > 0) { const func size() -> usize executes(pure, total); }
    const func need(pos value: usize) requires(value > 0) executes(pure, total) {}";

/// Returns the kind of each error in a module with `declarations` after [`SIZED`], with the line of its first label. The
/// first line of `declarations` is line 1.
fn errors(declarations: &str) -> Vec<(DiagnosticKind, usize)> {
    let prefix = format!("trusted module app;\ntrusted predicate witnessed();\n{SIZED}\n");
    let source = format!("{prefix}{declarations}");
    let compilation = compilation(&source);

    compilation
        .check_diagnostics()
        .iter()
        .filter(|diagnostic| diagnostic.severity() == SeverityKind::Error)
        .map(|diagnostic| {
            let span = diagnostic.primary_span().expect("an error points at the source");
            let start = usize::try_from(compilation.text_span(span).start().bytes()).expect("a source offset fits");

            (diagnostic.kind(), source[prefix.len()..start].matches('\n').count() + 1)
        })
        .collect()
}

#[test]
fn an_implementation_is_rejected_when_the_type_does_not_prove_what_the_trait_requires() {
    let source = format!(
        "module app; {SIZED}
        struct Good requires(self.count > 0) {{ count: usize; }}
        impl GoodSized = Good(Sized) {{
            const func size() -> usize ensures(result == self.count) executes(pure, total) {{ return self.count; }}
        }}
        struct Bad {{ count: usize; }}
        impl BadSized = Bad(Sized) {{
            const func size() -> usize ensures(result == self.count) executes(pure, total) {{ return self.count; }}
        }}"
    );

    let application = compilation(&source);
    let errors = application.check_diagnostics().iter().collect::<Vec<_>>();

    let [error] = errors.as_slice() else {
        panic!("only one implementation is wrong: {errors:?}");
    };

    let span = error.primary_span().expect("an error points at the source");
    let start = usize::try_from(application.text_span(span).start().bytes()).expect("a source offset fits");

    assert_eq!(error.kind(), DiagnosticKind::CheckingRequirementNotProven);
    assert!(source[start..].starts_with("impl BadSized"), "{}", &source[start..]);

    let hint = error
        .notes()
        .iter()
        .any(|note| note.kind() == DiagnosticNoteKind::RequireConditionOfSubjectType);

    assert!(hint, "{error:?}");
}

#[test]
fn a_generic_implementation_proves_the_requirement_from_its_own_constraints() {
    let filled = "trait Filled<const M: usize> requires(self.length() >= M) {
            const func length() -> usize executes(pure, total);
        }
        struct Table<const N: usize> { values: [u32; N]; }";

    let implementation = |constraint: &str| {
        format!(
            "{filled}
        impl TableFilled = Table<N>(Filled<2>) {constraint} {{
            const func length() -> usize ensures(result == N) executes(pure, total) {{ return N; }}
        }}"
        )
    };

    assert_eq!(errors(&implementation("with(N > 1)")), []);

    assert_eq!(errors(&implementation("")), [(DiagnosticKind::CheckingRequirementNotProven, 5)]);
}

#[test]
fn a_trusted_requirement_of_a_trait_needs_trusted_evidence_from_the_type() {
    let declarations = "trusted predicate live(value: usize);
        trait Handle requires(trusted live(value = self.address())) {
            const func address() -> usize executes(pure, total);
        }
        struct Open requires(trusted live(value = self.at)) { at: usize; }
        struct Closed { at: usize; }
        impl OpenHandle = Open(Handle) {
            const func address() -> usize ensures(result == self.at) executes(pure, total) { return self.at; }
        }
        impl ClosedHandle = Closed(Handle) {
            const func address() -> usize ensures(result == self.at) executes(pure, total) { return self.at; }
        }
        func use_live(pos value: usize) requires(trusted live(value = value)) {}
        func generic<T>(pos value: &T) with(T: Handle) { trusted use_live(value.address()); }
        func viewed(pos value: &view Handle) { trusted use_live(value.address()); }
        func unrelated<T>(pos value: &T, pos other: usize) with(T: Handle) { trusted use_live(other); }";

    assert_eq!(
        errors(declarations),
        [
            (DiagnosticKind::CheckingTrustedObligationNotProven, 10),
            (DiagnosticKind::CheckingTrustedObligationNotProven, 16),
        ]
    );
}

#[test]
fn generic_code_relies_on_what_each_of_its_traits_requires() {
    let declarations = "trait Wide<const N: usize> requires(self.width() > N) {
            const func width() -> usize executes(pure, total);
        }
        struct Pair<T> { value: T; }
        func touch<T>(pos value: &mut T) with(T: Sized) {}
        func both<T>(pos value: &T) with(T: Sized, T: Wide<4>) { need(value.size()); need(value.width() - 4); }
        func part<T>(pos pair: &Pair<T>) with(T: Sized) { need(pair.value.size()); }
        func changed<T>(pos value: &mut T) with(T: Sized) { touch(value); need(value.size()); }
        func less<T>(pos value: &T) with(T: Wide<3>) { need(value.width() - 4); }";

    assert_eq!(errors(declarations), [(DiagnosticKind::CheckingRequirementNotProven, 9)]);
}

#[test]
fn code_that_uses_a_trait_view_relies_on_the_requirements_of_the_trait() {
    let declarations = "func viewed(pos value: &view Sized) { need(value.size()); }
        func changed(pos value: &mut view Sized) { need(value.size()); }";

    assert_eq!(errors(declarations), []);
}

#[test]
fn a_default_body_relies_on_the_requirements_unless_they_run_it() {
    let declarations = "trait Plain requires(self.length() > 0) {
            const func length() -> usize executes(pure, total);
            func use_length() { need(self.length()); }
        }
        trait Circular requires(self.length() > 0) {
            const func length() -> usize executes(pure, total) { return self.other(); }
            const func other() -> usize executes(pure, total) { need(self.length()); return 1; }
        }";

    let errors = errors(declarations);

    assert!(
        errors.contains(&(DiagnosticKind::CheckingRequirementNotProven, 7)),
        "{errors:?}"
    );

    assert!(errors.iter().all(|(_, line)| *line > 4), "{errors:?}");
}

#[test]
fn a_function_that_a_requirement_calls_cannot_run_code_that_relies_on_it() {
    let implementation = |helper: &str, call: &str| {
        format!(
            "trait Tall requires(self.height() > 0) {{
                const func height() -> usize executes(pure, total);
                const func twice() -> usize ensures(result == 2) executes(pure, total) {{ need(self.height()); return 2; }}
            }}
            {helper}
            struct Loop {{}}
            impl LoopTall = Loop(Tall) {{
                const func height() -> usize ensures(result == 2) executes(pure, total) {{ return {call}; }}
            }}"
        )
    };

    let through_generic = "const func helper<T>(pos value: &T) -> usize
            with(T: Tall) ensures(result == 2) executes(pure, total) { need(value.height()); return 2; }";

    let through_view = "const func helper(pos value: &view Tall) -> usize
            ensures(result == 2) executes(pure, total) { need(value.height()); return 2; }";

    for (helper, call) in [
        ("", "self.twice()"),
        (through_generic, "helper(&self)"),
        (through_view, "helper(&self)"),
    ] {
        let errors = errors(&implementation(helper, call));

        assert!(
            matches!(errors.as_slice(), [(DiagnosticKind::CheckingExecutionGuaranteeNotProven, _)]),
            "{call}: {errors:?}"
        );
    }
}
