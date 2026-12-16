use bray_binder::BindingQueryContext;
use bray_diagnostics::{
    Diagnostic, DiagnosticArg, DiagnosticBag, DiagnosticId, DiagnosticKind, DiagnosticLabel, DiagnosticLabelKind,
    DiagnosticNote, DiagnosticNoteKind, SeverityKind,
};
use bray_symbols::{TypeData, TypeId};

use crate::compilation::Compilation;
use crate::compilation::checker::CompilationCheckerContext;
use crate::fact::FactQueryError;

use super::super::model::{OperationSite, SemanticResolution};

impl Compilation {
    /// Types `receiver.*` as the target of the borrow or box that the receiver holds.
    pub(super) fn resolve_target_selection(
        &self,
        site: &OperationSite<'_, '_>,
        receiver_type: TypeId,
        diagnostics: &mut DiagnosticBag,
    ) -> Result<Option<SemanticResolution>, FactQueryError> {
        let binding_context = site.binding_context;
        let receiver_type = self.resolve_contextual_self_type(binding_context, receiver_type, diagnostics)?;

        match binding_context.semantic_values().type_data(receiver_type) {
            TypeData::Borrow { target, .. } | TypeData::OwnedIndirection { target, .. } => {
                Ok(Some(SemanticResolution::new(site.expression, *target, [], None)))
            }
            _ => {
                let context = CompilationCheckerContext::new(*binding_context);
                let actual = bray_checker::diagnostic_type(&context, receiver_type)?;

                let anchor = site
                    .unit
                    .view()
                    .expression(site.expression)
                    .expect("a target selection retains its expression")
                    .origin()
                    .source_anchor()
                    .syntax();

                let span = bray_source::SourceSpan::new(anchor.source_id(), anchor.range());

                diagnostics.add(
                    Diagnostic::new(
                        DiagnosticId::new(anchor.range().start().bytes()),
                        DiagnosticKind::CheckingTargetSelectionNeedsIndirection,
                        SeverityKind::Error,
                    )
                    .with_primary_span(span)
                    .with_label(DiagnosticLabel::primary(DiagnosticLabelKind::SelectionFailure, span))
                    .with_arg(DiagnosticArg::actual_type(actual))
                    .with_note(DiagnosticNote::new(DiagnosticNoteKind::TargetSelectionNeedsIndirection)),
                );

                Ok(None)
            }
        }
    }
}
