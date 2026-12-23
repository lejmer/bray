use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

use bray_diagnostics::{
    DiagnosticArgName, DiagnosticDocumentParseKind, DiagnosticForeignText, DiagnosticMessageCatalogProblem,
    DiagnosticName, DiagnosticProjectCommandFailure, DiagnosticProjectOperation, DiagnosticSnippet,
};
use serde::de::{DeserializeOwned, IgnoredAny};
use serde::{Deserialize, Serialize};

use crate::locale::DiagnosticLocale;

use super::message::message_set_revision;
use super::{CatalogMessage, MessageTemplate, MessageTemplatePart};

pub(super) const MANIFEST_FILE_NAME: &str = "bundle.json";
pub(super) const FORMAT: u32 = 1;
pub(super) const ENGLISH: &str = "en";

/// Messages of one language.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) enum MessageCatalog {
    /// The built-in messages.
    #[default]
    English,
    /// A validated translation of every message.
    ///
    /// A process selects its language when it starts, and the language server selects it once more for its client. Each
    /// selection is used until the process exits, so it is never freed. This keeps renderers cheap to copy and lets
    /// every catalog return the same kind of template.
    Installed(&'static HashMap<CatalogMessage, MessageTemplate>),
}

impl MessageCatalog {
    pub(crate) fn template(self, message: CatalogMessage) -> MessageTemplate {
        match self {
            Self::English => message.english(),
            Self::Installed(templates) => *templates
                .get(&message)
                .unwrap_or_else(|| panic!("validated message catalog lacks {message:?}")),
        }
    }

    pub(crate) fn negotiate(
        directory: &Path,
        requested: &[DiagnosticLocale],
    ) -> Result<Self, DiagnosticProjectCommandFailure> {
        if requested.is_empty() {
            return Ok(Self::English);
        }

        let mut installed = installed_catalogs(directory)?;

        for tag in requested.iter().flat_map(DiagnosticLocale::lookup) {
            if tag == ENGLISH {
                break;
            }

            if let Some(catalog) = installed.remove(tag) {
                return Ok(Self::Installed(Box::leak(Box::new(leaked_templates(catalog)))));
            }
        }

        Ok(Self::English)
    }
}

#[derive(Deserialize)]
struct BundleVersion {
    format: u32,
}

#[derive(Deserialize)]
struct BundleManifest {
    message_set: u32,
    locales: Vec<CatalogText>,
}

/// One entry of a catalog file.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct TranslatedMessage {
    pub(super) message: CatalogText,
    /// The English message, which an export shows to the translator. It has no effect on the translation.
    #[serde(default, rename = "english")]
    _english: IgnoredAny,
    pub(super) text: Vec<TranslatedPart>,
}

#[derive(Deserialize, Serialize)]
#[serde(untagged)]
pub(super) enum TranslatedPart {
    Text(String),
    Argument(TranslatedArgument),
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct TranslatedArgument {
    pub(super) argument: CatalogText,
}

/// A validated translation of every message.
type ValidatedCatalog = HashMap<CatalogMessage, Vec<ValidatedPart>>;

pub(super) enum ValidatedPart {
    Text(String),
    Argument(DiagnosticArgName),
}

/// Text from a bundle file that is not yet known to name anything.
#[derive(Deserialize, Serialize)]
#[serde(transparent)]
pub(super) struct CatalogText(pub(super) String);

impl bray_diagnostics::DiagnosticSnippetSource for CatalogText {
    fn diagnostic_snippet(&self) -> std::borrow::Cow<'_, str> {
        self.0.as_str().into()
    }
}

/// Loads and validates every catalog of the bundle, so the locale that a user requests does not decide whether a broken
/// bundle is reported. The result is keyed by locale tag.
fn installed_catalogs(directory: &Path) -> Result<HashMap<String, ValidatedCatalog>, DiagnosticProjectCommandFailure> {
    installed_locales(directory)?
        .iter()
        .map(|locale| {
            let tag = locale.as_str();
            let path = catalog_path(directory, locale);

            let catalog = validated_catalog(load_translations(&path)?).map_err(|cause| problem(&path, cause))?;

            Ok((tag.to_owned(), catalog))
        })
        .collect()
}

pub(super) fn catalog_path(directory: &Path, locale: &DiagnosticLocale) -> PathBuf {
    directory.join(format!("messages-{}.json", locale.as_str()))
}

/// Returns the locales of a bundle that translates the messages of this toolchain.
fn installed_locales(directory: &Path) -> Result<Vec<DiagnosticLocale>, DiagnosticProjectCommandFailure> {
    let path = directory.join(MANIFEST_FILE_NAME);

    let Some(manifest) = load_manifest(&path)? else {
        return Ok(Vec::new());
    };

    let message_set = message_set_revision();

    if manifest.message_set != message_set {
        return Err(problem(
            &path,
            DiagnosticMessageCatalogProblem::MessageSetMismatch {
                expected: message_set,
                actual: manifest.message_set,
            },
        ));
    }

    listed_locales(&path, &manifest)
}

/// Returns the locales of a bundle, which can translate the messages of another toolchain.
pub(super) fn bundle_locales(directory: &Path) -> Result<Vec<DiagnosticLocale>, DiagnosticProjectCommandFailure> {
    let path = directory.join(MANIFEST_FILE_NAME);

    match load_manifest(&path)? {
        Some(manifest) => listed_locales(&path, &manifest),
        None => Ok(Vec::new()),
    }
}

/// Reads the bundle manifest. A directory without a manifest has no installed locales.
fn load_manifest(path: &Path) -> Result<Option<BundleManifest>, DiagnosticProjectCommandFailure> {
    let bytes = match fs::read(path) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        result => result.map_err(|error| read_failure(path, &error))?,
    };

    // The format comes first because the other fields can differ in another format.
    let BundleVersion { format } = decode(path, &bytes)?;

    if format != FORMAT {
        return Err(problem(
            path,
            DiagnosticMessageCatalogProblem::UnsupportedFormat { expected: FORMAT, actual: format },
        ));
    }

    decode(path, &bytes).map(Some)
}

fn listed_locales(
    path: &Path,
    manifest: &BundleManifest,
) -> Result<Vec<DiagnosticLocale>, DiagnosticProjectCommandFailure> {
    let mut locales = Vec::<DiagnosticLocale>::with_capacity(manifest.locales.len());

    for text in &manifest.locales {
        let locale = installed_locale(text).map_err(|cause| problem(path, cause))?;

        if locale.as_str() == ENGLISH || locales.contains(&locale) {
            return Err(problem(
                path,
                DiagnosticMessageCatalogProblem::DuplicateLocale(DiagnosticName::of(&locale)),
            ));
        }

        locales.push(locale);
    }

    Ok(locales)
}

fn installed_locale(text: &CatalogText) -> Result<DiagnosticLocale, DiagnosticMessageCatalogProblem> {
    let Some(locale) = DiagnosticLocale::try_new(&text.0) else {
        return Err(DiagnosticMessageCatalogProblem::InvalidLocale(DiagnosticSnippet::of(text)));
    };

    if locale.as_str() != text.0 {
        return Err(DiagnosticMessageCatalogProblem::NonCanonicalLocale {
            locale: DiagnosticSnippet::of(text),
            canonical: DiagnosticName::of(&locale),
        });
    }

    Ok(locale)
}

/// Reads the entries of a catalog file without checking that they translate the messages of this toolchain.
pub(super) fn load_translations(path: &Path) -> Result<Vec<TranslatedMessage>, DiagnosticProjectCommandFailure> {
    let bytes = fs::read(path).map_err(|error| read_failure(path, &error))?;

    decode(path, &bytes)
}

/// Gives the selected catalog the lifetime of the process, as [`MessageCatalog::Installed`] describes.
fn leaked_templates(catalog: ValidatedCatalog) -> HashMap<CatalogMessage, MessageTemplate> {
    catalog
        .into_iter()
        .map(|(message, parts)| {
            let parts = parts
                .into_iter()
                .map(|part| match part {
                    ValidatedPart::Text(text) => MessageTemplatePart::Text(text.leak()),
                    ValidatedPart::Argument(name) => MessageTemplatePart::Arg(name),
                })
                .collect::<Vec<_>>();

            (message, MessageTemplate::new(parts.leak()))
        })
        .collect()
}

fn validated_catalog(
    translations: Vec<TranslatedMessage>,
) -> Result<ValidatedCatalog, DiagnosticMessageCatalogProblem> {
    let messages = CatalogMessage::all()
        .map(|message| (message.key(), message))
        .collect::<HashMap<_, _>>();

    let mut catalog = HashMap::with_capacity(messages.len());

    for translation in translations {
        let Some(&message) = messages.get(&translation.message.0) else {
            return Err(DiagnosticMessageCatalogProblem::UnknownMessage(DiagnosticSnippet::of(
                &translation.message,
            )));
        };

        let parts = validated_parts(message, translation.text)?;

        if catalog.insert(message, parts).is_some() {
            return Err(DiagnosticMessageCatalogProblem::DuplicateMessage(DiagnosticName::of(&message)));
        }
    }

    match CatalogMessage::all().find(|message| !catalog.contains_key(message)) {
        Some(missing) => Err(DiagnosticMessageCatalogProblem::MissingMessage(DiagnosticName::of(&missing))),
        None => Ok(catalog),
    }
}

pub(super) fn validated_parts(
    message: CatalogMessage,
    translated: Vec<TranslatedPart>,
) -> Result<Vec<ValidatedPart>, DiagnosticMessageCatalogProblem> {
    let arguments = message.english().argument_names();
    let mut shown = HashSet::with_capacity(arguments.len());
    let mut parts = Vec::with_capacity(translated.len());

    for part in translated {
        parts.push(match part {
            TranslatedPart::Text(text) => ValidatedPart::Text(text),
            TranslatedPart::Argument(TranslatedArgument { argument }) => {
                let Some(&name) = arguments.iter().find(|name| name.as_str() == argument.0) else {
                    return Err(DiagnosticMessageCatalogProblem::UnknownArgument {
                        message: DiagnosticName::of(&message),
                        argument: DiagnosticSnippet::of(&argument),
                    });
                };

                shown.insert(name);

                ValidatedPart::Argument(name)
            }
        });
    }

    let is_empty = parts
        .iter()
        .all(|part| matches!(part, ValidatedPart::Text(text) if text.trim().is_empty()));

    if is_empty {
        return Err(DiagnosticMessageCatalogProblem::EmptyTranslation(DiagnosticName::of(&message)));
    }

    if let Some(&argument) = arguments.iter().find(|name| !shown.contains(*name)) {
        return Err(DiagnosticMessageCatalogProblem::MissingArgument {
            message: DiagnosticName::of(&message),
            argument,
        });
    }

    Ok(parts)
}

fn decode<T: DeserializeOwned>(path: &Path, bytes: &[u8]) -> Result<T, DiagnosticProjectCommandFailure> {
    serde_json::from_slice(bytes).map_err(|error| DiagnosticProjectCommandFailure::Document {
        operation: DiagnosticProjectOperation::MessageCatalogs,
        path: Some(path.to_path_buf()),
        problem: DiagnosticDocumentParseKind::from(error.classify()),
        detail: Some(DiagnosticForeignText::of(&error)),
    })
}

fn read_failure(path: &Path, error: &std::io::Error) -> DiagnosticProjectCommandFailure {
    DiagnosticProjectCommandFailure::Io {
        operation: DiagnosticProjectOperation::MessageCatalogs,
        path: path.to_path_buf(),
        error: error.kind().into(),
    }
}

pub(super) fn problem(path: &Path, problem: DiagnosticMessageCatalogProblem) -> DiagnosticProjectCommandFailure {
    DiagnosticProjectCommandFailure::MessageCatalog { path: path.to_path_buf(), problem }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::Path;

    use bray_diagnostics::{
        DiagnosticArgName, DiagnosticDocumentParseKind, DiagnosticIoErrorKind, DiagnosticKind,
        DiagnosticMessageCatalogProblem, DiagnosticProjectCommandFailure, SeverityKind,
    };
    use serde_json::{Value, json};
    use tempfile::TempDir;

    use super::{CatalogMessage, MANIFEST_FILE_NAME, MessageCatalog, message_set_revision};
    use crate::catalog::fixture::{catalog_path, manifest, translated, write_catalog, write_translated_bundle};
    use crate::locale::DiagnosticLocale;
    use crate::test_support::{name, snippet, temporary_directory};

    const READ_FAILED: CatalogMessage = CatalogMessage::Diagnostic(DiagnosticKind::SourceFileReadFailed);

    #[test]
    fn a_directory_without_a_bundle_selects_english() {
        let directory = temporary_directory();

        assert_eq!(negotiate(directory.path(), &["de"]), Ok(MessageCatalog::English));
    }

    #[test]
    fn an_empty_request_does_not_read_the_bundle() {
        let directory = temporary_directory();

        fs::write(directory.path().join(MANIFEST_FILE_NAME), "broken").expect("manifest must be written");

        assert_eq!(negotiate(directory.path(), &[]), Ok(MessageCatalog::English));
    }

    #[test]
    fn an_exact_locale_is_selected() {
        assert_eq!(selected(&["de", "de-AT"], &["de-AT"]), "de-AT");
    }

    #[test]
    fn a_less_specific_locale_is_selected_without_an_exact_match() {
        assert_eq!(selected(&["zh-Hant"], &["zh-Hant-TW"]), "zh-Hant");
    }

    #[test]
    fn a_more_specific_locale_does_not_match_a_general_request() {
        assert_eq!(selected(&["de-AT"], &["de"]), "error");
    }

    #[test]
    fn a_less_specific_form_of_an_earlier_request_precedes_a_later_request() {
        assert_eq!(selected(&["de", "fr"], &["de-AT", "fr"]), "de");
    }

    #[test]
    fn the_installation_order_does_not_affect_the_selection() {
        assert_eq!(selected(&["fr", "de"], &["de", "fr"]), "de");
    }

    #[test]
    fn a_request_for_english_precedes_later_requests() {
        assert_eq!(selected(&["de"], &["en-US", "de"]), "error");
    }

    #[test]
    fn a_regional_english_translation_precedes_the_built_in_messages() {
        assert_eq!(selected(&["en-GB"], &["en-GB"]), "en-GB");
    }

    #[test]
    fn requests_without_a_match_select_english() {
        assert_eq!(selected(&["de"], &["fr", "ja"]), "error");
    }

    #[test]
    fn a_translation_can_reorder_the_arguments_of_a_message() {
        let mut messages = translated("de");

        replace_text(
            &mut messages,
            READ_FAILED,
            json!([{"argument": "io_error_kind"}, " <- ", {"argument": "source_input"}]),
        );

        let directory = installed(&["de"], &messages);
        let catalog = negotiate(directory.path(), &["de"]).expect("bundle must be valid");

        let arguments = catalog.template(READ_FAILED).parts().iter().filter_map(|part| match part {
            super::MessageTemplatePart::Arg(name) => Some(*name),
            super::MessageTemplatePart::Text(_) => None,
        });

        assert_eq!(
            arguments.collect::<Vec<_>>(),
            [
                DiagnosticArgName::IoErrorKind,
                DiagnosticArgName::SourceInput
            ]
        );
    }

    #[test]
    fn a_broken_catalog_is_rejected_when_another_locale_is_requested() {
        for requested in ["de", "en", "ja"] {
            let directory = installed(&["de", "fr"], &translated("de"));

            fs::write(catalog_path(directory.path(), "fr"), "[]").expect("catalog must be written");

            let failure = negotiate(directory.path(), &[requested]).expect_err("one catalog is broken");

            assert!(
                matches!(
                    contract_problem(failure, "messages-fr.json"),
                    DiagnosticMessageCatalogProblem::MissingMessage(_)
                ),
                "{requested}"
            );
        }
    }

    #[test]
    fn malformed_manifest_syntax_is_rejected() {
        assert_eq!(
            document_problem(&manifest_failure("{")),
            DiagnosticDocumentParseKind::UnexpectedEnd
        );
    }

    #[test]
    fn a_manifest_without_locales_is_rejected() {
        let manifest = json!({"format": 1, "message_set": message_set_revision()}).to_string();

        assert_eq!(
            document_problem(&manifest_failure(&manifest)),
            DiagnosticDocumentParseKind::Schema
        );
    }

    #[test]
    fn another_format_is_rejected_before_its_fields_are_read() {
        assert_eq!(
            manifest_problem(&json!({"format": 2, "languages": []})),
            DiagnosticMessageCatalogProblem::UnsupportedFormat { expected: 1, actual: 2 }
        );
    }

    #[test]
    fn a_translation_of_another_message_set_is_rejected() {
        let expected = message_set_revision();
        let actual = expected.wrapping_add(1);

        assert_eq!(
            manifest_problem(&json!({"format": 1, "message_set": actual, "locales": ["de"]})),
            DiagnosticMessageCatalogProblem::MessageSetMismatch { expected, actual }
        );
    }

    #[test]
    fn an_installed_locale_must_be_a_bcp_47_tag() {
        assert_eq!(
            manifest_problem(&manifest(&["../de"])),
            DiagnosticMessageCatalogProblem::InvalidLocale(snippet("../de"))
        );
    }

    #[test]
    fn an_installed_locale_must_be_canonical() {
        assert_eq!(
            manifest_problem(&manifest(&["PT-br"])),
            DiagnosticMessageCatalogProblem::NonCanonicalLocale { locale: snippet("PT-br"), canonical: name("pt-BR") }
        );
    }

    #[test]
    fn an_installed_locale_must_be_unique() {
        assert_eq!(
            manifest_problem(&manifest(&["de", "de"])),
            DiagnosticMessageCatalogProblem::DuplicateLocale(name("de"))
        );
    }

    #[test]
    fn a_bundle_cannot_replace_the_built_in_messages() {
        assert_eq!(
            manifest_problem(&manifest(&["en"])),
            DiagnosticMessageCatalogProblem::DuplicateLocale(name("en"))
        );
    }

    #[test]
    fn an_unreadable_manifest_is_rejected() {
        let directory = temporary_directory();
        let path = directory.path().join(MANIFEST_FILE_NAME);

        fs::create_dir(&path).expect("directory must be created");

        let failure = negotiate(directory.path(), &["de"]).expect_err("a directory is not a manifest");

        assert!(
            matches!(&failure, DiagnosticProjectCommandFailure::Io { path: failed, .. } if *failed == path),
            "{failure:?}"
        );
    }

    #[test]
    fn a_listed_locale_must_have_a_catalog_file() {
        let directory = installed(&["de", "fr"], &translated("de"));
        let path = catalog_path(directory.path(), "fr");

        fs::remove_file(&path).expect("catalog must be removed");

        let failure = negotiate(directory.path(), &["fr"]).expect_err("the catalog file is missing");

        assert!(
            matches!(
                &failure,
                DiagnosticProjectCommandFailure::Io { path: failed, error: DiagnosticIoErrorKind::NotFound, .. }
                    if *failed == path
            ),
            "{failure:?}"
        );
    }

    #[test]
    fn a_catalog_entry_with_an_unknown_field_is_rejected() {
        let mut messages = translated("de");

        messages[0]["comment"] = json!("to do");

        assert_eq!(
            document_problem(&catalog_failure(&messages)),
            DiagnosticDocumentParseKind::Schema
        );
    }

    #[test]
    fn a_catalog_must_translate_every_message() {
        let mut messages = translated("de");

        messages.retain(|entry| entry["message"] != READ_FAILED.key());

        assert_eq!(
            catalog_problem(&messages),
            DiagnosticMessageCatalogProblem::MissingMessage(name("diagnostic.source_file_read_failed"))
        );
    }

    #[test]
    fn a_catalog_cannot_translate_an_unknown_message() {
        let mut messages = translated("de");

        messages.push(json!({"message": "diagnostic.retired", "text": ["text"]}));

        assert_eq!(
            catalog_problem(&messages),
            DiagnosticMessageCatalogProblem::UnknownMessage(snippet("diagnostic.retired"))
        );
    }

    #[test]
    fn a_catalog_cannot_translate_a_message_twice() {
        let mut messages = translated("de");

        messages.push(json!({"message": "severity.error", "text": ["Fehler"]}));

        assert_eq!(
            catalog_problem(&messages),
            DiagnosticMessageCatalogProblem::DuplicateMessage(name("severity.error"))
        );
    }

    #[test]
    fn a_translation_must_show_something() {
        for text in [json!([]), json!([""]), json!([" ", "\n"])] {
            let mut messages = translated("de");

            replace_text(&mut messages, CatalogMessage::Severity(SeverityKind::Error), text);

            assert_eq!(
                catalog_problem(&messages),
                DiagnosticMessageCatalogProblem::EmptyTranslation(name("severity.error"))
            );
        }
    }

    #[test]
    fn a_translation_must_show_every_argument() {
        let mut messages = translated("de");

        replace_text(&mut messages, READ_FAILED, json!([{"argument": "source_input"}]));

        assert_eq!(
            catalog_problem(&messages),
            DiagnosticMessageCatalogProblem::MissingArgument {
                message: name("diagnostic.source_file_read_failed"),
                argument: DiagnosticArgName::IoErrorKind,
            }
        );
    }

    #[test]
    fn a_translation_cannot_show_an_argument_of_another_message() {
        let mut messages = translated("de");

        replace_text(
            &mut messages,
            CatalogMessage::Severity(SeverityKind::Error),
            json!([{"argument": "source_input"}]),
        );

        assert_eq!(
            catalog_problem(&messages),
            DiagnosticMessageCatalogProblem::UnknownArgument {
                message: name("severity.error"),
                argument: snippet("source_input"),
            }
        );
    }

    fn negotiate(directory: &Path, requested: &[&str]) -> Result<MessageCatalog, DiagnosticProjectCommandFailure> {
        let requested = requested
            .iter()
            .map(|tag| DiagnosticLocale::try_new(tag).expect("fixture must be a BCP 47 tag"))
            .collect::<Vec<_>>();

        MessageCatalog::negotiate(directory, &requested)
    }

    /// Returns the error heading of the catalog that `requested` selects. Each fixture catalog uses its locale as that
    /// heading.
    fn selected(locales: &[&str], requested: &[&str]) -> &'static str {
        let directory = temporary_directory();

        write_translated_bundle(directory.path(), locales);

        let catalog = negotiate(directory.path(), requested).expect("bundle must be valid");

        match catalog.template(CatalogMessage::Severity(SeverityKind::Error)).parts() {
            [super::MessageTemplatePart::Text(text)] => text,
            parts => panic!("error heading must be one text part: {parts:?}"),
        }
    }

    fn manifest_failure(manifest: &str) -> DiagnosticProjectCommandFailure {
        let directory = temporary_directory();

        fs::write(directory.path().join(MANIFEST_FILE_NAME), manifest).expect("manifest must be written");

        negotiate(directory.path(), &["de"]).expect_err("manifest must be rejected")
    }

    fn manifest_problem(manifest: &Value) -> DiagnosticMessageCatalogProblem {
        contract_problem(manifest_failure(&manifest.to_string()), MANIFEST_FILE_NAME)
    }

    fn catalog_failure(messages: &[Value]) -> DiagnosticProjectCommandFailure {
        let directory = installed(&["de"], messages);

        negotiate(directory.path(), &["de"]).expect_err("catalog must be rejected")
    }

    fn catalog_problem(messages: &[Value]) -> DiagnosticMessageCatalogProblem {
        contract_problem(catalog_failure(messages), "messages-de.json")
    }

    fn contract_problem(failure: DiagnosticProjectCommandFailure, file: &str) -> DiagnosticMessageCatalogProblem {
        match failure {
            DiagnosticProjectCommandFailure::MessageCatalog { path, problem } if path.ends_with(file) => problem,
            failure => panic!("expected a contract problem in {file}: {failure:?}"),
        }
    }

    fn document_problem(failure: &DiagnosticProjectCommandFailure) -> DiagnosticDocumentParseKind {
        match failure {
            DiagnosticProjectCommandFailure::Document { problem, .. } => *problem,
            failure => panic!("expected a document problem: {failure:?}"),
        }
    }

    /// Creates a bundle that lists `locales` and gives each of them the catalog `messages`.
    fn installed(locales: &[&str], messages: &[Value]) -> TempDir {
        let directory = temporary_directory();

        fs::write(directory.path().join(MANIFEST_FILE_NAME), manifest(locales).to_string())
            .expect("manifest must be written");

        for locale in locales {
            write_catalog(directory.path(), locale, messages);
        }

        directory
    }

    fn replace_text(messages: &mut [Value], message: CatalogMessage, text: Value) {
        let entry = messages
            .iter_mut()
            .find(|entry| entry["message"] == message.key())
            .expect("message must be translated");

        entry["text"] = text;
    }
}
