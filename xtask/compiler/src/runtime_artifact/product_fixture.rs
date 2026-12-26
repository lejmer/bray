use std::fs;
use std::path::Path;
use std::process::Output;

use bray_symbols::NativeLinkRequirement;
use serde::Deserialize;

use super::command::CommandError;

/// A Bray program that a smoke test builds, runs and compares with what it must do.
pub(super) struct ProductFixture {
    name: String,
    source: String,
    expected: ExpectedRun,
}

/// What a program must do. A file with the program's name and the extension `json` holds it. A program without such a
/// file must succeed and write nothing.
#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub(super) struct ExpectedRun {
    /// The exit code.
    pub(super) exit: i32,
    /// The whole standard output.
    pub(super) stdout: String,
    /// The lines of standard error. A line that ends in `...` only says how the written line starts.
    pub(super) stderr: Vec<String>,
}

impl ProductFixture {
    /// Finds every program in a directory below `xtask/fixtures/runtime-products`, in the order of their names.
    pub(super) fn discover(directory: &str) -> Result<Vec<Self>, CommandError> {
        let directory = xtask::workspace::root()
            .map_err(CommandError::Workspace)?
            .join("xtask/fixtures/runtime-products")
            .join(directory);

        let mut paths = fs::read_dir(&directory)
            .and_then(|entries| entries.map(|entry| Ok(entry?.path())).collect::<Result<Vec<_>, _>>())
            .map_err(|error| CommandError::read(&directory, error))?;

        paths.sort();

        let mut fixtures = Vec::new();

        for path in &paths {
            match path.extension().and_then(|extension| extension.to_str()) {
                Some("bray") => fixtures.push(Self::load(path)?),
                Some("json") if path.with_extension("bray").is_file() => {}
                _ => {
                    return Err(CommandError::EntrySmoke(format!(
                        "{} is neither a program nor what one must do",
                        path.display()
                    )));
                }
            }
        }

        Ok(fixtures)
    }

    /// Creates a fixture for a program that isn't in the fixture directory.
    pub(super) fn new(name: &str, source: &str, expected: ExpectedRun) -> Self {
        Self {
            name: name.to_owned(),
            source: source.to_owned(),
            expected,
        }
    }

    fn load(path: &Path) -> Result<Self, CommandError> {
        let read = |path: &Path| fs::read_to_string(path).map_err(|error| CommandError::read(path, error));

        let expectation = path.with_extension("json");

        let expected = if expectation.is_file() {
            serde_json::from_str(&read(&expectation)?)
                .map_err(|error| CommandError::EntrySmoke(format!("{}: {error}", expectation.display())))?
        } else {
            ExpectedRun::default()
        };

        let name = path
            .file_stem()
            .and_then(|name| name.to_str())
            .expect("a fixture has a kebab-case name");

        Ok(Self::new(name, &read(path)?, expected))
    }

    pub(super) fn name(&self) -> &str {
        &self.name
    }

    pub(super) fn source(&self) -> &str {
        &self.source
    }

    pub(super) const fn expected(&self) -> &ExpectedRun {
        &self.expected
    }

    /// Returns the libraries that the program names in its link directives.
    pub(super) fn links(&self, libraries: &[NativeLinkRequirement]) -> Vec<NativeLinkRequirement> {
        libraries
            .iter()
            .filter(|library| self.source.contains(&format!("@link(name = \"{}\"", library.name())))
            // The compilation owns its link inputs, and several programs use the same library.
            .cloned()
            .collect()
    }
}

impl ExpectedRun {
    pub(super) fn matches(&self, run: &Output) -> bool {
        let stdout = String::from_utf8_lossy(&run.stdout).replace("\r\n", "\n");
        let stderr = String::from_utf8_lossy(&run.stderr);

        run.status.code() == Some(self.exit)
            && stdout == self.stdout
            && stderr.lines().count() == self.stderr.len()
            && stderr
                .lines()
                .zip(&self.stderr)
                .all(|(line, expected)| match expected.strip_suffix("...") {
                    Some(start) => line.starts_with(start),
                    None => line == expected,
                })
    }
}
