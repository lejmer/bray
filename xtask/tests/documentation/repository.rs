use std::collections::BTreeSet;
use std::path::Path;
use std::process::Command;

fn root() -> &'static Path {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("the xtask package lives in the repository root")
}

/// Reads a repository file. Line endings stay as checked out.
pub(crate) fn read(path: &str) -> String {
    std::fs::read_to_string(root().join(path)).unwrap_or_else(|error| panic!("cannot read {path}: {error}"))
}

/// Returns the repository-relative paths of the files that Git tracks and that match `pathspec`, with `/` separators.
pub(crate) fn tracked_files(pathspec: &str) -> Vec<String> {
    let output = Command::new("git")
        .args(["ls-files", "-z", "--", pathspec])
        .current_dir(root())
        .output()
        .unwrap_or_else(|error| panic!("documentation tests must be able to run git: {error}"));

    assert!(
        output.status.success(),
        "git ls-files failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );

    String::from_utf8(output.stdout)
        .expect("tracked paths must be UTF-8")
        .split('\0')
        .filter(|path| !path.is_empty())
        .map(str::to_owned)
        .collect()
}

/// The files Git tracks and the directories that contain them.
pub(crate) struct Tracked {
    paths: BTreeSet<String>,
}

impl Tracked {
    pub(crate) fn load() -> Self {
        Self::from_files(tracked_files("."))
    }

    pub(crate) fn from_files(files: impl IntoIterator<Item = impl Into<String>>) -> Self {
        let mut paths = BTreeSet::new();

        for file in files {
            let file = file.into();

            for (index, _) in file.match_indices('/') {
                paths.insert(file[..index].to_owned());
            }

            paths.insert(file);
        }

        Self { paths }
    }

    /// Whether `path` is a tracked file or a directory that holds one.
    pub(crate) fn contains(&self, path: &str) -> bool {
        self.paths.contains(path)
    }

    pub(crate) fn has_top_level_directory(&self, name: &str) -> bool {
        !name.is_empty()
            && self
                .paths
                .range(format!("{name}/")..)
                .next()
                .is_some_and(|path| path.starts_with(&format!("{name}/")))
    }
}
