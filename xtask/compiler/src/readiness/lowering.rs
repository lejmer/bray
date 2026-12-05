use std::collections::BTreeSet;

use serde::Deserialize;

use super::workspace::{
    RustWorkspace, require_executable_source_contracts, require_ordered_names, require_unique_names,
};

const REQUIRED_CONTRACTS: &[&str] = &[
    "mir-validation",
    "lazy-publication",
    "worker-determinism",
    "recovery",
];

const REQUIRED_SEMANTIC_INPUTS: &[&str] = &[
    "CheckerPublication",
    "BodyBehavior",
    "ConstantReferences",
    "ControlFlow",
    "ExpressionTypes",
    "LiteralValues",
    "Patterns",
    "Refinements",
];

const FORBIDDEN_DEPENDENCIES: &[&str] = &[
    "bray-binder",
    "bray-bound-tree",
    "bray-checker",
    "bray-compilation",
    "bray-lowering",
];

const CONSTRUCTION_CRATE: &str = "bray-mir-construction";

/// The only crates whose production code may obtain the MIR construction capability, and why.
/// Crates whose tests build MIR take the token crate as a development dependency.
const CONSTRUCTION_OWNERS: &[(&str, &str)] = &[
    ("bray-ir", "its builders and body rewrites require the capability"),
    ("bray-lowering", "it constructs and rewrites every production MIR body"),
    (
        "bray-package-interface",
        "its imported executable decoder reassembles an already-lowered serialized body and makes no lowering decisions",
    ),
    ("bray-testing", "its shared fixtures construct MIR for tests in other crates"),
];

#[derive(Deserialize)]
struct CoverageFixture {
    bound_expressions: Vec<CoverageRow>,
    structured_expressions: Vec<CoverageRow>,
    patterns: Vec<CoverageRow>,
    unit_roots: Vec<CoverageRow>,
    semantics: Vec<CoverageRow>,
    contracts: Vec<CoverageRow>,
}

#[derive(Deserialize)]
struct CoverageRow {
    name: String,
    production: String,
    test: String,
}

pub(super) fn audit(workspace: &RustWorkspace) -> Result<(), String> {
    let fixture: CoverageFixture = workspace.read_fixture("lowering-coverage.json")?;

    require_enum_coverage(&fixture.bound_expressions, workspace, "BoundExpression")?;

    require_enum_coverage(
        &fixture.structured_expressions,
        workspace,
        "BoundStructuredExpressionKind",
    )?;

    require_enum_coverage(&fixture.patterns, workspace, "BoundPatternKind")?;
    require_enum_coverage(&fixture.unit_roots, workspace, "BoundUnitRoot")?;
    require_semantic_input_coverage(&fixture.semantics, workspace)?;
    require_contract_names(&fixture.contracts)?;
    require_executable_rows(&fixture.contracts, workspace)?;
    require_codegen_boundary(workspace)?;

    require_construction_owners(workspace)
}

fn require_contract_names(rows: &[CoverageRow]) -> Result<(), String> {
    require_ordered_names(
        rows.iter().map(|row| row.name.as_str()),
        REQUIRED_CONTRACTS,
        "lowering readiness contracts",
    )
}

fn require_semantic_input_coverage(
    rows: &[CoverageRow],
    workspace: &RustWorkspace,
) -> Result<(), String> {
    require_unique_names(
        rows.iter().map(|row| row.name.as_str()),
        REQUIRED_SEMANTIC_INPUTS,
        "lowering semantic inputs",
    )?;

    require_executable_rows(rows, workspace)
}

fn require_enum_coverage(
    rows: &[CoverageRow],
    workspace: &RustWorkspace,
    enum_name: &str,
) -> Result<(), String> {
    let expected = workspace
        .enum_variants(enum_name)?
        .iter()
        .cloned()
        .collect::<BTreeSet<_>>();

    let actual = rows
        .iter()
        .map(|row| row.name.clone())
        .collect::<BTreeSet<_>>();

    if actual != expected {
        return Err(format!(
            "lowering coverage fixture drifted from {enum_name}: expected {expected:?}, found {actual:?}"
        ));
    }

    require_executable_rows(rows, workspace)
}

fn require_executable_rows(rows: &[CoverageRow], workspace: &RustWorkspace) -> Result<(), String> {
    require_executable_source_contracts(
        rows.iter().map(|row| {
            (
                row.name.as_str(),
                row.production.as_str(),
                row.test.as_str(),
            )
        }),
        workspace,
        "lowering",
    )
}

fn require_codegen_boundary(workspace: &RustWorkspace) -> Result<(), String> {
    let dependencies = workspace.package_dependencies("crates/bray-codegen/Cargo.toml")?;

    for forbidden in FORBIDDEN_DEPENDENCIES {
        if dependencies.contains_production(forbidden) {
            return Err(format!(
                "bray-codegen must consume MIR without depending on {forbidden}"
            ));
        }
    }

    if dependencies.contains_normal("bray-ir") {
        Ok(())
    } else {
        Err("bray-codegen must depend on bray-ir".to_owned())
    }
}

fn require_construction_owners(workspace: &RustWorkspace) -> Result<(), String> {
    let actual = workspace.production_dependents(CONSTRUCTION_CRATE);

    let expected = CONSTRUCTION_OWNERS
        .iter()
        .map(|(owner, _)| *owner)
        .collect::<BTreeSet<_>>();

    if actual == expected {
        Ok(())
    } else {
        Err(format!(
            "only {expected:?} may depend on {CONSTRUCTION_CRATE} outside development dependencies, found {actual:?}"
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::super::workspace::dependency_workspace;
    use super::{
        CONSTRUCTION_OWNERS, FORBIDDEN_DEPENDENCIES, require_codegen_boundary,
        require_construction_owners,
    };

    #[test]
    fn construction_capability_belongs_to_its_listed_owners() {
        let production = "[dependencies]\nbray-mir-construction = '1'";
        let development = "[dev-dependencies]\nbray-mir-construction = '1'";

        let mut packages = CONSTRUCTION_OWNERS
            .iter()
            .map(|(owner, _)| (*owner, production))
            .collect::<Vec<_>>();

        packages.push(("bray-codegen", development));

        let (_directory, workspace) = dependency_workspace(&packages);

        assert_eq!(require_construction_owners(&workspace), Ok(()));

        packages.push(("bray-compilation", production));

        let (_directory, workspace) = dependency_workspace(&packages);

        assert_eq!(
            require_construction_owners(&workspace),
            Err(
                "only {\"bray-ir\", \"bray-lowering\", \"bray-package-interface\", \"bray-testing\"} may depend on bray-mir-construction outside development dependencies, found {\"bray-compilation\", \"bray-ir\", \"bray-lowering\", \"bray-package-interface\", \"bray-testing\"}"
                    .to_owned()
            )
        );
    }

    #[test]
    fn codegen_boundary_allows_semantic_fixtures_only_as_development_dependencies() {
        for forbidden in FORBIDDEN_DEPENDENCIES {
            for section in ["dev-dependencies", "target.'cfg(windows)'.dev-dependencies"] {
                let manifest = format!(
                    r#"
                    [{section}]
                    fixture = {{ package = "{forbidden}", version = "1" }}

                    [dependencies]
                    bray-ir.workspace = true
                "#
                );

                let (_directory, workspace) = dependency_workspace(&[("bray-codegen", &manifest)]);

                assert_eq!(require_codegen_boundary(&workspace), Ok(()));
            }

            for section in [
                "dependencies",
                "build-dependencies",
                "target.'cfg(windows)'.dependencies",
                "target.'cfg(windows)'.build-dependencies",
            ] {
                let manifest = format!(
                    r#"
                    [dependencies]
                    bray-ir = "1"

                    [dev-dependencies]
                    semantic = {{ package = "{forbidden}", version = "1" }}

                    [{section}.semantic]
                    package = "{forbidden}"
                    version = "1"
                "#
                );

                let (_directory, workspace) = dependency_workspace(&[("bray-codegen", &manifest)]);

                assert_eq!(
                    require_codegen_boundary(&workspace),
                    Err(format!(
                        "bray-codegen must consume MIR without depending on {forbidden}"
                    ))
                );
            }
        }
    }

    #[test]
    fn codegen_boundary_requires_a_normal_mir_dependency() {
        for manifest in [
            "# bray-ir\n[package.metadata.readiness]\nnote = 'bray-ir'",
            "[dev-dependencies]\nbray-ir = '1'",
            "[build-dependencies]\nbray-ir = '1'",
            "[target.'cfg(windows)'.dev-dependencies]\nbray-ir = '1'",
        ] {
            let (_directory, workspace) = dependency_workspace(&[("bray-codegen", manifest)]);

            assert_eq!(
                require_codegen_boundary(&workspace),
                Err("bray-codegen must depend on bray-ir".to_owned())
            );
        }

        let (_directory, workspace) =
            dependency_workspace(&[("bray-codegen", "[dependencies]\nmir.workspace = true")]);

        assert_eq!(require_codegen_boundary(&workspace), Ok(()));
    }
}
