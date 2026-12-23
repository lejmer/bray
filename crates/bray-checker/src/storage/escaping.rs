use bray_diagnostics::{
    Diagnostic, DiagnosticArg, DiagnosticBag, DiagnosticKind, DiagnosticLabel, DiagnosticLabelKind, DiagnosticNote,
    DiagnosticNoteKind, DiagnosticRelatedLocation, DiagnosticRelatedLocationKind, SeverityKind,
};
use bray_source::SourceSpan;
use bray_symbols::StaticSymbolId;

use super::diagnostic::diagnostic_symbol_name;
use crate::flow::{BorrowExit, BorrowLimit, EscapingBorrow};
use crate::diagnostic::escaping_storage_dependency_diagnostic;
use crate::{CheckerQueryResult, CheckerRequestContext, CheckerUnitView};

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
        let source = request.source(*source).span();
        let storage = position.and_then(&input).unwrap_or_else(|| request.source(*storage).span());

        let (kind, note) = match (limit, exit) {
            (BorrowLimit::Static { declaration, .. }, BorrowExit::Storage) => {
                diagnostics.add(stored_static_diagnostic(request, source, *declaration)?);

                continue;
            }
            (BorrowLimit::Static { declaration, is_borrowed }, _) => {
                diagnostics.add(unnamed_static_diagnostic(request, source, *declaration, *is_borrowed)?);

                continue;
            }
            (_, BorrowExit::External) => (
                DiagnosticKind::CheckingInputBorrowStoredOutside,
                DiagnosticNoteKind::StoreValueWithoutBorrows,
            ),
            (BorrowLimit::External, BorrowExit::Storage) => {
                diagnostics.add(external_diagnostic(
                    source,
                    DiagnosticKind::CheckingStoredExternalBorrow,
                    DiagnosticLabelKind::StoredBorrow,
                    DiagnosticNoteKind::ReturnExternalBorrow,
                ));

                continue;
            }
            (BorrowLimit::External, _) => {
                diagnostics.add(external_diagnostic(
                    source,
                    DiagnosticKind::CheckingUnnamedExternalInResult,
                    DiagnosticLabelKind::ExternalStorageResult,
                    DiagnosticNoteKind::NameExternalInBorrows,
                ));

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
                diagnostics.add(escaping_storage_dependency_diagnostic(source, storage));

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
            BorrowExit::External | BorrowExit::Circle | BorrowExit::Hidden | BorrowExit::Part => (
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
            Diagnostic::new(kind, SeverityKind::Error)
                .with_primary_span(source)
                .with_label(DiagnosticLabel::primary(label, source))
                .with_related_location(DiagnosticRelatedLocation::new(related, storage))
                .with_note(DiagnosticNote::new(note)),
        );
    }

    Ok(diagnostics)
}

/// Creates an error for a borrow through which code can change storage outside the program.
fn external_diagnostic(
    source: SourceSpan,
    kind: DiagnosticKind,
    label: DiagnosticLabelKind,
    note: DiagnosticNoteKind,
) -> Diagnostic {
    Diagnostic::new(kind, SeverityKind::Error)
        .with_primary_span(source)
        .with_label(DiagnosticLabel::primary(label, source))
        .with_note(DiagnosticNote::new(note))
}

/// Creates the error for a result through which code can change a static that the declaration doesn't name.
fn unnamed_static_diagnostic<C: CheckerRequestContext + ?Sized>(
    request: CheckerUnitView<'_, C>,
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
        Diagnostic::new(DiagnosticKind::CheckingUnnamedStaticInResult, SeverityKind::Error)
            .with_primary_span(source)
            .with_label(DiagnosticLabel::primary(DiagnosticLabelKind::ChangeableStaticResult, source))
            .with_arg(DiagnosticArg::referenced_name(name.clone()))
            .with_note(DiagnosticNote::new(note).with_arg(DiagnosticArg::referenced_name(name))),
    )
}

/// Creates the error for a borrow in storage of a caller through which code can change a static.
fn stored_static_diagnostic<C: CheckerRequestContext + ?Sized>(
    request: CheckerUnitView<'_, C>,
    source: SourceSpan,
    declaration: StaticSymbolId,
) -> CheckerQueryResult<Diagnostic, C::UpstreamError> {
    let name = diagnostic_symbol_name(request, declaration.into())?;

    Ok(Diagnostic::new(DiagnosticKind::CheckingStoredStaticBorrow, SeverityKind::Error)
        .with_primary_span(source)
        .with_label(DiagnosticLabel::primary(DiagnosticLabelKind::StoredBorrow, source))
        .with_arg(DiagnosticArg::referenced_name(name.clone()))
        .with_note(
            DiagnosticNote::new(DiagnosticNoteKind::ReturnStaticBorrow).with_arg(DiagnosticArg::referenced_name(name)),
        ))
}
