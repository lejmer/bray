use std::path::{Path, PathBuf};
use std::process::ExitCode;

use bray_diagnostics::{DiagnosticBag, DiagnosticId};
use bray_messages::{DiagnosticLocale, MessageCatalogExport, TranslationProgress};
use bray_source::SourceStore;

use crate::diagnostic_output::failure_detail;

const USAGE: &str = "usage: cargo xtask message-catalogs export <directory> [--locale <tag>]...";

pub(crate) fn run(arguments: impl Iterator<Item = String>) -> ExitCode {
    match execute(arguments) {
        Ok(progress) => {
            for translation in progress {
                println!("{}", progress_line(&translation));
            }

            ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("{error}");

            ExitCode::FAILURE
        }
    }
}

fn execute(mut arguments: impl Iterator<Item = String>) -> Result<Vec<TranslationProgress>, String> {
    match arguments.next().as_deref() {
        Some("export") => {}
        Some(action) => return Err(format!("unexpected message-catalogs command: {action}\n{USAGE}")),
        None => return Err(USAGE.to_owned()),
    }

    let directory = arguments.next().map(PathBuf::from).ok_or(USAGE)?;
    let mut locales = Vec::new();

    while let Some(argument) = arguments.next() {
        if argument != "--locale" {
            return Err(format!("unexpected argument: {argument}\n{USAGE}"));
        }

        let tag = arguments.next().ok_or("--locale requires a language tag")?;
        let locale = DiagnosticLocale::try_new(&tag).ok_or_else(|| format!("{tag} is not a BCP 47 language tag"))?;

        locales.push(locale);
    }

    export(&directory, locales)
}

fn export(directory: &Path, locales: Vec<DiagnosticLocale>) -> Result<Vec<TranslationProgress>, String> {
    let export = MessageCatalogExport::new(directory, locales).map_err(|failure| {
        failure_detail(
            format!("could not export messages to {}", directory.display()),
            [&DiagnosticBag::single(
                failure.diagnostic(DiagnosticId::new(0)),
            )],
            &SourceStore::default(),
        )
    })?;

    if export.progress().is_empty() {
        return Err(format!(
            "{} has no translations, add one with --locale <tag>",
            directory.display()
        ));
    }

    std::fs::create_dir_all(directory).map_err(|error| format!("could not create {}: {error}", directory.display()))?;

    // The files lose these translations, so list them before the first file changes.
    for line in export.progress().iter().flat_map(left_out_lines) {
        println!("{line}");
    }

    for (path, text) in export.files() {
        // A translation is written by hand, so a crash must not lose it.
        bray_base::write_file_durably(path, text.as_bytes())
            .map_err(|error| format!("could not write {}: {error}", path.display()))?;
    }

    Ok(export.progress().to_vec())
}

fn left_out_lines(translation: &TranslationProgress) -> impl Iterator<Item = String> {
    let locale = translation.locale.as_str();

    translation
        .left_out
        .iter()
        .map(move |entry| format!("{locale}: left out the translation of an unknown message: {entry}"))
}

fn progress_line(translation: &TranslationProgress) -> String {
    let TranslationProgress { locale, messages, unfinished, .. } = translation;

    match unfinished {
        0 => format!("{}: all {messages} messages are translated", locale.as_str()),
        _ => format!("{}: {unfinished} of {messages} messages need a translation", locale.as_str()),
    }
}

#[cfg(test)]
mod tests {
    use super::{execute, left_out_lines, progress_line};

    #[test]
    fn export_creates_a_bundle_and_later_updates_it() {
        let directory = xtask::workspace::temporary_directory();
        let bundle = directory.path().join("messages");
        let path = bundle.display().to_string();

        let created = export(&[&path, "--locale", "DE", "--locale", "pt-br"]).expect("export must create the bundle");
        let updated = export(&[&path]).expect("export must update the bundle");

        assert_eq!(updated, created);
        assert!(bundle.join("messages-de.json").is_file());
        assert!(bundle.join("messages-pt-BR.json").is_file());

        let messages = created[0].messages;

        assert_eq!(
            created.iter().map(progress_line).collect::<Vec<_>>(),
            [
                format!("de: {messages} of {messages} messages need a translation"),
                format!("pt-BR: {messages} of {messages} messages need a translation"),
            ]
        );
    }

    #[test]
    fn export_lists_translations_that_it_leaves_out() {
        let directory = xtask::workspace::temporary_directory();
        let path = directory.path().display().to_string();
        let entry = r#"{"message":"severity.renamed","text":["Fehler"]}"#;

        std::fs::write(directory.path().join("messages-de.json"), format!("[{entry}]"))
            .expect("catalog must be written");

        let progress = export(&[&path, "--locale", "de"]).expect("export must update the catalog");

        assert_eq!(
            progress.iter().flat_map(left_out_lines).collect::<Vec<_>>(),
            [format!(
                "de: left out the translation of an unknown message: {entry}"
            )]
        );
    }

    #[test]
    fn export_needs_a_language() {
        let directory = xtask::workspace::temporary_directory();
        let path = directory.path().display().to_string();

        let error = export(&[&path]).expect_err("an empty bundle has nothing to export");

        assert!(error.ends_with("has no translations, add one with --locale <tag>"), "{error}");
    }

    #[test]
    fn export_reports_the_problem_of_a_broken_bundle() {
        let directory = xtask::workspace::temporary_directory();
        let path = directory.path().display().to_string();

        std::fs::write(directory.path().join("bundle.json"), "{").expect("manifest must be written");

        let error = export(&[&path]).expect_err("a broken manifest can't be updated");

        assert!(error.contains("bundle.json"), "{error}");
        assert!(error.contains("could not export messages to"), "{error}");
    }

    #[test]
    fn export_rejects_an_invalid_language_tag() {
        assert_eq!(
            export(&["messages", "--locale", "de_DE"]),
            Err("de_DE is not a BCP 47 language tag".to_owned())
        );
    }

    fn export(arguments: &[&str]) -> Result<Vec<bray_messages::TranslationProgress>, String> {
        execute(std::iter::once("export").chain(arguments.iter().copied()).map(str::to_owned))
    }
}
