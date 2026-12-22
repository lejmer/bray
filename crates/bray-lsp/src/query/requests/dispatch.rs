use super::super::semantic::{code_actions, diagnostics, semantic_tokens};
use super::QueryError;
use super::completion::{completion, resolve_completion};
use super::navigation::{definition, document_symbols, hover, references};
use super::signature::signature_help;
use crate::model::{CodeActionContext, CompletionItem, Position, Range};
use crate::workspace::DocumentSnapshot;
use bray_compilation::CancellationToken;
use bray_messages::DiagnosticRenderer;

pub(crate) enum Query {
    CodeActions {
        range: Range,
        context: CodeActionContext,
    },
    Completion(Position),
    CompletionResolve(Box<CompletionItem>),
    Definition(Position),
    Diagnostics,
    DocumentSymbols,
    Hover(Position),
    References {
        position: Position,
        include_declaration: bool,
    },
    SemanticTokens {
        multiline_support: bool,
    },
    SignatureHelp(Position),
}

pub(crate) fn execute(
    document: &DocumentSnapshot,
    query: Query,
    renderer: DiagnosticRenderer,
    cancellation: &CancellationToken,
) -> Result<serde_json::Value, QueryError> {
    let result = match query {
        Query::CodeActions { range, context } => {
            serde_json::to_value(code_actions(document, range, &context, renderer, cancellation)?)
        }
        Query::Completion(position) => serde_json::to_value(completion(document, position, cancellation)?),
        Query::CompletionResolve(item) => serde_json::to_value(resolve_completion(document, *item)),
        Query::Definition(position) => serde_json::to_value(definition(document, position, cancellation)?),
        Query::Diagnostics => serde_json::to_value(diagnostics(document, renderer, cancellation)?),
        Query::DocumentSymbols => serde_json::to_value(document_symbols(document, cancellation)?),
        Query::Hover(position) => serde_json::to_value(hover(document, position, cancellation)?),
        Query::References { position, include_declaration } => {
            serde_json::to_value(references(document, position, include_declaration, cancellation)?)
        }
        Query::SemanticTokens { multiline_support } => {
            serde_json::to_value(semantic_tokens(document, cancellation, multiline_support)?)
        }
        Query::SignatureHelp(position) => serde_json::to_value(signature_help(document, position, cancellation)?),
    };

    result.map_err(QueryError::Serialization)
}

#[cfg(test)]
mod tests {
    #[test]
    fn ignored_results_offer_discard_quick_fixes_without_creating_a_symbol() {
        let document = document("module app; func main() { 1; }");
        let cancellation = bray_compilation::CancellationToken::new();

        let report = diagnostics(&document, DiagnosticRenderer::english(), &cancellation)
            .expect("fixture `diagnostics` call must succeed");

        let warning = report
            .items
            .iter()
            .find(|item| item.code == bray_diagnostics::DiagnosticKind::CheckingIgnoredExpressionResult.code().raw())
            .expect("fixture lookup must find its expected value");

        assert_eq!(warning.severity, 2);

        let actions = super::code_actions(
            &document,
            warning.range,
            &crate::model::CodeActionContext {
                diagnostics: vec![crate::model::CodeActionContextDiagnostic {
                    range: warning.range,
                    code: warning.code,
                    data: Some(warning.data),
                }],
                only: Some(vec!["quickfix".to_owned()]),
            },
            DiagnosticRenderer::english(),
            &cancellation,
        )
        .expect("fixture `super::code_actions` call must succeed");

        assert_eq!(actions.len(), 1);

        assert_eq!(actions[0].edit.changes["file:///test.bray"][0].new_text, "_ = ");

        let fixed = self::document("module app; func main() { _ = 1; }");

        assert!(
            diagnostics(&fixed, DiagnosticRenderer::english(), &cancellation)
                .expect("fixture `diagnostics` call must succeed")
                .items
                .is_empty()
        );

        assert!(!contains_symbol(
            &document_symbols(&fixed, &cancellation).expect("fixed fixture source must resolve its document symbols"),
            "_"
        ));
    }

    use bray_compilation::{Compilation, CompilationOptions, CompilationRequest, WorkerBudget};
    use bray_messages::DiagnosticRenderer;
    use bray_source::{SourceId, SourceIdentity, SourceInput, SourceVersion};
    use bray_standard_library::PackageSourceAuthority;
    use bray_symbols::{PackageIdentity, ProductIdentity, ProductKind};

    use super::{
        QueryError, completion, definition, document_symbols, hover, references, resolve_completion, signature_help,
    };
    use crate::model::Position;
    use crate::query::semantic::{diagnostics, semantic_tokens};
    use crate::workspace::{CompilationRevision, DocumentSnapshot, Workspace};

    #[test]
    fn hover_reports_source_and_type_information() {
        let document = feature_document();
        let cancellation = bray_compilation::CancellationToken::new();

        let hover = hover(&document, Position { line: 9, character: 23 }, &cancellation)
            .unwrap_or_else(|error| panic!("hover should complete: {error:?}"));

        assert!(
            hover.as_ref().is_some_and(|hover| !hover.contents.value.is_empty()),
            "hover should contain semantic information: {hover:?}"
        );
    }

    #[test]
    fn definition_finds_the_referenced_declaration() {
        let document = feature_document();
        let cancellation = bray_compilation::CancellationToken::new();

        let definition = definition(&document, Position { line: 9, character: 23 }, &cancellation)
            .unwrap_or_else(|error| panic!("definition should complete: {error:?}"));

        assert!(
            definition.as_ref().is_some_and(|location| {
                location.uri == "file:///test.bray" && location.range.start != location.range.end
            }),
            "definition should identify source syntax: {definition:?}"
        );
    }

    #[test]
    fn references_find_declarations_and_uses() {
        let document = feature_document();
        let cancellation = bray_compilation::CancellationToken::new();

        let references = references(&document, Position { line: 9, character: 23 }, true, &cancellation)
            .unwrap_or_else(|error| panic!("references should complete: {error:?}"));

        assert_eq!(references.len(), 2, "unexpected references: {references:?}");

        assert!(
            references
                .iter()
                .all(|location| { location.uri == "file:///test.bray" && location.range.start != location.range.end })
        );

        assert_ne!(references[0].range, references[1].range);
    }

    #[test]
    fn qualified_references_cover_the_member_name() {
        let document = document(concat!(
            "module app;\n",
            "\n",
            "func helper<T>(pos value: T) -> T\n",
            "{\n",
            "    return value;\n",
            "}\n",
            "\n",
            "func main()\n",
            "{\n",
            "    _ = app.helper<i32>(1);\n",
            "    let pick: func(pos value: i32) -> i32 = app.helper<i32>;\n",
            "}\n",
        ));

        let cancellation = bray_compilation::CancellationToken::new();

        let references = references(&document, Position { line: 9, character: 13 }, false, &cancellation)
            .unwrap_or_else(|error| panic!("references should complete: {error:?}"));

        let ranges = references
            .iter()
            .map(|location| {
                (
                    location.range.start.line,
                    location.range.start.character,
                    location.range.end.character,
                )
            })
            .collect::<Vec<_>>();

        // Each use is reported at `.helper`, not at the whole `app.helper<i32>` application.
        assert!(ranges.contains(&(9, 11, 18)), "unexpected references: {references:?}");
        assert!(ranges.contains(&(10, 47, 54)), "unexpected references: {references:?}");
    }

    #[test]
    fn completion_includes_surface_and_visible_local_names() {
        let document = feature_document();
        let cancellation = bray_compilation::CancellationToken::new();

        let completion = completion(&document, Position { line: 10, character: 4 }, &cancellation)
            .unwrap_or_else(|error| panic!("completion should complete: {error:?}"));

        assert!(completion.iter().any(|item| item.label == "add"));
        assert!(completion.iter().any(|item| item.label == "value"));
        assert!(!completion.iter().any(|item| item.label == "left"));
        assert!(!completion.iter().any(|item| item.label == "right"));
    }

    #[test]
    fn completion_after_a_member_access_lists_only_the_receiver_members() {
        let document = document(concat!(
            "module app;\n",
            "\n",
            "struct Point\n",
            "{\n",
            "    x: i32;\n",
            "    y: i32;\n",
            "}\n",
            "\n",
            "impl Point\n",
            "{\n",
            "    func length() -> i32\n",
            "    {\n",
            "        return self.x;\n",
            "    }\n",
            "}\n",
            "\n",
            "func unrelated() {}\n",
            "\n",
            "func main()\n",
            "{\n",
            "    let point: Point = Point { x = 1, y = 2 };\n",
            "    point.\n",
            "}\n",
        ));

        let cancellation = bray_compilation::CancellationToken::new();

        let completion = completion(&document, Position { line: 21, character: 10 }, &cancellation)
            .unwrap_or_else(|error| panic!("completion should complete: {error:?}"));

        let labels = completion.iter().map(|item| item.label.as_str()).collect::<Vec<_>>();

        assert_eq!(labels, ["length", "x", "y"]);
    }

    #[test]
    fn completion_in_a_type_position_lists_only_types_and_modules() {
        let document = document(concat!(
            "module app;\n",
            "\n",
            "struct Point\n",
            "{\n",
            "    x: i32;\n",
            "}\n",
            "\n",
            "func unrelated() {}\n",
            "\n",
            "func main()\n",
            "{\n",
            "    let count: i32 = 1;\n",
            "    let point: Po\n",
            "}\n",
        ));

        let cancellation = bray_compilation::CancellationToken::new();

        let completion = completion(&document, Position { line: 12, character: 17 }, &cancellation)
            .unwrap_or_else(|error| panic!("completion should complete: {error:?}"));

        let labels = completion.iter().map(|item| item.label.as_str()).collect::<Vec<_>>();

        for expected in ["Point", "i32", "bool", "usize"] {
            assert!(labels.contains(&expected), "{labels:?}");
        }

        assert!(
            !labels.iter().any(|label| ["count", "main", "unrelated"].contains(label)),
            "{labels:?}"
        );
    }

    #[test]
    fn completion_offers_the_keywords_that_begin_the_word() {
        let document = document(concat!(
            "module app;\n",
            "\n",
            "fu\n",
            "\n",
            "func main()\n",
            "{\n",
            "    le\n",
            "}\n",
        ));

        let cancellation = bray_compilation::CancellationToken::new();

        let item = completion(&document, Position { line: 2, character: 2 }, &cancellation)
            .unwrap_or_else(|error| panic!("completion should complete: {error:?}"));

        assert!(item.iter().all(|item| item.kind == 14), "{item:?}");
        assert!(item.iter().any(|item| item.label == "func"), "{item:?}");

        let statement = completion(&document, Position { line: 6, character: 6 }, &cancellation)
            .unwrap_or_else(|error| panic!("completion should complete: {error:?}"));

        assert!(
            statement.iter().any(|item| item.label == "let" && item.kind == 14),
            "{statement:?}"
        );

        assert!(statement.iter().any(|item| item.label == "main"), "{statement:?}");
    }

    #[test]
    fn completion_items_carry_signatures_scope_order_and_documentation() {
        let document = document(concat!(
            "module app;\n",
            "\n",
            "/// Adds two numbers.\n",
            "func add(left: i32,\n",
            "    right: i32) -> i32\n",
            "{\n",
            "    return left + right;\n",
            "}\n",
            "\n",
            "func main()\n",
            "{\n",
            "    let total: i32 = 1;\n",
            "    {\n",
            "        let inner: i32 = total;\n",
            "        \n",
            "    }\n",
            "}\n",
        ));

        let cancellation = bray_compilation::CancellationToken::new();

        let mut items = completion(&document, Position { line: 14, character: 8 }, &cancellation)
            .unwrap_or_else(|error| panic!("completion should complete: {error:?}"));

        items.sort_by(|left, right| left.sort_text.cmp(&right.sort_text));

        let item = |label: &str| {
            items
                .iter()
                .find(|item| item.label == label)
                .unwrap_or_else(|| panic!("completion should offer {label}: {items:?}"))
        };

        let order = |label: &str| items.iter().position(|item| item.label == label);

        assert!(order("inner") < order("total") && order("total") < order("add"), "{items:?}");
        assert!(order("add") < order("let"), "{items:?}");

        assert_eq!(item("inner").detail.as_deref(), Some("i32"));
        assert_eq!(item("add").detail.as_deref(), Some("func add(left: i32, right: i32) -> i32"));

        let resolved = resolve_completion(&document, item("add").clone());

        assert_eq!(
            resolved.documentation.map(|documentation| documentation.value).as_deref(),
            Some("Adds two numbers.")
        );

        assert_eq!(resolve_completion(&document, item("main").clone()).documentation, None);
    }

    const RECOVERY_PRELUDE: &str = concat!(
        "module app;\n",
        "\n",
        "struct Point\n",
        "{\n",
        "    x: i32;\n",
        "    y: i32;\n",
        "}\n",
        "\n",
        "func add(left: i32, right: i32) -> i32\n",
        "{\n",
        "    return left + right;\n",
        "}\n",
        "\n",
        "func main()\n",
        "{\n",
        "    let point: Point = Point { x = 1, y = 2 };\n",
    );

    /// Returns the labels completion offers at the `$` in `tail`, which follows the recovery prelude.
    fn recovered_completion_labels(tail: &str) -> Vec<String> {
        let marked = format!("{RECOVERY_PRELUDE}{tail}");
        let cursor = marked.find('$').unwrap_or_else(|| panic!("the tail marks the cursor with $"));
        let before = &marked[..cursor];
        let line = u32::try_from(before.matches('\n').count()).unwrap_or_else(|_| panic!("line fits in u32"));
        let column = before.len() - before.rfind('\n').map_or(0, |newline| newline + 1);
        let character = u32::try_from(column).unwrap_or_else(|_| panic!("column fits in u32"));
        let document = document(&marked.replacen('$', "", 1));
        let cancellation = bray_compilation::CancellationToken::new();

        completion(&document, Position { line, character }, &cancellation)
            .unwrap_or_else(|error| panic!("completion should complete: {error:?}"))
            .into_iter()
            .map(|item| item.label)
            .collect()
    }

    #[test]
    fn completion_leaves_a_binding_out_of_its_own_initializer() {
        let labels = recovered_completion_labels("    let total: i32 = 1 + po$;\n    let after: i32 = to\n}\n");

        assert!(labels.iter().any(|label| label == "point"), "{labels:?}");
        assert!(!labels.iter().any(|label| label == "total"), "{labels:?}");

        let after = recovered_completion_labels("    let total: i32 = 1;\n    let after: i32 = to$\n}\n");

        assert!(after.iter().any(|label| label == "total"), "{after:?}");
        assert!(!after.iter().any(|label| label == "after"), "{after:?}");
    }

    #[test]
    fn completion_after_a_bare_dot_lists_the_receiver_members() {
        for tail in [
            "    point.$\n}\n",
            "    point.$",
            "    add(point.$\n}\n",
            "    add(point.$",
        ] {
            assert_eq!(recovered_completion_labels(tail), ["x", "y"], "{tail:?}");
        }
    }

    #[test]
    fn completion_in_an_unclosed_call_offers_the_remaining_parameters() {
        for tail in [
            "    add(left = 1, $\n}\n",
            "    add(left = 1, $",
            "    add(left = 1,\n        $",
        ] {
            let labels = recovered_completion_labels(tail);

            assert!(labels.iter().any(|label| label == "right"), "{tail:?}: {labels:?}");
            assert!(!labels.iter().any(|label| label == "left"), "{tail:?}: {labels:?}");
            assert!(labels.iter().any(|label| label == "point"), "{tail:?}: {labels:?}");
        }
    }

    #[test]
    fn completion_after_a_statement_that_does_not_parse_keeps_the_scope() {
        for tail in [
            "    let = ;\n    po$\n}\n",
            "    let total: i32 = 1 +\n    po$\n}\n",
            "    let = ;\n    po$",
            "    let total: i32 = po$",
        ] {
            let labels = recovered_completion_labels(tail);

            for expected in ["point", "add", "Point", "return"] {
                assert!(labels.iter().any(|label| label == expected), "{tail:?}: {labels:?}");
            }
        }
    }

    #[test]
    fn signature_help_reports_callable_parameters() {
        let document = feature_document();
        let cancellation = bray_compilation::CancellationToken::new();

        let signature = signature_help(&document, Position { line: 9, character: 29 }, &cancellation)
            .unwrap_or_else(|error| panic!("signature help should complete: {error:?}"));

        assert!(
            signature.as_ref().is_some_and(|signature| {
                signature.signatures.len() == 1
                    && signature.signatures[0].parameters.len() == 2
                    && signature.active_parameter == 1
            }),
            "unexpected signature help: {signature:?}"
        );
    }

    #[test]
    fn completion_describes_a_function_after_an_unselected_module() {
        let document = document_after(&[UNSELECTED_SOURCE], "module app;\n\nfunc run(count: i32)\n{\n    count;\n}\n");
        let cancellation = bray_compilation::CancellationToken::new();

        let items = completion(&document, Position { line: 4, character: 4 }, &cancellation)
            .unwrap_or_else(|error| panic!("completion should complete: {error:?}"));

        let run = items.iter().find(|item| item.label == "run").map(|item| item.detail.as_deref());

        assert_eq!(run, Some(Some("func run(count: i32)")));
    }

    #[test]
    fn signature_help_works_after_an_unselected_module() {
        let document = document_after(
            &[UNSELECTED_SOURCE],
            "module app;\n\nfunc run(count: i32)\n{\n    run(count);\n}\n",
        );

        let cancellation = bray_compilation::CancellationToken::new();

        let help = signature_help(&document, Position { line: 4, character: 8 }, &cancellation)
            .unwrap_or_else(|error| panic!("signature help should complete: {error:?}"))
            .expect("the cursor is in the arguments of a call");

        assert_eq!(help.signatures[0].parameters.len(), 1, "{help:?}");
    }

    #[test]
    fn document_symbols_preserve_declaration_hierarchy() {
        let document = feature_document();
        let cancellation = bray_compilation::CancellationToken::new();

        let symbols = document_symbols(&document, &cancellation)
            .unwrap_or_else(|error| panic!("document symbols should complete: {error:?}"));

        assert!(contains_symbol(&symbols, "add"));
    }

    #[test]
    fn semantic_tokens_cover_keywords_and_comments() {
        let document = feature_document();
        let cancellation = bray_compilation::CancellationToken::new();

        let tokens = semantic_tokens(&document, &cancellation, false)
            .unwrap_or_else(|error| panic!("semantic tokens should complete: {error:?}"));

        assert!(!tokens.data.is_empty());
        assert!(tokens.data.as_chunks::<5>().0.iter().any(|token| token[3] == 7));
        assert!(tokens.data.as_chunks::<5>().0.iter().any(|token| token[3] == 8));
        assert!(tokens.data.as_chunks::<5>().0.iter().any(|token| token[3] == 11));
        assert!(tokens.data.as_chunks::<5>().0.iter().any(|token| token[3] == 13));
        assert!(tokens.data.as_chunks::<5>().0.iter().any(|token| token[3] == 15));
    }

    #[test]
    fn multiline_tokens_are_split_when_the_client_does_not_support_them() {
        let document = document(concat!("module app;\n", "/* first\n", "   second */\n",));

        let cancellation = bray_compilation::CancellationToken::new();

        let tokens = semantic_tokens(&document, &cancellation, false)
            .unwrap_or_else(|error| panic!("semantic tokens should complete: {error:?}"));

        let comment_lines = absolute_tokens(&tokens.data)
            .into_iter()
            .filter(|token| token.3 == 15)
            .map(|token| token.0)
            .collect::<Vec<_>>();

        assert_eq!(comment_lines, [1, 2]);
    }

    #[test]
    fn cancelled_queries_stop_before_publishing_results() {
        let document = document("module app;\n");
        let cancellation = bray_compilation::CancellationToken::new();

        cancellation.cancel();

        assert!(matches!(
            semantic_tokens(&document, &cancellation, false),
            Err(QueryError::Cancelled)
        ));
    }

    #[test]
    fn diagnostics_render_localized_messages() {
        let document = document("module app\n");
        let cancellation = bray_compilation::CancellationToken::new();

        let diagnostics = diagnostics(&document, DiagnosticRenderer::english(), &cancellation)
            .unwrap_or_else(|error| panic!("diagnostics should complete: {error:?}"));

        assert!(
            diagnostics.items.iter().any(|diagnostic| {
                diagnostic.code == 3003
                    && diagnostic.message == "unexpected end of file while expecting ';'\nsource ends here\ninsert ';'"
            }),
            "missing localized syntax diagnostic: {:?}",
            diagnostics.items
        );
    }

    #[test]
    fn diagnostics_match_the_check_diagnostics_located_in_the_document() {
        let document =
            document("module app;\nfunc main() {\n    1;\n    let value: Int32 = true;\n    missing();\n}\n");

        let checked = assert_served_diagnostics_match_check(&document);

        assert!(checked >= 3, "fixture should report several diagnostics, found {checked}");
    }

    #[test]
    fn standard_library_workspace_diagnostics_match_its_check_diagnostics() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("..")
            .join("standard-library");

        let root = std::path::absolute(root).unwrap_or_else(|error| panic!("test root should resolve: {error:?}"));

        let graph = bray_tooling::load_workspace_graph(&root, PackageSourceAuthority::StandardLibrary)
            .unwrap_or_else(|diagnostics| panic!("repository standard library should load: {diagnostics:?}"));

        let target = graph
            .targets()
            .iter()
            .find(|target| target.name() == "x86-64-linux")
            .unwrap_or_else(|| panic!("standard library should declare x86-64-linux"))
            .identity()
            .clone();

        let source = root.join("std").join("src").join("io.bray");

        let text = std::fs::read_to_string(&source)
            .unwrap_or_else(|error| panic!("standard library source should read: {error:?}"));

        let uri = bray_source::SourceOrigin::file_uri_from_path(&source)
            .unwrap_or_else(|error| panic!("test source URI should form: {error:?}"));

        let mut workspace = Workspace::new(&root, std::sync::Arc::new(graph), target, None, WorkerBudget::default());

        let document = workspace
            .open_document(uri, 1, text)
            .unwrap_or_else(|error| panic!("standard library source should open: {error:?}"))
            .current;

        assert_served_diagnostics_match_check(&document);
    }

    /// Asserts that the server publishes for `document` the codes and ranges of the product's check diagnostics
    /// located in it, and returns how many there are.
    fn assert_served_diagnostics_match_check(document: &DocumentSnapshot) -> usize {
        let cancellation = bray_compilation::CancellationToken::new();

        let published = diagnostics(document, DiagnosticRenderer::english(), &cancellation)
            .unwrap_or_else(|error| panic!("diagnostics should complete: {error:?}"));

        let source = document
            .compilation
            .sources()
            .get(document.source_id)
            .unwrap_or_else(|| panic!("test source should exist"));

        let mut checked = document
            .compilation
            .check_diagnostics()
            .iter()
            .filter_map(|diagnostic| {
                let span = diagnostic.primary_span()?;
                let range = super::super::presentation::lsp_range(source, span.range())?;

                (span.source_id() == document.source_id).then_some((diagnostic.kind().code().raw(), range))
            })
            .collect::<Vec<_>>();

        let mut served = published.items.iter().map(|item| (item.code, item.range)).collect::<Vec<_>>();

        checked.sort_by_key(|(code, range)| (*code, range.start.line, range.start.character));
        served.sort_by_key(|(code, range)| (*code, range.start.line, range.start.character));

        assert_eq!(served, checked);

        checked.len()
    }

    #[test]
    fn recovered_parameter_names_keep_every_query_available() {
        // `consume` is a keyword on purpose. The parser recovers it as a parameter without a
        // name, which leaves `consume` without a complete callable signature.
        let document = document(concat!(
            "module app;\n",
            "\n",
            "func consume(value: u64) -> u64\n",
            "{\n",
            "    return value;\n",
            "}\n",
            "\n",
            "func main() {}\n",
        ));

        let cancellation = bray_compilation::CancellationToken::new();

        let report = diagnostics(&document, DiagnosticRenderer::english(), &cancellation)
            .unwrap_or_else(|error| panic!("diagnostics should complete: {error:?}"));

        assert!(
            report.items.iter().any(|item| item.severity == 1),
            "recovered syntax must publish its syntax error: {:?}",
            report.items
        );

        for position in [
            Position { line: 2, character: 6 },
            Position { line: 2, character: 14 },
            Position { line: 4, character: 12 },
            Position { line: 7, character: 6 },
        ] {
            hover(&document, position, &cancellation)
                .unwrap_or_else(|error| panic!("hover should complete: {error:?}"));

            definition(&document, position, &cancellation)
                .unwrap_or_else(|error| panic!("definition should complete: {error:?}"));

            references(&document, position, true, &cancellation)
                .unwrap_or_else(|error| panic!("references should complete: {error:?}"));

            completion(&document, position, &cancellation)
                .unwrap_or_else(|error| panic!("completion should complete: {error:?}"));

            signature_help(&document, position, &cancellation)
                .unwrap_or_else(|error| panic!("signature help should complete: {error:?}"));
        }
    }

    /// A module that a library product leaves out, so its declarations shift the numbering of the discovered ones.
    const UNSELECTED_SOURCE: &str = "@test\nmodule app.tests;\n\nfunc unselected(first: i32, second: i32) {}\n";

    fn feature_document() -> DocumentSnapshot {
        document(concat!(
            "module app;\n",
            "\n",
            "func add(pos left: i32, pos right: i32) -> i32\n",
            "{\n",
            "    return left + right;\n",
            "}\n",
            "\n",
            "func main()\n",
            "{\n",
            "    let value: i32 = add(1, 2);\n",
            "    value;\n",
            "}\n",
            "// trailing comment\n",
        ))
    }

    fn document(text: &str) -> DocumentSnapshot {
        document_after(&[], text)
    }

    /// Opens `text` in a product whose `earlier` sources come before it.
    fn document_after(earlier: &[&str], text: &str) -> DocumentSnapshot {
        let Some(package) = PackageIdentity::try_new("test.package") else {
            panic!("test package identity should be valid");
        };

        let earlier_uris = (0..earlier.len()).map(|index| format!("file:///earlier{index}.bray"));

        let sources = earlier
            .iter()
            .zip(earlier_uris)
            .chain([(&text, String::from("file:///test.bray"))])
            .zip(0..)
            .map(|((text, uri), identity)| {
                SourceInput::lsp_open_document(SourceIdentity::new(identity), uri, SourceVersion::new(1), *text)
            })
            .collect::<Vec<_>>();

        let source_id = SourceId::new(earlier.len().try_into().expect("the test has few sources"));

        let request = CompilationRequest::with_options(
            package.clone(),
            sources,
            CompilationOptions::new(
                WorkerBudget::serial(),
                ProductKind::Library,
                bray_compilation::SelectedTarget::baseline(),
            ),
        );

        let compilation =
            Compilation::load(request).unwrap_or_else(|error| panic!("test compilation should load: {error:?}"));

        let product = ProductIdentity::try_new(package, "test")
            .unwrap_or_else(|| panic!("test product identity should be valid"));

        let target = bray_compilation::SelectedTarget::baseline().profile().identity().clone();

        DocumentSnapshot {
            compilation: std::sync::Arc::new(compilation),
            source_id,
            uri: String::from("file:///test.bray"),
            revision: 1,
            compilation_revision: CompilationRevision { product, target, generation: 1 },
        }
    }

    fn contains_symbol(symbols: &[crate::model::DocumentSymbol], name: &str) -> bool {
        symbols
            .iter()
            .any(|symbol| symbol.name == name || contains_symbol(&symbol.children, name))
    }

    fn absolute_tokens(data: &[u32]) -> Vec<(u32, u32, u32, u32)> {
        let mut line = 0_u32;
        let mut character = 0_u32;
        let mut tokens = Vec::new();

        for token in data.as_chunks::<5>().0 {
            line = line.saturating_add(token[0]);

            character = if token[0] == 0 {
                character.saturating_add(token[1])
            } else {
                token[1]
            };

            tokens.push((line, character, token[2], token[3]));
        }

        tokens
    }
}
