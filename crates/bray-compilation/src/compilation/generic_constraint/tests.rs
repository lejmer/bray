use std::sync::Arc;

use bray_diagnostics::DiagnosticKind;
use bray_symbols::{GenericConstraintObligationKey, GenericOwnerId};

use crate::test_support::{compilation, diagnostic_kinds};

/// A call to a callable whose constraint is the satisfied literal `true`.
const TRUE_CONSTRAINED_CALL: &str = r#"
module app;

func constrained()
    with(true) {}

func main()
{
    constrained();
}
"#;

#[test]
fn concrete_generic_constraints_participate_in_callable_selection() {
    let accepted = compilation(TRUE_CONSTRAINED_CALL);

    assert!(
        accepted.check_diagnostics().is_empty(),
        "{:?}",
        accepted.check_diagnostics()
    );

    let rejected = compilation(r#"
        module app;

        func constrained()
            with(false) {}

        func main()
        {
            constrained();
        }
    "#);

    assert!(
        diagnostic_kinds(rejected.check_diagnostics())
            .contains(&DiagnosticKind::CheckingNoApplicableCandidate)
    );
}

#[test]
fn copyable_constraints_apply_inside_generic_bodies_and_at_instantiation() {
    let compilation = compilation(r#"
        module app;

        func duplicate<T>(pos value: T) -> T
            with(T: Copyable)
        {
            let first: T = value;
            let second: T = value;

            return second;
        }

        func main()
        {
            let result: i32 = duplicate<i32>(1);
        }
    "#);

    assert!(
        compilation.check_diagnostics().is_empty(),
        "{:#?}",
        compilation.check_diagnostics()
    );
}

#[test]
fn copyable_constraints_reject_non_copyable_instantiations() {
    let compilation = compilation(r#"
        module app;

        struct Resource
        {
            value: i32;
        }

        func duplicate<T>(pos value: T) -> T
            with(T: Copyable)
        {
            return value;
        }

        func main()
        {
            let resource: Resource = Resource
            {
                value = 1
            };

            let duplicate: Resource = duplicate<Resource>(resource);
        }
    "#);

    assert!(
        diagnostic_kinds(compilation.check_diagnostics())
            .contains(&DiagnosticKind::CheckingNoApplicableCandidate)
    );
}

#[test]
fn trait_satisfaction_constraints_select_exact_implementations() {
    let accepted = compilation(r#"
        module app;

        trait Marker
        {
        }

        struct Resource
        {
            value: i32;
        }

        impl Resource(Marker)
        {
        }

        func accept<T>(pos value: T) -> T
            with(T: Marker)
        {
            return value;
        }

        func main()
        {
            let resource: Resource = Resource
            {
                value = 1
            };

            let accepted: Resource = accept<Resource>(resource);
        }
    "#);

    assert!(
        accepted.check_diagnostics().is_empty(),
        "{:#?}",
        accepted.check_diagnostics()
    );

    let rejected = compilation(r#"
        module app;

        trait Marker
        {
        }

        func accept<T>(pos value: T) -> T
            with(T: Marker)
        {
            return value;
        }

        func main()
        {
            let rejected: i32 = accept<i32>(1);
        }
    "#);

    assert!(
        diagnostic_kinds(rejected.check_diagnostics())
            .contains(&DiagnosticKind::CheckingNoApplicableCandidate)
    );
}

#[test]
fn generic_constraint_results_are_cached_by_exact_substitution() {
    let compilation = compilation(TRUE_CONSTRAINED_CALL);

    let graph = compilation
        .symbol_graph()
        .unwrap_or_else(|error| panic!("symbol graph must be available: {error:?}"));

    let function = graph
        .functions()
        .iter()
        .find(|function| {
            graph
                .member_name(function.id().into())
                .is_some_and(|name| name.as_str() == "constrained")
        })
        .unwrap_or_else(|| panic!("constrained function must be declared"));

    let symbol = function.id().into();

    let owner = GenericOwnerId::try_new(symbol)
        .unwrap_or_else(|| panic!("function must be a generic owner"));

    let values = compilation
        .semantic_value_store()
        .unwrap_or_else(|error| panic!("semantic values must be available: {error:?}"));

    let substitution = super::super::substitution::empty_substitution(values, symbol)
        .unwrap_or_else(|error| panic!("empty substitution must be available: {error:?}"));

    let obligation = GenericConstraintObligationKey::new(owner, substitution);

    let first = compilation
        .generic_constraint_satisfaction(obligation)
        .unwrap_or_else(|error| panic!("constraint result must be available: {error:?}"));

    let second = compilation
        .generic_constraint_satisfaction(obligation)
        .unwrap_or_else(|error| panic!("constraint result must be reusable: {error:?}"));

    assert!(Arc::ptr_eq(&first, &second));
}

#[test]
fn members_of_generic_types_come_from_their_constraints() {
    use DiagnosticKind::{BindingUnresolvedName, CheckingIncompatibleExpressionType};

    for (ty, member, expected) in [
        ("u32", "T.MAX", None),
        ("bool", "T.MAX", Some(CheckingIncompatibleExpressionType)),
        ("bool", "2 == T.MAX", None),
        ("u32", "T.missing", Some(BindingUnresolvedName)),
        ("u32", "value.missing", Some(BindingUnresolvedName)),
        ("u32", "value.MAX", Some(BindingUnresolvedName)),
    ] {
        let compilation = compilation(&format!(
            r#"
                module app;

                trait Limit
                {{
                    const MAX: u32;
                }}

                func read<T>(pos value: &T) -> {ty}
                    with(T: Limit)
                {{
                    return {member};
                }}
            "#
        ));

        assert_eq!(
            diagnostic_kinds(compilation.check_diagnostics()),
            Vec::from_iter(expected),
            "{ty} {member}"
        );
    }
}

#[test]
fn generic_parameters_without_a_name_only_report_syntax_errors() {
    let compilation = compilation(
        r#"
            module app;

            func read<T: Limit>(pos value: T) -> T
            {
                return value;
            }
        "#,
    );

    assert!(
        diagnostic_kinds(compilation.check_diagnostics())
            .iter()
            .all(|kind| *kind == DiagnosticKind::SyntaxExpectedToken),
        "{:#?}",
        compilation.check_diagnostics()
    );

    assert!(!compilation.check_diagnostics().is_empty());
}
