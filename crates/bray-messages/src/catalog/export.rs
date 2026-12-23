use std::collections::HashMap;
use std::path::{Path, PathBuf};

use bray_diagnostics::{
    DiagnosticIoErrorKind, DiagnosticMessageCatalogProblem, DiagnosticName, DiagnosticProjectCommandFailure,
};
use serde::Serialize;

use crate::locale::DiagnosticLocale;

use super::bundle::{
    CatalogText, ENGLISH, FORMAT, MANIFEST_FILE_NAME, TranslatedArgument, TranslatedMessage, TranslatedPart,
    bundle_locales, catalog_path, load_translations, problem, validated_parts,
};
use super::message::message_set_revision;
use super::{CatalogMessage, MessageTemplatePart};

/// A bundle of translated messages brought up to date with the messages of this toolchain.
#[derive(Debug)]
pub struct MessageCatalogExport {
    files: Vec<(PathBuf, String)>,
    progress: Vec<TranslationProgress>,
}

/// How much of one translation is done.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TranslationProgress {
    /// Language of the translation.
    pub locale: DiagnosticLocale,
    /// Number of messages that a translation covers.
    pub messages: usize,
    /// Number of messages that have no valid translation.
    pub unfinished: usize,
    /// Catalog entries, as JSON, whose text the export leaves out because this toolchain has no such message.
    pub left_out: Vec<String>,
}

impl MessageCatalogExport {
    /// Updates every translation of the bundle in `directory` and adds the locales in `added`.
    ///
    /// A catalog lists every message with its English text. Existing translations of these messages are kept, even when
    /// they no longer fit. A message without a translation gets an empty one, which keeps the bundle invalid until it is
    /// translated. Translations of messages that no longer exist are left out and listed in the progress. Nothing is
    /// written.
    ///
    /// # Errors
    ///
    /// Returns an error when a file of the bundle can't be read or has another format, when a catalog translates one
    /// message more than once, and when `added` holds English, which is built in.
    pub fn new(
        directory: &Path,
        added: impl IntoIterator<Item = DiagnosticLocale>,
    ) -> Result<Self, DiagnosticProjectCommandFailure> {
        let manifest_path = directory.join(MANIFEST_FILE_NAME);
        let mut locales = bundle_locales(directory)?;

        for locale in added {
            if locale.as_str() == ENGLISH {
                return Err(problem(
                    &manifest_path,
                    DiagnosticMessageCatalogProblem::DuplicateLocale(DiagnosticName::of(&locale)),
                ));
            }

            if !locales.contains(&locale) {
                locales.push(locale);
            }
        }

        let manifest = ExportedManifest {
            format: FORMAT,
            message_set: message_set_revision(),
            locales: locales.iter().map(DiagnosticLocale::as_str).collect(),
        };

        let manifest = (manifest_path, file_text(&manifest));
        let mut files = Vec::with_capacity(locales.len() + 1);
        let mut progress = Vec::with_capacity(locales.len());

        for locale in locales {
            let path = catalog_path(directory, &locale);

            let (messages, left_out) = exported_messages(&path)?;

            files.push((path, file_text(&messages)));

            progress.push(TranslationProgress {
                locale,
                messages: messages.len(),
                unfinished: messages
                    .into_iter()
                    .map(ExportedMessage::has_valid_translation)
                    .filter(|valid| !valid)
                    .count(),
                left_out,
            });
        }

        // The manifest comes last, so that an interrupted write does not claim the new message set.
        files.push(manifest);

        Ok(Self { files, progress })
    }

    /// Returns the path and the content of each file of the bundle, in the order in which to write them.
    pub fn files(&self) -> &[(PathBuf, String)] {
        &self.files
    }

    /// Returns the progress of each translation, in the order of the bundle manifest.
    pub fn progress(&self) -> &[TranslationProgress] {
        &self.progress
    }
}

#[derive(Serialize)]
struct ExportedManifest<'locale> {
    format: u32,
    message_set: u32,
    locales: Vec<&'locale str>,
}

#[derive(Serialize)]
struct ExportedMessage {
    #[serde(skip)]
    identity: CatalogMessage,
    message: String,
    english: Vec<TranslatedPart>,
    text: Vec<TranslatedPart>,
}

impl ExportedMessage {
    fn has_valid_translation(self) -> bool {
        validated_parts(self.identity, self.text).is_ok()
    }
}

#[derive(Serialize)]
struct LeftOutMessage {
    message: String,
    text: Vec<TranslatedPart>,
}

/// Returns every message of this toolchain with the translation that the catalog at `path` has for it, and the
/// translations of other messages as JSON.
fn exported_messages(path: &Path) -> Result<(Vec<ExportedMessage>, Vec<String>), DiagnosticProjectCommandFailure> {
    let translations = match load_translations(path) {
        Err(DiagnosticProjectCommandFailure::Io { error: DiagnosticIoErrorKind::NotFound, .. }) => Vec::new(),
        result => result?,
    };

    let mut texts = HashMap::with_capacity(translations.len());

    for TranslatedMessage { message, text, .. } in translations {
        texts.entry(message.0).or_insert_with(Vec::new).push(text);
    }

    let messages = CatalogMessage::all()
        .map(|identity| {
            let message = identity.key();
            let mut translations = texts.remove(&message).unwrap_or_default();
            let text = translations.pop().unwrap_or_default();

            if !translations.is_empty() {
                return Err(problem(
                    path,
                    DiagnosticMessageCatalogProblem::DuplicateMessage(DiagnosticName::of(&identity)),
                ));
            }

            Ok(ExportedMessage {
                identity,
                message,
                english: english_parts(identity),
                text,
            })
        })
        .collect::<Result<_, _>>()?;

    Ok((messages, left_out_entries(texts)))
}

fn left_out_entries(texts: HashMap<String, Vec<Vec<TranslatedPart>>>) -> Vec<String> {
    let mut entries = texts
        .into_iter()
        .flat_map(|(message, texts)| {
            texts
                .into_iter()
                .map(move |text| LeftOutMessage { message: message.clone(), text })
        })
        .filter(|entry| !entry.text.is_empty())
        .map(|entry| serde_json::to_string(&entry).expect("catalog entries hold only text"))
        .collect::<Vec<_>>();

    entries.sort_unstable();

    entries
}

fn english_parts(message: CatalogMessage) -> Vec<TranslatedPart> {
    message
        .english()
        .parts()
        .iter()
        .map(|part| match part {
            MessageTemplatePart::Text(text) => TranslatedPart::Text((*text).to_owned()),
            MessageTemplatePart::Arg(name) => {
                TranslatedPart::Argument(TranslatedArgument { argument: CatalogText(name.as_str().to_owned()) })
            }
        })
        .collect()
}

fn file_text(content: &impl Serialize) -> String {
    let mut text = serde_json::to_string_pretty(content).expect("bundle files hold only text and numbers");

    text.push('\n');

    text
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use bray_diagnostics::{DiagnosticMessageCatalogProblem, DiagnosticProjectCommandFailure, SeverityKind};
    use serde_json::{Value, json};

    use super::{MessageCatalogExport, TranslationProgress};
    use crate::catalog::fixture::{catalog_path, manifest, translated, write_catalog, write_translated_bundle};
    use crate::catalog::{CatalogMessage, MessageCatalog};
    use crate::locale::DiagnosticLocale;
    use crate::test_support::{name, temporary_directory};

    const ERROR: CatalogMessage = CatalogMessage::Severity(SeverityKind::Error);

    #[test]
    fn a_new_translation_lists_every_message_without_text() {
        let directory = temporary_directory();
        let export = export(directory.path(), &["de"]);
        let messages = CatalogMessage::all().count();

        write(&export);

        assert_eq!(
            export.progress(),
            [TranslationProgress {
                locale: locale("de"),
                messages,
                unfinished: messages,
                left_out: Vec::new(),
            }]
        );

        assert_eq!(
            entry(
                &read(&catalog_path(directory.path(), "de")),
                "diagnostic.binding_unresolved_name"
            ),
            json!({
                "message": "diagnostic.binding_unresolved_name",
                "english": ["could not resolve ", {"argument": "referenced_name"}],
                "text": [],
            })
        );
    }

    #[test]
    fn an_unfinished_translation_is_not_a_valid_bundle() {
        let directory = temporary_directory();

        write(&export(directory.path(), &["de"]));

        assert!(matches!(
            MessageCatalog::negotiate(directory.path(), &[locale("de")]),
            Err(DiagnosticProjectCommandFailure::MessageCatalog {
                problem: DiagnosticMessageCatalogProblem::EmptyTranslation(_),
                ..
            })
        ));
    }

    #[test]
    fn an_updated_translation_keeps_its_text_and_stays_valid() {
        let directory = temporary_directory();

        write_translated_bundle(directory.path(), &["de", "fr"]);

        let before = read(&catalog_path(directory.path(), "de"));
        let export = export(directory.path(), &[]);

        write(&export);

        let after = read(&catalog_path(directory.path(), "de"));

        assert_eq!(
            entry(&after, "severity.error")["text"],
            entry(&before, "severity.error")["text"]
        );

        assert_eq!(
            export.progress().iter().map(|progress| progress.unfinished).collect::<Vec<_>>(),
            [0, 0]
        );

        MessageCatalog::negotiate(directory.path(), &[locale("fr")]).expect("the updated bundle must be valid");
    }

    #[test]
    fn an_update_adds_missing_messages_and_lists_the_unknown_ones_it_leaves_out() {
        let directory = temporary_directory();
        let mut messages = translated("de");

        messages.retain(|message| message["message"] != "severity.error");
        messages.push(json!({"message": "severity.removed", "text": ["entfernt ", {"argument": "source_input"}]}));
        messages.push(json!({"message": "severity.moved", "text": ["verschoben"]}));
        messages.push(json!({"message": "severity.never_translated", "text": []}));

        // The bundle still translates the messages of an earlier toolchain.
        write_bundle(directory.path(), 1, &messages);

        let export = export(directory.path(), &[]);

        write(&export);

        let updated = read(&catalog_path(directory.path(), "de"));

        assert_eq!(export.progress()[0].unfinished, 1);

        assert_eq!(
            export.progress()[0].left_out,
            [
                r#"{"message":"severity.moved","text":["verschoben"]}"#,
                r#"{"message":"severity.removed","text":["entfernt ",{"argument":"source_input"}]}"#,
            ]
        );

        assert_eq!(entry(&updated, "severity.error")["text"], json!([]));
        assert_eq!(updated.as_array().map(Vec::len), Some(CatalogMessage::all().count()));
        assert_eq!(read(&directory.path().join("bundle.json")), manifest(&["de"]));
    }

    #[test]
    fn a_translation_that_no_longer_fits_is_kept_and_counted_as_unfinished() {
        let directory = temporary_directory();
        let mut messages = translated("de");
        let text = json!(["Fehler in ", {"argument": "source_input"}]);

        let error = messages
            .iter_mut()
            .find(|message| message["message"] == ERROR.key())
            .expect("the fixture translates every message");

        error["text"] = text.clone();

        write_bundle(directory.path(), 1, &messages);

        let export = export(directory.path(), &[]);

        write(&export);

        assert_eq!(export.progress()[0].unfinished, 1);

        assert_eq!(
            entry(&read(&catalog_path(directory.path(), "de")), "severity.error")["text"],
            text
        );
    }

    #[test]
    fn a_message_with_two_translations_is_rejected() {
        let directory = temporary_directory();
        let mut messages = translated("de");

        messages.push(json!({"message": "severity.error", "text": ["Fehler"]}));

        write_bundle(directory.path(), 1, &messages);

        assert_eq!(
            problem(MessageCatalogExport::new(directory.path(), [])),
            DiagnosticMessageCatalogProblem::DuplicateMessage(name("severity.error"))
        );
    }

    #[test]
    fn english_cannot_be_added() {
        let directory = temporary_directory();

        assert_eq!(
            problem(MessageCatalogExport::new(directory.path(), [locale("en")])),
            DiagnosticMessageCatalogProblem::DuplicateLocale(name("en"))
        );
    }

    fn export(directory: &Path, added: &[&str]) -> MessageCatalogExport {
        MessageCatalogExport::new(directory, added.iter().map(|tag| locale(tag))).expect("the bundle must export")
    }

    fn write(export: &MessageCatalogExport) {
        for (path, text) in export.files() {
            std::fs::write(path, text).expect("exported file must be written");
        }
    }

    fn write_bundle(directory: &Path, message_set: u32, messages: &[Value]) {
        let mut manifest = manifest(&["de"]);

        manifest["message_set"] = message_set.into();

        std::fs::write(directory.join("bundle.json"), manifest.to_string()).expect("manifest must be written");
        write_catalog(directory, "de", messages);
    }

    fn read(path: &Path) -> Value {
        serde_json::from_slice(&std::fs::read(path).expect("bundle file must be read")).expect("bundle file must parse")
    }

    fn entry(catalog: &Value, message: &str) -> Value {
        catalog
            .as_array()
            .and_then(|entries| entries.iter().find(|entry| entry["message"] == message))
            .cloned()
            .unwrap_or_else(|| panic!("catalog must have an entry for {message}"))
    }

    fn problem(
        result: Result<MessageCatalogExport, DiagnosticProjectCommandFailure>,
    ) -> DiagnosticMessageCatalogProblem {
        match result {
            Err(DiagnosticProjectCommandFailure::MessageCatalog { problem, .. }) => problem,
            result => panic!("the export must find a problem in the bundle: {result:?}"),
        }
    }

    fn locale(tag: &str) -> DiagnosticLocale {
        DiagnosticLocale::try_new(tag).expect("fixture must be a BCP 47 tag")
    }
}
