use std::collections::BTreeMap;
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::ProjectLoadError;
use bray_diagnostics::DiagnosticProjectManifestField;

pub(crate) const MANIFEST_FORMAT_REVISION: u32 = 1;

/// Text decoded from a project document, such as a manifest or a generator report.
///
/// Only document decoding creates it. The loader converts it into a domain value through that
/// value's checked constructor and quotes it when the conversion fails.
#[derive(Clone, Debug, Deserialize, Eq, Hash, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(transparent)]
pub struct ProjectDocumentText(Box<str>);

impl ProjectDocumentText {
    /// Returns the exact decoded text.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl bray_diagnostics::DiagnosticSnippetSource for ProjectDocumentText {
    fn diagnostic_snippet(&self) -> std::borrow::Cow<'_, str> {
        std::borrow::Cow::Borrowed(self.as_str())
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum ManifestRevision {
    Revision1,
}

impl ManifestRevision {
    const fn from_number(number: u32) -> Option<Self> {
        match number {
            MANIFEST_FORMAT_REVISION => Some(Self::Revision1),
            _ => None,
        }
    }
}

#[derive(Deserialize)]
struct ManifestRevisionProbe {
    format: u32,
}

#[derive(Debug, Deserialize, Eq, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct WorkspaceManifest {
    pub format: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub package: Option<WorkspacePackageMetadataManifest>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub formatter_configuration: Option<ProjectDocumentText>,
    pub output_root: ProjectDocumentText,
    pub targets: Vec<TargetManifest>,
    pub packages: Vec<WorkspacePackageManifest>,
}

#[derive(Debug, Deserialize, Eq, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct WorkspacePackageMetadataManifest {
    pub version: ProjectDocumentText,
}

#[derive(Debug, Deserialize, Eq, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct TargetManifest {
    pub name: ProjectDocumentText,
    pub identity: ProjectDocumentText,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cpu: Option<ProjectDocumentText>,
}

#[derive(Debug, Deserialize, Eq, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct WorkspacePackageManifest {
    pub path: ProjectDocumentText,
    pub role: PackageRoleManifest,
    #[serde(default)]
    pub features: Vec<ProjectDocumentText>,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum PackageRoleManifest {
    Root,
    Vendored,
}

#[derive(Debug, Deserialize, Eq, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct PackageManifest {
    pub format: u32,
    pub identity: ProjectDocumentText,
    pub version: PackageVersionManifest,
    #[serde(default)]
    pub features: Vec<ProjectDocumentText>,
    pub source_roots: Vec<SourceRootManifest>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub generators: Vec<GeneratorManifest>,
    pub products: Vec<ProductManifest>,
}

#[derive(Debug, Deserialize, Eq, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(untagged)]
pub(crate) enum PackageVersionManifest {
    Explicit(ProjectDocumentText),
    Inherited(WorkspacePackageVersionManifest),
}

#[derive(Debug, Deserialize, Eq, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct WorkspacePackageVersionManifest {
    pub workspace: bool,
}

/// A rejected inheritance selection is quoted as its canonical document spelling.
impl bray_diagnostics::DiagnosticSnippetSource for WorkspacePackageVersionManifest {
    fn diagnostic_snippet(&self) -> std::borrow::Cow<'_, str> {
        std::borrow::Cow::Owned(serde_json::to_string(self).expect("a decoded version selection serializes"))
    }
}

#[derive(Debug, Deserialize, Eq, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct SourceRootManifest {
    pub name: ProjectDocumentText,
    pub path: ProjectDocumentText,
}

#[derive(Debug, Deserialize, Eq, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct GeneratorManifest {
    pub name: ProjectDocumentText,
    pub tool: GeneratorToolManifest,
    pub inputs: Vec<ProjectDocumentText>,
    pub generated_inputs: Vec<GeneratedInputManifest>,
    pub outputs: Vec<ProjectDocumentText>,
    pub environment: BTreeMap<ProjectDocumentText, ProjectDocumentText>,
    pub permissions: GeneratorPermissionsManifest,
}

#[derive(Debug, Deserialize, Eq, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct GeneratorToolManifest {
    pub package: ProjectDocumentText,
    pub product: ProjectDocumentText,
    pub target: ProjectDocumentText,
}

#[derive(Debug, Deserialize, Eq, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct GeneratedInputManifest {
    pub generator: ProjectDocumentText,
    pub output: ProjectDocumentText,
}

#[derive(Debug, Deserialize, Eq, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct GeneratorPermissionsManifest {
    pub network: bool,
}

#[derive(Debug, Deserialize, Eq, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct DependencyManifest {
    pub package: ProjectDocumentText,
    pub product: ProjectDocumentText,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub when: Option<TargetPredicateManifest>,
}

#[derive(Debug, Deserialize, Eq, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ProductManifest {
    pub name: ProjectDocumentText,
    pub kind: ProductKindManifest,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tested_library: Option<ProjectDocumentText>,
    pub source_roots: Vec<ProjectDocumentText>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub generated_sources: Vec<ProjectDocumentText>,
    pub targets: Vec<ProjectDocumentText>,
    #[serde(default)]
    pub dependencies: Vec<DependencyManifest>,
    pub outputs: Vec<OutputKindManifest>,
    #[serde(default)]
    pub platform_services: Vec<PlatformServiceManifest>,
}

#[derive(Debug, Deserialize, Eq, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct PlatformServiceManifest {
    pub role: ProjectDocumentText,
    pub declaration: ProjectDocumentText,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum ProductKindManifest {
    Executable,
    Library,
    Test,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum OutputKindManifest {
    Assembly,
    BackendIr,
    BackendBitcode,
    RelocatableObject,
    ExecutableModule,
    DebugCompanion,
    PackageInterface,
    PackageImplementation,
    PackageNativeImplementation,
    DependencyMetadata,
    Executable,
    StaticLibrary,
    SharedLibrary,
    LinkedCompanion,
}

#[derive(Clone, Debug, Deserialize, Eq, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(untagged)]
pub(crate) enum TargetPredicateValueManifest {
    String(ProjectDocumentText),
    Usize(u64),
    Boolean(bool),
}

#[derive(Debug, Deserialize, Eq, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(untagged)]
pub(crate) enum TargetPredicateManifest {
    All(AllPredicateManifest),
    Any(AnyPredicateManifest),
    Not(NotPredicateManifest),
    Equals(EqualsPredicateManifest),
    NotEquals(NotEqualsPredicateManifest),
    In(InPredicateManifest),
}

#[derive(Debug, Deserialize, Eq, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct AllPredicateManifest {
    pub all: Vec<TargetPredicateManifest>,
}

#[derive(Debug, Deserialize, Eq, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct AnyPredicateManifest {
    pub any: Vec<TargetPredicateManifest>,
}

#[derive(Debug, Deserialize, Eq, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct NotPredicateManifest {
    pub not: Box<TargetPredicateManifest>,
}

#[derive(Debug, Deserialize, Eq, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct EqualsPredicateManifest {
    pub property: ProjectDocumentText,
    pub equals: TargetPredicateValueManifest,
}

#[derive(Debug, Deserialize, Eq, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct NotEqualsPredicateManifest {
    pub property: ProjectDocumentText,
    pub not_equals: TargetPredicateValueManifest,
}

#[derive(Debug, Deserialize, Eq, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct InPredicateManifest {
    pub property: ProjectDocumentText,
    #[serde(rename = "in")]
    pub values: Vec<TargetPredicateValueManifest>,
}

pub(crate) fn decode_workspace_manifest(source: &str, path: &Path) -> Result<WorkspaceManifest, ProjectLoadError> {
    match manifest_revision(source, path)? {
        ManifestRevision::Revision1 => decode_revision_1(source, path),
    }
}

pub(crate) fn decode_package_manifest(source: &str, path: &Path) -> Result<PackageManifest, ProjectLoadError> {
    match manifest_revision(source, path)? {
        ManifestRevision::Revision1 => decode_revision_1(source, path),
    }
}

/// Decodes and writes one workspace manifest in the canonical supported serialization.
pub fn canonicalize_workspace_manifest(source: &str, path: &Path) -> Result<String, ProjectLoadError> {
    let mut manifest = decode_workspace_manifest(source, path)?;

    manifest.normalize();

    Ok(encode_manifest(&manifest))
}

/// Decodes and writes one package manifest in the canonical supported serialization.
pub fn canonicalize_package_manifest(source: &str, path: &Path) -> Result<String, ProjectLoadError> {
    let mut manifest = decode_package_manifest(source, path)?;

    manifest.normalize();

    Ok(encode_manifest(&manifest))
}

fn manifest_revision(source: &str, path: &Path) -> Result<ManifestRevision, ProjectLoadError> {
    let probe =
        serde_json::from_str::<ManifestRevisionProbe>(source).map_err(|error| parse_manifest_error(path, &error))?;

    ManifestRevision::from_number(probe.format).ok_or_else(|| {
        ProjectLoadError::unsupported_format(
            path.to_path_buf(),
            DiagnosticProjectManifestField::WorkspaceFormat,
            u64::from(probe.format),
            u64::from(MANIFEST_FORMAT_REVISION),
        )
    })
}

fn decode_revision_1<T>(source: &str, path: &Path) -> Result<T, ProjectLoadError>
where
    T: serde::de::DeserializeOwned,
{
    serde_json::from_str(source).map_err(|error| parse_manifest_error(path, &error))
}

fn encode_manifest<T>(manifest: &T) -> String
where
    T: Serialize,
{
    let source = serde_json::to_string_pretty(manifest).expect("project manifests serialize to JSON");

    format!("{source}\n")
}

/// Reports a manifest that `serde_json::from_str` rejected.
///
/// # Panics
///
/// Panics when the error has no source position. Text deserialization positions every
/// syntax, end-of-input and data error it reports.
fn parse_manifest_error(path: &Path, error: &serde_json::Error) -> ProjectLoadError {
    assert!(
        error.line() > 0,
        "serde_json must position a manifest error it read from text: {error}"
    );

    let position = |value: usize| u64::try_from(value).expect("a text position fits in 64 bits");

    ProjectLoadError::ParseManifest {
        path: path.to_path_buf(),
        kind: bray_diagnostics::DiagnosticDocumentParseKind::from(error.classify()),
        line: position(error.line()),
        column: position(error.column()),
    }
}

impl WorkspaceManifest {
    fn normalize(&mut self) {
        self.targets.sort_unstable();

        for package in &mut self.packages {
            package.features.sort_unstable();
            package.features.dedup();
        }

        self.packages.sort_unstable();
    }
}

impl PackageManifest {
    fn normalize(&mut self) {
        self.features.sort_unstable();
        self.features.dedup();
        self.source_roots.sort_unstable();

        for generator in &mut self.generators {
            generator.outputs.sort_unstable();
        }

        self.generators.sort_unstable();

        for product in &mut self.products {
            product.normalize();
        }

        self.products.sort_unstable();
    }
}

impl ProductManifest {
    fn normalize(&mut self) {
        self.source_roots.sort_unstable();
        self.source_roots.dedup();
        self.generated_sources.sort_unstable();
        self.generated_sources.dedup();
        self.targets.sort_unstable();
        self.targets.dedup();
        self.outputs.sort_unstable();
        self.outputs.dedup();
        self.platform_services.sort_unstable();
        self.platform_services.dedup();

        for dependency in &mut self.dependencies {
            if let Some(predicate) = &mut dependency.when {
                predicate.normalize();
            }
        }

        self.dependencies.sort_unstable();
    }
}

impl TargetPredicateManifest {
    fn normalize(&mut self) {
        match self {
            Self::All(manifest) => normalize_predicates(&mut manifest.all),
            Self::Any(manifest) => normalize_predicates(&mut manifest.any),
            Self::Not(manifest) => manifest.not.normalize(),
            Self::In(manifest) => {
                manifest.values.sort_unstable();
                manifest.values.dedup();
            }
            Self::Equals(_) | Self::NotEquals(_) => {}
        }
    }
}

fn normalize_predicates(predicates: &mut Vec<TargetPredicateManifest>) {
    for predicate in predicates.iter_mut() {
        predicate.normalize();
    }

    predicates.sort_unstable();
    predicates.dedup();
}
