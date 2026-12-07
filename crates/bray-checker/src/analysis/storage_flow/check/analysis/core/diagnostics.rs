use bray_bound_tree::{
    StorageAccessId, StorageAccessPlan, StorageAccessPurpose, StorageAccessRoot, StorageIdentity, StorageProjection,
};
use bray_diagnostics::{
    Diagnostic, DiagnosticKind, DiagnosticLabel, DiagnosticLabelKind, DiagnosticRelatedLocation,
    DiagnosticRelatedLocationKind, DiagnosticStorageAccess, DiagnosticStorageAccessPurpose,
    DiagnosticStorageProjection, DiagnosticStorageRoot, SeverityKind,
};
use bray_symbols::{AnySymbolId, BorrowKind};

use crate::{CheckerQueryError, CheckerRequestContext};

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
            .with_label(DiagnosticLabel::primary(storage_diagnostic_label(kind), source.span()));

        if let Some(origin) = origin {
            diagnostic = self.with_operation_origins(diagnostic, source.span(), origin);
        }

        self.diagnostics.record_with_argument(
            DiagnosticSubject::Storage(kind, access_id),
            diagnostic,
            Some(DiagnosticArgument::StorageAccess(access_id, purpose)),
        );
    }

    pub(in crate::analysis::storage_flow::check::analysis) fn diagnostic_storage_access(
        &self,
        access_id: StorageAccessId,
        purpose: StorageAccessPurpose,
    ) -> Result<DiagnosticStorageAccess, CheckerQueryError<C::UpstreamError>> {
        let access = self.storage.access(access_id).unwrap_or_else(|| {
            panic!("diagnostic_storage_access requires planned storage access, access_id: {access_id:?}")
        });

        let root = match access.root() {
            StorageAccessRoot::Storage(storage) => self.diagnostic_storage_identity(storage),
            StorageAccessRoot::Borrow(_) => DiagnosticStorageRoot::Borrow,
            StorageAccessRoot::BorrowedStorage { .. } => DiagnosticStorageRoot::BorrowedStorage,
            StorageAccessRoot::OwnedIndirection { .. } => DiagnosticStorageRoot::OwnedIndirection,
            StorageAccessRoot::Recovery(_) => DiagnosticStorageRoot::Recovery,
        };

        let projections = access
            .projections()
            .iter()
            .map(|projection| self.diagnostic_storage_projection(*projection))
            .collect::<Result<Vec<_>, _>>()?;

        let reached_type = crate::diagnostic::diagnostic_type(self.request.context(), access.reached_type())?;

        Ok(DiagnosticStorageAccess::new(
            diagnostic_storage_purpose(purpose),
            root,
            projections,
            reached_type,
        ))
    }

    fn diagnostic_storage_identity(&self, identity: bray_bound_tree::StorageIdentityId) -> DiagnosticStorageRoot {
        match self.storage.identity(identity) {
            Some(StorageIdentity::LocalOwned(_)) => DiagnosticStorageRoot::Local,
            Some(StorageIdentity::Parameter(_) | StorageIdentity::ContractParameter(_)) => {
                DiagnosticStorageRoot::Parameter
            }
            Some(StorageIdentity::Receiver(_)) => DiagnosticStorageRoot::Receiver,
            Some(StorageIdentity::Static(_)) => DiagnosticStorageRoot::Static,
            Some(StorageIdentity::AnonymousParameter(_)) => DiagnosticStorageRoot::AnonymousParameter,
            Some(StorageIdentity::PredicateParameter(_)) => DiagnosticStorageRoot::PredicateParameter,
            Some(StorageIdentity::PostconditionResult(_)) => DiagnosticStorageRoot::PostconditionResult,
            Some(StorageIdentity::Result(_)) => DiagnosticStorageRoot::Result,
            Some(
                StorageIdentity::Temporary(_) | StorageIdentity::Evaluated(_) | StorageIdentity::InvocationInput { .. },
            ) => DiagnosticStorageRoot::Temporary,
            Some(StorageIdentity::CustomIndexBorrow(_)) => DiagnosticStorageRoot::CustomIndexBorrow,
            Some(StorageIdentity::InvocationResult(bray_bound_tree::BoundExecutionSite::Iterate(_))) => {
                DiagnosticStorageRoot::IterationCursor
            }
            Some(StorageIdentity::InvocationResult(bray_bound_tree::BoundExecutionSite::Next(_))) => {
                DiagnosticStorageRoot::IterationElement
            }
            Some(StorageIdentity::InvocationResult(_) | StorageIdentity::ScopedResultReplacement(_)) => {
                DiagnosticStorageRoot::Temporary
            }
            Some(StorageIdentity::ScopedCapability { .. }) => DiagnosticStorageRoot::ScopedCapability,
            Some(StorageIdentity::Allocation(_)) => DiagnosticStorageRoot::Allocation,
            Some(StorageIdentity::CompilerCreated(_)) => DiagnosticStorageRoot::CompilerCreated,
            Some(StorageIdentity::Alternative { .. }) => DiagnosticStorageRoot::Alternative,
            Some(StorageIdentity::Error(_)) => DiagnosticStorageRoot::Recovery,
            None => {
                panic!(
                    "A planned storage identity is absent from its source body's storage plan. in diagnostic_storage_identity, identity: {:?}",
                    identity
                );
            }
        }
    }

    fn diagnostic_storage_projection(
        &self,
        projection: StorageProjection,
    ) -> Result<DiagnosticStorageProjection, CheckerQueryError<C::UpstreamError>> {
        let projection = match projection {
            StorageProjection::ProductField(field) => {
                DiagnosticStorageProjection::ProductField(self.diagnostic_symbol_name(field.into())?)
            }
            StorageProjection::TupleElement(ordinal) => {
                DiagnosticStorageProjection::TupleElement(u64::from(ordinal.raw()))
            }
            StorageProjection::ElementFromStart(ordinal) => {
                DiagnosticStorageProjection::ElementFromStart(u64::from(ordinal.raw()))
            }
            StorageProjection::ElementFromEnd(ordinal) => {
                DiagnosticStorageProjection::ElementFromEnd(u64::from(ordinal.raw()))
            }
            StorageProjection::ActiveUnionPayloadField { variant, field } => {
                DiagnosticStorageProjection::ActiveUnionPayloadField {
                    variant: self.diagnostic_symbol_name(variant.into())?,
                    field: self.diagnostic_symbol_name(field.into())?,
                }
            }
            StorageProjection::Element(_) | StorageProjection::ElementFromInput(_) | StorageProjection::AnyElement => {
                DiagnosticStorageProjection::IndexedElement
            }
            StorageProjection::SliceRange { start, end } => {
                DiagnosticStorageProjection::SliceRange { has_start: start.is_some(), has_end: end.is_some() }
            }
            StorageProjection::NullableValue => DiagnosticStorageProjection::NullableValue,
            StorageProjection::OwnedTarget => DiagnosticStorageProjection::OwnedTarget,
            StorageProjection::AddressTarget => DiagnosticStorageProjection::AddressTarget,
            StorageProjection::UninitPayload => DiagnosticStorageProjection::UninitPayload,
        };

        Ok(projection)
    }

    fn diagnostic_symbol_name(
        &self,
        symbol: AnySymbolId,
    ) -> Result<bray_diagnostics::DiagnosticName, CheckerQueryError<C::UpstreamError>> {
        Ok(self
            .request
            .member_name(symbol)?
            .map(bray_diagnostics::DiagnosticName::of)
            .unwrap_or_else(|| panic!("checked storage symbol {symbol:?} must retain its member name")))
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

fn storage_diagnostic_label(kind: DiagnosticKind) -> DiagnosticLabelKind {
    match kind {
        DiagnosticKind::CheckingUseOfMovedStorage => DiagnosticLabelKind::MovedStorageUse,
        DiagnosticKind::CheckingConflictingBorrow => DiagnosticLabelKind::ConflictingBorrowOperation,
        DiagnosticKind::CheckingMissingMutationAuthority => DiagnosticLabelKind::MissingMutationAuthority,
        DiagnosticKind::CheckingMissingStorageOwnership => DiagnosticLabelKind::MissingStorageOwnership,
        DiagnosticKind::CheckingInactiveUnionPayload => DiagnosticLabelKind::InactiveUnionPayload,
        _ => unreachable!("storage-flow diagnostics must describe a storage operation"),
    }
}

fn diagnostic_storage_purpose(purpose: StorageAccessPurpose) -> DiagnosticStorageAccessPurpose {
    match purpose {
        StorageAccessPurpose::Read => DiagnosticStorageAccessPurpose::Read,
        StorageAccessPurpose::Initialize => DiagnosticStorageAccessPurpose::Initialize,
        StorageAccessPurpose::Write => DiagnosticStorageAccessPurpose::Write,
        StorageAccessPurpose::Move => DiagnosticStorageAccessPurpose::Move,
        StorageAccessPurpose::Copy | StorageAccessPurpose::ValueTransfer => DiagnosticStorageAccessPurpose::Copy,
        StorageAccessPurpose::Borrow(BorrowKind::Shared) => DiagnosticStorageAccessPurpose::SharedBorrow,
        StorageAccessPurpose::Borrow(BorrowKind::Mutable) => DiagnosticStorageAccessPurpose::MutableBorrow,
        StorageAccessPurpose::Assignment => DiagnosticStorageAccessPurpose::Assignment,
        StorageAccessPurpose::Member => DiagnosticStorageAccessPurpose::MemberSelection,
        StorageAccessPurpose::Index => DiagnosticStorageAccessPurpose::IndexSelection,
        StorageAccessPurpose::Slice => DiagnosticStorageAccessPurpose::SliceSelection,
        StorageAccessPurpose::Projection => DiagnosticStorageAccessPurpose::Projection,
    }
}
