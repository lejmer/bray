use std::collections::BTreeSet;
use std::path::Path;

use bray_project::{PACKAGE_MANIFEST_FILE_NAME, WORKSPACE_MANIFEST_FILE_NAME};
use bray_source::SourceOrigin;
use bray_symbols::ProductIdentity;
use bray_tooling::load_workspace_graph;

use super::WorkspaceError;
use super::sources::absolute_path;
use super::state::Workspace;
use crate::model::{FileChangeKind, FileEvent};

impl Workspace {
    /// Follows changes to project files on disk.
    ///
    /// A changed manifest, a created or deleted source, and a source changed outside the editor reload the project
    /// graph and every product that open documents need. Open documents keep the text that the editor sent. A change
    /// to the file of an open document is the editor saving it, so it reloads nothing. Returns the products whose
    /// compilations are stale. When the project fails to load, the workspace keeps its previous state.
    pub(super) fn follow_file_changes(
        &mut self,
        changes: &[FileEvent],
    ) -> Result<BTreeSet<ProductIdentity>, WorkspaceError> {
        let mut changes_project = false;

        for change in changes {
            changes_project |= self.changes_project(change)?;
        }

        if !changes_project {
            return Ok(BTreeSet::new());
        }

        let graph =
            load_workspace_graph(&self.root, self.graph.source_authority()).map_err(WorkspaceError::ProjectLoad)?;

        let (reopened, products) = self.reopened_for(graph)?;

        *self = reopened;

        Ok(products)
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

    use bray_compilation::CancellationToken;
    use bray_messages::DiagnosticRenderer;

    use super::super::{Workspace, WorkspaceChange, WorkspaceError};
    use crate::model::{FileChangeKind, FileEvent};
    use crate::query::{Query, execute};
    use crate::test_support::{ProjectFixture, apply};

    #[test]
    fn a_created_source_file_takes_effect_without_a_restart() {
        let fixture = ProjectFixture::new();

        let (mut workspace, uri) = fixture
            .open_workspace("module app;\n\nfunc main()\n{\n    let value: i32 = helper();\n    _ = value;\n}\n");

        assert!(!diagnostic_codes(&workspace, &uri).is_empty());

        let saved = apply(
            &mut workspace,
            vec![WorkspaceChange::Files(vec![event(
                &fixture.source,
                FileChangeKind::Changed,
            )])],
        );

        assert!(saved.is_empty(), "saving an open document should reload nothing");

        let helper = fixture.path().join("app").join("src").join("helper.bray");

        std::fs::write(&helper, "module app;\n\nfunc helper() -> i32\n{\n    return 1;\n}\n")
            .unwrap_or_else(|error| panic!("new source should write: {error}"));

        let reloaded = apply(
            &mut workspace,
            vec![WorkspaceChange::Files(vec![event(
                &helper,
                FileChangeKind::Created,
            )])],
        );

        assert_eq!(reloaded.iter().collect::<Vec<_>>(), [&uri]);
        assert_eq!(diagnostic_codes(&workspace, &uri), Vec::<u64>::new());
    }

    #[test]
    fn an_added_dependency_takes_effect_without_a_restart() {
        let fixture = ProjectFixture::new();

        let (mut workspace, uri) = fixture.open_workspace("module app;\n\nusing example.math;\n\nfunc main()\n{\n    let value: i32 = example.math.math.answer();\n    _ = value;\n}\n",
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

        apply(
            &mut workspace,
            vec![WorkspaceChange::Files(vec![
                event(&workspace_manifest, FileChangeKind::Changed),
                event(&package_manifest, FileChangeKind::Changed),
            ])],
        );

        assert_eq!(diagnostic_codes(&workspace, &uri), Vec::<u64>::new());
    }

    #[test]
    fn a_manifest_that_fails_to_load_keeps_the_previous_state() {
        let fixture = ProjectFixture::new();

        let (mut workspace, uri) = fixture.open_workspace(fixture.source_text);

        let before = workspace
            .document(&uri)
            .unwrap_or_else(|| panic!("the document should be open"));

        let manifest = fixture.path().join("app").join("bray-package.json");

        write(&manifest, "{");

        let failed = workspace.apply(vec![WorkspaceChange::Files(vec![event(
            &manifest,
            FileChangeKind::Changed,
        )])]);

        assert!(
            matches!(failed.errors.as_slice(), [WorkspaceError::ProjectLoad(_)]),
            "a broken manifest should fail to load: {:?}",
            failed.errors
        );

        assert!(workspace.is_current(&before.compilation_revision));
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
