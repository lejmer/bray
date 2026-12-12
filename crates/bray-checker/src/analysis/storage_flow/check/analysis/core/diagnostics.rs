use bray_bound_tree::{StorageAccessPlan, StorageAccessPurpose};
use bray_diagnostics::{
    Diagnostic, DiagnosticKind, DiagnosticLabel, DiagnosticRelatedLocation, DiagnosticRelatedLocationKind, SeverityKind,
};

use crate::CheckerRequestContext;

use super::super::diagnostics::{DiagnosticArgument, DiagnosticSubject};
use super::collector::StorageFlowCollector;
use super::status::StorageOperationOrigin;

impl<'analysis, C> StorageFlowCollector<'analysis, C>
where
    C: CheckerRequestContext + ?Sized,
{
    pub(super) fn add_diagnostic(
        &mut self,
        kind: DiagnosticKind,
        plan: StorageAccessPlan,
        purpose: StorageAccessPurpose,
        origin: Option<StorageOperationOrigin>,
    ) {
        if self.query_failed {
            return;
        }

        let access_id = plan.access();

        let Some(access) = self.storage.access(access_id) else {
            panic!(
                "A planned storage access is absent from its source body's storage plan. in add_diagnostic, access: {:?}",
                access_id
            );
        };

        let source = self.request.source(access.source());

        let mut diagnostic = Diagnostic::new(bray_diagnostics::DiagnosticId::new(0), kind, SeverityKind::Error)
            .with_primary_span(source.span())
            .with_label(DiagnosticLabel::primary(
                crate::storage::storage_access_label(kind),
                source.span(),
            ));

        if let Some(origin) = origin {
            diagnostic = self.with_operation_origins(diagnostic, source.span(), origin);
        }

        self.diagnostics.record_with_argument(
            DiagnosticSubject::Storage(kind, access_id),
            diagnostic,
            Some(DiagnosticArgument::StorageAccess(access_id, purpose)),
        );
    }

    fn with_operation_origins(
        &self,
        mut diagnostic: Diagnostic,
        primary: bray_source::SourceSpan,
        origin: StorageOperationOrigin,
    ) -> Diagnostic {
        let (kind, sources) = match origin {
            StorageOperationOrigin::Borrows(borrows) => (
                DiagnosticRelatedLocationKind::BorrowOrigin,
                borrows
                    .into_iter()
                    .filter_map(|borrow| self.storage.borrow_capability(borrow)?.source().into())
                    .collect::<Vec<_>>(),
            ),
            StorageOperationOrigin::Moves(expressions) => (
                DiagnosticRelatedLocationKind::MoveOrigin,
                expressions
                    .into_iter()
                    .filter_map(|expression| Some(self.request.view().expression(expression)?.origin().source_anchor()))
                    .collect::<Vec<_>>(),
            ),
        };

        for related in sources
            .into_iter()
            .map(|source| self.request.source(source))
            .filter(|related| related.span() != primary)
        {
            diagnostic = diagnostic.with_related_location(DiagnosticRelatedLocation::new(kind, related.span()));
        }

        diagnostic
    }
}
