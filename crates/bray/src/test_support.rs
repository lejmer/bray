use std::path::Path;

use tempfile::TempDir;

pub(crate) struct ProjectWorkspace {
    directory: TempDir,
}

impl ProjectWorkspace {
    pub(crate) fn basic() -> Self {
        let workspace = Self::new();

        workspace.write(
            "bray-workspace.json",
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
        );

        workspace.write(
            "app/bray-package.json",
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
        );

        workspace.write("app/src/main.bray", "module app;\n\nfunc main()\n{\n}\n");

        workspace
    }

    /// The basic workspace with a second target for a newer CPU, which its product also selects.
    pub(crate) fn with_two_cpus() -> Self {
        let workspace = Self::basic();

        workspace.replace(
            "bray-workspace.json",
            r#""identity": "x86_64-unknown-linux-gnu""#,
            r#""identity": "x86_64-unknown-linux-gnu"},
                {"name": "modern", "identity": "x86_64-unknown-linux-gnu", "cpu": "x86-64-v3""#,
        );

        workspace.replace("app/bray-package.json", r#"["native"]"#, r#"["native", "modern"]"#);

        workspace
    }

    /// Replaces the only occurrence of `from` in one file.
    pub(crate) fn replace(&self, path: &str, from: &str, to: &str) {
        let content = std::fs::read_to_string(self.path().join(path)).expect("the fixture has the file");

        assert_eq!(content.matches(from).count(), 1, "{content}");

        self.write(path, &content.replace(from, to));
    }

    pub(crate) fn with_vendor() -> Self {
        let workspace = Self::basic();

        workspace.write(
            "bray-workspace.json",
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
        );

        workspace.write(
            "app/bray-package.json",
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
        );

        workspace.write(
            "vendor/math/bray-package.json",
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
        );

        workspace.write("vendor/math/src/math.bray", "module math;\n");

        workspace
    }

    pub(crate) fn standard_library() -> Self {
        let workspace = Self::new();

        workspace.write(
            "bray-workspace.json",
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
                        "path": "std",
                        "role": "root",
                        "features": []
                    }
                ]
            }"#,
        );

        workspace.write(
            "std/bray-package.json",
            r#"{
                "format": 1,
                "identity": "std",
                "version": {"workspace": true},
                "features": [],
                "source_roots": [
                    {"name": "library", "path": "src"},
                    {"name": "tests-api", "path": "tests/api"}
                ],
                "products": [
                    {
                        "name": "library",
                        "kind": "library",
                        "source_roots": ["library"],
                        "targets": ["native"],
                        "dependencies": [],
                        "outputs": ["package_interface"],
                        "platform_services": [
                            {
                                "role": "platform.context.identity",
                                "declaration": "std.platform.context_identity"
                            }
                        ]
                    },
                    {
                        "name": "api",
                        "kind": "test",
                        "tested_library": "library",
                        "source_roots": ["tests-api"],
                        "targets": ["native"],
                        "dependencies": [],
                        "outputs": ["executable"]
                    }
                ]
            }"#,
        );

        workspace.write("std/src/std.bray", "module std;\n");

        workspace.write(
            "std/tests/api/api.bray",
            "module std.tests.api;\n\n@test\nfunc api_contract()\n{\n}\n",
        );

        workspace
    }

    fn new() -> Self {
        Self { directory: bray_testing::temporary_directory() }
    }

    pub(crate) fn path(&self) -> &Path {
        self.directory.path()
    }

    pub(crate) fn set_product_outputs(&self, outputs: &[&str]) {
        let path = self.path().join("app/bray-package.json");

        let source = std::fs::read_to_string(&path)
            .unwrap_or_else(|error| panic!("test package manifest should be readable: {error:?}"));

        let mut manifest: serde_json::Value = serde_json::from_str(&source)
            .unwrap_or_else(|error| panic!("test package manifest should be valid: {error:?}"));

        manifest["products"][0]["outputs"] = serde_json::json!(outputs);

        let source = serde_json::to_string_pretty(&manifest)
            .unwrap_or_else(|error| panic!("test package manifest should serialize: {error:?}"));

        std::fs::write(path, source)
            .unwrap_or_else(|error| panic!("test package manifest should be writable: {error:?}"));
    }

    pub(crate) fn set_formatter_configuration(&self, configuration: &str) {
        let path = self.path().join("bray-workspace.json");

        let source = std::fs::read_to_string(&path)
            .unwrap_or_else(|error| panic!("test workspace manifest should be readable: {error:?}"));

        let mut manifest: serde_json::Value = serde_json::from_str(&source)
            .unwrap_or_else(|error| panic!("test workspace manifest should be valid: {error:?}"));

        manifest["formatter_configuration"] = configuration.into();

        let source = serde_json::to_string_pretty(&manifest)
            .unwrap_or_else(|error| panic!("test workspace manifest should serialize: {error:?}"));

        std::fs::write(path, source)
            .unwrap_or_else(|error| panic!("test workspace manifest should be writable: {error:?}"));
    }

    pub(crate) fn write(&self, relative_path: &str, contents: &str) {
        let path = relative_path
            .split('/')
            .fold(self.path().to_path_buf(), |path, part| path.join(part));

        let parent = path.parent().unwrap_or_else(|| panic!("test file should have a parent"));

        std::fs::create_dir_all(parent).unwrap_or_else(|error| panic!("test file parent should be created: {error:?}"));

        std::fs::write(path, contents).unwrap_or_else(|error| panic!("test file should be written: {error:?}"));
    }
}

/// Parses fixture text as one command-line argument value.
pub(crate) fn command_line_text(text: &str) -> bray_tooling::CommandLineText {
    use clap::builder::TypedValueParser;

    bray_tooling::CommandLineTextParser
        .parse_ref(&clap::Command::new("fixture"), None, std::ffi::OsStr::new(text))
        .expect("fixture argument text is valid UTF-8")
}

/// Decodes fixture text as recorded profile report text.
pub(crate) fn profile_text(text: &str) -> bray_profile::ProfileText {
    serde_json::from_value(serde_json::Value::from(text)).expect("fixture profile text decodes")
}
