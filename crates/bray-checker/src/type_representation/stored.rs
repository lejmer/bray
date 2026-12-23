use bray_diagnostics::{
    Diagnostic, DiagnosticArg, DiagnosticKind, DiagnosticLabel, DiagnosticLabelKind, DiagnosticNote,
    DiagnosticNoteKind, DiagnosticStoredTypeProblem, SeverityKind,
};
use bray_source::SourceSpan;
use bray_symbols::{SemanticValueStore, TypeData, TypeId};

/// Whether a type is a slice or a trait view, which has no fixed size.
pub(crate) fn is_unsized(values: &SemanticValueStore, ty: TypeId) -> bool {
    matches!(values.type_data(ty), TypeData::Slice(_) | TypeData::TraitView(_))
}

/// Returns why no place can hold a value of a type: the type is or contains a slice or a trait view, whose size is only
/// known behind a borrow or a box. The fields of named types are checked where those types are declared.
pub fn stored_type_problem(values: &SemanticValueStore, ty: TypeId) -> Option<DiagnosticStoredTypeProblem> {
    let mut pending = vec![ty];

    while let Some(ty) = pending.pop() {
        match values.type_data(ty) {
            TypeData::Slice(_) => return Some(DiagnosticStoredTypeProblem::Slice),
            TypeData::TraitView(_) => return Some(DiagnosticStoredTypeProblem::TraitView),
            TypeData::Array { element, .. } | TypeData::Nullable(element) => pending.push(*element),
            TypeData::Tuple(elements) => pending.extend(elements.iter().copied()),
            TypeData::Borrow { target, .. } | TypeData::OwnedIndirection { target, .. } => {
                match values.type_data(*target) {
                    TypeData::Slice(element) => pending.push(*element),
                    TypeData::TraitView(_) => {}
                    _ => pending.push(*target),
                }
            }
            TypeData::Callable(callable) => {
                pending.extend(callable.parameters().iter().map(|parameter| parameter.ty()));
                pending.push(callable.result());
            }
            _ => {}
        }
    }

    None
}

/// Creates the error for a type that no place can hold.
pub fn invalid_stored_type_diagnostic(span: SourceSpan, problem: DiagnosticStoredTypeProblem) -> Diagnostic {
    let label = match problem {
        DiagnosticStoredTypeProblem::Slice | DiagnosticStoredTypeProblem::TraitView => {
            DiagnosticLabelKind::UnsizedValue
        }
        DiagnosticStoredTypeProblem::FlexibleArrayRequiresFinalCStructField
        | DiagnosticStoredTypeProblem::FlexibleArrayElementRequiresPlainCStorage
        | DiagnosticStoredTypeProblem::ContextualSelf
        | DiagnosticStoredTypeProblem::ReferencedTypeHasNoFiniteRepresentation => {
            DiagnosticLabelKind::InvalidTypeRepresentationContract
        }
    };

    Diagnostic::new(DiagnosticKind::CheckingInvalidStoredType, SeverityKind::Error)
        .with_primary_span(span)
        .with_label(DiagnosticLabel::primary(label, span))
        .with_arg(DiagnosticArg::stored_type_problem(problem))
        .with_note(DiagnosticNote::new(DiagnosticNoteKind::StoredTypeRequiresIndirection))
}
