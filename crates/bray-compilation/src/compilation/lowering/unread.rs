//! Warnings about stored values that a body never reads.

use std::collections::BTreeSet;

use bray_bound_tree::{BoundPatternKind, BoundUnitKey};
use bray_checker::flow::unread_stores;
use bray_diagnostics::{
    Diagnostic, DiagnosticBag, DiagnosticKind, DiagnosticLabel, DiagnosticLabelKind, DiagnosticNote,
    DiagnosticNoteKind, SeverityKind,
};
use bray_ir::MirUnit;

use super::super::Compilation;
use crate::fact::{CancellationToken, FactQueryError};

impl Compilation {
    pub(super) fn unread_store_warnings(
        &self,
        key: &BoundUnitKey,
        mir: &MirUnit,
        cancellation: &CancellationToken,
    ) -> Result<DiagnosticBag, FactQueryError> {
        let mut warnings = DiagnosticBag::new();
        let stores = unread_stores(mir);

        if stores.is_empty() {
            return Ok(warnings);
        }

        let bound = self.bound_unit_with_cancellation(key.clone(), cancellation)?;

        let names = bound
            .result()
            .value()
            .tree()
            .patterns()
            .filter(|(_, pattern)| pattern.kind() == BoundPatternKind::Binding)
            .map(|(_, pattern)| pattern.origin())
            .collect::<BTreeSet<_>>();

        for store in stores {
            // A discarded value and the result of an expression have a storage as well, but no name.
            if !store.is_parameter && !names.contains(&store.variable) {
                continue;
            }

            // Code that a type declares runs when the value ends, so the value has a use.
            if self.has_declared_end(store.ty, cancellation)? {
                continue;
            }

            let span = store.origin.source_anchor().span();

            warnings.add(
                Diagnostic::new(DiagnosticKind::CheckingUnreadStore, SeverityKind::Warning)
                    .with_primary_span(span)
                    .with_label(DiagnosticLabel::primary(DiagnosticLabelKind::UnreadStore, span))
                    .with_note(DiagnosticNote::new(DiagnosticNoteKind::RemoveUnreadStore)),
            );
        }

        Ok(warnings)
    }
}
