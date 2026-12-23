use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use bray_project::ProjectGraph;
use bray_source::SourceVersion;
use bray_symbols::ProductIdentity;

use super::WorkspaceError;
use super::sources::{WorkspaceSource, append_open_source, source_index_for_uri};
use super::state::{DocumentOwner, ProductState, Workspace};
use crate::model::FileEvent;
use crate::panic::contain;

/// One change that the client reports to the workspace.
#[derive(Debug)]
pub(crate) enum WorkspaceChange {
    Opened {
        uri: String,
        version: SourceVersion,
        text: Arc<str>,
    },
    Edited {
        uri: String,
        version: SourceVersion,
        /// The whole text after the edit.
        text: Arc<str>,
    },
    Closed {
        uri: String,
    },
    /// Files changed on disk.
    Files(Vec<FileEvent>),
}

/// What a batch of changes did to the workspace.
#[derive(Debug, Default)]
pub(crate) struct AppliedChanges {
    /// The open documents that have a new compilation.
    pub(crate) documents: BTreeSet<String>,
    /// The changes that did not take effect.
    pub(crate) errors: Vec<WorkspaceError>,
}

impl Workspace {
    /// Applies `changes` in their order and then rebuilds every affected compilation once.
    ///
    /// A change that fails leaves the others in effect. When a compilation fails to build, its documents keep their new
    /// text with the previous compilation, and the next change builds it from the current text. A compiler panic is
    /// contained in the same way.
    pub(crate) fn apply(&mut self, changes: Vec<WorkspaceChange>) -> AppliedChanges {
        let mut changed = BTreeSet::new();
        let mut errors = Vec::new();

        for change in changes {
            match contained(|| self.apply_change(change)) {
                Ok(products) => changed.extend(products),
                Err(error) => errors.push(error),
            }
        }

        // A reload can remove a product that an earlier change touched.
        changed.retain(|product| self.products.contains_key(product));

        let rebuilt = match contained(|| self.rebuild_products_from(&changed)) {
            Ok(rebuilt) => rebuilt,
            Err(error) => {
                errors.push(error);

                BTreeSet::new()
            }
        };

        let documents = self
            .documents
            .iter()
            .filter(|(_, owner)| rebuilt.contains(&owner.product))
            .map(|(uri, _)| uri.to_owned())
            .collect();

        AppliedChanges { documents, errors }
    }

    /// Applies one change to the source texts and returns the products whose compilations it makes stale.
    fn apply_change(&mut self, change: WorkspaceChange) -> Result<BTreeSet<ProductIdentity>, WorkspaceError> {
        let product = match change {
            WorkspaceChange::Opened { uri, version, text } => self.open_source(uri, version, text)?,
            WorkspaceChange::Edited { uri, version, text } => self.edit_document(&uri, version, text)?,
            WorkspaceChange::Closed { uri } => self.close_document(&uri)?,
            WorkspaceChange::Files(changes) => return self.follow_file_changes(&changes),
        };

        Ok(BTreeSet::from([product]))
    }

    pub(super) fn open_source(
        &mut self,
        uri: String,
        version: SourceVersion,
        text: Arc<str>,
    ) -> Result<ProductIdentity, WorkspaceError> {
        let product = self.product_for_uri(&uri)?.identity().clone();

        self.ensure_product_loaded(&product)?;

        let state = self.products.get_mut(&product).ok_or(WorkspaceError::ProductNotFound)?;

        let source_index = match source_index_for_uri(&state.sources, &uri) {
            Some(index) => index,
            None => append_open_source(&mut state.sources, &uri)?,
        };

        let source = state.sources.get_mut(source_index).ok_or(WorkspaceError::DocumentNotFound)?;

        source.uri.clone_from(&uri);
        source.version = version;
        source.text = text;
        source.is_open = true;

        let owner = DocumentOwner::new(product.clone(), source.identity);

        self.documents.insert(uri, owner);

        Ok(product)
    }

    fn edit_document(
        &mut self,
        uri: &str,
        version: SourceVersion,
        text: Arc<str>,
    ) -> Result<ProductIdentity, WorkspaceError> {
        let owner = self.documents.get(uri).ok_or(WorkspaceError::DocumentNotFound)?;
        let source = source_of(&mut self.products, owner)?;

        source.version = version;
        source.text = text;

        // The caller owns the Arc-backed product identity after the document borrow ends.
        Ok(owner.product.clone())
    }

    fn close_document(&mut self, uri: &str) -> Result<ProductIdentity, WorkspaceError> {
        let owner = self.documents.remove(uri).ok_or(WorkspaceError::DocumentNotFound)?;
        let source = source_of(&mut self.products, &owner)?;

        // A document without a file keeps its last text.
        if let Some(path) = source.path.as_ref() {
            // The error owns the path, because it outlives this borrow of the source.
            let text = std::fs::read_to_string(path)
                .map_err(|cause| WorkspaceError::SourceRead { path: path.clone(), cause })?;

            source.version = source
                .version
                .checked_next()
                .ok_or(WorkspaceError::VersionExhausted { current: source.version.raw() })?;

            source.text = text.into();
        }

        source.is_open = false;

        Ok(owner.product)
    }

    /// Opens every document of this workspace in a new workspace for `graph`. Returns the new workspace and the
    /// products that the documents belong to.
    pub(super) fn reopened_for(
        &self,
        graph: ProjectGraph,
    ) -> Result<(Self, BTreeSet<ProductIdentity>), WorkspaceError> {
        let mut reopened = Self::new(
            self.root.clone(),
            Arc::new(graph),
            self.target.clone(),
            self.standard_library.clone(),
            self.worker_budget,
        );

        // Later generations leave every snapshot of the previous state stale.
        reopened.next_generation = self.next_generation;

        let mut products = BTreeSet::new();

        for (uri, owner) in &self.documents {
            let source = self
                .products
                .get(&owner.product)
                .and_then(|state| state.source(owner))
                .ok_or(WorkspaceError::DocumentNotFound)?;

            // The previous workspace stays complete until the new one replaces it.
            products.insert(reopened.open_source(uri.clone(), source.version, source.text.clone())?);
        }

        Ok((reopened, products))
    }
}

fn source_of<'products>(
    products: &'products mut BTreeMap<ProductIdentity, ProductState>,
    owner: &DocumentOwner,
) -> Result<&'products mut WorkspaceSource, WorkspaceError> {
    products
        .get_mut(&owner.product)
        .ok_or(WorkspaceError::ProductNotFound)?
        .sources
        .iter_mut()
        .find(|source| source.identity == owner.identity)
        .ok_or(WorkspaceError::DocumentNotFound)
}

/// Runs one step of an update and turns a compiler panic in it into an error.
fn contained<T>(step: impl FnOnce() -> Result<T, WorkspaceError>) -> Result<T, WorkspaceError> {
    contain(step).unwrap_or_else(|panic| Err(WorkspaceError::Panicked(panic)))
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::sync::Arc;

    use bray_messages::LanguageServerMessage;
    use bray_source::{SourceOrigin, SourceSnapshot};

    use super::contained;
    use crate::test_support::{ProjectFixture, apply, edit_change, open_change};
    use crate::workspace::{DocumentSnapshot, Workspace, WorkspaceError};

    #[test]
    fn document_edits_create_revisioned_immutable_compilation_snapshots() {
        let fixture = ProjectFixture::new();

        let (mut workspace, uri) = fixture.open_workspace(fixture.source_text);

        let opened = document(&workspace, &uri);

        apply(
            &mut workspace,
            vec![edit_change(
                &uri,
                2,
                &fixture.source_text.replace("module app;", "module new;"),
            )],
        );

        let changed = document(&workspace, &uri);

        assert_eq!(opened.revision, 1);
        assert_eq!(changed.revision, 2);

        assert!(!Arc::ptr_eq(&opened.compilation, &changed.compilation));

        assert_eq!(text(&opened), Some(fixture.source_text));
        assert!(text(&changed).is_some_and(|text| text.starts_with("module new;")));

        assert!(!workspace.is_current(&opened.compilation_revision));
        assert!(workspace.is_current(&changed.compilation_revision));
    }

    #[test]
    fn a_batch_of_edits_builds_one_compilation() {
        let fixture = ProjectFixture::new();

        let (mut workspace, uri) = fixture.open_workspace(fixture.source_text);

        let opened = document(&workspace, &uri);

        apply(
            &mut workspace,
            (2..12)
                .map(|version| edit_change(&uri, version, &format!("module app;\n// {version}\n")))
                .collect(),
        );

        let changed = document(&workspace, &uri);

        assert_eq!(text(&changed), Some("module app;\n// 11\n"));

        assert_eq!(
            changed.compilation_revision.generation,
            opened.compilation_revision.generation + 1
        );
    }

    #[test]
    fn a_failed_change_leaves_the_others_in_effect() {
        let fixture = ProjectFixture::new();

        let (mut workspace, uri) = fixture.open_workspace(fixture.source_text);

        let applied = workspace.apply(vec![
            edit_change("file:///unknown.bray", 2, "module unknown;\n"),
            edit_change(&uri, 2, "module app;\n"),
        ]);

        assert!(
            matches!(applied.errors.as_slice(), [WorkspaceError::DocumentNotFound]),
            "{:?}",
            applied.errors
        );

        assert_eq!(text(&document(&workspace, &uri)), Some("module app;\n"));
    }

    #[test]
    fn a_panicking_step_fails_with_the_panic() {
        let failed = contained(|| -> Result<(), WorkspaceError> { panic!("injected update panic") })
            .expect_err("the step panics");

        assert_eq!(failed.message(), LanguageServerMessage::CompilerPanicked);
        assert_eq!(failed.data()["message"], "injected update panic");
    }

    #[test]
    fn edits_invalidate_other_open_documents_in_the_same_compilation() {
        let fixture = ProjectFixture::new();
        let other = fixture.path().join("app").join("src").join("other.bray");

        std::fs::write(&other, "module app;\n")
            .unwrap_or_else(|error| panic!("second test source should write: {error}"));

        let other_uri = SourceOrigin::file_uri_from_path(&other)
            .unwrap_or_else(|error| panic!("second source URI should form: {error:?}"));

        let (mut workspace, uri) = fixture.open_workspace(fixture.source_text);

        apply(&mut workspace, vec![open_change(&other_uri, "module app;\n")]);

        let before = document(&workspace, &other_uri);

        let affected = apply(
            &mut workspace,
            vec![edit_change(
                &uri,
                2,
                &fixture.source_text.replace("module app;", "module changed;"),
            )],
        );

        let after = document(&workspace, &other_uri);

        assert!(affected.contains(&other_uri));

        assert!(!workspace.is_current(&before.compilation_revision));
        assert!(workspace.is_current(&after.compilation_revision));

        assert_eq!(before.revision, after.revision);
    }

    #[test]
    fn workspace_dependencies_use_live_compilations_without_emitted_interfaces() {
        let fixture = ProjectFixture::new();
        let vendor = add_dependency(&fixture);

        let application = concat!(
            "module app;\n",
            "\n",
            "using example.math.math;\n",
            "\n",
            "const FIRST: i32 = example.math.math.start();\n",
            "static SECOND: i32 = example.math.math.start();\n",
            "\n",
            "func main() {}\n",
        );

        let (mut workspace, uri) = fixture.open_workspace(application);

        let opened = document(&workspace, &uri);

        assert!(!fixture.path().join("build").exists());

        let errors = opened.compilation.check_diagnostics();

        assert!(
            !errors.has_errors(),
            "a dependency gives the bodies of its const functions: {errors:?}"
        );

        let dependency_uri = SourceOrigin::file_uri_from_path(&vendor.join("src").join("math.bray"))
            .unwrap_or_else(|error| panic!("dependency source URI should form: {error:?}"));

        let affected = apply(&mut workspace, vec![open_change(&dependency_uri, DEPENDENCY)]);
        let dependent = document(&workspace, &uri);

        assert!(affected.contains(&uri));

        assert!(!workspace.is_current(&opened.compilation_revision));
        assert!(workspace.is_current(&dependent.compilation_revision));

        assert_eq!(opened.revision, dependent.revision);
    }

    #[test]
    fn an_edit_shares_the_unchanged_inputs_of_the_other_compilations() {
        let fixture = ProjectFixture::new();

        add_dependency(&fixture);

        let other = fixture.path().join("app").join("src").join("other.bray");

        std::fs::write(&other, "module app;\n")
            .unwrap_or_else(|error| panic!("second test source should write: {error}"));

        let (mut workspace, uri) = fixture.open_workspace(fixture.source_text);

        let inputs = |workspace: &Workspace| {
            let opened = document(workspace, &uri);

            let text = opened
                .compilation
                .sources()
                .iter()
                .find(|source| {
                    source.identity()
                        != opened
                            .compilation
                            .source(opened.source_id)
                            .map_or_else(|| panic!("the document should have a source"), SourceSnapshot::identity)
                })
                .unwrap_or_else(|| panic!("the product should have a second source"))
                .shared_text();

            let encoded = workspace
                .products
                .values()
                .find_map(|state| state.encoded.get())
                .cloned()
                .unwrap_or_else(|| panic!("the dependency should be encoded"));

            (text, encoded)
        };

        let (text, encoded) = inputs(&workspace);

        apply(&mut workspace, vec![edit_change(&uri, 2, "module app;\n")]);

        let (updated_text, updated_encoded) = inputs(&workspace);

        assert!(Arc::ptr_eq(&text, &updated_text));
        assert!(Arc::ptr_eq(&encoded.interface, &updated_encoded.interface));
        assert!(Arc::ptr_eq(&encoded.implementation, &updated_encoded.implementation));
    }

    const DEPENDENCY: &str = "module math;\n\nconst func start() -> i32\n{\n    return 3;\n}\n";

    /// Adds the workspace dependency `math` to the fixture and returns its directory.
    fn add_dependency(fixture: &ProjectFixture) -> PathBuf {
        let vendor = fixture.path().join("vendor").join("math");

        std::fs::create_dir_all(vendor.join("src"))
            .unwrap_or_else(|error| panic!("vendor source directory should form: {error}"));

        std::fs::write(
            fixture.path().join("bray-workspace.json"),
            r#"{
                "format": 1,
                "package": {"version": "0.1.0"},
                "output_root": "build",
                "targets": [
                    {
                        "name": "native",
                        "identity": "x86_64-unknown-linux-gnu"
                    }
                ],
                "packages": [
                    {
                        "path": "app",
                        "role": "root",
                        "features": []
                    },
                    {
                        "path": "vendor/math",
                        "role": "vendored",
                        "features": []
                    }
                ]
            }"#,
        )
        .unwrap_or_else(|error| panic!("workspace manifest should update: {error}"));

        std::fs::write(
            fixture.path().join("app").join("bray-package.json"),
            r#"{
                "format": 1,
                "identity": "example.application",
                "version": {"workspace": true},
                "features": [],
                "source_roots": [
                    {
                        "name": "main",
                        "path": "src"
                    }
                ],
                "products": [
                    {
                        "name": "application",
                        "kind": "executable",
                        "source_roots": ["main"],
                        "targets": ["native"],
                        "dependencies": [
                            {
                                "package": "example.math",
                                "product": "math"
                            }
                        ],
                        "outputs": ["executable"]
                    }
                ]
            }"#,
        )
        .unwrap_or_else(|error| panic!("application manifest should update: {error}"));

        std::fs::write(
            vendor.join("bray-package.json"),
            r#"{
                "format": 1,
                "identity": "example.math",
                "version": "1.0.0",
                "features": [],
                "source_roots": [
                    {
                        "name": "library",
                        "path": "src"
                    }
                ],
                "products": [
                    {
                        "name": "math",
                        "kind": "library",
                        "source_roots": ["library"],
                        "targets": ["native"],
                        "dependencies": [],
                        "outputs": ["package_interface"]
                    }
                ]
            }"#,
        )
        .unwrap_or_else(|error| panic!("dependency manifest should write: {error}"));

        std::fs::write(vendor.join("src").join("math.bray"), DEPENDENCY)
            .unwrap_or_else(|error| panic!("dependency source should write: {error}"));

        vendor
    }

    fn document(workspace: &Workspace, uri: &str) -> DocumentSnapshot {
        workspace.document(uri).unwrap_or_else(|| panic!("the document should be open"))
    }

    fn text(document: &DocumentSnapshot) -> Option<&str> {
        document.compilation.source(document.source_id).map(SourceSnapshot::text)
    }
}
