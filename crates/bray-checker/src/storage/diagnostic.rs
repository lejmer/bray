use bray_bound_tree::{
    StorageAccessId, StorageAccessPurpose, StorageAccessRoot, StorageIdentity, StorageIdentityId, StoragePlan,
    StorageProjection,
};
use bray_diagnostics::{
    Diagnostic, DiagnosticArg, DiagnosticId, DiagnosticKind, DiagnosticLabel, DiagnosticLabelKind, DiagnosticName,
    DiagnosticStorageAccess, DiagnosticStorageAccessPurpose, DiagnosticStorageProjection, DiagnosticStorageRoot,
    SeverityKind,
};
use bray_symbols::{AnySymbolId, BorrowKind};

use crate::{CheckerQueryError, CheckerQueryResult, CheckerRequestContext, CheckerUnitView};

/// Creates the error for one access that the program may not make, at the source of that access.
pub(super) fn storage_access_diagnostic<C: CheckerRequestContext + ?Sized>(
    request: CheckerUnitView<'_, C>,
    storage: &StoragePlan,
    kind: DiagnosticKind,
    access: StorageAccessId,
    purpose: StorageAccessPurpose,
) -> CheckerQueryResult<Diagnostic, C::UpstreamError> {
    let record = storage.access(access).expect("a rejected access keeps its record");
    let source = request.source(record.source());

    let label = DiagnosticLabel::primary(storage_access_label(kind), source.span());
    let argument = diagnostic_storage_access(request, storage, access, purpose)?;

    Ok(Diagnostic::new(DiagnosticId::new(0), kind, SeverityKind::Error)
        .with_primary_span(source.span())
        .with_label(label)
        .with_arg(DiagnosticArg::storage_access(argument)))
}

/// Returns the label that marks the rejected access.
pub(crate) fn storage_access_label(kind: DiagnosticKind) -> DiagnosticLabelKind {
    match kind {
        DiagnosticKind::CheckingUseOfMovedStorage => DiagnosticLabelKind::MovedStorageUse,
        DiagnosticKind::CheckingConflictingBorrow => DiagnosticLabelKind::ConflictingBorrowOperation,
        DiagnosticKind::CheckingMissingMutationAuthority => DiagnosticLabelKind::MissingMutationAuthority,
        DiagnosticKind::CheckingMissingStorageOwnership => DiagnosticLabelKind::MissingStorageOwnership,
        DiagnosticKind::CheckingInactiveUnionPayload => DiagnosticLabelKind::InactiveUnionPayload,
        _ => unreachable!("a rejected storage access has a label: {kind:?}"),
    }
}

/// Describes an access as the argument of a diagnostic.
pub(crate) fn diagnostic_storage_access<C: CheckerRequestContext + ?Sized>(
    request: CheckerUnitView<'_, C>,
    storage: &StoragePlan,
    access_id: StorageAccessId,
    purpose: StorageAccessPurpose,
) -> Result<DiagnosticStorageAccess, CheckerQueryError<C::UpstreamError>> {
    let access = storage.access(access_id).unwrap_or_else(|| {
        panic!("diagnostic_storage_access requires planned storage access, access_id: {access_id:?}")
    });

    let root = match access.root() {
        StorageAccessRoot::Storage(root) => diagnostic_storage_identity(storage, root),
        StorageAccessRoot::Borrow(_) => DiagnosticStorageRoot::Borrow,
        StorageAccessRoot::BorrowedStorage { .. } => DiagnosticStorageRoot::BorrowedStorage,
        StorageAccessRoot::OwnedIndirection { .. } => DiagnosticStorageRoot::OwnedIndirection,
        StorageAccessRoot::Recovery(_) => DiagnosticStorageRoot::Recovery,
    };

    let projections = access
        .projections()
        .iter()
        .map(|projection| diagnostic_storage_projection(request, *projection))
        .collect::<Result<Vec<_>, _>>()?;

    let reached_type = crate::diagnostic::diagnostic_type(request.context(), access.reached_type())?;

    Ok(DiagnosticStorageAccess::new(
        diagnostic_storage_purpose(purpose),
        root,
        projections,
        reached_type,
    ))
}

fn diagnostic_storage_identity(storage: &StoragePlan, identity: StorageIdentityId) -> DiagnosticStorageRoot {
    match storage.identity(identity) {
        Some(StorageIdentity::LocalOwned(_)) => DiagnosticStorageRoot::Local,
        Some(StorageIdentity::Parameter(_) | StorageIdentity::ContractParameter(_)) => DiagnosticStorageRoot::Parameter,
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

fn diagnostic_storage_projection<C: CheckerRequestContext + ?Sized>(
    request: CheckerUnitView<'_, C>,
    projection: StorageProjection,
) -> Result<DiagnosticStorageProjection, CheckerQueryError<C::UpstreamError>> {
    let projection = match projection {
        StorageProjection::ProductField(field) => {
            DiagnosticStorageProjection::ProductField(diagnostic_symbol_name(request, field.into())?)
        }
        StorageProjection::TupleElement(ordinal) => DiagnosticStorageProjection::TupleElement(u64::from(ordinal.raw())),
        StorageProjection::ElementFromStart(ordinal) => {
            DiagnosticStorageProjection::ElementFromStart(u64::from(ordinal.raw()))
        }
        StorageProjection::ElementFromEnd(ordinal) => {
            DiagnosticStorageProjection::ElementFromEnd(u64::from(ordinal.raw()))
        }
        StorageProjection::ActiveUnionPayloadField { variant, field } => {
            DiagnosticStorageProjection::ActiveUnionPayloadField {
                variant: diagnostic_symbol_name(request, variant.into())?,
                field: diagnostic_symbol_name(request, field.into())?,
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

fn diagnostic_symbol_name<C: CheckerRequestContext + ?Sized>(
    request: CheckerUnitView<'_, C>,
    symbol: AnySymbolId,
) -> Result<DiagnosticName, CheckerQueryError<C::UpstreamError>> {
    Ok(request
        .member_name(symbol)?
        .map(DiagnosticName::of)
        .unwrap_or_else(|| panic!("checked storage symbol {symbol:?} must retain its member name")))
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
