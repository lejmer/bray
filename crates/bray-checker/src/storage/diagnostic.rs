use bray_bound_tree::{
    BoundSourceAnchor, EntryInput, StorageAccessId, StorageAccessPurpose, StorageAccessRoot, StorageIdentity,
    StorageIdentityId, StoragePlan, StorageProjection,
};
use bray_diagnostics::{
    Diagnostic, DiagnosticArg, DiagnosticBag, DiagnosticId, DiagnosticKind, DiagnosticLabel, DiagnosticLabelKind,
    DiagnosticName, DiagnosticNote, DiagnosticNoteKind, DiagnosticRelatedLocation, DiagnosticRelatedLocationKind,
    DiagnosticStorageAccess, DiagnosticStorageAccessPurpose, DiagnosticStorageProjection, DiagnosticStorageRoot,
    SeverityKind,
};
use bray_ir::MirPlaceEffect;
use bray_source::SourceSpan;
use bray_symbols::{AnySymbolId, BorrowKind, StaticSymbolId, TypeData};

use crate::body::{
    AccessRejection, BorrowExit, BorrowLimit, EscapingBorrow, RejectedAccess, RejectionOrigin, UnrestoredMove,
};
use crate::diagnostic::{diagnostic_type, escaping_storage_dependency_diagnostic};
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

    let (label, hint) = storage_access_label_and_hint(kind);

    // Replacing a whole binding that holds a `&mut` borrow usually means to change what it borrows.
    let replaces_borrow = matches!(purpose, StorageAccessPurpose::Write | StorageAccessPurpose::Assignment)
        && record.projections().is_empty()
        && matches!(
            request.semantic_values().type_data(record.reached_type()),
            TypeData::Borrow { kind: BorrowKind::Mutable, .. }
        );

    let hint = match kind {
        DiagnosticKind::CheckingMissingMutationAuthority if replaces_borrow => {
            Some(DiagnosticNoteKind::WriteThroughBorrow)
        }
        _ => hint,
    };

    let argument = diagnostic_storage_access(request, storage, access, purpose)?;

    let diagnostic = Diagnostic::new(DiagnosticId::new(0), kind, SeverityKind::Error)
        .with_primary_span(source.span())
        .with_label(DiagnosticLabel::primary(label, source.span()))
        .with_arg(DiagnosticArg::storage_access(argument));

    Ok(match hint {
        Some(hint) => diagnostic.with_note(DiagnosticNote::new(hint)),
        None => diagnostic,
    })
}

/// Creates the errors for the accesses that the check of a lowered body rejects.
pub fn rejected_access_diagnostics<C: CheckerRequestContext + ?Sized>(
    request: CheckerUnitView<'_, C>,
    storage: &StoragePlan,
    rejected: &[RejectedAccess],
) -> CheckerQueryResult<DiagnosticBag, C::UpstreamError> {
    let mut diagnostics = DiagnosticBag::new();

    for RejectedAccess { access, effect, reason } in rejected {
        let (kind, related, origins): (_, _, &[_]) = match reason {
            AccessRejection::Moved(origins) => (
                DiagnosticKind::CheckingUseOfMovedStorage,
                DiagnosticRelatedLocationKind::MoveOrigin,
                origins,
            ),
            AccessRejection::Borrowed { origins, .. } => (
                DiagnosticKind::CheckingConflictingBorrow,
                DiagnosticRelatedLocationKind::BorrowOrigin,
                origins,
            ),
            AccessRejection::InactivePayload => (
                DiagnosticKind::CheckingInactiveUnionPayload,
                DiagnosticRelatedLocationKind::MoveOrigin,
                &[],
            ),
            AccessRejection::AbsentValue => (
                DiagnosticKind::CheckingAbsentNullableValue,
                DiagnosticRelatedLocationKind::MoveOrigin,
                &[],
            ),
        };

        let mut diagnostic = storage_access_diagnostic(request, storage, kind, *access, effect_purpose(*effect))?;

        if let AccessRejection::Borrowed { unknown_elements: true, .. } = reason {
            diagnostic = diagnostic.with_note(DiagnosticNote::new(DiagnosticNoteKind::ShowElementsDiffer));
        }

        let mut spans = origins
            .iter()
            .map(|origin| request.source(origin_source(storage, *origin)).span())
            .filter(|span| diagnostic.primary_span() != Some(*span))
            .collect::<Vec<_>>();

        spans.sort_unstable();
        spans.dedup();

        for span in spans {
            diagnostic = diagnostic.with_related_location(DiagnosticRelatedLocation::new(related, span));
        }

        diagnostics.add(diagnostic.with_id(DiagnosticId::from_index(diagnostics.len())));
    }

    Ok(diagnostics)
}

/// Creates the errors for the borrows that a body lets last longer than they may.
///
/// `input` returns the source of the input at a position, when the body belongs to a declaration. `is_unknown` says whether
/// a value of a type holds borrows only where the body doesn't know its type.
pub fn escaping_borrow_diagnostics<C: CheckerRequestContext + ?Sized>(
    request: CheckerUnitView<'_, C>,
    escaping: &[EscapingBorrow],
    input: impl Fn(u32) -> Option<SourceSpan>,
    is_unknown: impl Fn(bray_symbols::TypeId) -> bool,
) -> CheckerQueryResult<DiagnosticBag, C::UpstreamError> {
    let mut diagnostics = DiagnosticBag::new();

    for EscapingBorrow {
        source,
        exit,
        limit,
        storage,
        input: position,
        stored,
    } in escaping
    {
        let id = DiagnosticId::from_index(diagnostics.len());
        let source = request.source(*source).span();
        let storage = position.and_then(&input).unwrap_or_else(|| request.source(*storage).span());

        let (kind, note) = match (limit, exit) {
            (BorrowLimit::Static { declaration, is_borrowed }, _) => {
                diagnostics.add(unnamed_static_diagnostic(request, id, source, *declaration, *is_borrowed)?);

                continue;
            }
            (_, BorrowExit::Isolation) => (
                DiagnosticKind::CheckingBrokenIsolation,
                DiagnosticNoteKind::KeepIsolatedStorageUnreached,
            ),
            (_, BorrowExit::Part) => (
                DiagnosticKind::CheckingBorrowedPartEndsFirst,
                DiagnosticNoteKind::PutBorrowedPartFirst,
            ),
            (_, BorrowExit::Circle) => {
                (DiagnosticKind::CheckingCircularBorrow, DiagnosticNoteKind::StoreBorrowElsewhere)
            }
            (_, BorrowExit::Hidden) if stored.is_some_and(&is_unknown) => (
                DiagnosticKind::CheckingHiddenBorrowStore,
                DiagnosticNoteKind::StateSelfContainedOrOwnStorage,
            ),
            (_, BorrowExit::Hidden) => (
                DiagnosticKind::CheckingHiddenBorrowStore,
                DiagnosticNoteKind::StoreCopyOrOwnStorage,
            ),
            (BorrowLimit::Storage, _) | (_, BorrowExit::Scope) => {
                diagnostics.add(escaping_storage_dependency_diagnostic(id, source, storage));

                continue;
            }
            (BorrowLimit::Declaration, BorrowExit::Result) => (
                DiagnosticKind::CheckingUndeclaredResultBorrow,
                DiagnosticNoteKind::ResultBorrowRequiresDeclaration,
            ),
            (BorrowLimit::Declaration, BorrowExit::Storage) => (
                DiagnosticKind::CheckingStoredLentBorrow,
                DiagnosticNoteKind::StoredBorrowRequiresOwnedInput,
            ),
        };

        let (label, related) = match exit {
            BorrowExit::Circle | BorrowExit::Hidden | BorrowExit::Part => (
                DiagnosticLabelKind::StoredBorrow,
                DiagnosticRelatedLocationKind::DependencyStorageOrigin,
            ),
            BorrowExit::Isolation => (DiagnosticLabelKind::StoredBorrow, DiagnosticRelatedLocationKind::LentInput),
            _ => (
                DiagnosticLabelKind::OutlivingLentBorrow,
                DiagnosticRelatedLocationKind::LentInput,
            ),
        };

        diagnostics.add(
            Diagnostic::new(id, kind, SeverityKind::Error)
                .with_primary_span(source)
                .with_label(DiagnosticLabel::primary(label, source))
                .with_related_location(DiagnosticRelatedLocation::new(related, storage))
                .with_note(DiagnosticNote::new(note)),
        );
    }

    Ok(diagnostics)
}

/// Creates the error for a result through which code can change a static that the declaration doesn't name.
fn unnamed_static_diagnostic<C: CheckerRequestContext + ?Sized>(
    request: CheckerUnitView<'_, C>,
    id: DiagnosticId,
    source: SourceSpan,
    declaration: StaticSymbolId,
    is_borrowed: bool,
) -> CheckerQueryResult<Diagnostic, C::UpstreamError> {
    let name = diagnostic_symbol_name(request, declaration.into())?;

    let note = if is_borrowed {
        DiagnosticNoteKind::NameStaticInBorrows
    } else {
        DiagnosticNoteKind::NameStaticContentsInBorrows
    };

    Ok(
        Diagnostic::new(id, DiagnosticKind::CheckingUnnamedStaticInResult, SeverityKind::Error)
            .with_primary_span(source)
            .with_label(DiagnosticLabel::primary(DiagnosticLabelKind::ChangeableStaticResult, source))
            .with_arg(DiagnosticArg::referenced_name(name.clone()))
            .with_note(DiagnosticNote::new(note).with_arg(DiagnosticArg::referenced_name(name))),
    )
}

/// Creates the errors for owners that end at one point while they hold borrows of each other. The error points at the
/// definition of the later owner and names the earlier one.
pub fn mutual_borrow_diagnostics<C: CheckerRequestContext + ?Sized>(
    request: CheckerUnitView<'_, C>,
    unit: &bray_ir::MirUnit,
    mutual: &[crate::body::MutualBorrow],
) -> DiagnosticBag {
    let definition = |storage: bray_ir::MirStorageId| {
        let data = unit.storage(storage).expect("an owner belongs to its body");

        let bray_ir::MirSourceAnchor::Source(definition) = data.source() else {
            panic!("an owner that holds a borrow the body made has source, but it is {data:?}");
        };

        request.source(definition.source_anchor()).span()
    };

    let mut diagnostics = DiagnosticBag::new();

    for crate::body::MutualBorrow { owners: [first, second], .. } in mutual {
        let span = definition(*second);

        diagnostics.add(
            Diagnostic::new(
                DiagnosticId::from_index(diagnostics.len()),
                DiagnosticKind::CheckingMutuallyBorrowingOwners,
                SeverityKind::Error,
            )
            .with_primary_span(span)
            .with_label(DiagnosticLabel::primary(DiagnosticLabelKind::MutuallyBorrowingOwner, span))
            .with_related_location(DiagnosticRelatedLocation::new(
                DiagnosticRelatedLocationKind::DependencyStorageOrigin,
                definition(*first),
            ))
            .with_note(DiagnosticNote::new(DiagnosticNoteKind::LetOneValueBorrowTheOther)),
        );
    }

    diagnostics
}

/// Creates the errors for what a destructor's body does that could give its receiver a graceful-cleanup obligation again.
/// The error points at the operation and names the type of a value that the body puts into the receiver.
pub fn terminal_breach_diagnostics<C: CheckerRequestContext + ?Sized>(
    request: CheckerUnitView<'_, C>,
    unit: &bray_ir::MirUnit,
    breaches: &[crate::body::TerminalBreach],
) -> CheckerQueryResult<DiagnosticBag, C::UpstreamError> {
    let mut diagnostics = DiagnosticBag::new();

    for breach in breaches {
        let (operation, kind, note) = match *breach {
            crate::body::TerminalBreach::Introduced { operation, .. } => (
                operation,
                DiagnosticKind::CheckingDestructorOwnershipIntroduction,
                DiagnosticNoteKind::StoreCleanupValueElsewhere,
            ),
            crate::body::TerminalBreach::Unproven { operation } => (
                operation,
                DiagnosticKind::CheckingUnprovedDestructorEffects,
                DiagnosticNoteKind::LimitDestructorCallEffects,
            ),
        };

        let source = unit.operation(operation).expect("a breach belongs to its body").source();

        let bray_ir::MirSourceAnchor::Source(source) = source else {
            panic!("an operation of a destructor's body has source, but it is {source:?}");
        };

        let span = request.source(source.source_anchor()).span();

        let mut diagnostic = Diagnostic::new(DiagnosticId::from_index(diagnostics.len()), kind, SeverityKind::Error)
            .with_primary_span(span)
            .with_label(DiagnosticLabel::primary(
                DiagnosticLabelKind::DestructorOwnershipOperation,
                span,
            ))
            .with_note(DiagnosticNote::new(note));

        if let crate::body::TerminalBreach::Introduced { ty, .. } = breach {
            diagnostic = diagnostic.with_arg(DiagnosticArg::actual_type(diagnostic_type(request.context(), *ty)?));
        }

        diagnostics.add(diagnostic);
    }

    Ok(diagnostics)
}

/// Creates the errors for values that an async body keeps across an `await` although they can't move to another thread.
/// The error points at the definition of the value and names the `await`.
pub fn kept_value_diagnostics<C: CheckerRequestContext + ?Sized>(
    request: CheckerUnitView<'_, C>,
    unit: &bray_ir::MirUnit,
    kept: &[crate::body::KeptValue],
) -> CheckerQueryResult<DiagnosticBag, C::UpstreamError> {
    let span = |source: &bray_ir::MirSourceAnchor| {
        let bray_ir::MirSourceAnchor::Source(source) = source else {
            panic!("a value that a body keeps across an await has source, but it is {source:?}");
        };

        request.source(source.source_anchor()).span()
    };

    let mut diagnostics = DiagnosticBag::new();

    for crate::body::KeptValue { suspension, storage } in kept {
        let data = unit.storage(*storage).expect("a kept value belongs to its body");
        let block = unit.block(*suspension).expect("a suspension belongs to its body");
        let definition = span(data.source());

        diagnostics.add(
            Diagnostic::new(
                DiagnosticId::from_index(diagnostics.len()),
                DiagnosticKind::CheckingValueKeptAcrossAwait,
                SeverityKind::Error,
            )
            .with_primary_span(definition)
            .with_label(DiagnosticLabel::primary(DiagnosticLabelKind::KeptAcrossAwait, definition))
            .with_arg(DiagnosticArg::actual_type(diagnostic_type(request.context(), data.ty())?))
            .with_related_location(DiagnosticRelatedLocation::new(
                DiagnosticRelatedLocationKind::Suspension,
                span(block.terminator().source()),
            ))
            .with_note(DiagnosticNote::new(DiagnosticNoteKind::EndValueBeforeAwait)),
        );
    }

    Ok(diagnostics)
}

/// Reports the values that a body moves out through a raw pointer and doesn't put back in time, at each move.
pub fn unrestored_move_diagnostics<C: CheckerRequestContext + ?Sized>(
    request: CheckerUnitView<'_, C>,
    unrestored: &[UnrestoredMove],
) -> CheckerQueryResult<DiagnosticBag, C::UpstreamError> {
    let mut diagnostics = DiagnosticBag::new();

    for UnrestoredMove { moved, needed, ty } in unrestored {
        let span = request.source(*moved).span();

        let mut diagnostic = Diagnostic::new(
            DiagnosticId::from_index(diagnostics.len()),
            DiagnosticKind::CheckingUnrestoredRawMove,
            SeverityKind::Error,
        )
        .with_primary_span(span)
        .with_label(DiagnosticLabel::primary(DiagnosticLabelKind::RawMove, span))
        .with_arg(DiagnosticArg::actual_type(diagnostic_type(request.context(), *ty)?));

        if let Some(needed) = needed
            .map(|needed| request.source(needed).span())
            .filter(|needed| *needed != span)
        {
            diagnostic = diagnostic.with_related_location(DiagnosticRelatedLocation::new(
                DiagnosticRelatedLocationKind::MovedValueNeeded,
                needed,
            ));
        }

        diagnostics.add(diagnostic.with_note(DiagnosticNote::new(DiagnosticNoteKind::WriteMovedValueBack)));
    }

    Ok(diagnostics)
}

/// A place in a default value that changes an earlier by-value argument, or a borrow through which it can change.
pub struct ArgumentChange<'unit> {
    /// Where the default value changes or borrows it.
    pub source: &'unit bray_ir::MirSourceAnchor,
    /// The type of the argument.
    pub ty: bray_symbols::TypeId,
}

/// Reports where a default value can change a by-value argument. The call has already checked the argument, and what a
/// borrow of it changes later wouldn't reach the value that the callable gets.
pub fn argument_change_diagnostics<C: CheckerRequestContext + ?Sized>(
    request: CheckerUnitView<'_, C>,
    changes: &[ArgumentChange<'_>],
) -> CheckerQueryResult<DiagnosticBag, C::UpstreamError> {
    let mut diagnostics = DiagnosticBag::new();

    for change in changes {
        let bray_ir::MirSourceAnchor::Source(source) = change.source else {
            panic!("only source changes an argument in a default value, not {:?}", change.source);
        };

        let span = request.source(source.source_anchor()).span();

        diagnostics.add(
            Diagnostic::new(
                DiagnosticId::from_index(diagnostics.len()),
                DiagnosticKind::CheckingDefaultChangesArgument,
                SeverityKind::Error,
            )
            .with_primary_span(span)
            .with_label(DiagnosticLabel::primary(DiagnosticLabelKind::ArgumentChange, span))
            .with_arg(DiagnosticArg::actual_type(diagnostic_type(request.context(), change.ty)?))
            .with_note(DiagnosticNote::new(DiagnosticNoteKind::TakeDefaultSourceByBorrow)),
        );
    }

    Ok(diagnostics)
}

/// Reports where a body hands generic code a function that may store a borrow where that code can't see it.
pub fn hidden_callable_store_diagnostics<C: CheckerRequestContext + ?Sized>(
    request: CheckerUnitView<'_, C>,
    sources: &[&bray_ir::MirSourceAnchor],
) -> DiagnosticBag {
    let mut diagnostics = DiagnosticBag::new();

    for source in sources {
        let bray_ir::MirSourceAnchor::Source(source) = source else {
            panic!("only source hands over a function, not {source:?}");
        };

        let span = request.source(source.source_anchor()).span();

        diagnostics.add(
            Diagnostic::new(
                DiagnosticId::from_index(diagnostics.len()),
                DiagnosticKind::CheckingHiddenCallableStore,
                SeverityKind::Error,
            )
            .with_primary_span(span)
            .with_label(DiagnosticLabel::primary(DiagnosticLabelKind::HiddenCallableStore, span))
            .with_note(DiagnosticNote::new(DiagnosticNoteKind::LimitCallableWrites)),
        );
    }

    diagnostics
}

/// A borrow of a part of a packed value whose place isn't aligned for its type.
pub struct MisalignedBorrow<'unit> {
    /// Where the body borrows.
    pub source: &'unit bray_ir::MirSourceAnchor,
    /// The type of the borrowed part.
    pub ty: bray_symbols::TypeId,
}

/// Reports the borrows of packed fields and payload components that aren't aligned for their types.
pub fn misaligned_borrow_diagnostics<C: CheckerRequestContext + ?Sized>(
    request: CheckerUnitView<'_, C>,
    misaligned: &[MisalignedBorrow<'_>],
) -> CheckerQueryResult<DiagnosticBag, C::UpstreamError> {
    let mut diagnostics = DiagnosticBag::new();

    for borrow in misaligned {
        let bray_ir::MirSourceAnchor::Source(source) = borrow.source else {
            panic!("only source borrows a part of a packed value, not {:?}", borrow.source);
        };

        let span = request.source(source.source_anchor()).span();

        diagnostics.add(
            Diagnostic::new(
                DiagnosticId::from_index(diagnostics.len()),
                DiagnosticKind::CheckingMisalignedPackedBorrow,
                SeverityKind::Error,
            )
            .with_primary_span(span)
            .with_label(DiagnosticLabel::primary(DiagnosticLabelKind::MisalignedPackedBorrow, span))
            .with_arg(DiagnosticArg::actual_type(diagnostic_type(request.context(), borrow.ty)?))
            .with_note(DiagnosticNote::new(DiagnosticNoteKind::CopyPackedValueBeforeBorrow)),
        );
    }

    Ok(diagnostics)
}

/// Reports the values that end on a successful exit although their end can return an error that no code receives or, in
/// a synchronous body, has to wait. Each value comes with whether its end only has to wait.
pub fn unfinished_end_diagnostics<C: CheckerRequestContext + ?Sized>(
    request: CheckerUnitView<'_, C>,
    unit: &bray_ir::MirUnit,
    unfinished: &[(crate::body::UnfinishedEnd, bool)],
) -> CheckerQueryResult<DiagnosticBag, C::UpstreamError> {
    let mut diagnostics = DiagnosticBag::new();

    for (crate::body::UnfinishedEnd { exit, place, .. }, waits) in unfinished {
        let operation = unit.operation(*exit).expect("an exit belongs to its body");

        let bray_ir::MirSourceAnchor::Source(source) = operation.source() else {
            panic!("the exit of an unfinished value has source, but it is {:?}", operation.source());
        };

        let span = request.source(source.source_anchor()).span();

        let (kind, note) = match waits {
            true => (
                DiagnosticKind::CheckingAsyncFinalizationOutsideAsyncCallable,
                DiagnosticNoteKind::FinishBeforeSynchronousEnd,
            ),
            false => (
                DiagnosticKind::CheckingUnresolvedFinalization,
                DiagnosticNoteKind::ResolveFinalization,
            ),
        };

        diagnostics.add(
            Diagnostic::new(DiagnosticId::from_index(diagnostics.len()), kind, SeverityKind::Error)
                .with_arg(DiagnosticArg::actual_type(diagnostic_type(request.context(), place.ty())?))
                .with_primary_span(span)
                .with_label(DiagnosticLabel::primary(DiagnosticLabelKind::UnresolvedFinalization, span))
                .with_note(DiagnosticNote::new(note)),
        );
    }

    Ok(diagnostics)
}

/// Reports the values with whole-value lifecycle behavior that may end without a part, at each partial move that leaves
/// one so.
pub fn incomplete_end_diagnostics<C: CheckerRequestContext + ?Sized>(
    request: CheckerUnitView<'_, C>,
    storage: &StoragePlan,
    incomplete: &[crate::body::IncompleteEnd],
) -> CheckerQueryResult<DiagnosticBag, C::UpstreamError> {
    let mut diagnostics = DiagnosticBag::new();

    for crate::body::IncompleteEnd { origin, ty } in incomplete {
        let span = request.source(origin_source(storage, *origin)).span();

        diagnostics.add(
            Diagnostic::new(
                DiagnosticId::from_index(diagnostics.len()),
                DiagnosticKind::CheckingIncompleteLifecycleStorage,
                SeverityKind::Error,
            )
            .with_primary_span(span)
            .with_label(DiagnosticLabel::primary(DiagnosticLabelKind::IncompleteLifecycleStorage, span))
            .with_arg(DiagnosticArg::actual_type(diagnostic_type(request.context(), *ty)?))
            .with_note(DiagnosticNote::new(DiagnosticNoteKind::RestoreMovedPart)),
        );
    }

    Ok(diagnostics)
}

/// Returns the source of the operation that makes a body reject something.
fn origin_source(storage: &StoragePlan, origin: RejectionOrigin) -> BoundSourceAnchor {
    match origin {
        RejectionOrigin::Access(access) => storage.access(access).expect("a move keeps its planned access").source(),
        RejectionOrigin::Source(source) => source,
    }
}

/// Returns the purpose that a message gives an access, from what the access does to its place.
const fn effect_purpose(effect: MirPlaceEffect) -> StorageAccessPurpose {
    match effect {
        MirPlaceEffect::Read | MirPlaceEffect::Measure => StorageAccessPurpose::Read,
        MirPlaceEffect::Move => StorageAccessPurpose::Move,
        MirPlaceEffect::Borrow(kind) => StorageAccessPurpose::Borrow(kind),
        MirPlaceEffect::Initialize | MirPlaceEffect::Assign => StorageAccessPurpose::Assignment,
        MirPlaceEffect::Update | MirPlaceEffect::End => StorageAccessPurpose::Write,
    }
}

/// Returns the label that marks the rejected access, and the hint that says how to make it valid when the way isn't
/// obvious.
fn storage_access_label_and_hint(kind: DiagnosticKind) -> (DiagnosticLabelKind, Option<DiagnosticNoteKind>) {
    match kind {
        DiagnosticKind::CheckingUseOfMovedStorage => (DiagnosticLabelKind::MovedStorageUse, None),
        DiagnosticKind::CheckingConflictingBorrow => (
            DiagnosticLabelKind::ConflictingBorrowOperation,
            Some(DiagnosticNoteKind::FinishBorrowBeforeAccess),
        ),
        DiagnosticKind::CheckingMissingMutationAuthority => (
            DiagnosticLabelKind::MissingMutationAuthority,
            Some(DiagnosticNoteKind::MakeStorageMutable),
        ),
        DiagnosticKind::CheckingMissingStorageOwnership => (
            DiagnosticLabelKind::MissingStorageOwnership,
            Some(DiagnosticNoteKind::TakeOwnershipOrCopy),
        ),
        DiagnosticKind::CheckingUnsizedValue => (
            DiagnosticLabelKind::UnsizedValue,
            Some(DiagnosticNoteKind::BorrowUnsizedStorage),
        ),
        DiagnosticKind::CheckingInactiveUnionPayload => (
            DiagnosticLabelKind::InactiveUnionPayload,
            Some(DiagnosticNoteKind::CheckActiveVariant),
        ),
        DiagnosticKind::CheckingAbsentNullableValue => (
            DiagnosticLabelKind::AbsentNullableValue,
            Some(DiagnosticNoteKind::CheckValuePresence),
        ),
        _ => unreachable!("a rejected storage access has a label: {kind:?}"),
    }
}

/// Describes an access as the argument of a diagnostic.
fn diagnostic_storage_access<C: CheckerRequestContext + ?Sized>(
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

    let reached_type = diagnostic_type(request.context(), access.reached_type())?;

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
        Some(
            StorageIdentity::Parameter(_)
            | StorageIdentity::ContractParameter(_)
            | StorageIdentity::Entry(EntryInput::Parameter(_) | EntryInput::Local(_)),
        ) => DiagnosticStorageRoot::Parameter,
        Some(StorageIdentity::Receiver(_) | StorageIdentity::Entry(EntryInput::Receiver(_))) => {
            DiagnosticStorageRoot::Receiver
        }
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
        StorageProjection::Element(_)
        | StorageProjection::ElementFromInput(_)
        | StorageProjection::AnyElement
        | StorageProjection::AddressElement(_) => DiagnosticStorageProjection::IndexedElement,
        StorageProjection::AddressRange { .. } => {
            DiagnosticStorageProjection::SliceRange { has_start: true, has_end: true }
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
