use bray_bound_tree::BoundReferenceTarget;
use bray_diagnostics::{DiagnosticBag, DiagnosticKind};
use bray_source::{SourceId, TextSize};

use super::SemanticAvailability;
use super::keyword;
use crate::fact::{CancellationToken, FactCellTestEvent, QueryPriority};
use crate::test_support::{
    FactEvaluationLog, FactTestGate, INDISTINGUISHABLE_OVERLOAD_ARMS_SOURCE, compilation, compilation_with_options,
    compilation_with_sources_and_worker_budget,
};
use crate::{CompilationOptions, CompletionCandidate, SelectedTarget, WorkerBudget};

const SOURCE: &str = r#"
    module app;

    func identity(pos value: i32) -> i32
    {
        let copy: i32 = value;

        return copy;
    }

    func main()
    {
        let answer: i32 = identity(1);
    }
    "#;

#[test]
fn missing_tooling_source_retains_the_requested_source_identity() {
    let compilation = compilation(SOURCE);
    let missing = SourceId::new(99);

    let panic = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        compilation.build_source_reference_index(missing, &CancellationToken::new(), QueryPriority::Interactive)
    }))
    .expect_err("compiler invariant must panic");

    let message = bray_testing::panic_payload_text(panic.as_ref());

    assert!(message.contains("SourceId(99)"), "{message}");
}

#[test]
fn source_unit_query_does_not_bind_units_from_other_sources() {
    let first = r#"
            module app;

            func first() {}
        "#;

    let second = r#"
            module app;

            func second() {}
        "#;

    let compilation = compilation_with_sources_and_worker_budget(&[first, second], WorkerBudget::serial());

    let units = compilation
        .bound_units_for_source(SourceId::new(0), &CancellationToken::new(), QueryPriority::Interactive)
        .unwrap_or_else(|error| panic!("source bound units must be available: {error:?}"));

    assert_eq!(units.len(), 1);

    assert!(
        units
            .iter()
            .all(|unit| { unit.value().key().source().source_id() == SourceId::new(0) })
    );

    let keys = compilation
        .declared_unit_keys()
        .unwrap_or_else(|error| panic!("unit keys must be available: {error:?}"));

    let second_source_keys = keys.iter().filter(|key| key.source().source_id() == SourceId::new(1));

    assert!(second_source_keys.into_iter().all(|key| {
        compilation
            .state
            .bound_units
            .is_published(key)
            .is_ok_and(|published| !published)
    }));
}

#[test]
fn position_queries_resolve_syntax_declarations_symbols_definitions_and_types() {
    let compilation = compilation(SOURCE);
    let cancellation = CancellationToken::new();
    let source_id = SourceId::new(0);
    let call_position = position(SOURCE, "identity(1)");

    let syntax = compilation
        .syntax_at(source_id, call_position, &cancellation, QueryPriority::Interactive)
        .unwrap_or_else(|error| panic!("syntax query must complete: {error:?}"))
        .unwrap_or_else(|| panic!("call syntax must be available"));

    let declaration = compilation
        .declaration_at(
            source_id,
            position(SOURCE, "func main"),
            &cancellation,
            QueryPriority::Interactive,
        )
        .unwrap_or_else(|error| panic!("declaration query must complete: {error:?}"));

    assert!(matches!(declaration, SemanticAvailability::Available(_)));

    let symbol = compilation
        .symbol_for_syntax(syntax, &cancellation, QueryPriority::Interactive)
        .unwrap_or_else(|error| panic!("symbol query must complete: {error:?}"));

    assert!(matches!(
        symbol,
        SemanticAvailability::Available(BoundReferenceTarget::Surface(_))
    ));

    let references = compilation
        .references_at(source_id, call_position, &cancellation, QueryPriority::Interactive)
        .unwrap_or_else(|error| panic!("reference query must complete: {error:?}"));

    assert!(matches!(
        references,
        SemanticAvailability::Available(references) if references.len() == 2
    ));

    let first_index = compilation.state.source_reference_indexes[0]
        .get()
        .map(std::ptr::from_ref)
        .unwrap_or_else(|| panic!("source reference index must be published"));

    let _ = compilation
        .references_at(source_id, call_position, &cancellation, QueryPriority::Interactive)
        .unwrap_or_else(|error| panic!("repeated reference query must complete: {error:?}"));

    let repeated_index = compilation.state.source_reference_indexes[0]
        .get()
        .map(std::ptr::from_ref)
        .unwrap_or_else(|| panic!("source reference index must remain published"));

    assert_eq!(first_index, repeated_index);

    let definition = compilation
        .definition_for_syntax(syntax, &cancellation, QueryPriority::Interactive)
        .unwrap_or_else(|error| panic!("definition query must complete: {error:?}"));

    let SemanticAvailability::Available(definition) = definition else {
        panic!("source call must resolve a source definition");
    };

    assert!(
        compilation
            .text_span(definition.span())
            .range()
            .contains(position(SOURCE, "func identity"))
    );

    let expression_type = compilation
        .expression_type_for_syntax(syntax, &cancellation, QueryPriority::Interactive)
        .unwrap_or_else(|error| panic!("type query must complete: {error:?}"));

    assert!(matches!(
        expression_type,
        SemanticAvailability::Available(result) if !result.is_recovered()
    ));

    let local_position = position_after(SOURCE, "return ");

    let local_symbol = compilation
        .symbol_at(source_id, local_position, &cancellation, QueryPriority::Interactive)
        .unwrap_or_else(|error| panic!("local symbol query must complete: {error:?}"));

    assert!(matches!(
        local_symbol,
        SemanticAvailability::Available(BoundReferenceTarget::Local(_))
    ));

    let local_definition = compilation
        .definition_at(source_id, local_position, &cancellation, QueryPriority::Interactive)
        .unwrap_or_else(|error| panic!("local definition query must complete: {error:?}"));

    let SemanticAvailability::Available(local_definition) = local_definition else {
        panic!("local reference must resolve its parameter definition");
    };

    assert!(
        compilation
            .text_span(local_definition.span())
            .range()
            .contains(position(SOURCE, "copy: i32"))
    );
}

#[test]
fn narrow_queries_do_not_bind_unrelated_bodies_or_request_package_diagnostics() {
    let compilation = compilation(SOURCE);
    let cancellation = CancellationToken::new();
    let call_position = position(SOURCE, "identity(1)");
    let evaluations = FactEvaluationLog::default();

    compilation
        .state
        .fact_runtime
        .set_test_observer(evaluations.observer())
        .unwrap_or_else(|error| panic!("runtime must accept test observation: {error:?}"));

    let symbol = compilation
        .symbol_at(SourceId::new(0), call_position, &cancellation, QueryPriority::Interactive)
        .unwrap_or_else(|error| panic!("symbol query must complete: {error:?}"));

    assert!(matches!(symbol, SemanticAvailability::Available(_)));
    assert!(compilation.state.check_diagnostics.get().is_none());

    let keys = compilation
        .declared_unit_keys()
        .unwrap_or_else(|error| panic!("unit keys must be available: {error:?}"));

    let identity_position = position(SOURCE, "return copy");

    let identity = keys
        .iter()
        .find(|key| compilation.text_span(key.source().span()).range().contains(identity_position))
        .unwrap_or_else(|| panic!("identity body key must be available"));

    let main = keys
        .iter()
        .find(|key| compilation.text_span(key.source().span()).range().contains(call_position))
        .unwrap_or_else(|| panic!("main body key must be available"));

    assert_eq!(compilation.state.bound_units.is_published(identity), Ok(false));

    assert_eq!(compilation.state.bound_units.is_published(main), Ok(true));

    assert_eq!(compilation.state.expression_semantics.is_published(main), Ok(false));

    let evaluated = evaluations.keys();

    assert!(evaluated.contains(&crate::fact::CompilationFactKey::BoundUnit(main.clone())));

    assert!(!evaluated.contains(&crate::fact::CompilationFactKey::BoundUnit(identity.clone())));

    assert!(!evaluated.contains(&crate::fact::CompilationFactKey::CheckDiagnostics));

    assert!(!evaluated.contains(&crate::fact::CompilationFactKey::ExpressionSemantics(main.clone())));
}

#[test]
fn cancelled_queries_return_without_publishing_semantic_bodies() {
    let compilation = compilation(SOURCE);
    let cancellation = CancellationToken::new();

    cancellation.cancel();

    let result = compilation.symbol_at(
        SourceId::new(0),
        position(SOURCE, "identity(1)"),
        &cancellation,
        QueryPriority::Interactive,
    );

    assert!(matches!(result, Err(crate::FactQueryError::Cancelled)));

    let keys = compilation
        .declared_unit_keys()
        .unwrap_or_else(|error| panic!("unit keys must be available: {error:?}"));

    assert!(keys.iter().all(|key| {
        compilation
            .state
            .bound_units
            .is_published(key)
            .is_ok_and(|published| !published)
    }));
}

#[test]
fn symbol_queries_do_not_use_enclosing_declarations_as_fallbacks() {
    let compilation = compilation(SOURCE);
    let cancellation = CancellationToken::new();

    let symbol = compilation
        .symbol_at(
            SourceId::new(0),
            position(SOURCE, "i32 = identity"),
            &cancellation,
            QueryPriority::Interactive,
        )
        .unwrap_or_else(|error| panic!("type syntax symbol query must complete: {error:?}"));

    assert_eq!(symbol, SemanticAvailability::Unavailable);
}

#[test]
fn source_diagnostics_report_a_constant_cycle_where_the_check_does() {
    let source = r#"
        module app;

        func main()
        {
            let value: i32 = SECOND;
        }

        const FIRST: i32 = SECOND;
        const SECOND: i32 = FIRST;
    "#;

    let served = compilation(source)
        .semantic_diagnostics_for_source(SourceId::new(0), &CancellationToken::new(), QueryPriority::Interactive)
        .unwrap_or_else(|error| panic!("semantic diagnostics must complete: {error:?}"));

    let cycles = |diagnostics: &DiagnosticBag| {
        diagnostics
            .iter()
            .filter(|diagnostic| diagnostic.kind() == DiagnosticKind::CheckingCyclicConstantDefinition)
            .map(|diagnostic| diagnostic.primary_span())
            .collect::<Vec<_>>()
    };

    let served = cycles(&served);

    assert_eq!(served.len(), 1);
    assert_eq!(served, cycles(compilation(source).check_diagnostics()));
}

#[test]
fn source_diagnostics_report_unread_variables_only_without_errors() {
    for (statement, expected) in [("", 1), ("missing;", 0)] {
        let source = format!("module app;\n\nfunc main()\n{{\n    let value = 1;\n    {statement}\n}}\n");

        let served = compilation(&source)
            .semantic_diagnostics_for_source(SourceId::new(0), &CancellationToken::new(), QueryPriority::Interactive)
            .unwrap_or_else(|error| panic!("semantic diagnostics must complete: {error:?}"));

        assert_eq!(
            served.by_kind(DiagnosticKind::BindingUnreadVariable).count(),
            expected,
            "{source}"
        );
    }
}

#[test]
fn diagnostic_queries_preserve_source_and_package_scope() {
    let compilation = compilation(
        r#"
            module app
            func main()
            {
                missing;
            }
        "#,
    );

    let cancellation = CancellationToken::new();

    let source_diagnostics = compilation
        .diagnostics_for_source(SourceId::new(0), &cancellation, QueryPriority::Interactive)
        .unwrap_or_else(|error| panic!("source diagnostics must complete: {error:?}"));

    assert!(
        source_diagnostics
            .iter()
            .any(|diagnostic| { diagnostic.kind() == DiagnosticKind::SyntaxExpectedToken })
    );

    assert!(compilation.state.check_diagnostics.get().is_none());

    let semantic_diagnostics = compilation
        .semantic_diagnostics_for_source(SourceId::new(0), &cancellation, QueryPriority::Interactive)
        .unwrap_or_else(|error| panic!("semantic diagnostics must complete: {error:?}"));

    assert!(
        semantic_diagnostics
            .iter()
            .any(|diagnostic| { diagnostic.kind() == DiagnosticKind::BindingUnresolvedName })
    );

    assert!(compilation.state.check_diagnostics.get().is_none());

    let package_diagnostics = compilation
        .diagnostics_for_package(&cancellation, QueryPriority::Background)
        .unwrap_or_else(|error| panic!("package diagnostics must complete: {error:?}"));

    assert!(
        package_diagnostics
            .iter()
            .any(|diagnostic| { diagnostic.kind() == DiagnosticKind::BindingUnresolvedName })
    );

    assert!(compilation.state.check_diagnostics.get().is_some());
}

#[test]
fn package_diagnostics_are_deterministic_across_workers_priorities_and_shared_waiters() {
    let serial = compilation_with_options(
        INDISTINGUISHABLE_OVERLOAD_ARMS_SOURCE,
        CompilationOptions::new(
            WorkerBudget::serial(),
            bray_symbols::ProductKind::Library,
            SelectedTarget::baseline(),
        ),
    );

    let serial_diagnostics = serial
        .diagnostics_for_package(&CancellationToken::new(), QueryPriority::Interactive)
        .unwrap_or_else(|error| panic!("serial query must complete: {error:?}"));

    let parallel_budget =
        WorkerBudget::new(2).unwrap_or_else(|error| panic!("parallel worker budget must be valid: {error:?}"));

    let parallel = compilation_with_options(
        INDISTINGUISHABLE_OVERLOAD_ARMS_SOURCE,
        CompilationOptions::new(parallel_budget, bray_symbols::ProductKind::Library, SelectedTarget::baseline()),
    );

    let gate = FactTestGate::holding(FactCellTestEvent::Computing);

    parallel
        .state
        .check_diagnostics
        .set_test_observer(gate.observer())
        .unwrap_or_else(|error| panic!("diagnostic result must accept observation: {error:?}"));

    let parallel_diagnostics = std::thread::scope(|scope| {
        let parallel = &parallel;
        let background_cancellation = CancellationToken::new();
        let interactive_cancellation = CancellationToken::new();

        let background =
            scope.spawn(move || parallel.diagnostics_for_package(&background_cancellation, QueryPriority::Background));

        gate.wait_until_observed(FactCellTestEvent::Computing, 1);

        let interactive = scope
            .spawn(move || parallel.diagnostics_for_package(&interactive_cancellation, QueryPriority::Interactive));

        gate.wait_until_observed(FactCellTestEvent::Waiting, 1);
        gate.release();

        [background, interactive].map(|request| {
            request
                .join()
                .unwrap_or_else(|_| panic!("parallel query must not panic"))
                .unwrap_or_else(|error| panic!("parallel query must complete: {error:?}"))
        })
    });

    assert_eq!(parallel_diagnostics[0], serial_diagnostics);
    assert_eq!(parallel_diagnostics[1], serial_diagnostics);

    assert!(
        serial_diagnostics
            .iter()
            .any(|diagnostic| { diagnostic.kind() == DiagnosticKind::CheckingConflictingCallableOverloadSignature })
    );

    let repeated = parallel
        .diagnostics_for_package(&CancellationToken::new(), QueryPriority::Normal)
        .unwrap_or_else(|error| panic!("repeated query must complete: {error:?}"));

    assert_eq!(repeated, serial_diagnostics);
}

#[test]
fn cancelled_package_diagnostics_publish_no_partial_result() {
    let compilation = compilation(SOURCE);
    let cancellation = CancellationToken::new();
    let gate = FactTestGate::holding(FactCellTestEvent::Computing);

    compilation
        .state
        .check_diagnostics
        .set_test_observer(gate.observer())
        .unwrap_or_else(|error| panic!("diagnostic result must accept an observer: {error:?}"));

    let result = std::thread::scope(|scope| {
        let request = scope.spawn(|| compilation.diagnostics_for_package(&cancellation, QueryPriority::Interactive));

        gate.wait_until_observed(FactCellTestEvent::Computing, 1);
        cancellation.cancel();
        gate.release();

        request
            .join()
            .unwrap_or_else(|_| panic!("cancelled diagnostic query must not panic"))
    });

    assert!(matches!(result, Err(crate::FactQueryError::Cancelled)));
    assert!(compilation.state.check_diagnostics.get().is_none());
}

fn position(source: &str, text: &str) -> TextSize {
    let offset = source.find(text).unwrap_or_else(|| panic!("test source must contain {text:?}"));

    TextSize::try_from(offset).unwrap_or_else(|_| panic!("test source offset must fit in TextSize"))
}

fn position_after(source: &str, text: &str) -> TextSize {
    let position = position(source, text);

    let length = TextSize::try_from(text.len()).unwrap_or_else(|_| panic!("test text length must fit in TextSize"));

    position
        .checked_add(length)
        .unwrap_or_else(|| panic!("test source position must fit in TextSize"))
}

#[test]
fn a_missing_member_name_leaves_the_receiver_type_available() {
    let source = r#"
    module app;

    struct Point
    {
        x: i32;
    }

    func main()
    {
        let point: Point = Point { x = 1 };
        point.
    }
    "#;

    let compilation = compilation(source);

    let receiver = compilation
        .expression_type_at(
            SourceId::new(0),
            position(source, "point.\n"),
            &CancellationToken::new(),
            QueryPriority::Interactive,
        )
        .unwrap_or_else(|error| panic!("expression type query must complete: {error:?}"));

    // The access syntax stays recovered, but the receiver's own type does not.
    let (SemanticAvailability::Available(receiver) | SemanticAvailability::Recovered(Some(receiver))) = receiver else {
        panic!("the receiver of a member access must have a type");
    };

    assert!(!receiver.is_recovered());
}

const MEMBER_SOURCE: &str = r#"
module app;

struct Point
{
    x: i32;
    y: i32;
}

impl Point
{
    func length() -> i32
    {
        return self.x;
    }
}

trait Shape
{
    func area() -> i32;
}

impl Point(Shape)
{
    func area() -> i32
    {
        return self.y;
    }
}

func unrelated() {}

func main()
{
    let point: Point = Point { x = 1, y = 2 };
    let first: i32 = point.x;
    point.
}
"#;

#[test]
fn member_completion_lists_fields_methods_and_trait_members_of_the_receiver() {
    let compilation = compilation(MEMBER_SOURCE);

    for position in [
        position_after(MEMBER_SOURCE, "= point."),
        position_after(MEMBER_SOURCE, "    point."),
    ] {
        let names = member_completion_names(&compilation, position)
            .unwrap_or_else(|| panic!("a member access must offer member completion"));

        assert_eq!(names, ["area", "length", "x", "y"]);
    }
}

#[test]
fn member_completion_does_not_apply_outside_a_member_name() {
    let compilation = compilation(MEMBER_SOURCE);

    assert!(member_completion_names(&compilation, position(MEMBER_SOURCE, "point.x")).is_none());
    assert!(member_completion_names(&compilation, position(MEMBER_SOURCE, "let first")).is_none());
}

fn member_completion_names(compilation: &crate::Compilation, position: TextSize) -> Option<Vec<String>> {
    compilation
        .member_completion_candidates_at(
            SourceId::new(0),
            position,
            &CancellationToken::new(),
            QueryPriority::Interactive,
        )
        .unwrap_or_else(|error| panic!("member completion must complete: {error:?}"))
        .map(|candidates| candidates.iter().map(|candidate| candidate.name().to_owned()).collect())
}

#[test]
fn member_completion_after_a_type_name_offers_what_selection_accepts() {
    let source = "module app;\nunion Shape\n{\n    Circle(radius: i32);\n    Empty;\n}\nfunc main()\n{\n    let s: Shape = Shape.\n}\n";
    let compilation = compilation(source);

    assert_eq!(
        member_completion_names(&compilation, position_after(source, "= Shape.")),
        Some(vec!["Circle".to_owned(), "Empty".to_owned()])
    );
}

#[test]
fn an_unfinished_module_path_is_checked_without_a_crash() {
    let main = "module app;\nfunc main()\n{\n    app.\n}\n";
    let shapes = "module app.shapes;\npublic func area() -> i32 { return 1; }\n";
    let compilation = compilation_with_sources_and_worker_budget(&[main, shapes], WorkerBudget::serial());

    assert!(!compilation.check_diagnostics().is_empty());
}

const SHAPES_SOURCE: &str = "module app.shapes;\npublic func area() -> i32 { return 1; }\nfunc hidden() {}\n";

#[test]
fn module_path_completion_lists_the_members_and_child_modules_of_the_module() {
    let main = "module app;\nusing app.shapes;\nfunc main()\n{\n    let a: i32 = app.shapes.area();\n    app.\n}\n";
    let compilation = compilation_with_sources_and_worker_budget(&[main, SHAPES_SOURCE], WorkerBudget::serial());

    for text in ["= app.", "    app."] {
        let at = position_after(main, text);

        assert_eq!(
            member_completion_names(&compilation, at),
            Some(vec!["main".to_owned(), "shapes".to_owned()]),
            "after {text:?}"
        );
    }
}

#[test]
fn module_path_completion_follows_a_nested_module_path() {
    let main = "module app;\nusing app.shapes;\nfunc main()\n{\n    let a: i32 = app.shapes.ar;\n    app.shapes.\n}\n";
    let compilation = compilation_with_sources_and_worker_budget(&[main, SHAPES_SOURCE], WorkerBudget::serial());

    for text in ["app.shapes.ar", "    app.shapes."] {
        let at = position_after(main, text);

        assert_eq!(
            member_completion_names(&compilation, at),
            Some(vec!["area".to_owned(), "hidden".to_owned()]),
            "after {text:?}"
        );
    }
}

#[test]
fn using_path_completion_lists_what_the_module_path_can_name() {
    let main = "module app;\nusing app.\nusing app.shapes.ar;\nfunc main() {}\n";
    let compilation = compilation_with_sources_and_worker_budget(&[main, SHAPES_SOURCE], WorkerBudget::serial());

    assert_eq!(
        member_completion_names(&compilation, position_after(main, "using app.shapes.ar")),
        Some(vec!["area".to_owned(), "hidden".to_owned()])
    );

    assert_eq!(
        member_completion_names(&compilation, position_after(main, "using app.")),
        Some(vec!["main".to_owned(), "shapes".to_owned()])
    );

    assert!(member_completion_names(&compilation, position_after(main, "using app")).is_none());
}

#[test]
fn using_path_completion_does_not_need_another_using_declaration() {
    let main = "module app;\nusing app.sh;\nfunc main() {}\n";
    let compilation = compilation_with_sources_and_worker_budget(&[main, SHAPES_SOURCE], WorkerBudget::serial());

    assert_eq!(
        member_completion_names(&compilation, position_after(main, "using app.sh")),
        Some(vec!["main".to_owned(), "shapes".to_owned()])
    );
}

/// A module that a library product leaves out, so its declarations shift the numbering of the discovered ones.
const UNSELECTED_SOURCE: &str = "@test\nmodule app.tests;\nusing app.shapes;\nfunc unselected(other: i32) {}\n";

#[test]
fn completion_offers_the_parameters_of_the_enclosing_function_after_an_unselected_module() {
    let main = "module app;\nfunc earlier(left: i32) {}\nfunc main(count: i32)\n{\n    count;\n}\n";
    let compilation = compilation_with_sources_and_worker_budget(&[UNSELECTED_SOURCE, main], WorkerBudget::serial());

    let candidates = compilation
        .completion_candidates_at(
            SourceId::new(1),
            position(main, "count;"),
            &CancellationToken::new(),
            QueryPriority::Interactive,
        )
        .unwrap_or_else(|error| panic!("completion must complete: {error:?}"));

    let names = candidate_names(&candidates);

    assert!(names.contains(&"count"), "{names:?}");
    assert!(!names.contains(&"left"), "{names:?}");
}

#[test]
fn using_path_completion_works_after_an_unselected_module() {
    let main = "module app;\nusing app.shapes.ar;\nfunc main() {}\n";
    let sources = [UNSELECTED_SOURCE, main, SHAPES_SOURCE];
    let compilation = compilation_with_sources_and_worker_budget(&sources, WorkerBudget::serial());

    let candidates = compilation
        .member_completion_candidates_at(
            SourceId::new(1),
            position_after(main, "using app.shapes.ar"),
            &CancellationToken::new(),
            QueryPriority::Interactive,
        )
        .unwrap_or_else(|error| panic!("completion must complete: {error:?}"))
        .unwrap_or_default();

    assert_eq!(candidate_names(&candidates), ["area", "hidden"]);
}

#[test]
fn using_path_completion_in_an_unselected_module_offers_nothing() {
    let compilation = compilation_with_sources_and_worker_budget(&[UNSELECTED_SOURCE], WorkerBudget::serial());

    assert_eq!(
        member_completion_names(&compilation, position_after(UNSELECTED_SOURCE, "using app.sh")),
        Some(Vec::new())
    );
}

const POSITION_SOURCE: &str = "module app;\nunion Shape\n{\n    Circle(radius: i32);\n    Empty;\n}\nfunc area(shape: Shape, scale: i32) -> i32\n{\n    return 0;\n}\nfunc typed(shape: Shape)\n{\n    let t: Sh = shape;\n}\nfunc qualified(shape: Shape)\n{\n    match shape\n    {\n        case Shape.Ci { }\n    }\n}\nfunc dotted(shape: Shape)\n{\n    match shape\n    {\n        case .Em { }\n    }\n}\nfunc bare(shape: Shape)\n{\n    match shape\n    {\n        case Ci { }\n        case Circle(radius = r) { }\n    }\n}\nfunc named(shape: Shape)\n{\n    area(shape = shape, sc);\n}\nfunc first(shape: Shape)\n{\n    area(sca);\n}\nfunc expression(shape: Shape, scale: i32)\n{\n    area(shape, scale + s);\n}\nfunc returned() -> i32\n{\n    return 0;\n}\n";

fn completion_position(source: &str, text: &str) -> crate::CompletionPosition {
    compilation(source)
        .completion_position_at(
            SourceId::new(0),
            position_after(source, text),
            &CancellationToken::new(),
            QueryPriority::Interactive,
        )
        .unwrap_or_else(|error| panic!("completion position must complete: {error:?}"))
}

fn candidate_names(candidates: &[CompletionCandidate]) -> Vec<&str> {
    candidates.iter().map(CompletionCandidate::name).collect()
}

#[test]
fn completion_position_recognizes_a_type_position() {
    assert_eq!(
        completion_position(POSITION_SOURCE, "let t: Sh"),
        crate::CompletionPosition::Type
    );

    assert_eq!(completion_position(POSITION_SOURCE, "let t: "), crate::CompletionPosition::Type);

    assert_eq!(
        completion_position(POSITION_SOURCE, "return "),
        crate::CompletionPosition::Expression(keyword::EXPRESSION)
    );
}

#[test]
fn completion_position_offers_the_subject_variants_in_a_match_arm_pattern() {
    for text in ["case Shape.Ci", "case .Em", "case Ci"] {
        let crate::CompletionPosition::Pattern(variants) = completion_position(POSITION_SOURCE, text) else {
            panic!("a match arm pattern is a pattern position after {text:?}");
        };

        assert_eq!(candidate_names(&variants), ["Circle", "Empty"], "after {text:?}");
    }

    // A payload field that is not a union offers no variants.
    assert_eq!(
        completion_position(POSITION_SOURCE, "radius = r"),
        crate::CompletionPosition::Pattern(Vec::new())
    );
}

#[test]
fn completion_position_offers_the_parameters_that_no_argument_names() {
    let crate::CompletionPosition::Argument(parameters) = completion_position(POSITION_SOURCE, "shape = shape, sc")
    else {
        panic!("an argument name is an argument position");
    };

    assert_eq!(candidate_names(&parameters), ["scale"]);

    let crate::CompletionPosition::Argument(parameters) = completion_position(POSITION_SOURCE, "area(sca") else {
        panic!("an argument name is an argument position");
    };

    assert_eq!(candidate_names(&parameters), ["shape", "scale"]);

    assert_eq!(
        completion_position(POSITION_SOURCE, "scale + s"),
        crate::CompletionPosition::Expression(keyword::EXPRESSION)
    );
}

#[test]
fn completion_position_offers_the_variants_of_a_payload_field_union() {
    let source = "module app;\nunion Shape\n{\n    Circle(radius: i32);\n    Empty;\n}\nunion Outer\n{\n    Wrap(shape: Shape);\n}\nfunc f(outer: Outer)\n{\n    match outer\n    {\n        case Wrap(shape = Ci) { }\n        case Wr { }\n    }\n}\n";

    let crate::CompletionPosition::Pattern(variants) = completion_position(source, "shape = Ci") else {
        panic!("a payload field's pattern is a pattern position");
    };

    assert_eq!(candidate_names(&variants), ["Circle", "Empty"]);

    let crate::CompletionPosition::Pattern(variants) = completion_position(source, "case Wr") else {
        panic!("a match arm's pattern is a pattern position");
    };

    assert_eq!(candidate_names(&variants), ["Wrap"]);
}

#[test]
fn completion_position_offers_the_keywords_that_begin_the_word() {
    let source = "module app;\nfu\nstruct Point\n{\n    x: i32;\n    co\n}\ntrait Shape\n{\n    ty\n}\nfunc main(flag: bool, values: [i32; 2])\n{\n    le\n    let a: i32 = 1 + i;\n    let b: i32 = a m;\n    match co\n    {\n        ca\n    }\n    for value in mu\n    {\n    }\n}\n";

    let keywords = |text: &str| completion_position(source, text).keywords();

    assert_eq!(
        completion_position(source, "\nfu"),
        crate::CompletionPosition::Keywords(keyword::SOURCE_UNIT)
    );

    assert!(keywords("\nfu").contains(&"func"));

    assert_eq!(
        completion_position(source, "    co"),
        crate::CompletionPosition::Keywords(keyword::STRUCT_BODY)
    );

    assert!(keywords("    co").contains(&"consume") && keywords("    co").contains(&"const"));
    assert!(keywords("    ty").contains(&"type"));

    assert_eq!(
        completion_position(source, "    le"),
        crate::CompletionPosition::Expression(keyword::STATEMENT)
    );

    assert!(keywords("    le").contains(&"let") && keywords("    le").contains(&"return"));

    assert_eq!(
        completion_position(source, "1 + i"),
        crate::CompletionPosition::Expression(keyword::EXPRESSION)
    );

    assert!(keywords("1 + i").contains(&"if") && !keywords("1 + i").contains(&"let"));

    assert!(keywords("match co").contains(&"consume"));
    assert!(keywords("in mu").contains(&"mut") && keywords("in mu").contains(&"move"));

    assert_eq!(completion_position(source, "a m"), crate::CompletionPosition::Any);

    assert_eq!(
        completion_position(source, "        ca"),
        crate::CompletionPosition::Keywords(keyword::MATCH_ARM)
    );
}

#[test]
fn declaration_documentation_reads_the_documentation_comments_before_a_declaration() {
    let source = "module app;\n/**\n * Draws a shape.\n *\n * Fills it too.\n */\n// An ordinary comment.\nfunc draw() {}\n\n/// First line.\n///   Indented line.\nfunc fill() {}\n\n// Not documentation.\nfunc plain() {}\n";
    let compilation = compilation(source);
    let documentation = |name: &str| compilation.declaration_documentation(SourceId::new(0), position(source, name));

    assert_eq!(documentation("func draw").as_deref(), Some("Draws a shape.\n\nFills it too."));
    assert_eq!(documentation("func fill").as_deref(), Some("First line.\n  Indented line."));
    assert_eq!(documentation("func plain"), None);
}

#[test]
fn a_position_at_the_end_of_an_unfinished_source_is_in_its_last_declaration() {
    let source = "module app;\nfunc main()\n{\n    let total: i32 = to";
    let compilation = compilation(source);
    let end = TextSize::try_from(source.len()).unwrap_or_else(|_| panic!("test source length must fit in TextSize"));

    let declaration = match compilation.declaration_at(
        SourceId::new(0),
        end,
        &CancellationToken::new(),
        QueryPriority::Interactive,
    ) {
        Ok(SemanticAvailability::Available(declaration) | SemanticAvailability::Recovered(Some(declaration))) => {
            declaration
        }
        other => panic!("the end of the source must be in `main`: {other:?}"),
    };

    let record = compilation
        .declaration_table()
        .declaration(declaration)
        .unwrap_or_else(|| panic!("a found declaration has a record"));

    assert_eq!(compilation.text_span(record.span()).start(), position(source, "func main"));
}
