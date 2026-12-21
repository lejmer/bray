use super::super::workspace::RustWorkspace;

const SYNTAX: &[&str] = &[
    "bray-source",
    "bray-syntax",
    "bray-parser",
    "bray-declarations",
];

const SEMANTIC: &[&str] = &[
    "bray-symbols",
    "bray-binder",
    "bray-bound-tree",
    "bray-checker",
];

const SEMANTIC_PHASES: &[&str] = &["bray-binder", "bray-bound-tree", "bray-checker"];
const LOWERING: &[&str] = &["bray-lowering", "bray-ir"];

const BACKEND: &[&str] = &[
    "bray-codegen",
    "bray-codegen-llvm",
    "bray-emitter",
    "bray-linker",
];

const LLVM_BACKEND: &[&str] = &["bray-codegen-llvm", "inkwell"];
const ORCHESTRATION: &[&str] = &[
    "bray-compilation",
    "bray-tooling",
    "bray-driver",
    "bray-lsp",
];

/// One production dependency rule for the package in a workspace directory.
#[derive(Clone, Copy, Debug)]
enum Rule {
    /// The package must not depend on any package in these groups.
    Forbid(&'static [&'static [&'static str]]),
    /// The package must have a normal dependency on this package.
    Require(&'static str),
    /// Among the compiler crates under `crates/`, the package may depend only on these and the compiler crates they
    /// already depend on, so it never waits for a rebuild of any other compiler crate.
    CompilerCratesOnly(&'static [&'static str]),
    /// Among workspace packages, the package may depend only on these.
    WorkspacePackagesOnly(&'static [&'static str]),
    /// The package must not have any production dependency.
    NoDependencies,
    /// Only these packages may take a production dependency on the package.
    OnlyDependents(&'static [&'static str]),
}

/// Production dependency boundaries derived from phase and package responsibilities.
///
/// Development dependencies are outside these boundaries, so tests may use any fixture.
const BOUNDARIES: &[(&str, Rule)] = &[
    // Syntax-level crates produce and aggregate syntax without semantic, lowering, or backend knowledge.
    (
        "crates/bray-syntax",
        Rule::Forbid(&[SEMANTIC, LOWERING, BACKEND, ORCHESTRATION]),
    ),
    (
        "crates/bray-parser",
        Rule::Forbid(&[SEMANTIC, LOWERING, BACKEND, ORCHESTRATION]),
    ),
    (
        "crates/bray-declarations",
        Rule::Forbid(&[SEMANTIC, LOWERING, BACKEND, ORCHESTRATION]),
    ),
    // Binding resolves names before checking. The checker checks the MIR that lowering builds, so it reads MIR but
    // never depends on lowering.
    (
        "crates/bray-binder",
        Rule::Forbid(&[&["bray-checker"], LOWERING, BACKEND, ORCHESTRATION]),
    ),
    (
        "crates/bray-checker",
        Rule::Forbid(&[&["bray-lowering"], BACKEND, ORCHESTRATION]),
    ),
    // Code generation consumes MIR, and only the composition root selects the LLVM backend.
    (
        "crates/bray-codegen",
        Rule::Forbid(&[
            SEMANTIC_PHASES,
            &["bray-lowering"],
            ORCHESTRATION,
            LLVM_BACKEND,
        ]),
    ),
    ("crates/bray-codegen", Rule::Require("bray-ir")),
    ("crates/bray-compilation", Rule::Forbid(&[LLVM_BACKEND])),
    // The emitter receives backend artifacts and the linker receives typed link plans.
    (
        "crates/bray-emitter",
        Rule::Forbid(&[SYNTAX, SEMANTIC_PHASES, LOWERING, ORCHESTRATION]),
    ),
    (
        "crates/bray-linker",
        Rule::Forbid(&[
            SYNTAX,
            SEMANTIC_PHASES,
            LOWERING,
            &["bray-codegen", "bray-codegen-llvm", "bray-emitter"],
            ORCHESTRATION,
        ]),
    ),
    // Command packages reach the compiler only through their owned driver.
    ("crates/bray", Rule::Require("bray-tooling")),
    (
        "crates/bray",
        Rule::Forbid(&[&[
            "bray-compilation",
            "bray-formatter",
            "bray-lsp",
            "bray-driver",
        ]]),
    ),
    ("crates/brayc", Rule::Require("bray-driver")),
    ("crates/brayc", Rule::Forbid(&[&["bray-tooling"]])),
    ("crates/brayfmt", Rule::Require("bray-formatter")),
    ("crates/brayfmt", Rule::Forbid(&[&["bray-compilation", "bray-driver", "bray"]])),
    ("crates/bray-driver", Rule::Require("bray-tooling")),
    ("crates/bray-driver", Rule::Forbid(&[&["bray"]])),
    ("crates/bray-tooling", Rule::Forbid(&[&["bray", "bray-driver"]])),
    // Native code and other compiler crates share these records without pulling in dependencies.
    ("crates/bray-runtime-abi", Rule::NoDependencies),
    // Only MIR owners obtain construction authority. Tests that build MIR take it as a development dependency.
    (
        "crates/bray-mir-construction",
        Rule::OnlyDependents(&[
            // Its builders and body rewrites require the capability.
            "bray-ir",
            // It constructs and rewrites every production MIR body.
            "bray-lowering",
            // Its imported executable decoder reassembles an already-lowered serialized body and makes no lowering
            // decisions. The decoder is the only use in this crate.
            "bray-package-interface",
            // Its shared fixtures construct MIR for tests in other crates.
            "bray-testing",
        ]),
    ),
    ("crates/bray-mir-construction", Rule::NoDependencies),
    // Rust style enforcement is project-independent. It shares the prose rules with documentation and message checks.
    ("tools/rust-style", Rule::WorkspacePackagesOnly(&["prose-style"])),
    // Compiler crate tests and tools share the prose rules without pulling in dependencies.
    ("tools/prose-style", Rule::NoDependencies),
    // Repository tasks run without waiting for a rebuild of the checker, code generation, or LLVM.
    (
        "xtask",
        Rule::CompilerCratesOnly(&[
            "bray-target",
            "bray-parser",
            "bray-declarations",
            "bray-formatter",
        ]),
    ),
];

pub(in crate::readiness) fn audit(workspace: &RustWorkspace) -> Result<(), String> {
    require_boundaries(workspace, BOUNDARIES)
}

fn require_boundaries(workspace: &RustWorkspace, boundaries: &[(&str, Rule)]) -> Result<(), String> {
    for (directory, rule) in boundaries {
        require_boundary(workspace, directory, *rule)?;
    }

    Ok(())
}

fn require_boundary(workspace: &RustWorkspace, directory: &str, rule: Rule) -> Result<(), String> {
    let package = workspace.package_dependencies(&format!("{directory}/Cargo.toml"))?;
    let metadata = workspace.dependencies();

    let violation = match rule {
        Rule::Forbid(groups) => groups
            .iter()
            .flat_map(|group| group.iter())
            .find(|forbidden| package.contains_production(forbidden))
            .map(|forbidden| format!("{directory} must not depend on {forbidden}")),
        Rule::Require(required) => {
            (!package.contains_normal(required)).then(|| format!("{directory} must depend on {required}"))
        }
        Rule::CompilerCratesOnly(allowed) => {
            let closure = metadata.production_closure(allowed);

            package
                .production()
                .find(|name| metadata.is_compiler_crate(name) && !closure.contains(*name))
                .map(|name| {
                    format!(
                        "{directory} may depend only on {} and their dependencies among compiler crates, found {name}",
                        allowed.join(", ")
                    )
                })
        }
        Rule::WorkspacePackagesOnly(allowed) => package
            .production()
            .find(|name| metadata.is_workspace_package(name) && !allowed.contains(name))
            .map(|name| format!("{directory} must not depend on workspace package {name}")),
        Rule::NoDependencies => package
            .production()
            .next()
            .map(|name| format!("{directory} must have no dependencies, found {name}")),
        Rule::OnlyDependents(allowed) => metadata
            .production_dependents(package.name())
            .find(|dependent| !allowed.contains(dependent))
            .map(|dependent| {
                format!(
                    "{directory} may be a production dependency only of {}, found {dependent}",
                    allowed.join(", ")
                )
            }),
    };

    violation.map_or(Ok(()), Err)
}

#[cfg(test)]
mod tests {
    use super::super::super::workspace::{RustWorkspace, dependency_workspace};
    use super::{BOUNDARIES, Rule, require_boundaries};

    fn repository() -> RustWorkspace {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../..")
            .canonicalize()
            .expect("resolve the repository root");

        RustWorkspace::load(root).expect("load the repository workspace")
    }

    fn directory(package: &str) -> String {
        if package.contains('/') {
            package.trim_start_matches("./").to_owned()
        } else {
            format!("crates/{package}")
        }
    }

    fn audit_fixture(packages: &[(&str, &str)]) -> Result<(), String> {
        let (_directory, workspace) = dependency_workspace(packages);

        let boundaries = BOUNDARIES
            .iter()
            .filter(|(boundary, _)| packages.iter().any(|(package, _)| *boundary == directory(package)))
            .copied()
            .collect::<Vec<_>>();

        require_boundaries(&workspace, &boundaries)
    }

    // Satisfies the package's required dependencies so only the forbidden edge can fail.
    fn required_dependencies(package: &str) -> String {
        let directory = directory(package);

        BOUNDARIES
            .iter()
            .filter_map(|(boundary, rule)| match rule {
                Rule::Require(required) if *boundary == directory => Some(format!("{required} = \"1\"\n")),
                _ => None,
            })
            .collect()
    }

    fn assert_forbidden(package: &str, forbidden: &str, expected: &str) {
        let required = required_dependencies(package);

        let development = format!(
            r#"
            [dependencies]
            {required}

            [dev-dependencies]
            fixture = {{ package = "{forbidden}", version = "1" }}
        "#
        );

        assert_eq!(audit_fixture(&[(package, &development)]), Ok(()));

        for section in [
            "dependencies",
            "build-dependencies",
            "target.'cfg(windows)'.dependencies",
            "target.'cfg(windows)'.build-dependencies",
        ] {
            let production = format!(
                r#"
                {development}

                [{section}.renamed]
                package = "{forbidden}"
                version = "1"
            "#
            );

            assert_eq!(
                audit_fixture(&[(package, &production)]),
                Err(expected.to_owned()),
                "{package} with {forbidden} in {section}"
            );
        }
    }

    fn assert_forbidden_dependency(package: &str, forbidden: &str) {
        assert_forbidden(
            package,
            forbidden,
            &format!("{} must not depend on {forbidden}", directory(package)),
        );
    }

    #[test]
    fn repository_satisfies_every_dependency_boundary() {
        assert_eq!(require_boundaries(&repository(), BOUNDARIES), Ok(()));
    }

    #[test]
    fn syntax_level_crates_reject_semantic_lowering_and_backend_dependencies() {
        for package in ["bray-syntax", "bray-parser", "bray-declarations"] {
            for forbidden in [
                "bray-symbols",
                "bray-binder",
                "bray-checker",
                "bray-lowering",
                "bray-ir",
                "bray-codegen",
                "bray-compilation",
            ] {
                assert_forbidden_dependency(package, forbidden);
            }
        }
    }

    #[test]
    fn binder_rejects_a_checker_dependency() {
        assert_forbidden_dependency("bray-binder", "bray-checker");
    }

    #[test]
    fn checker_rejects_lowering_and_code_generation_dependencies() {
        for forbidden in ["bray-lowering", "bray-codegen", "bray-codegen-llvm"] {
            assert_forbidden_dependency("bray-checker", forbidden);
        }
    }

    #[test]
    fn code_generation_consumes_mir_without_semantic_or_llvm_dependencies() {
        for forbidden in [
            "bray-binder",
            "bray-bound-tree",
            "bray-checker",
            "bray-lowering",
            "bray-compilation",
            "bray-codegen-llvm",
            "inkwell",
        ] {
            assert_forbidden_dependency("bray-codegen", forbidden);
        }

        for manifest in [
            "# bray-ir\n[package.metadata.readiness]\nnote = 'bray-ir'",
            "[dev-dependencies]\nbray-ir = '1'",
            "[build-dependencies]\nbray-ir = '1'",
        ] {
            assert_eq!(
                audit_fixture(&[("bray-codegen", manifest)]),
                Err("crates/bray-codegen must depend on bray-ir".to_owned())
            );
        }

        assert_eq!(
            audit_fixture(&[("bray-codegen", "[dependencies]\nmir.workspace = true")]),
            Ok(())
        );
    }

    #[test]
    fn compilation_rejects_the_llvm_backend() {
        for forbidden in ["bray-codegen-llvm", "inkwell"] {
            assert_forbidden_dependency("bray-compilation", forbidden);
        }
    }

    #[test]
    fn emitter_and_linker_reject_source_semantic_and_mir_dependencies() {
        for package in ["bray-emitter", "bray-linker"] {
            for forbidden in [
                "bray-source",
                "bray-parser",
                "bray-bound-tree",
                "bray-checker",
                "bray-lowering",
                "bray-ir",
                "bray-compilation",
            ] {
                assert_forbidden_dependency(package, forbidden);
            }
        }

        assert_forbidden_dependency("bray-linker", "bray-emitter");
    }

    #[test]
    fn command_packages_depend_only_on_their_owned_driver() {
        for (package, forbidden) in [
            ("bray", "bray-compilation"),
            ("bray", "bray-driver"),
            ("brayc", "bray-tooling"),
            ("brayfmt", "bray-compilation"),
            ("brayfmt", "bray-driver"),
            ("bray-driver", "bray"),
            ("bray-tooling", "bray-driver"),
        ] {
            assert_forbidden_dependency(package, forbidden);
        }

        assert_eq!(
            audit_fixture(&[("brayc", "[dev-dependencies]\nbray-driver = '1'")]),
            Err("crates/brayc must depend on bray-driver".to_owned())
        );
    }

    #[test]
    fn rust_style_rejects_every_workspace_package() {
        let manifest = r#"
            [dependencies]
            base = { package = "bray-base", path = "../../crates/bray-base" }
        "#;

        assert_eq!(
            audit_fixture(&[("tools/rust-style", manifest), ("bray-base", "")]),
            Err("tools/rust-style must not depend on workspace package bray-base".to_owned())
        );

        assert_eq!(
            audit_fixture(&[
                ("tools/rust-style", &manifest.replace("[dependencies]", "[dev-dependencies]")),
                ("bray-base", ""),
            ]),
            Ok(())
        );

        let prose = r#"
            [dependencies]
            prose-style = { path = "../prose-style" }
        "#;

        assert_eq!(
            audit_fixture(&[
                ("tools/rust-style", prose),
                ("tools/prose-style", ""),
                ("bray-base", "")
            ]),
            Ok(())
        );
    }

    #[test]
    fn xtask_uses_only_the_target_model_parser_and_formatter_among_compiler_crates() {
        let manifest = r#"
            [dependencies]
            bray-formatter = { path = "../crates/bray-formatter" }
            bray-parser = { path = "../crates/bray-parser" }
            bray-source = { path = "../crates/bray-source" }
            rust-style = { path = "../tools/rust-style" }

            [build-dependencies]
            bray-checker = { path = "../crates/bray-checker" }
        "#;

        let packages = |manifest| {
            [
                ("./xtask", manifest),
                ("bray-formatter", "[dependencies]\nbray-source = { path = '../bray-source' }"),
                ("bray-parser", ""),
                ("bray-source", ""),
                ("bray-checker", ""),
                ("tools/rust-style", ""),
            ]
        };

        assert_eq!(
            audit_fixture(&packages(manifest)),
            Err(
                "xtask may depend only on bray-target, bray-parser, bray-declarations, bray-formatter and their dependencies among compiler crates, found bray-checker"
                    .to_owned()
            )
        );

        let development = manifest.replace("[build-dependencies]", "[dev-dependencies]");

        assert_eq!(audit_fixture(&packages(&development)), Ok(()));
    }

    #[test]
    fn dependency_free_crates_reject_any_production_dependency() {
        for package in ["bray-runtime-abi", "bray-mir-construction"] {
            assert_forbidden(
                package,
                "serde",
                &format!("crates/{package} must have no dependencies, found serde"),
            );
        }
    }

    #[test]
    fn construction_capability_has_only_its_listed_dependents() {
        let fixture = |dependent: &str| {
            audit_fixture(&[
                ("bray-mir-construction", ""),
                ("bray-lowering", "[dependencies]\nbray-mir-construction = '1'"),
                ("bray-compilation", dependent),
            ])
        };

        assert_eq!(fixture("[dev-dependencies]\nbray-mir-construction = '1'"), Ok(()));

        for section in [
            "dependencies",
            "build-dependencies",
            "target.'cfg(windows)'.dependencies",
        ] {
            assert_eq!(
                fixture(&format!(
                    "[{section}.renamed]\npackage = \"bray-mir-construction\"\nversion = \"1\""
                )),
                Err(
                    "crates/bray-mir-construction may be a production dependency only of bray-ir, bray-lowering, bray-package-interface, bray-testing, found bray-compilation"
                        .to_owned()
                ),
                "{section}"
            );
        }
    }
}
