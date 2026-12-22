use std::path::Path;

use serde_json::{Value, json};

use super::process::{SOURCE, ServerProcess, write_workspace};

#[test]
fn relative_workspace_roots_open_documents_and_publish_diagnostics() {
    let directory = bray_testing::temporary_directory();
    let workspace = directory.path().join("workspace");
    let source = write_workspace(&workspace);

    for (current_directory, root) in [
        (workspace.clone(), "."),
        (directory.path().to_path_buf(), "workspace"),
        (workspace.join("app"), ".."),
    ] {
        assert_eq!(
            published_diagnostics(&current_directory, root, &source),
            json!([]),
            "workspace root {root:?} from {current_directory:?}"
        );
    }
}

/// Starts the server in `current_directory` with the relative `root` and returns the diagnostics of `source`.
fn published_diagnostics(current_directory: &Path, root: &str, source: &Path) -> Value {
    let mut server = ServerProcess::start(current_directory, root, &[]);

    server.initialize(&json!({ "capabilities": {} }));

    let diagnostics = server.published_diagnostics(source, SOURCE);

    server.exit();

    diagnostics
}
