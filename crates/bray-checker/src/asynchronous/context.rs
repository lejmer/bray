use bray_bound_tree::{
    AsyncTaskOperationKind, BoundCallResult, BoundExpression, BoundUnitRoot, CheckedSemanticSelections,
    SemanticSelection,
};
use bray_diagnostics::{
    Diagnostic, DiagnosticBag, DiagnosticKind, DiagnosticLabel, DiagnosticLabelKind, DiagnosticNote,
    DiagnosticNoteKind, SeverityKind,
};
use bray_symbols::CallableExecution;

use crate::diagnostic::{diagnostic_id, expression_span};
use crate::{CheckerRequestContext, CheckerUnitView};

/// Whether the unit is the body of a synchronous callable, where nothing can suspend.
pub(crate) fn is_synchronous<C: CheckerRequestContext + ?Sized>(request: CheckerUnitView<'_, C>) -> bool {
    matches!(
        request.unit().root(),
        BoundUnitRoot::CallableBody { execution: CallableExecution::Synchronous, .. }
            | BoundUnitRoot::AnonymousCallable { execution: CallableExecution::Synchronous, .. }
    )
}

/// Reports the operations that only an asynchronous callable can perform when a synchronous one performs them: an
/// `await`, a `with` whose entry or exit suspends, and starting a task.
pub(crate) fn check_asynchronous_operations<C>(
    request: CheckerUnitView<'_, C>,
    selections: &CheckedSemanticSelections,
) -> DiagnosticBag
where
    C: CheckerRequestContext + ?Sized,
{
    let mut diagnostics = DiagnosticBag::new();

    // The check of the whole unit reports what a part of it does.
    if request.part().is_some() || !is_synchronous(request) {
        return diagnostics;
    }

    let awaits = request
        .unit()
        .tree()
        .expressions()
        .filter(|(_, expression)| matches!(expression, BoundExpression::Await(_)))
        .map(|(id, _)| (id, DiagnosticKind::CheckingAwaitOutsideAsyncCallable));

    let selected = selections.entries().iter().flat_map(|entry| {
        let kinds = match entry.selection() {
            SemanticSelection::ScopedUse(scoped) => [scoped.enter_result(), scoped.exit_result()]
                .into_iter()
                .filter(|result| matches!(result, BoundCallResult::LazyFuture(_)))
                .map(|_| DiagnosticKind::CheckingAwaitOutsideAsyncCallable)
                .collect(),
            SemanticSelection::Call(call) if call.task_operation() == Some(AsyncTaskOperationKind::Start) => {
                vec![DiagnosticKind::CheckingTaskStartOutsideAsyncCallable]
            }
            _ => Vec::new(),
        };

        kinds.into_iter().map(|kind| (entry.expression(), kind))
    });

    for (expression, kind) in awaits.chain(selected) {
        report_outside_async_callable(request, expression, kind, &mut diagnostics);
    }

    diagnostics
}

/// Reports an operation that can suspend in a callable that can't.
pub(crate) fn report_outside_async_callable<C: CheckerRequestContext + ?Sized>(
    request: CheckerUnitView<'_, C>,
    expression: bray_bound_tree::BoundExpressionId,
    kind: DiagnosticKind,
    diagnostics: &mut DiagnosticBag,
) {
    let span = expression_span(request, expression);

    diagnostics.add(
        Diagnostic::new(diagnostic_id(diagnostics.len()), kind, SeverityKind::Error)
            .with_primary_span(span)
            .with_label(DiagnosticLabel::primary(DiagnosticLabelKind::InvalidAsyncOperation, span))
            .with_note(DiagnosticNote::new(DiagnosticNoteKind::AsynchronousCallableRequired)),
    );
}
