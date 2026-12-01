use crate::test_support::{
    assert_expression_representation, compilation, only_call_selection, source_callable_body_key,
};
use bray_bound_tree::{SelectedArgument, SemanticSelection};
use bray_compiler_known::RepresentationRole;
use bray_diagnostics::DiagnosticKind;
use bray_symbols::ConstantValueKind;

#[test]
fn trait_default_bodies_apply_associated_type_equalities_in_either_query_order() {
    for equality in [
        "Self(Cursor).Element == Element",
        "Self(Operations).Element == Self(Cursor).Element",
        "",
    ] {
        for header_first in [false, true] {
            let constraints = if equality.is_empty() {
                "Self: Cursor".to_owned()
            } else {
                format!("Self: Cursor, {equality}")
            };

            let source = r#"
                module app;

                trait Cursor
                {
                    type Element;
                    mut func next() -> Element?;
                }

                trait Operations
                {
                    type Element;

                    consume mut func first() -> Element?
                        with ($CONSTRAINTS)
                    {
                        let item: Element? = self(Cursor).next();
                        return item;
                    }
                }
            "#
            .replace("$CONSTRAINTS", &constraints);

            let compilation = compilation(&source);

            assert!(
                compilation.syntax_tree_result().diagnostics().is_empty(),
                "{source}\n{:#?}",
                compilation.syntax_tree_result().diagnostics()
            );

            let key =
                crate::test_support::source_trait_callable_member_body_key(&compilation, "first");

            if header_first {
                let symbols = compilation
                    .symbol_graph()
                    .expect("fixture compilation must build its symbol graph");

                let owner = symbols
                    .symbol_for_key(key.declared_owner())
                    .expect("fixture `symbol_for_key` call must succeed");

                let cancellation = crate::fact::CancellationToken::new();

                let binding = compilation
                    .binding_context(&cancellation)
                    .expect("fixture compilation must provide a binding context");

                let constraints = bray_binder::SymbolQueryProvider::resolve_symbol_query(
                    &binding,
                    bray_symbols::SymbolQueryRequest::<bray_symbols::GenericTypeConstraintsQuery>::new(
                        bray_symbols::GenericOwnerId::try_new(owner).expect("fixture generic owner id must be valid"),
                    ),
                ).expect("fixture symbol query must resolve");

                assert!(constraints.diagnostics().is_empty());
            }

            let types = compilation
                .expression_types(key.clone())
                .expect("fixture callable must complete expression typing");

            if equality.is_empty() {
                bray_testing::assert_goal_state_diagnostic_kind(
                    types.diagnostics(),
                    DiagnosticKind::CheckingIncompatibleExpressionType,
                );
            } else {
                assert!(
                    types.diagnostics().is_empty(),
                    "{source}\nheader first: {header_first}\n{:#?}",
                    types.diagnostics()
                );

                assert!(
                    compilation.check_diagnostics().is_empty(),
                    "{:#?}",
                    compilation.check_diagnostics()
                );

                assert!(
                    compilation
                        .lowered_unit(key)
                        .expect("fixture callable must lower successfully")
                        .value()
                        .is_some()
                );
            }
        }
    }
}

#[test]
fn literal_values_are_adapted_once_to_final_types_and_selected_target() {
    let compilation = compilation(concat!(
        "module app;\n",
        "func main()\n",
        "{\n",
        "    let fixed: i8 = 42;\n",
        "    let target_sized: usize = 42;\n",
        "}\n",
    ));

    let key = source_callable_body_key(&compilation);

    assert_eq!(
        compilation.state.expression_semantics.is_published(&key),
        Ok(false)
    );

    let values = match compilation.literal_values(key.clone()) {
        Ok(values) => values,
        Err(error) => panic!("literal values must publish: {error:?}"),
    };

    assert_eq!(
        compilation.state.expression_semantics.is_published(&key),
        Ok(true)
    );

    assert_eq!(values.value().entries().len(), 2);

    assert_eq!(
        values.value().target_integer_width_bits(),
        compilation.selected_target().target().integer_width_bits()
    );

    let semantic_values = match compilation.semantic_value_store() {
        Ok(values) => values,
        Err(error) => panic!("semantic values must publish: {error:?}"),
    };

    for entry in values.value().entries() {
        let value = semantic_values.constant_value_data(entry.value());

        assert!(matches!(value.kind(), ConstantValueKind::Integer(_)));
    }

    assert!(values.diagnostics().is_empty());
}

#[test]
fn expression_typing_and_call_selection_converge_into_cached_results() {
    let compilation = compilation(concat!(
        "module app;\n",
        "func main()\n",
        "{\n",
        "    let result = identity(1);\n",
        "}\n",
        "func identity(pos value: i64) -> i64\n",
        "{\n",
        "    return value;\n",
        "}\n",
    ));

    let key = source_callable_body_key(&compilation);

    assert_eq!(
        compilation.state.expression_semantics.is_published(&key),
        Ok(false)
    );

    assert_eq!(
        compilation.state.expression_semantics.is_published(&key),
        Ok(false)
    );

    assert_eq!(
        compilation.state.expression_semantics.is_published(&key),
        Ok(false)
    );

    let types = match compilation.expression_types(key.clone()) {
        Ok(types) => types,
        Err(error) => panic!("expression types must publish: {error:?}"),
    };

    let selections = match compilation.semantic_selections(key.clone()) {
        Ok(selections) => selections,
        Err(error) => panic!("semantic selections must publish: {error:?}"),
    };

    assert!(
        types.diagnostics().is_empty(),
        "expression typing must be diagnostic-free: {:?}",
        types.diagnostics()
    );

    assert!(
        selections.diagnostics().is_empty(),
        "semantic selection must be diagnostic-free: {:?}",
        selections.diagnostics()
    );

    let selection = only_call_selection(selections.value());

    let SemanticSelection::Call(call) = selection.selection() else {
        panic!("direct call must publish a callable selection");
    };

    let [
        SelectedArgument::Explicit {
            expression: argument,
            ..
        },
    ] = call.arguments()
    else {
        panic!("direct call must retain one explicit argument");
    };

    let Some(call_type) = types.value().expression(selection.expression()) else {
        panic!("selected call must have a final type");
    };

    let Some(argument_type) = types.value().expression(*argument) else {
        panic!("selected argument must have a final type");
    };

    assert!(!call_type.is_recovered());
    assert_eq!(argument_type, call_type);

    assert_expression_representation(
        &compilation,
        types.value(),
        selection.expression(),
        RepresentationRole::ScalarI64,
    );

    assert_eq!(
        compilation.state.expression_semantics.is_published(&key),
        Ok(true)
    );

    let repeated_types = match compilation.expression_types(key.clone()) {
        Ok(types) => types,
        Err(error) => panic!("repeated expression types must publish: {error:?}"),
    };

    let repeated_selections = match compilation.semantic_selections(key) {
        Ok(selections) => selections,
        Err(error) => panic!("repeated semantic selections must publish: {error:?}"),
    };

    let literals = compilation
        .literal_values(source_callable_body_key(&compilation))
        .unwrap_or_else(|error| panic!("literal values must publish: {error:?}"));

    assert_eq!(types.snapshot_address(), repeated_types.snapshot_address());

    assert_eq!(
        selections.snapshot_address(),
        repeated_selections.snapshot_address()
    );

    assert_eq!(types.snapshot_address(), selections.snapshot_address());
    assert_eq!(types.snapshot_address(), literals.snapshot_address());
}
