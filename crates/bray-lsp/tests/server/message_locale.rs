use std::ffi::OsStr;
use std::path::Path;

use serde_json::json;

use super::process::{ServerProcess, write_workspace};

const INVALID_SOURCE: &str = "module app;\n\nfunc main()\n{\n    let value: i32 = absent;\n}\n";

#[test]
fn diagnostics_use_the_locale_of_the_client() {
    let bundle = translated_bundle();

    assert_eq!(diagnostic_language(bundle.path(), &[], "pt-br"), "pt");
}

#[test]
fn a_locale_option_precedes_the_locale_of_the_client() {
    let bundle = translated_bundle();

    assert_eq!(diagnostic_language(bundle.path(), &["--locale", "de"], "pt-br"), "de");
}

#[test]
fn the_locale_of_the_client_is_used_when_no_requested_locale_is_installed() {
    let bundle = translated_bundle();

    assert_eq!(diagnostic_language(bundle.path(), &["--locale", "ja"], "pt-br"), "pt");
}

#[test]
fn a_client_locale_that_is_not_a_language_tag_has_no_effect() {
    let bundle = translated_bundle();

    assert_eq!(diagnostic_language(bundle.path(), &["--locale", "de"], "pt_BR.UTF-8"), "de");
}

#[test]
fn a_broken_bundle_warns_the_client_and_keeps_english() {
    let bundle = translated_bundle();

    std::fs::remove_file(bundle.path().join("messages-de.json")).expect("catalog must be removed");

    let directory = bray_testing::temporary_directory();
    let source = write_workspace(directory.path());
    let mut server = start(directory.path(), bundle.path(), &[]);

    server.initialize(&json!({ "capabilities": {}, "locale": "pt" }));

    let warning = server.receive(|message| message["method"] == "window/showMessage");
    let text = warning["params"]["message"].as_str().expect("the warning has text");

    assert_eq!(warning["params"]["type"], 2);
    assert!(text.starts_with("Messages are shown in English: "), "{text}");
    assert!(text.contains("messages-de.json"), "{text}");

    let diagnostics = server.published_diagnostics(&source, INVALID_SOURCE);
    let message = diagnostics[0]["message"].as_str().expect("the source has an error");

    assert!(message.contains("absent") && !message.starts_with("pt "), "{message}");

    server.exit();
}

fn translated_bundle() -> tempfile::TempDir {
    let bundle = bray_testing::temporary_directory();

    bray_messages::write_translated_bundle(bundle.path(), &["de", "pt"]);

    bundle
}

/// Returns the first word of a published diagnostic, which the fixture bundle sets to the locale of its catalog.
fn diagnostic_language(bundle: &Path, options: &[&str], client_locale: &str) -> String {
    let directory = bray_testing::temporary_directory();
    let source = write_workspace(directory.path());
    let mut server = start(directory.path(), bundle, options);

    server.initialize(&json!({ "capabilities": {}, "locale": client_locale }));

    let diagnostics = server.published_diagnostics(&source, INVALID_SOURCE);

    server.exit();

    diagnostics[0]["message"]
        .as_str()
        .and_then(|message| message.split_whitespace().next())
        .expect("the source has an error")
        .to_owned()
}

fn start(workspace: &Path, bundle: &Path, options: &[&str]) -> ServerProcess {
    let mut arguments = vec![OsStr::new("--message-catalogs"), bundle.as_os_str()];

    arguments.extend(options.iter().map(OsStr::new));

    ServerProcess::start(workspace, ".", &arguments)
}
