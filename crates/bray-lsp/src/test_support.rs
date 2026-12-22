use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use bray_compilation::{Compilation, CompilationOptions, CompilationRequest, SelectedTarget, WorkerBudget};
use bray_project::{ProjectGraph, load_project_graph};
use bray_source::{SourceId, SourceIdentity, SourceInput, SourceOrigin, SourceVersion};
use bray_symbols::{PackageIdentity, ProductIdentity, ProductKind};
use bray_target::TargetIdentity;
use tempfile::TempDir;

use crate::model::ContentChange;
use crate::workspace::{CompilationRevision, DocumentSnapshot, Workspace, WorkspaceChange};

pub(crate) struct ProjectFixture {
    root: TempDir,
    pub(crate) source: PathBuf,
    pub(crate) source_text: &'static str,
}

impl ProjectFixture {
    pub(crate) fn new() -> Self {
        let root = bray_testing::temporary_directory();
        let source = root.path().join("app").join("src").join("main.bray");

        let source_text = concat!(
            "module app;\n",
            "\n",
            "func add(pos left: i32, pos right: i32) -> i32\n",
            "{\n",
            "    return left + right;\n",
            "}\n",
            "\n",
            "func main()\n",
            "{\n",
            "    let value: i32 = add(1, 2);\n",
            "}\n",
        );

        std::fs::create_dir_all(source.parent().unwrap_or(root.path()))
            .unwrap_or_else(|error| panic!("test source directory should form: {error}"));

        std::fs::write(
            root.path().join("bray-workspace.json"),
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
                    }
                ]
            }"#,
        )
        .unwrap_or_else(|error| panic!("test workspace manifest should write: {error}"));

        std::fs::write(
            root.path().join("app").join("bray-package.json"),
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
                        "dependencies": [],
                        "outputs": ["executable"]
                    }
                ]
            }"#,
        )
        .unwrap_or_else(|error| panic!("test package manifest should write: {error}"));

        std::fs::write(&source, source_text).unwrap_or_else(|error| panic!("test source should write: {error}"));

        Self { root, source, source_text }
    }

    pub(crate) fn path(&self) -> &Path {
        self.root.path()
    }

    /// Returns the URI of the project's source file.
    pub(crate) fn uri(&self) -> String {
        SourceOrigin::file_uri_from_path(&self.source)
            .unwrap_or_else(|error| panic!("test source URI should form: {error:?}"))
    }

    /// Loads the project graph and its only target.
    pub(crate) fn graph(&self) -> (Arc<ProjectGraph>, TargetIdentity) {
        let graph =
            load_project_graph(self.path()).unwrap_or_else(|error| panic!("test project should load: {error:?}"));

        let target = graph
            .targets()
            .first()
            .unwrap_or_else(|| panic!("test target should exist"))
            .identity()
            .clone();

        (Arc::new(graph), target)
    }

    /// Loads the project as it is on disk, without open documents.
    pub(crate) fn workspace(&self) -> Workspace {
        let (graph, target) = self.graph();

        Workspace::new(self.path(), graph, target, None, WorkerBudget::serial())
    }

    /// Loads the project and opens its source file with `text`. Returns the workspace and the document's URI.
    pub(crate) fn open_workspace(&self, text: &str) -> (Workspace, String) {
        let mut workspace = self.workspace();
        let uri = self.uri();

        apply(&mut workspace, vec![open_change(&uri, text)]);

        (workspace, uri)
    }
}

/// The change that opens a document as version 1.
pub(crate) fn open_change(uri: &str, text: &str) -> WorkspaceChange {
    WorkspaceChange::Opened {
        uri: uri.to_owned(),
        version: 1,
        text: text.to_owned(),
    }
}

/// The change that replaces the whole text of a document.
pub(crate) fn replace_change(uri: &str, version: i64, text: &str) -> WorkspaceChange {
    WorkspaceChange::Edited {
        uri: uri.to_owned(),
        version,
        edits: vec![ContentChange { range: None, text: text.to_owned() }],
    }
}

/// Applies changes that must all succeed. Returns the documents that have a new compilation.
pub(crate) fn apply(workspace: &mut Workspace, changes: Vec<WorkspaceChange>) -> BTreeSet<String> {
    let applied = workspace.apply(changes);

    assert!(applied.errors.is_empty(), "the changes should apply: {:?}", applied.errors);

    applied.documents
}

/// A document with a function, a call and comments.
pub(crate) fn feature_document() -> DocumentSnapshot {
    document(concat!(
        "module app;\n",
        "\n",
        "func add(pos left: i32, pos right: i32) -> i32\n",
        "{\n",
        "    return left + right;\n",
        "}\n",
        "\n",
        "func main()\n",
        "{\n",
        "    let value: i32 = add(1, 2);\n",
        "    value;\n",
        "}\n",
        "// trailing comment\n",
    ))
}

/// Opens a document in a library product of its own.
pub(crate) fn document(text: &str) -> DocumentSnapshot {
    document_after(&[], text)
}

/// Opens `text` in a library product whose `earlier` sources come before it.
pub(crate) fn document_after(earlier: &[&str], text: &str) -> DocumentSnapshot {
    let Some(package) = PackageIdentity::try_new("test.package") else {
        panic!("test package identity should be valid");
    };

    let earlier_uris = (0..earlier.len()).map(|index| format!("file:///earlier{index}.bray"));

    let sources = earlier
        .iter()
        .zip(earlier_uris)
        .chain([(&text, String::from("file:///test.bray"))])
        .zip(0..)
        .map(|((text, uri), identity)| {
            SourceInput::lsp_open_document(SourceIdentity::new(identity), uri, SourceVersion::new(1), *text)
        })
        .collect::<Vec<_>>();

    let source_id = SourceId::new(earlier.len().try_into().expect("the test has few sources"));

    let request = CompilationRequest::with_options(
        package.clone(),
        sources,
        CompilationOptions::new(WorkerBudget::serial(), ProductKind::Library, SelectedTarget::baseline()),
    );

    let compilation =
        Compilation::load(request).unwrap_or_else(|error| panic!("test compilation should load: {error:?}"));

    let product =
        ProductIdentity::try_new(package, "test").unwrap_or_else(|| panic!("test product identity should be valid"));

    let target = SelectedTarget::baseline().profile().identity().clone();

    DocumentSnapshot {
        compilation: Arc::new(compilation),
        source_id,
        uri: String::from("file:///test.bray"),
        revision: 1,
        compilation_revision: CompilationRevision { product, target, generation: 1 },
        tokens: Arc::default(),
    }
}
