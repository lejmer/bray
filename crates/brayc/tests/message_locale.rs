use std::ffi::OsStr;
use std::path::Path;
use std::process::{Command, Output};

use bray_testing::TemporaryFile;

const SOURCE: &[u8] = b"module app;\n\nfunc main()\n{\n    let value: i32 = absent;\n}\n";

#[test]
fn text_diagnostics_use_the_requested_locale() {
    let bundle = bray_testing::temporary_directory();

    bray_messages::write_translated_bundle(bundle.path(), &["de"]);

    let output = check(bundle.path(), &["--locale", "de-AT"]);

    assert!(!output.status.success(), "{output:?}");
    assert!(stderr(&output).contains("de E"), "{}", stderr(&output));
}

#[test]
fn the_locale_of_the_environment_has_no_effect() {
    let bundle = bray_testing::temporary_directory();

    bray_messages::write_translated_bundle(bundle.path(), &["de"]);

    let output = check(bundle.path(), &[]);

    assert!(!output.status.success(), "{output:?}");
    assert!(stderr(&output).contains("error E"), "{}", stderr(&output));
}

#[test]
fn a_broken_bundle_is_an_error() {
    let bundle = bray_testing::temporary_directory();

    std::fs::write(bundle.path().join("bundle.json"), "{").expect("manifest must be written");

    let output = check(bundle.path(), &["--locale", "de"]);

    assert!(!output.status.success(), "{output:?}");

    assert!(
        stderr(&output).contains("could not load translated messages"),
        "{}",
        stderr(&output)
    );

    assert!(!stderr(&output).contains("absent"), "{}", stderr(&output));
}

#[test]
fn a_locale_requires_a_catalog_directory() {
    let output = Command::new(env!("CARGO_BIN_EXE_brayc"))
        .args(["--locale", "de", "check"])
        .output()
        .expect("brayc runs");

    assert!(!output.status.success(), "{output:?}");
    assert!(stderr(&output).contains("--message-catalogs"), "{}", stderr(&output));
}

/// Checks a source with an error in an environment whose own locale is German.
fn check(bundle: &Path, options: &[&str]) -> Output {
    let source = TemporaryFile::write("main.bray", SOURCE);

    Command::new(env!("CARGO_BIN_EXE_brayc"))
        .envs([
            ("LANG", "de_DE.UTF-8"),
            ("LC_ALL", "de_DE.UTF-8"),
            ("LANGUAGE", "de"),
        ])
        .arg("--message-catalogs")
        .arg(bundle)
        .args(options)
        .args([OsStr::new("check"), source.path().as_os_str()])
        .output()
        .expect("brayc runs")
}

fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}
