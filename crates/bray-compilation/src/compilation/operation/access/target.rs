use bray_binder::BindingQueryContext;
use bray_compiler_known::RepresentationRole;
use bray_diagnostics::{
    Diagnostic, DiagnosticArg, DiagnosticBag, DiagnosticId, DiagnosticKind, DiagnosticLabel, DiagnosticLabelKind,
    DiagnosticNote, DiagnosticNoteKind, SeverityKind,
};
use bray_source::SourceSpan;
use bray_symbols::{TypeData, TypeId};

use crate::compilation::Compilation;
use crate::compilation::binder::CompilationBindingContext;
use crate::compilation::checker::CompilationCheckerContext;
use crate::fact::FactQueryError;

use super::super::model::{OperationSite, SemanticResolution};

impl Compilation {
    /// Types `receiver.*` as the target of the borrow, box or raw data pointer that the receiver holds.
    pub(super) fn resolve_target_selection(
        &self,
        site: &OperationSite<'_, '_>,
        receiver_type: TypeId,
        diagnostics: &mut DiagnosticBag,
    ) -> Result<Option<SemanticResolution>, FactQueryError> {
        let binding_context = site.binding_context;
        let receiver_type = self.resolve_contextual_self_type(binding_context, receiver_type, diagnostics)?;

        let values = binding_context.semantic_values();

        match values.type_data(receiver_type) {
            TypeData::Borrow { target, .. } | TypeData::OwnedIndirection { target, .. } => {
                Ok(Some(SemanticResolution::new(site.expression, *target, [], None)))
            }
            // The target of a raw data pointer is a raw place.
            TypeData::Named { definition, .. }
                if crate::compilation::foreign::compiler_known_representation(self, *definition)
                    == Some(RepresentationRole::RawPointer) =>
            {
                let target = self
                    .available_compiler_known_symbols()
                    .unary_representation_argument(values, RepresentationRole::RawPointer, receiver_type)
                    .expect("a raw data pointer keeps the type that it points to");

                Ok(Some(SemanticResolution::new(site.expression, target, [], None)))
            }
            _ => {
                let anchor = site
                    .unit
                    .view()
                    .expression(site.expression)
                    .expect("a target selection retains its expression")
                    .origin()
                    .source_anchor()
                    .syntax();

                let span = SourceSpan::new(anchor.source_id(), anchor.range());

                diagnostics.add(target_selection_error(binding_context, span, receiver_type)?);

                Ok(None)
            }
        }
    }
}

/// Returns the error for `.*` on a value of a type that is neither a borrow nor a box.
pub(in crate::compilation) fn target_selection_error(
    binding_context: &CompilationBindingContext<'_>,
    span: SourceSpan,
    ty: TypeId,
) -> Result<Diagnostic, FactQueryError> {
    let context = CompilationCheckerContext::new(*binding_context);
    let actual = bray_checker::diagnostic_type(&context, ty)?;

    Ok(Diagnostic::new(
        DiagnosticId::new(span.range().start().bytes()),
        DiagnosticKind::CheckingTargetSelectionNeedsIndirection,
        SeverityKind::Error,
    )
    .with_primary_span(span)
    .with_label(DiagnosticLabel::primary(DiagnosticLabelKind::SelectionFailure, span))
    .with_arg(DiagnosticArg::actual_type(actual))
    .with_note(DiagnosticNote::new(DiagnosticNoteKind::TargetSelectionNeedsIndirection)))
}
