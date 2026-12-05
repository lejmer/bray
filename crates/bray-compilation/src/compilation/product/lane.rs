use std::collections::BTreeSet;

use bray_compiler_known::ImplementationHook;
use bray_declarations::SyntaxAnchor;
use bray_diagnostics::{
    DiagnosticArg, DiagnosticBag, DiagnosticCondition, DiagnosticContractObligation,
    DiagnosticContractObligationKind, DiagnosticKind, DiagnosticLabelKind, DiagnosticNote,
    DiagnosticNoteKind,
};
use bray_symbols::{CallableDefinitionId, CallableExecutionRequirement, FunctionSymbolId};

use crate::compilation::Compilation;
use crate::compilation::diagnostics::labeled_source_diagnostic;
use crate::fact::{CancellationToken, FactQueryError};

/// Rejects current-lane work that an async execution root cannot establish.
///
/// An async executable or test root runs on the cooperative main-thread lane, which
/// establishes only `main_thread_execution()`. Each direct call or driven computation that
/// reaches another execution requirement is reported where it occurs. A requirement that no
/// such site explains, such as one the root declares itself, is reported at the root.
pub(super) fn validate_async_root_lane(
    compilation: &Compilation,
    function: FunctionSymbolId,
    cancellation: &CancellationToken,
    diagnostics: &mut DiagnosticBag,
) -> Result<bool, FactQueryError> {
    let definition = CallableDefinitionId::try_new(function.into())
        .expect("a function symbol is a callable definition");

    let Some(body) = compilation.callable_body_key(definition)? else {
        return Ok(true);
    };

    let behavior = compilation.body_behavior_with_cancellation(body.clone(), cancellation)?;

    // Body diagnostics already reject an incomplete behavior summary.
    if behavior.result().diagnostics().has_errors() {
        return Ok(true);
    }

    let known = compilation.available_compiler_known_symbols();

    let unavailable = |requirement: &CallableExecutionRequirement| {
        matches!(
            known.symbol_implementation(requirement.declaration()),
            Some(ImplementationHook::BlockingExecution | ImplementationHook::ComputeExecution)
        )
    };

    let mut unexplained = behavior
        .result()
        .value()
        .execution_requirements()
        .iter()
        .copied()
        .filter(unavailable)
        .collect::<BTreeSet<_>>();

    if unexplained.is_empty() {
        return Ok(true);
    }

    let mut sites = BTreeSet::new();

    for (source, requirements) in compilation.current_lane_call_requirements(&body, cancellation)? {
        let Some(source) = source else {
            continue;
        };

        for requirement in requirements.into_iter().filter(unavailable) {
            unexplained.remove(&requirement);
            sites.insert((source.syntax(), requirement));
        }
    }

    if !unexplained.is_empty() {
        let symbols = compilation.symbol_graph()?;

        let anchor = symbols
            .declaration_syntax_anchor(function.into())
            .expect("a validated product entry retains its declaration anchor");

        sites.extend(unexplained.into_iter().map(|requirement| (anchor, requirement)));
    }

    let mut sites = sites.into_iter().collect::<Vec<_>>();

    sites.sort_by_key(|(anchor, requirement)| (anchor.full_range().start(), *requirement));

    for (anchor, requirement) in sites {
        diagnostics.add(lane_diagnostic(compilation, anchor, requirement)?);
    }

    Ok(false)
}

fn lane_diagnostic(
    compilation: &Compilation,
    anchor: SyntaxAnchor,
    requirement: CallableExecutionRequirement,
) -> Result<bray_diagnostics::Diagnostic, FactQueryError> {
    let name = compilation
        .symbol_graph()?
        .member_name(requirement.declaration())
        .expect("an ambient execution predicate retains its source name");

    let condition = || DiagnosticCondition::Application {
        path: vec![bray_diagnostics::DiagnosticName::new(name.as_str())],
        types: Vec::new(),
        arguments: Vec::new(),
    };

    let obligation = DiagnosticContractObligation {
        kind: DiagnosticContractObligationKind::ExecutionRequirement,
        required: condition(),
        actual: condition(),
    };

    Ok(labeled_source_diagnostic(
        anchor,
        DiagnosticKind::CheckingExecutionRequirementNotProven,
        DiagnosticLabelKind::ExecutionRequirementFailure,
    )
    .with_arg(DiagnosticArg::contract_obligation(obligation))
    .with_note(DiagnosticNote::new(DiagnosticNoteKind::StartOnCompatibleLane)))
}

#[cfg(test)]
mod tests {
    use bray_diagnostics::{
        DiagnosticArgValue, DiagnosticCondition, DiagnosticKind, DiagnosticNoteKind,
    };
    use bray_symbols::ProductKind;

    use crate::test_support::compilation_with_product;

    const BLOCKING_WORK: &str = r#"
        func read_blocking() -> i32
            requires(blocking_execution())
        {
            return 1;
        }

        async func read() -> i32
            requires(blocking_execution())
        {
            return read_blocking();
        }

        async func summed() -> i32
            requires(compute_execution())
        {
            return 2;
        }
    "#;

    /// Returns the source line and required predicate of each lane rejection.
    fn lane_rejections(root: &str, kind: ProductKind) -> Vec<(String, String)> {
        let source = format!("module app;\n{BLOCKING_WORK}\n{root}\n");
        let compilation = compilation_with_product(&source, kind);
        let diagnostics = compilation.check_diagnostics();

        assert!(
            diagnostics.iter().all(|diagnostic| {
                diagnostic.kind() == DiagnosticKind::CheckingExecutionRequirementNotProven
            }),
            "{root}: {diagnostics:#?}"
        );

        bray_testing::assert_goal_state_diagnostics(diagnostics);

        diagnostics
            .iter()
            .map(|diagnostic| {
                let range = diagnostic
                    .primary_span()
                    .and_then(|span| span.range().to_usize_range())
                    .expect("a lane rejection has a source span");

                let [argument] = diagnostic.args() else {
                    panic!("a lane rejection names its requirement: {diagnostic:#?}");
                };

                let DiagnosticArgValue::ContractObligation(obligation) = argument.value() else {
                    panic!("a lane rejection names its requirement: {diagnostic:#?}");
                };

                let DiagnosticCondition::Application { path, .. } = &obligation.actual else {
                    panic!("an execution requirement is a predicate application: {obligation:#?}");
                };

                assert_eq!(
                    diagnostic
                        .notes()
                        .iter()
                        .map(|note| note.kind())
                        .collect::<Vec<_>>(),
                    [DiagnosticNoteKind::StartOnCompatibleLane]
                );

                // Declaration spans begin with their leading trivia.
                let start = range.end - source[range].trim_start().len();

                let line_start = source[..start]
                    .rfind('\n')
                    .map_or(0, |index| index + 1);

                let line_end = source[start..]
                    .find('\n')
                    .map_or(source.len(), |index| start + index);

                (source[line_start..line_end].trim().to_owned(), bray_diagnostics::DiagnosticName::qualified(path).as_str().to_owned())
            })
            .collect()
    }

    fn rejection(text: &str, predicate: &str) -> (String, String) {
        (text.to_owned(), predicate.to_owned())
    }

    #[test]
    fn synchronous_roots_establish_blocking_and_compute_execution() {
        let root = r#"
            func main() -> i32
                requires(compute_execution())
            {
                return read_blocking();
            }
        "#;

        assert_eq!(lane_rejections(root, ProductKind::Executable), []);
    }

    #[test]
    fn async_roots_start_unavailable_work_on_a_compatible_lane() {
        let root = r#"
            async func main()
            {
                let task = read().start();
                let outcome: RunResult<i32> = await task.join();

                _ = outcome;
                _ = await summed().start().join();
            }
        "#;

        assert_eq!(lane_rejections(root, ProductKind::Executable), []);
    }

    #[test]
    fn async_executable_roots_reject_direct_unavailable_work() {
        let root = r#"
            async func main()
            {
                let pending = read();

                _ = await pending;
                _ = read_blocking();
                _ = await summed();
            }
        "#;

        assert_eq!(
            lane_rejections(root, ProductKind::Executable),
            [
                rejection("_ = await pending;", "blocking_execution"),
                rejection("_ = read_blocking();", "blocking_execution"),
                rejection("_ = await summed();", "compute_execution"),
            ]
        );
    }

    #[test]
    fn async_test_roots_follow_the_async_entry_contract() {
        let root = r#"
            @test
            func synchronous()
            {
                _ = read_blocking();
            }

            @test
            async func asynchronous()
            {
                _ = await read();
            }
        "#;

        assert_eq!(
            lane_rejections(root, ProductKind::Test),
            [rejection("_ = await read();", "blocking_execution")]
        );
    }

    #[test]
    fn async_roots_cannot_declare_unavailable_requirements() {
        let root = r#"
            @entrypoint
            async func start()
                requires(blocking_execution())
            {
            }
        "#;

        assert_eq!(
            lane_rejections(root, ProductKind::Executable),
            [rejection("@entrypoint", "blocking_execution")]
        );
    }
}
