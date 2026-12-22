use std::fs;
use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use super::CatalogMessage;
use super::bundle::MANIFEST_FILE_NAME;
use super::message::message_set_revision;

/// Installs a valid bundle in `directory` that translates each message to its locale followed by its arguments.
///
/// Gives tests a translation that is easy to tell from the built-in messages.
pub fn write_translated_bundle(directory: &Path, locales: &[&str]) {
    fs::create_dir_all(directory).expect("bundle directory must be created");

    fs::write(directory.join(MANIFEST_FILE_NAME), manifest(locales).to_string()).expect("manifest must be written");

    for locale in locales {
        write_catalog(directory, locale, &translated(locale));
    }
}

pub(super) fn write_catalog(directory: &Path, locale: &str, messages: &[Value]) {
    fs::write(catalog_path(directory, locale), Value::from(messages).to_string()).expect("catalog must be written");
}

pub(super) fn catalog_path(directory: &Path, locale: &str) -> PathBuf {
    directory.join(format!("messages-{locale}.json"))
}

pub(super) fn manifest(locales: &[&str]) -> Value {
    json!({"format": 1, "message_set": message_set_revision(), "locales": locales})
}

/// Returns a catalog that translates each message to `text` followed by its arguments.
pub(super) fn translated(text: &str) -> Vec<Value> {
    CatalogMessage::all()
        .map(|message| {
            let mut parts = vec![json!(text)];

            for argument in message.english().argument_names() {
                parts.push(json!(" "));
                parts.push(json!({"argument": argument.as_str()}));
            }

            json!({"message": message.key(), "text": parts})
        })
        .collect()
}
