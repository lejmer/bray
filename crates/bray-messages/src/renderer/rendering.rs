use bray_diagnostics::{
    Diagnostic, DiagnosticArg, DiagnosticArgName, DiagnosticBag, DiagnosticKind, DiagnosticLabel, DiagnosticNote,
    DiagnosticNoteKind, DiagnosticProjectCommandFailure, DiagnosticRelatedLocation, DiagnosticRelatedLocationKind,
    DiagnosticSuggestion, DiagnosticSuggestionKind, SeverityKind,
};
use bray_source::{SourceLocation, SourceSpan};
use std::path::Path;

use crate::catalog::{
    CatalogMessage, MessageCatalog, MessageTemplatePart, english, format_condition, format_source_location,
    format_source_span, format_value,
};
use crate::locale::DiagnosticLocale;
use crate::rendered_diagnostic::{
    RenderedDiagnostic, RenderedDiagnosticLabel, RenderedDiagnosticNote, RenderedDiagnosticNoteKind,
    RenderedDiagnosticRelatedLocation, RenderedDiagnosticSuggestion,
};

/// Renderer for structured diagnostics in the language of one message catalog.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct DiagnosticRenderer {
    catalog: MessageCatalog,
}

impl DiagnosticRenderer {
    /// Creates a renderer for the built-in English messages.
    pub const fn english() -> Self {
        Self { catalog: MessageCatalog::English }
    }

    /// Creates a renderer for the best match between `requested` and the bundle of translated messages installed in
    /// `directory`.
    ///
    /// Requested locales are tried in order. Each one matches its exact tag first and then its less specific forms.
    /// English is built in, and it is also the result when nothing matches or no bundle is installed. An empty
    /// request selects English without reading any file.
    ///
    /// # Errors
    ///
    /// Returns an error when the bundle manifest or any catalog in it can't be read or violates its contract, whichever
    /// locale is requested.
    pub fn negotiate(
        directory: &Path,
        requested: &[DiagnosticLocale],
    ) -> Result<Self, DiagnosticProjectCommandFailure> {
        Ok(Self {
            catalog: MessageCatalog::negotiate(directory, requested)?,
        })
    }

    /// Renders one structured diagnostic.
    pub fn render(self, diagnostic: &Diagnostic) -> RenderedDiagnostic {
        let kind = diagnostic.kind();

        let labels = diagnostic.labels().iter().map(|label| self.render_label(kind, label)).collect();

        let notes = diagnostic.notes().iter().map(|note| self.render_note(kind, note)).collect();

        let related_locations = diagnostic
            .related_locations()
            .iter()
            .map(|location| self.render_related_location(kind, location))
            .collect();

        let suggestions = diagnostic
            .suggestions()
            .iter()
            .map(|suggestion| self.render_suggestion(kind, suggestion))
            .collect();

        RenderedDiagnostic::new(
            diagnostic,
            self.render_template(
                CatalogMessage::Diagnostic(kind),
                diagnostic.args(),
                kind,
                format_args!("primary message"),
            ),
            labels,
            notes,
            related_locations,
            suggestions,
        )
    }

    /// Renders all diagnostics in insertion order.
    pub fn render_bag(self, bag: &DiagnosticBag) -> Vec<RenderedDiagnostic> {
        bag.iter().map(|diagnostic| self.render(diagnostic)).collect()
    }

    /// Renders a contract condition as diagnostics show it, such as the report of a failed
    /// contract assertion without a message.
    pub fn render_condition(self, condition: &bray_diagnostics::DiagnosticCondition) -> String {
        format_condition(condition)
    }

    /// Renders a source span for terminal diagnostic output.
    pub fn render_source_span(self, span: SourceSpan) -> String {
        format_source_span(span)
    }

    /// Renders a resolved source location for terminal diagnostic output.
    pub fn render_source_location(self, location: SourceLocation<'_>) -> String {
        format_source_location(location)
    }

    /// Renders a severity heading for terminal diagnostic output.
    pub fn render_severity(self, severity: SeverityKind) -> String {
        self.render_heading(CatalogMessage::Severity(severity))
    }

    /// Renders a note heading for terminal diagnostic output.
    pub fn render_note_heading(self, kind: RenderedDiagnosticNoteKind) -> String {
        self.render_severity(match kind {
            RenderedDiagnosticNoteKind::Note => SeverityKind::Note,
            RenderedDiagnosticNoteKind::Help => SeverityKind::Help,
        })
    }

    /// Renders the heading for a supporting source location.
    pub fn render_related_location_heading(self) -> String {
        self.render_heading(CatalogMessage::RelatedLocationHeading)
    }

    /// Returns typed arguments referenced by a diagnostic's primary message template.
    pub fn diagnostic_argument_names(self, kind: DiagnosticKind) -> Vec<DiagnosticArgName> {
        self.catalog.template(CatalogMessage::Diagnostic(kind)).argument_names()
    }

    /// Returns whether the primary template contains recovery or next-action prose.
    ///
    /// This English-catalog guardrail complements semantic review. A primary diagnostic message
    /// identifies what failed and why. Recovery belongs in structured notes or suggestions.
    pub fn primary_message_contains_recovery_instruction(self, kind: DiagnosticKind) -> bool {
        self.catalog
            .template(CatalogMessage::Diagnostic(kind))
            .contains_recovery_instruction()
    }

    /// Returns typed arguments referenced by one note template.
    pub fn note_argument_names(self, kind: DiagnosticNoteKind) -> Vec<DiagnosticArgName> {
        self.catalog.template(CatalogMessage::Note(kind)).argument_names()
    }

    /// Returns typed arguments referenced by one related-location template.
    pub fn related_location_argument_names(self, kind: DiagnosticRelatedLocationKind) -> Vec<DiagnosticArgName> {
        self.catalog.template(CatalogMessage::RelatedLocation(kind)).argument_names()
    }

    /// Returns typed arguments referenced by one suggestion template.
    pub fn suggestion_argument_names(self, kind: DiagnosticSuggestionKind) -> Vec<DiagnosticArgName> {
        self.catalog.template(CatalogMessage::Suggestion(kind)).argument_names()
    }

    /// Returns every typed argument name consumed by an actually present rendered component.
    pub fn component_argument_names(self, diagnostic: &Diagnostic) -> Vec<DiagnosticArgName> {
        let messages = std::iter::once(CatalogMessage::Diagnostic(diagnostic.kind()))
            .chain(diagnostic.labels().iter().map(|label| CatalogMessage::Label(label.kind())))
            .chain(diagnostic.notes().iter().map(|note| CatalogMessage::Note(note.kind())))
            .chain(
                diagnostic
                    .related_locations()
                    .iter()
                    .map(|location| CatalogMessage::RelatedLocation(location.kind())),
            )
            .chain(
                diagnostic
                    .suggestions()
                    .iter()
                    .map(|suggestion| CatalogMessage::Suggestion(suggestion.kind())),
            );

        let mut names = messages
            .flat_map(|message| self.catalog.template(message).argument_names())
            .collect::<Vec<_>>();

        names.sort_unstable();
        names.dedup();

        names
    }

    fn render_label(self, kind: DiagnosticKind, label: &DiagnosticLabel) -> RenderedDiagnosticLabel {
        RenderedDiagnosticLabel::new(
            label.kind(),
            label.style(),
            label.span(),
            self.render_template(
                CatalogMessage::Label(label.kind()),
                label.args(),
                kind,
                format_args!("label {:?}", label.kind()),
            ),
        )
    }

    fn render_note(self, kind: DiagnosticKind, note: &DiagnosticNote) -> RenderedDiagnosticNote {
        RenderedDiagnosticNote::new(
            note.kind(),
            english::note_kind(note.kind()),
            self.render_template(
                CatalogMessage::Note(note.kind()),
                note.args(),
                kind,
                format_args!("note {:?}", note.kind()),
            ),
        )
    }

    fn render_related_location(
        self,
        kind: DiagnosticKind,
        location: &DiagnosticRelatedLocation,
    ) -> RenderedDiagnosticRelatedLocation {
        RenderedDiagnosticRelatedLocation::new(
            location.kind(),
            location.span(),
            self.render_template(
                CatalogMessage::RelatedLocation(location.kind()),
                location.args(),
                kind,
                format_args!("related location {:?}", location.kind()),
            ),
        )
    }

    fn render_suggestion(
        self,
        kind: DiagnosticKind,
        suggestion: &DiagnosticSuggestion,
    ) -> RenderedDiagnosticSuggestion {
        RenderedDiagnosticSuggestion::new(
            suggestion.kind(),
            suggestion.applicability(),
            suggestion.edits().to_vec(),
            self.render_template(
                CatalogMessage::Suggestion(suggestion.kind()),
                suggestion.args(),
                kind,
                format_args!("suggestion {:?}", suggestion.kind()),
            ),
        )
    }

    /// Renders one component of a `kind` diagnostic. A template argument that the component does not carry is a
    /// producer bug, which the diagnostic quality contract and producer tests are meant to catch.
    fn render_template(
        self,
        message: CatalogMessage,
        args: &[DiagnosticArg],
        kind: DiagnosticKind,
        component: std::fmt::Arguments<'_>,
    ) -> String {
        self.format_parts(message, |name| {
            let argument = args
                .iter()
                .find(|arg| arg.name() == name)
                .unwrap_or_else(|| panic!("{kind:?} diagnostic {component} lacks its template argument {name:?}"));

            format_value(argument.value())
        })
    }

    /// Renders a message that has no arguments.
    fn render_heading(self, message: CatalogMessage) -> String {
        self.format_parts(message, |name| panic!("{message:?} has no template argument {name:?}"))
    }

    fn format_parts(self, message: CatalogMessage, argument: impl Fn(DiagnosticArgName) -> String) -> String {
        let mut text = String::new();

        for part in self.catalog.template(message).parts() {
            match part {
                MessageTemplatePart::Text(part) => text.push_str(part),
                MessageTemplatePart::Arg(name) => text.push_str(&argument(*name)),
            }
        }

        text
    }
}
