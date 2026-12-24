use bray_diagnostics::{DiagnosticKind, SeverityKind};
use bray_messages::DiagnosticRenderer;

use super::fixtures::{compilation, execution_consumer};

const API: &str = r#"
    module api;

    trait Labels { func label() -> i32; }
    trait Converts<T> { func convert() -> T; }
    trait Limited<const LIMIT: i32> { func limit() -> i32; }
    trait Pairs<A, B> { func first() -> A?; }
    trait Fails { func failing() -> Result<i32, i32>; }

    struct Widget {}
    struct Plain {}
    struct Wrapper<T> { value: T; }

    impl WidgetLabels = Widget(Labels) { func label() -> i32 { return 1; } }
    impl WidgetLimited = Widget(Limited<N>) { func limit() -> i32 { return N; } }
    impl WidgetPairs = Widget(Pairs<Z, A>) { func first() -> Z? { return none; } }
    impl WidgetFails = Widget(Fails) { func failing() -> Result<i32, i32> { return Ok(1); } }
    impl WidgetConvertsToNumber = Widget(Converts<i32>) { func convert() -> i32 { return 1; } }
    impl WidgetConvertsToTruth = Widget(Converts<bool>) { func convert() -> bool { return true; } }

    overload Widget(Converts) = { WidgetConvertsToNumber, WidgetConvertsToTruth, }

    impl WrapperLabels = Wrapper<T>(Labels) with(T: Labels) { func label() -> i32 { return 1; } }

    func widget() -> Widget { return {}; }
    func plain() -> Plain { return {}; }
"#;

/// Checks the body of a function that uses the module [`API`] of another package, and returns its errors.
fn errors(usings: &str, body: &str) -> Vec<(DiagnosticKind, String)> {
    let provider = compilation(API);

    assert!(!provider.check_diagnostics().has_errors(), "{:?}", provider.check_diagnostics());

    let source = format!(
        "module app;
        using example.package.api;
        {usings}
        func f() -> Result<i32, i32> {{ {body} return Ok(1); }}"
    );

    execution_consumer(&provider, &source)
        .check_diagnostics()
        .iter()
        .filter(|diagnostic| diagnostic.severity() == SeverityKind::Error)
        .map(|diagnostic| {
            let message = DiagnosticRenderer::english().render(diagnostic).message().to_owned();

            (diagnostic.kind(), message)
        })
        .collect()
}

#[test]
fn a_use_of_an_implementation_that_is_not_imported_names_it() {
    let uses = [
        (
            "_ = example.package.api.widget()(example.package.api.Labels).label();",
            "WidgetLabels",
        ),
        ("_ = example.package.api.widget().label();", "WidgetLabels"),
        (
            "let widget = example.package.api.widget(); _ = (&widget)(example.package.api.Labels).label();",
            "WidgetLabels",
        ),
        (
            "let widget = example.package.api.widget(); let labels: &view example.package.api.Labels = &widget;",
            "WidgetLabels",
        ),
        // The error says why the `try` around the call has no type.
        (
            "_ = try example.package.api.widget()(example.package.api.Fails).failing();",
            "WidgetFails",
        ),
        // Only one of the implementations gives the trait with this argument.
        (
            "_ = example.package.api.widget()(example.package.api.Converts<bool>).convert();",
            "WidgetConvertsToTruth",
        ),
    ];

    for (body, implementation) in uses {
        let name = format!("example.package.api.{implementation}");

        assert_eq!(
            errors("", body),
            [(
                DiagnosticKind::CheckingImplementationNotImported,
                format!("the implementation '{name}' for example.package.api.Widget is not imported")
            )],
            "{body}"
        );

        assert_eq!(errors(&format!("using {name};"), body), [], "{body}");
    }
}

#[test]
fn the_constraints_of_generic_code_count_for_an_implementation_that_is_not_imported() {
    let provider = compilation(API);

    for (constraints, expected) in [
        (
            " with(T: example.package.api.Labels)",
            [
                DiagnosticKind::CheckingImplementationNotImported,
                DiagnosticKind::CheckingImplementationNotImported,
            ],
        ),
        (
            "",
            [
                DiagnosticKind::CheckingMissingViewImplementation,
                DiagnosticKind::BindingUnresolvedName,
            ],
        ),
    ] {
        let source = format!(
            "module app;
            using example.package.api;
            func f<T>(pos value: &example.package.api.Wrapper<T>){constraints} {{
                _ = value(example.package.api.Labels).label();
                _ = value.label();
            }}"
        );

        let consumer = execution_consumer(&provider, &source);

        let kinds = consumer
            .check_diagnostics()
            .iter()
            .filter(|diagnostic| diagnostic.severity() == SeverityKind::Error)
            .map(|diagnostic| diagnostic.kind())
            .collect::<Vec<_>>();

        assert_eq!(kinds, expected, "{constraints}");
    }
}

#[test]
fn an_implementation_that_an_import_does_not_help_with_is_not_named() {
    for receiver in [
        "example.package.api.plain()",
        // The implementation needs one for the value inside, which has none.
        "example.package.api.Wrapper<i32> { value = 1 }",
    ] {
        let kinds = |body: &str| errors("", body).into_iter().map(|(kind, _)| kind).collect::<Vec<_>>();

        assert_eq!(
            kinds(&format!(
                "let value = {receiver}; _ = value(example.package.api.Labels).label();"
            )),
            [DiagnosticKind::CheckingMissingViewImplementation],
            "{receiver}"
        );

        assert_eq!(
            kinds(&format!("let value = {receiver}; _ = value.label();")),
            [DiagnosticKind::BindingUnresolvedName],
            "{receiver}"
        );
    }
}

#[test]
fn an_implementation_that_is_not_imported_has_a_goal_state_diagnostic() {
    let provider = compilation(API);

    let consumer = execution_consumer(
        &provider,
        "module app; using example.package.api; func f() { _ = example.package.api.widget().label(); }",
    );

    bray_testing::assert_goal_state_diagnostic_kind(
        consumer.check_diagnostics(),
        DiagnosticKind::CheckingImplementationNotImported,
    );
}

#[test]
fn a_parameter_of_an_imported_implementation_needs_an_argument() {
    let using = "using internal example.package.api.WidgetLimited;";

    assert_eq!(
        errors(using, "_ = example.package.api.widget().limit();"),
        [(
            DiagnosticKind::CheckingUndeterminedImplementationParameter,
            "this use of 'limit' doesn't determine 'N', a parameter of the selected implementation".to_owned()
        )]
    );

    assert_eq!(
        errors(
            using,
            "_ = example.package.api.widget()(example.package.api.Limited<3>).limit();"
        ),
        []
    );

    // The parameters keep their order, whatever their names are.
    assert_eq!(
        errors(
            "using internal example.package.api.WidgetPairs;",
            "let first: bool? = example.package.api.widget()(example.package.api.Pairs<bool, i32>).first();"
        ),
        []
    );
}
