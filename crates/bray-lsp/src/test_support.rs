use std::path::{Path, PathBuf};
use std::sync::Arc;

use bray_compilation::{Compilation, CompilationOptions, CompilationRequest, SelectedTarget, WorkerBudget};
use bray_source::{SourceId, SourceIdentity, SourceInput, SourceVersion};
use bray_symbols::{PackageIdentity, ProductIdentity, ProductKind};
use tempfile::TempDir;

use crate::workspace::{CompilationRevision, DocumentSnapshot};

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
