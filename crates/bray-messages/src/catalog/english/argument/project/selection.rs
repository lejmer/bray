use super::super::source::{format_english_path, format_english_quoted_code, format_english_quoted_text};

pub(crate) fn format_english_unavailable_cpu(cpu: &bray_diagnostics::DiagnosticUnavailableCpu) -> String {
    let available = cpu
        .available
        .iter()
        .map(|name| format_english_quoted_code(name.as_str()))
        .collect::<Vec<_>>()
        .join(", ");

    format!(
        "CPU {} is not available for target {}. Select one of these CPUs: {available}",
        format_english_quoted_text(cpu.cpu.bounded()),
        format_english_quoted_code(cpu.target.as_str()),
    )
}

pub(crate) fn format_english_project_selection_problem(
    problem: &bray_diagnostics::DiagnosticProjectSelectionProblem,
) -> String {
    use bray_diagnostics::DiagnosticProjectSelectionProblem as Problem;

    match problem {
        Problem::WorkerCountZero => "worker count must be greater than zero".to_owned(),
        Problem::ProfileRequiresCompilation => {
            "profiling is available only for commands that invoke the compiler".to_owned()
        }
        Problem::InvalidStandardLibraryRoot { path } => {
            format!("standard-library root {} must be an absolute path", format_english_path(path))
        }
        Problem::InvalidPackageIdentity(value) => {
            format!(
                "{} is not a valid package identity",
                format_english_quoted_text(value.bounded())
            )
        }
        Problem::InvalidSourcePackageIdentity(value) => {
            format!(
                "{} is not a valid source-package identity",
                format_english_quoted_text(value.bounded())
            )
        }
        Problem::InvalidPackageVersion(value) => {
            format!(
                "{} is not a valid semantic package version",
                format_english_quoted_text(value.bounded())
            )
        }
        Problem::InvalidProductIdentity(value) => {
            format!(
                "{} cannot form a valid product identity",
                format_english_quoted_text(value.bounded())
            )
        }
        Problem::DependencyArgumentCountMismatch { products, interfaces, implementations } => format!(
            "dependency options contain {products} products, {interfaces} interface paths, and {implementations} implementation paths. Each selected product requires one interface path and either zero or one implementation path"
        ),
        Problem::InvalidDependencyProduct(value) => {
            format!(
                "{} is not a valid dependency product identity",
                format_english_quoted_text(value.bounded())
            )
        }
        Problem::InvalidPlatformServiceBinding(value) => {
            format!(
                "{} is not a valid platform-service binding",
                format_english_quoted_text(value.bounded())
            )
        }
        Problem::NoMatchingProduct(selection) => {
            format!(
                "no product and target match selection {}",
                format_english_quoted_text(selection.bounded())
            )
        }
        Problem::NoMatchingSelection { package, product, target } => {
            let part = |value: &Option<bray_diagnostics::DiagnosticSnippet>| {
                value
                    .as_ref()
                    .map_or("*", bray_diagnostics::DiagnosticSnippet::bounded)
                    .to_owned()
            };

            format!(
                "no product and target match selection {}",
                format_english_quoted_text(&[part(package), part(product), part(target)].join("/"))
            )
        }
        Problem::SingleProductRequired { actual } => {
            format!("this command requires exactly one product and target, but {actual} matched")
        }
        Problem::InvalidPackageSelector(value) => {
            format!(
                "{} is not a valid package selector",
                format_english_quoted_text(value.bounded())
            )
        }
        Problem::UnknownPackage(value) => {
            format!("project has no package {}", format_english_quoted_text(value.bounded()))
        }
        Problem::UnknownTarget(value) => {
            format!("project has no target {}", format_english_quoted_text(value.bounded()))
        }
        Problem::UnavailableCpu(cpu) => format_english_unavailable_cpu(cpu),
        Problem::TestTargetAmbiguous { product, targets } => {
            let targets = targets
                .iter()
                .map(|target| format_english_quoted_text(target.as_str()))
                .collect::<Vec<_>>()
                .join(", ");

            format!(
                "test product {} is selected for several targets: {targets}. Select one of them with `--target`",
                format_english_quoted_text(product.as_str())
            )
        }
        Problem::ProductTargetUnavailable { product, target } => format!(
            "product {} is not available for target {}",
            format_english_quoted_text(product.as_str()),
            format_english_quoted_text(target.as_str())
        ),
        Problem::InvalidInstallName(value) => {
            format!(
                "{} is not a portable dependency installation name",
                format_english_quoted_text(value.bounded())
            )
        }
        Problem::MissingExecutable => "the completed build did not publish an executable artifact".to_owned(),
        Problem::MissingExecutableOutput => "the completed build did not publish an executable output path".to_owned(),
        Problem::MissingTestExecutableOutput => {
            "the completed test build did not publish its executable output".to_owned()
        }
        Problem::MissingTestCatalogOutput => "the completed test build did not publish its test catalog".to_owned(),
        Problem::MissingReusableBuildIdentity(product) => format!(
            "the retained test product {} has no reusable build identity",
            format_english_quoted_text(product.as_str()),
        ),
        Problem::ReusableBuildIdentityMismatch { product, part } => format!(
            "the retained test product {} has a mismatched {} identity",
            format_english_quoted_text(product.as_str()),
            format_english_reusable_build_identity_part(*part)
        ),
        Problem::TargetRequired => "this command requires an explicit target".to_owned(),
        Problem::InvalidTestFilter(value) => {
            format!(
                "{} is not a valid test-name filter",
                format_english_quoted_text(value.bounded())
            )
        }
        Problem::InvalidLocale(value) => {
            format!("{} is not a BCP 47 language tag", format_english_quoted_text(value.bounded()))
        }
    }
}

const fn format_english_reusable_build_identity_part(
    part: bray_diagnostics::DiagnosticReusableBuildIdentityPart,
) -> &'static str {
    use bray_diagnostics::DiagnosticReusableBuildIdentityPart as Part;

    match part {
        Part::Inputs => "inputs",
        Part::Compiler => "compiler",
        Part::Toolchain => "toolchain",
        Part::StandardLibrary => "standard library",
        Part::Runtime => "runtime",
        Part::CatalogProtocol => "catalog protocol",
        Part::RunnerProtocol => "runner protocol",
    }
}
