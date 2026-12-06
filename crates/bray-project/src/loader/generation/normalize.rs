use bray_diagnostics::DiagnosticSnippet;
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::sync::Arc;

use bray_diagnostics::{
    DiagnosticProjectGeneratorFailure as Failure, DiagnosticProjectManifestField as Field,
};
use bray_standard_library::PackageSourceAuthority;
use bray_symbols::{PackageIdentity, ProductIdentity};

use super::super::validation::{local_name, package_identity, paths_overlap, project_path};
use crate::manifest::GeneratorManifest;
use crate::{
    GeneratorIdentity, GeneratorPermissions, GeneratorTool, ProjectGenerator, ProjectLoadError,
    ProjectPath, ProjectTarget,
};

pub(in super::super) fn normalize_generators(
    manifests: Vec<GeneratorManifest>,
    package: &PackageIdentity,
    targets: &[ProjectTarget],
    manifest_path: &Path,
    authority: PackageSourceAuthority,
) -> Result<Arc<[ProjectGenerator]>, ProjectLoadError> {
    let mut generators = Vec::with_capacity(manifests.len());

    for manifest in manifests {
        let name = local_name(&manifest.name, manifest_path, Field::GeneratorName)?;

        // Generator identities share the package's immutable Arc-backed identity.
        let identity = GeneratorIdentity {
            package: package.clone(),
            name,
        };

        let failure = |failure| ProjectLoadError::Generator {
            path: manifest_path.to_path_buf(),
            generator: identity.clone(),
            failure,
        };

        let tool_package = package_identity(
            &manifest.tool.package,
            manifest_path,
            authority,
            Field::GeneratorTool,
        )?;

        let tool_name = local_name(&manifest.tool.product, manifest_path, Field::GeneratorTool)?;

        let product = ProductIdentity::try_new(tool_package, tool_name)
            .expect("validated tool name must form a product identity");

        let target = targets
            .iter()
            .find(|target| target.name() == manifest.tool.target.as_str())
            .ok_or_else(|| {
                ProjectLoadError::unknown_target(
                    manifest_path.to_path_buf(),
                    Field::GeneratorTool,
                    DiagnosticSnippet::of(&manifest.tool.target),
                )
            })?;

        let inputs = manifest
            .inputs
            .into_iter()
            .map(|path| project_path(&path, false, manifest_path, Field::GeneratorInputs))
            .collect::<Result<Vec<_>, _>>()?;

        let mut seen_inputs = BTreeSet::new();

        for input in &inputs {
            if !seen_inputs.insert(input) {
                return Err(ProjectLoadError::duplicate_selection(
                    manifest_path.to_path_buf(),
                    Field::GeneratorInputs,
                    DiagnosticSnippet::of(input),
                ));
            }
        }

        let generated_inputs = manifest
            .generated_inputs
            .into_iter()
            .map(|input| {
                let name = local_name(&input.generator, manifest_path, Field::GeneratorInputs)?;

                let output =
                    project_path(&input.output, false, manifest_path, Field::GeneratorInputs)?;

                Ok((
                    GeneratorIdentity {
                        package: package.clone(),
                        name,
                    },
                    output,
                ))
            })
            .collect::<Result<Arc<[_]>, ProjectLoadError>>()?;

        let mut seen_generated = BTreeSet::new();

        for input in generated_inputs.iter() {
            if !seen_generated.insert(input) {
                return Err(ProjectLoadError::duplicate_selection(
                    manifest_path.to_path_buf(),
                    Field::GeneratorInputs,
                    DiagnosticSnippet::of(&GeneratedInputReference(&input.0, &input.1)),
                ));
            }
        }

        let mut outputs = manifest
            .outputs
            .into_iter()
            .map(|path| {
                let output = ProjectPath::try_relative(path.as_str()).filter(|_| {
                    Path::new(path.as_str())
                        .extension()
                        .is_some_and(|extension| extension == "bray")
                });

                output.ok_or_else(|| {
                    failure(Failure::InvalidOutput {
                        path: DiagnosticSnippet::of(&path),
                    })
                })
            })
            .collect::<Result<Vec<_>, _>>()?;

        if outputs.is_empty() {
            return Err(ProjectLoadError::missing_selection(
                manifest_path.to_path_buf(),
                Field::GeneratorOutputs,
            ));
        }

        outputs.sort_unstable();

        for (index, output) in outputs.iter().enumerate() {
            if outputs[index + 1..]
                .iter()
                .any(|other| paths_overlap(output, other))
            {
                return Err(failure(Failure::OutputCollision {
                    path: DiagnosticSnippet::of(output),
                }));
            }
        }

        let mut environment = BTreeMap::new();

        for (name, value) in manifest.environment {
            if name.as_str().is_empty()
                || name.as_str().contains(['=', '\0'])
                || value.as_str().contains('\0')
            {
                return Err(failure(Failure::InvalidEnvironment {
                    name: DiagnosticSnippet::of(&name),
                }));
            }

            environment.insert(Arc::from(name.as_str()), Arc::from(value.as_str()));
        }

        generators.push(ProjectGenerator {
            identity,
            tool: GeneratorTool::new(product, target.identity().clone()),
            inputs: inputs.into(),
            generated_inputs,
            outputs: outputs.into(),
            environment,
            permissions: GeneratorPermissions {
                network: manifest.permissions.network,
            },
        });
    }

    generators.sort_unstable_by(|left, right| left.identity.cmp(&right.identity));

    if let Some(pair) = generators
        .windows(2)
        .find(|pair| pair[0].identity == pair[1].identity)
    {
        return Err(ProjectLoadError::duplicate_selection(
            manifest_path.to_path_buf(),
            Field::GeneratorName,
            DiagnosticSnippet::of(&pair[0].identity.local_name()),
        ));
    }

    for generator in &generators {
        for (input, output) in generator.generated_inputs.iter() {
            if !generators
                .iter()
                .any(|candidate| candidate.identity == *input && candidate.outputs.contains(output))
            {
                return Err(ProjectLoadError::Generator {
                    path: manifest_path.to_path_buf(),
                    generator: generator.identity.clone(),
                    failure: Failure::UnknownReference {
                        name: DiagnosticSnippet::of(&GeneratedInputReference(input, output)),
                    },
                });
            }
        }
    }

    Ok(generators.into())
}

/// One generated input, spelled as the producing generator and its output path.
struct GeneratedInputReference<'input>(&'input GeneratorIdentity, &'input ProjectPath);

impl bray_diagnostics::DiagnosticSnippetSource for GeneratedInputReference<'_> {
    fn diagnostic_snippet(&self) -> std::borrow::Cow<'_, str> {
        std::borrow::Cow::Owned(format!("{}/{}", self.0.qualified_name(), self.1.as_str()))
    }
}
