use std::path::Path;
use std::sync::Arc;

use bray_project::{PACKAGE_MANIFEST_FILE_NAME, WORKSPACE_MANIFEST_FILE_NAME};
use bray_source::SourceOrigin;
use bray_tooling::load_workspace_graph;

use super::WorkspaceError;
use super::sources::absolute_path;
use super::state::{DocumentSnapshot, Workspace};
use crate::model::{FileChangeKind, FileEvent};

impl Workspace {
    /// Follows changes to project files on disk.
    ///
    /// A changed manifest, a created or deleted source, and a source changed outside the editor reload the project
    /// graph and every product that open documents need. Open documents keep the text that the editor sent. A change
    /// to the file of an open document is the editor saving it, so it reloads nothing. Returns the open documents with
    /// their new compilations. When the project fails to load, the workspace keeps its previous state.
    pub(crate) fn follow_file_changes(
        &mut self,
        changes: &[FileEvent],
    ) -> Result<Vec<DocumentSnapshot>, WorkspaceError> {
        let mut changes_project = false;

        for change in changes {
            changes_project |= self.changes_project(change)?;
        }

        if !changes_project {
            return Ok(Vec::new());
        }

        let graph =
            load_workspace_graph(&self.root, self.graph.source_authority()).map_err(WorkspaceError::ProjectLoad)?;

        let mut reloaded = Self::new(
            self.root.clone(),
            Arc::new(graph),
            self.target.clone(),
            self.standard_library.clone(),
            self.worker_budget,
        );

        // Later generations leave every snapshot of the previous state stale.
        reloaded.next_generation = self.next_generation;

        for (uri, owner) in &self.documents {
            let source = self
                .products
                .get(&owner.product)
                .and_then(|state| state.sources.iter().find(|source| source.identity == owner.identity))
                .ok_or(WorkspaceError::DocumentNotFound)?;

            reloaded.open_source(uri.clone(), source.version, source.text.clone())?;
        }

        let documents = reloaded.documents.keys().filter_map(|uri| reloaded.document(uri)).collect();

        *self = reloaded;

        Ok(documents)
    }

    fn changes_project(&self, change: &FileEvent) -> Result<bool, WorkspaceError> {
        let path = SourceOrigin::path_from_document_uri(&change.uri)
            .map_err(|cause| WorkspaceError::InvalidDocumentUri { uri: change.uri.clone(), cause })?;

        // Only files on disk belong to the project.
        let Some(path) = path else {
            return Ok(false);
        };

        let path = absolute_path(&path)?;

        if path
            .file_name()
            .is_some_and(|name| name == WORKSPACE_MANIFEST_FILE_NAME || name == PACKAGE_MANIFEST_FILE_NAME)
        {
            return Ok(true);
        }

        Ok(path.extension().is_some_and(|extension| extension == "bray")
            && (change.kind != FileChangeKind::Changed || !self.is_open(&change.uri, &path)))
    }

    fn is_open(&self, uri: &str, path: &Path) -> bool {
        self.documents.contains_key(uri)
            || self
                .products
                .values()
                .flat_map(|state| &state.sources)
                .filter(|source| source.is_open)
                .filter_map(|source| source.path.as_deref())
                .any(|source| absolute_path(source).is_ok_and(|source| source == path))
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;
    use std::sync::Arc;

    use bray_compilation::{CancellationToken, WorkerBudget};
    use bray_messages::DiagnosticRenderer;
    use bray_project::load_project_graph;

    use super::super::{Workspace, WorkspaceError};
    use crate::model::{FileChangeKind, FileEvent};
    use crate::query::{Query, execute};
    use crate::test_support::ProjectFixture;

    #[test]
    fn a_created_source_file_takes_effect_without_a_restart() {
        let fixture = ProjectFixture::new();

        let (mut workspace, uri) =
            open_main(&fixture, "module app;\n\nfunc main()\n{\n    let value: i32 = helper();\n}\n");

        assert!(!diagnostic_codes(&workspace, &uri).is_empty());

        let saved = workspace
            .follow_file_changes(&[event(&fixture.source, FileChangeKind::Changed)])
            .unwrap_or_else(|error| panic!("saving the open document should succeed: {error:?}"));

        assert!(saved.is_empty(), "saving an open document should reload nothing");

        let helper = fixture.path().join("app").join("src").join("helper.bray");

        std::fs::write(&helper, "module app;\n\nfunc helper() -> i32\n{\n    return 1;\n}\n")
            .unwrap_or_else(|error| panic!("new source should write: {error}"));

        let reloaded = workspace
            .follow_file_changes(&[event(&helper, FileChangeKind::Created)])
            .unwrap_or_else(|error| panic!("the project should reload: {error:?}"));

        assert_eq!(reloaded.iter().map(|document| &document.uri).collect::<Vec<_>>(), [&uri]);
        assert_eq!(diagnostic_codes(&workspace, &uri), Vec::<u64>::new());
    }

    #[test]
    fn an_added_dependency_takes_effect_without_a_restart() {
        let fixture = ProjectFixture::new();

        let (mut workspace, uri) = open_main(
            &fixture,
            "module app;\n\nusing example.math;\n\nfunc main()\n{\n    let value: i32 = example.math.math.answer();\n}\n",
        );

        assert!(!diagnostic_codes(&workspace, &uri).is_empty());

        let vendor = fixture.path().join("vendor").join("math");

        write(
            &vendor.join("src").join("math.bray"),
            "module math;\n\nfunc answer() -> i32\n{\n    return 42;\n}\n",
        );

        write(
            &vendor.join("bray-package.json"),
            r#"{"format": 1, "identity": "example.math", "version": "1.0.0", "features": [],
                "source_roots": [{"name": "library", "path": "src"}],
                "products": [{"name": "math", "kind": "library", "source_roots": ["library"], "targets": ["native"],
                              "dependencies": [], "outputs": ["package_interface"]}]}"#,
        );

        let workspace_manifest = fixture.path().join("bray-workspace.json");
        let package_manifest = fixture.path().join("app").join("bray-package.json");

        rewrite(
            &workspace_manifest,
            r#""features": []
                    }"#,
            r#""features": []
                    },
                    {"path": "vendor/math", "role": "vendored", "features": []}"#,
        );

        rewrite(
            &package_manifest,
            r#""dependencies": []"#,
            r#""dependencies": [{"package": "example.math", "product": "math"}]"#,
        );

        workspace
            .follow_file_changes(&[
                event(&workspace_manifest, FileChangeKind::Changed),
                event(&package_manifest, FileChangeKind::Changed),
            ])
            .unwrap_or_else(|error| panic!("the project should reload: {error:?}"));

        assert_eq!(diagnostic_codes(&workspace, &uri), Vec::<u64>::new());
    }

    #[test]
    fn a_manifest_that_fails_to_load_keeps_the_previous_state() {
        let fixture = ProjectFixture::new();

        let (mut workspace, uri) = open_main(&fixture, fixture.source_text);

        let before = workspace
            .document(&uri)
            .unwrap_or_else(|| panic!("the document should be open"));

        let manifest = fixture.path().join("app").join("bray-package.json");

        write(&manifest, "{");

        let failed = workspace.follow_file_changes(&[event(&manifest, FileChangeKind::Changed)]);

        assert!(
            matches!(failed, Err(WorkspaceError::ProjectLoad(_))),
            "a broken manifest should fail to load"
        );

        assert!(workspace.is_current(&before.compilation_revision));
    }

    fn open_main(fixture: &ProjectFixture, text: &str) -> (Workspace, String) {
        let graph =
            load_project_graph(fixture.path()).unwrap_or_else(|error| panic!("test project should load: {error:?}"));

        let target = graph
            .targets()
            .first()
            .unwrap_or_else(|| panic!("test target should exist"))
            .identity()
            .clone();

        let uri = bray_source::SourceOrigin::file_uri_from_path(&fixture.source)
            .unwrap_or_else(|error| panic!("test source URI should form: {error:?}"));

        let mut workspace = Workspace::new(fixture.path(), Arc::new(graph), target, None, WorkerBudget::serial());

        workspace
            .open_document(uri.clone(), 1, text.to_owned())
            .unwrap_or_else(|error| panic!("test document should open: {error:?}"));

        (workspace, uri)
    }

    fn diagnostic_codes(workspace: &Workspace, uri: &str) -> Vec<u64> {
        let document = workspace.document(uri).unwrap_or_else(|| panic!("the document should be open"));

        let report = execute(
            &document,
            Query::Diagnostics,
            DiagnosticRenderer::english(),
            &CancellationToken::new(),
        )
        .unwrap_or_else(|error| panic!("diagnostics should complete: {error:?}"));

        report["items"]
            .as_array()
            .unwrap_or_else(|| panic!("diagnostics should be a list: {report}"))
            .iter()
            .filter_map(|item| item["code"].as_u64())
            .collect()
    }

    fn event(path: &Path, kind: FileChangeKind) -> FileEvent {
        FileEvent {
            uri: bray_source::SourceOrigin::file_uri_from_path(path)
                .unwrap_or_else(|error| panic!("test file URI should form: {error:?}")),
            kind,
        }
    }

    fn write(path: &Path, text: &str) {
        std::fs::create_dir_all(path.parent().unwrap_or_else(|| panic!("test file should have a directory")))
            .unwrap_or_else(|error| panic!("test directory should form: {error}"));

        std::fs::write(path, text).unwrap_or_else(|error| panic!("test file should write: {error}"));
    }

    fn rewrite(path: &Path, from: &str, to: &str) {
        let text = std::fs::read_to_string(path).unwrap_or_else(|error| panic!("test file should read: {error}"));

        assert!(text.contains(from), "{path:?} should contain {from:?}");

        write(path, &text.replace(from, to));
    }
}
