use super::support::fixtures::source_errors;
use super::support::selection::selection_rejections;
use crate::test_support::{compilation, source_callable_body_key};
use bray_bound_tree::{ConstructionTarget, SelectedOperation, SemanticSelection};
use bray_diagnostics::{DiagnosticConstructionInputRejection, DiagnosticKind, DiagnosticSelectionRejectionReason};
use bray_messages::DiagnosticRenderer;
use bray_testing::assert_goal_state_diagnostic_kind;

#[test]
fn construction_selections_retain_struct_and_union_targets() {
    let compilation = compilation(concat!(
        "module app;\n",
        "struct Point\n",
        "{\n",
        "    x: i32;\n",
        "}\n",
        "union Maybe\n",
        "{\n",
        "    Some(value: i32);\n",
        "    None;\n",
        "}\n",
        "func main()\n",
        "{\n",
        "    let point = Point { x = 1 };\n",
        "    let present: Maybe = Some(value = 1);\n",
        "}\n",
    ));

    let key = source_callable_body_key(&compilation);

    let selections = match compilation.semantic_selections(key) {
        Ok(selections) => selections,
        Err(error) => panic!("construction selections must publish: {error:?}"),
    };

    let targets = selections.value().entries().iter().filter_map(|entry| {
        let SemanticSelection::Operation(SelectedOperation::Construction(construction)) = entry.selection() else {
            return None;
        };

        Some(construction.target())
    });

    assert_eq!(
        targets.filter(|target| matches!(target, ConstructionTarget::Struct(_))).count(),
        1
    );

    assert_eq!(
        selections
            .value()
            .entries()
            .iter()
            .filter(|entry| {
                matches!(
                    entry.selection(),
                    SemanticSelection::Operation(SelectedOperation::Construction(
                        construction
                    )) if matches!(
                        construction.target(),
                        ConstructionTarget::UnionVariant(_)
                    )
                )
            })
            .count(),
        1
    );

    assert!(selections.diagnostics().is_empty(), "{:?}", selections.diagnostics());
}

#[test]
fn invalid_source_construction_reports_incompatible_candidate() {
    let compilation = compilation(concat!(
        "module app;\n",
        "struct Point\n",
        "{\n",
        "    x: i32;\n",
        "}\n",
        "func main()\n",
        "{\n",
        "    let point = Point { y = 1 };\n",
        "}\n",
    ));

    let key = source_callable_body_key(&compilation);

    let selections = match compilation.semantic_selections(key) {
        Ok(selections) => selections,
        Err(error) => panic!("invalid construction selections must recover: {error:?}"),
    };

    assert_eq!(
        selections
            .diagnostics()
            .by_kind(DiagnosticKind::CheckingIncompatibleCandidate)
            .count(),
        1,
        "{:?}",
        selections.diagnostics()
    );

    assert_goal_state_diagnostic_kind(selections.diagnostics(), DiagnosticKind::CheckingIncompatibleCandidate);

    let diagnostic = selections
        .diagnostics()
        .by_kind(DiagnosticKind::CheckingIncompatibleCandidate)
        .next()
        .unwrap_or_else(|| panic!("incompatible construction diagnostic must exist"));

    let rejections = selection_rejections(diagnostic);

    assert_eq!(rejections.rejections().len(), 1);
    assert_eq!(rejections.omitted_count(), 0);

    assert!(matches!(
        rejections.rejections()[0].reason(),
        DiagnosticSelectionRejectionReason::ConstructionInput(
            DiagnosticConstructionInputRejection::UnknownName { provided, accepted }
        ) if provided == "y" && accepted.as_ref() == [bray_testing::diagnostic_name("x")]
    ));
}

#[test]
fn operation_selection_reports_invalid_conversions() {
    let compilation = compilation(
        r#"module app;

struct Value
{
}

func convert(pos value: Value) -> i32
{
    return value as i32;
}
"#,
    );

    let key = source_callable_body_key(&compilation);

    let semantics = compilation
        .expression_types(key)
        .unwrap_or_else(|error| panic!("invalid conversion must remain checkable: {error:?}"));

    assert!(semantics.diagnostics().has_errors());
}

#[test]
fn narrowing_integer_conversions_reach_the_user_as_conversion_diagnostics() {
    let compilation = compilation(concat!(
        "module app;\n",
        "func narrow(pos value: u64) -> u8\n",
        "{\n",
        "    return value as u8;\n",
        "}\n",
    ));

    let diagnostic = compilation
        .check_diagnostics()
        .iter()
        .find(|diagnostic| diagnostic.kind() == DiagnosticKind::CheckingNoApplicableCandidate)
        .unwrap_or_else(|| panic!("narrowing conversion diagnostic must be published"));

    assert_eq!(
        DiagnosticRenderer::english().render(diagnostic).message(),
        "no applicable conversion candidate"
    );

    assert!(diagnostic.primary_span().is_some());
}

#[test]
fn box_construction_selection_retains_the_storage_implementation() {
    let compilation = compilation(concat!(
        "module app;\n",
        "func main()\n",
        "{\n",
        "    let stored: box i32 = box(1);\n",
        "}\n",
    ));

    let key = source_callable_body_key(&compilation);

    let selections = match compilation.semantic_selections(key) {
        Ok(selections) => selections,
        Err(error) => panic!("box construction selection must publish: {error:?}"),
    };

    assert!(selections.value().entries().iter().any(|entry| {
        matches!(
            entry.selection(),
            SemanticSelection::Operation(SelectedOperation::Construction(construction))
                if matches!(construction.target(), ConstructionTarget::TypeForm { .. })
        )
    }));

    assert!(selections.diagnostics().is_empty(), "{:?}", selections.diagnostics());
}

#[test]
fn construction_inputs_retain_identity_and_one_nullable_insertion() {
    let application = compilation(
        r#"
        module app;

        struct Holder { value: i32?; }
        struct Nested { value: (i32?)?; }
        union Choice { Some(value: i32?); None; }

        func main(pos value: i32, pos optional: i32?)
        {
            let direct = Holder { value = value };
            let identity = Holder { value = optional };
            let nested = Nested { value = optional };
            let variant: Choice = Some(value = value);
        }
        "#,
    );

    assert!(
        !application.check_diagnostics().has_errors(),
        "{:?}",
        application.check_diagnostics()
    );

    let selections = application
        .semantic_selections(source_callable_body_key(&application))
        .expect("fixture callable must have semantic selections");

    let conversions = selections
        .value()
        .entries()
        .iter()
        .filter_map(|entry| {
            let SemanticSelection::Operation(SelectedOperation::Construction(construction)) = entry.selection() else {
                return None;
            };

            Some(construction.inputs().iter().filter_map(|input| match input {
                bray_bound_tree::SelectedConstructionInput::Explicit { conversion, .. } => Some(conversion.target()),
                _ => None,
            }))
        })
        .flatten()
        .collect::<Vec<_>>();

    assert_eq!(
        conversions,
        vec![
            &bray_bound_tree::ConversionTarget::NullablePresent,
            &bray_bound_tree::ConversionTarget::Identity,
            &bray_bound_tree::ConversionTarget::NullablePresent,
            &bray_bound_tree::ConversionTarget::NullablePresent,
        ]
    );
}

#[test]
fn construction_inputs_reject_nullable_extraction_and_scalar_coercion() {
    for (source, target) in [("i32?", "i32"), ("u32", "i32?"), ("i32", "i64")] {
        let source = format!(
            r#"
            module app;
            struct Holder {{ value: {target}; }}
            func main(pos value: {source}) {{ let holder = Holder {{ value = value }}; }}
        "#
        );

        let application = compilation(&source);

        assert_goal_state_diagnostic_kind(
            application.check_diagnostics(),
            DiagnosticKind::CheckingIncompatibleExpressionType,
        );
    }
}

#[test]
fn construction_inputs_adapt_array_literals_to_their_field_types() {
    let application = compilation(
        r#"
        module app;

        struct Holder { indices: [usize; 2]; nested: [[u8; 2]; 1]; }

        func main()
        {
            let holder = Holder { indices = [0, 1], nested = [[2, 3]] };
        }
        "#,
    );

    assert!(
        !application.check_diagnostics().has_errors(),
        "{:?}",
        application.check_diagnostics()
    );

    let selections = application
        .semantic_selections(source_callable_body_key(&application))
        .expect("fixture callable must have semantic selections");

    // The literals take the field types, so the final selection needs no conversion.
    assert!(selections.value().entries().iter().any(|entry| {
        matches!(entry.selection(), SemanticSelection::Operation(SelectedOperation::Construction(construction))
            if construction.inputs().iter().all(|input| matches!(input,
                bray_bound_tree::SelectedConstructionInput::Explicit { conversion, .. }
                    if conversion.target() == &bray_bound_tree::ConversionTarget::Identity)))
    }));
}

#[test]
fn construction_inputs_take_the_type_that_the_field_expects() {
    let declarations = r#"
        module app;

        struct Entry { range: (u8, u32); }
        struct Holder { value: i8; limit: u64?; entry: (Entry, string); bounds: (u8, u32)?; }
        union Shape { Size(pos value: u8, limit: (u8, i64)); }

        func values(pos condition: bool)
        {
            let first = Holder
            {
                value = 1 + 2,
                limit = 3 * 4,
                entry = ({ range = (1, 100000) }, "first"),
                bounds = (1, 100000),
            };

            let second: Holder =
            {
                value = if condition { yield -4; } else { yield 5; },
                limit = none,
                entry = ({ range = (2, 200000) }, "second"),
                bounds = none,
            };

            let shape: Shape = Size(1 + 2, limit = (3, -4));
        }
    "#;

    assert_eq!(source_errors(declarations), []);

    let errors = source_errors(
        r#"
        module app;

        struct Holder { value: i8; pair: (u8, u32); }

        func main()
        {
            let holder = Holder { value = "text", pair = (1, true) };
        }
        "#,
    );

    let mismatch = DiagnosticKind::CheckingIncompatibleExpressionType;

    assert_eq!(
        errors,
        [
            (mismatch, "\"text\"".to_owned()),
            (mismatch, "true".to_owned())
        ]
    );
}

#[test]
fn construction_inputs_reject_typed_arrays_and_mismatched_array_literals() {
    for value in ["values", "[0, 1, 2]", "[0.5, 1.5]"] {
        let source = format!(
            r#"
            module app;
            struct Holder {{ indices: [usize; 2]; }}
            func main() {{ let values: [i32; 2] = [0, 1]; let holder = Holder {{ indices = {value} }}; }}
        "#
        );

        let application = compilation(&source);

        assert_goal_state_diagnostic_kind(
            application.check_diagnostics(),
            DiagnosticKind::CheckingIncompatibleExpressionType,
        );
    }
}

#[test]
fn a_nullable_result_takes_the_value_of_a_construction() {
    let compilation = compilation(
        r#"
module app;

struct Token { id: u8; }
struct Box<T> { value: T; }

func token() -> Token? { return Token { id = 1 }; }
func boxed() -> Box<u8>? { return Box { value = 1 }; }
func plain() -> Box<u8> { return Box { value = 1 }; }
"#,
    );

    assert!(
        compilation.check_diagnostics().is_empty(),
        "{:#?}",
        compilation.check_diagnostics()
    );
}

#[test]
fn empty_braces_construct_the_expected_struct() {
    let source = r#"
        module app;

        struct Marker {}
        struct Reference { marker: Marker; }
        struct Optional { marker: Marker?; }
        union Slot { Closed(pos reference: Reference); }

        const MADE: Marker = {};

        func unchanged<T>(pos value: T) -> T { return value; }
        func defaulted(marker: Marker = {}) {}
        func defaults(marker: Marker = Marker {}, reference: Reference = { marker = {} }) {}

        func returned() -> Marker { return {}; }
        func present() -> Marker? { return {}; }
        func nested() -> Reference { return { marker = {} }; }
        func optional() -> Optional { return { marker = {} }; }
        func payload() -> Slot { return Slot.Closed({ marker = {} }); }
        func argument() -> Marker { return unchanged<Marker>({}); }
        const func constant() -> Reference { return { marker = {} }; }

        func chosen(pos flag: bool) -> Marker
        {
            return if flag { yield {}; } else { yield {}; };
        }

        func block() -> unit
        {
            {};
            let nothing = {};

            return unchanged<unit>(nothing);
        }
    "#;

    let compilation = compilation(source);

    assert!(
        !compilation.check_diagnostics().has_errors(),
        "{:#?}",
        compilation.check_diagnostics()
    );

    for function in [
        "returned", "present", "nested", "optional", "payload", "argument", "constant", "chosen", "block",
    ] {
        let lowered = crate::test_support::source_function_lowering(&compilation, function);

        assert!(lowered.value().is_some(), "{function}: {:#?}", lowered.diagnostics());
    }
}

#[test]
fn a_construction_makes_only_the_type_that_it_names() {
    const INCOMPATIBLE: DiagnosticKind = DiagnosticKind::CheckingIncompatibleExpressionType;
    const NOT_CONSTRUCTIBLE: DiagnosticKind = DiagnosticKind::CheckingTypeNotConstructible;
    const NOT_INFERRED: DiagnosticKind = DiagnosticKind::CheckingCannotInferExpressionType;

    for (function, expected) in [
        ("func make() -> Marker { return Marker {}; }", None),
        ("func make() -> Holder<u8> { return Holder { value = 1 }; }", None),
        ("func make() -> Holder<u8>? { return Holder { value = 1 }; }", None),
        ("func make() -> Holder<u8> { return Holder<u8> { value = 1 }; }", None),
        (
            "func make() -> u32 { let holder = Holder<u32> { value = 1 }; return holder.value; }",
            None,
        ),
        ("func make() -> Other { return Marker {}; }", Some(INCOMPATIBLE)),
        ("func make() -> u32 { return Marker {}; }", Some(INCOMPATIBLE)),
        (
            "func make() -> Holder<u8> { return Holder<u32> { value = 1 }; }",
            Some(INCOMPATIBLE),
        ),
        ("func make() -> u32 { return {}; }", Some(NOT_CONSTRUCTIBLE)),
        ("func make() -> u32 { return u32 {}; }", Some(NOT_CONSTRUCTIBLE)),
        ("func make() -> never { return never {}; }", Some(NOT_CONSTRUCTIBLE)),
        ("func make() -> Choice { return {}; }", Some(NOT_CONSTRUCTIBLE)),
        ("func make<T>() -> T { return {}; }", Some(NOT_CONSTRUCTIBLE)),
        ("func make() { let value: u32 = { number = 1 }; }", Some(NOT_CONSTRUCTIBLE)),
        ("func make() { let value = { number = 1 }; }", Some(NOT_INFERRED)),
        (
            "func make<T>(pos value: T) -> T { return T { value = value }; }",
            Some(NOT_INFERRED),
        ),
    ] {
        let source = format!(
            "module app; struct Marker {{}} struct Other {{}} struct Holder<T> {{ value: T; }} union Choice {{ One; }} \
             {function}"
        );

        let compilation = compilation(&source);

        bray_testing::assert_goal_state_diagnostic_outcome(compilation.check_diagnostics(), expected, &source);
    }
}

#[test]
fn a_method_is_called_directly_on_a_union_variant() {
    let errors = source_errors(concat!(
        "module app;\n",
        "@copy\n",
        "union Switch\n",
        "{\n",
        "    On;\n",
        "    Off;\n",
        "    func is_on() -> bool\n",
        "    {\n",
        "        return self matches Switch.On;\n",
        "    }\n",
        "}\n",
        "func main() -> bool\n",
        "{\n",
        "    return Switch.On.is_on();\n",
        "}\n",
    ));

    assert_eq!(errors, []);
}
