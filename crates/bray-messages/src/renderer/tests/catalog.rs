use bray_diagnostics::{
    Diagnostic, DiagnosticArg, DiagnosticArgName, DiagnosticId, DiagnosticIoErrorKind, DiagnosticKind,
    DiagnosticLabelKind, DiagnosticNote, DiagnosticNoteKind, DiagnosticRelatedLocationKind, DiagnosticSourceInput,
    DiagnosticSourceInputOrigin, DiagnosticSuggestionKind, SeverityKind,
};

use crate::catalog::{
    MessageCatalog, MessageTemplate, MessageTemplatePart, forbidden_internal_term, forbidden_ordinary_diagnostic_term,
    vague_predicate,
};
use crate::renderer::DiagnosticRenderer;
use crate::{DiagnosticLocale, RenderedDiagnosticNoteKind};

/// Arguments that identify the construct a vague predicate such as `invalid` applies to.
///
/// Names, identities, paths, types, and source spellings identify a construct directly. The
/// structured causes listed here identify the affected symbol, record, or overload arm.
const CONSTRUCT_NAMING_ARGUMENTS: &[DiagnosticArgName] = &[
    DiagnosticArgName::ActualProductIdentity,
    DiagnosticArgName::ActualType,
    DiagnosticArgName::ArtifactOrdinal,
    DiagnosticArgName::ArtifactPath,
    DiagnosticArgName::CallableOverloadProblem,
    DiagnosticArgName::Character,
    DiagnosticArgName::DeclarationName,
    DiagnosticArgName::FilePath,
    DiagnosticArgName::ImplementationOverloadProblem,
    DiagnosticArgName::InputIndex,
    DiagnosticArgName::InterfaceRecordIndex,
    DiagnosticArgName::InterfaceSemanticProblem,
    DiagnosticArgName::InterfaceSymbolGraphProblem,
    DiagnosticArgName::MemoryOperation,
    DiagnosticArgName::ReferencedName,
    DiagnosticArgName::SourceInput,
    DiagnosticArgName::TargetTriple,
    DiagnosticArgName::TokenText,
];

#[test]
fn primary_templates_render_every_required_contract_argument() {
    let renderer = DiagnosticRenderer::english();

    for &kind in DiagnosticKind::ALL {
        let required = kind.quality_contract().primary_message_args();
        let rendered = renderer.diagnostic_argument_names(kind);

        assert!(
            required.iter().all(|name| rendered.contains(name)),
            "{kind:?} primary template omits required context: required {required:?}, rendered {rendered:?}",
        );
    }
}

#[test]
fn renderer_renders_every_diagnostic_kind() {
    for &locale in DiagnosticLocale::ALL {
        render_every_diagnostic_kind(DiagnosticRenderer::new(locale));
    }
}

// A diagnostic renders only with the arguments its templates name, so this checks the templates' own text.
fn render_every_diagnostic_kind(renderer: DiagnosticRenderer) {
    let catalog = MessageCatalog::new(renderer.locale());

    for &kind in DiagnosticKind::ALL {
        let template = catalog.diagnostic_template(kind);

        assert!(!template.parts().is_empty(), "{kind:?}");

        let message = template_text(template);

        if let Some(predicate) = vague_predicate(&message) {
            let arguments = renderer.diagnostic_argument_names(kind);

            assert!(
                arguments.iter().any(|name| CONSTRUCT_NAMING_ARGUMENTS.contains(name)),
                "{kind:?} primary message uses {predicate:?} without naming the affected construct: {message:?}",
            );
        }

        let components = [
            ("primary", message),
            (
                "label",
                template_text(catalog.label_template(DiagnosticLabelKind::InvalidCharacter)),
            ),
            (
                "note",
                template_text(catalog.note_template(DiagnosticNoteKind::SourceFileMustBeReadable)),
            ),
            (
                "related location",
                template_text(catalog.related_location_template(DiagnosticRelatedLocationKind::FirstDeclaration)),
            ),
            (
                "suggestion",
                template_text(catalog.suggestion_template(DiagnosticSuggestionKind::FormatSource)),
            ),
        ];

        for (component, message) in components {
            assert!(
                !message.contains([';', '—']),
                "{kind:?} {component} uses prohibited prose punctuation: {message:?}"
            );

            let forbidden = if kind.as_str().starts_with("inspection_") {
                forbidden_internal_term(&message)
            } else {
                forbidden_ordinary_diagnostic_term(&message)
            };

            assert_eq!(
                forbidden,
                None,
                "{:?} {kind:?} {component} exposes compiler implementation language: {message:?}",
                renderer.locale(),
            );
        }
    }
}

/// Joins a template's literal text, with a space where each argument renders.
fn template_text(template: MessageTemplate) -> String {
    template
        .parts()
        .iter()
        .map(|part| match part {
            MessageTemplatePart::Text(text) => text,
            MessageTemplatePart::Arg(_) => " ",
        })
        .collect()
}

#[test]
fn primary_messages_never_contain_recovery_instructions() {
    let renderer = DiagnosticRenderer::english();

    for &kind in DiagnosticKind::ALL {
        assert!(
            !renderer.primary_message_contains_recovery_instruction(kind),
            "{kind:?} must put recovery guidance in a typed note or suggestion"
        );
    }
}

#[test]
fn renderer_renders_diagnostic_messages_from_structured_catalog() {
    let diagnostic = Diagnostic::new(DiagnosticId::new(7), DiagnosticKind::SourceFileReadFailed, SeverityKind::Error)
        .with_arg(DiagnosticArg::source_input(DiagnosticSourceInput::new(
            0,
            bray_source::SourceInputKind::File,
            DiagnosticSourceInputOrigin::File("main.bray".into()),
        )))
        .with_arg(DiagnosticArg::io_error_kind(DiagnosticIoErrorKind::NotFound))
        .with_note(DiagnosticNote::new(DiagnosticNoteKind::SourceFileMustBeReadable));

    let rendered = DiagnosticRenderer::english().render(&diagnostic);

    assert_eq!(rendered.id(), DiagnosticId::new(7));
    assert_eq!(rendered.kind(), DiagnosticKind::SourceFileReadFailed);
    assert_eq!(rendered.severity(), SeverityKind::Error);

    assert_eq!(rendered.message(), "could not read file source input 0 at main.bray: not found");

    let [note] = rendered.notes() else {
        panic!("expected one rendered note: {rendered:?}");
    };

    assert_eq!(note.kind(), DiagnosticNoteKind::SourceFileMustBeReadable);
    assert_eq!(note.rendered_kind(), RenderedDiagnosticNoteKind::Help);

    assert_eq!(note.message(), "source files must be readable before compilation");
}
