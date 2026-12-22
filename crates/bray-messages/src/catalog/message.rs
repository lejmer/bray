use bray_base::StableDigestHasher;
use bray_diagnostics::{
    DiagnosticKind, DiagnosticLabelKind, DiagnosticNoteKind, DiagnosticRelatedLocationKind, DiagnosticSuggestionKind,
    SeverityKind,
};
use std::hash::Hasher;

use super::{MessageTemplate, english};

/// One message that every message catalog translates.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub(crate) enum CatalogMessage {
    Diagnostic(DiagnosticKind),
    Label(DiagnosticLabelKind),
    Note(DiagnosticNoteKind),
    RelatedLocation(DiagnosticRelatedLocationKind),
    RelatedLocationHeading,
    Severity(SeverityKind),
    Suggestion(DiagnosticSuggestionKind),
}

impl CatalogMessage {
    pub(crate) fn all() -> impl Iterator<Item = Self> {
        let diagnostics = DiagnosticKind::ALL.iter().copied().map(Self::Diagnostic);
        let labels = DiagnosticLabelKind::ALL.iter().copied().map(Self::Label);
        let notes = DiagnosticNoteKind::ALL.iter().copied().map(Self::Note);
        let related_locations = DiagnosticRelatedLocationKind::ALL.iter().copied().map(Self::RelatedLocation);
        let severities = SeverityKind::ALL.iter().copied().map(Self::Severity);
        let suggestions = DiagnosticSuggestionKind::ALL.iter().copied().map(Self::Suggestion);

        diagnostics
            .chain(labels)
            .chain(notes)
            .chain(related_locations)
            .chain([Self::RelatedLocationHeading])
            .chain(severities)
            .chain(suggestions)
    }

    /// Returns the name that identifies this message in a catalog file.
    pub(crate) fn key(self) -> String {
        match self {
            Self::Diagnostic(kind) => format!("diagnostic.{}", kind.as_str()),
            Self::Label(kind) => format!("label.{}", kind.as_str()),
            Self::Note(kind) => format!("note.{}", kind.as_str()),
            Self::RelatedLocation(kind) => format!("related_location.{}", kind.as_str()),
            Self::RelatedLocationHeading => "related_location_heading".to_owned(),
            Self::Severity(kind) => format!("severity.{}", kind.as_str()),
            Self::Suggestion(kind) => format!("suggestion.{}", kind.as_str()),
        }
    }

    /// Returns the built-in English template, which also defines the arguments of this message.
    pub(crate) const fn english(self) -> MessageTemplate {
        match self {
            Self::Diagnostic(kind) => english::diagnostic_template(kind),
            Self::Label(kind) => english::label_template(kind),
            Self::Note(kind) => english::note_template(kind),
            Self::RelatedLocation(kind) => english::related_location_template(kind),
            Self::RelatedLocationHeading => english::related_location_heading_template(),
            Self::Severity(kind) => english::severity_template(kind),
            Self::Suggestion(kind) => english::suggestion_template(kind),
        }
    }
}

impl bray_diagnostics::DiagnosticNameSource for CatalogMessage {
    fn diagnostic_name(&self) -> std::borrow::Cow<'_, str> {
        self.key().into()
    }
}

/// Returns the revision of all messages and their arguments. It changes when a translation of the previous set of
/// messages no longer fits, and stays the same when only English wording changes.
pub(super) fn message_set_revision() -> u32 {
    let mut signatures = CatalogMessage::all()
        .map(|message| {
            let mut signature = message.key();

            for argument in message.english().argument_names() {
                signature.push(' ');
                signature.push_str(argument.as_str());
            }

            signature
        })
        .collect::<Vec<_>>();

    signatures.sort_unstable();

    let mut hasher = StableDigestHasher::new();

    for signature in signatures {
        hasher.write(signature.as_bytes());
        hasher.write(b"\n");
    }

    let [first, second, third, fourth, ..] = hasher.finalize();

    u32::from_le_bytes([first, second, third, fourth])
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::CatalogMessage;

    #[test]
    fn every_message_has_its_own_key() {
        let mut keys = HashSet::new();

        for message in CatalogMessage::all() {
            assert!(keys.insert(message.key()), "{message:?}");
        }
    }
}
