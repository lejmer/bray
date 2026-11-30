use std::collections::BTreeMap;
use std::sync::Mutex;
use std::time::Instant;

use bray_diagnostics::DiagnosticDocumentParseKind;
use bray_messages::{BuildProgressLineKind, BuildProgressMessageRenderer, BuildProgressOperation};
use bray_tooling::{OutputFormat, write_diagnostic_groups};

use super::model::{
    BuildProgressPackage, BuildProgressPlan, BuildProgressReport, BuildProgressStatus,
    PackageProgressReport,
};
use super::presentation::max_column_width;
use super::terminal::TerminalBuildProgress;
use super::text::{message_action, message_configuration, render_inspection_line, render_line};
use crate::tack::result::TackRunResult;

pub(crate) struct WorkflowProgress {
    interactive: bool,
    verbose: bool,
    reports: Mutex<Vec<BuildProgressReport>>,
}

impl WorkflowProgress {
    pub(crate) const fn new(interactive: bool, verbose: bool) -> Self {
        Self {
            interactive,
            verbose,
            reports: Mutex::new(Vec::new()),
        }
    }

    pub(crate) fn begin(&self, plan: BuildProgressPlan) -> BuildProgressSession<'_> {
        let terminal = self
            .interactive
            .then(|| TerminalBuildProgress::new(&plan, self.verbose));

        BuildProgressSession {
            workflow: self,
            plan,
            terminal,
            started_at: Instant::now(),
            package_states: Mutex::new(BTreeMap::new()),
            package_reports: Mutex::new(Vec::new()),
            completed: false,
        }
    }

    pub(crate) const fn interactive(&self) -> bool {
        self.interactive
    }

    pub(crate) fn write_to_result(
        &self,
        result: &mut TackRunResult,
    ) -> Result<(), DiagnosticDocumentParseKind> {
        let reports = self
            .reports
            .lock()
            .unwrap_or_else(|error| error.into_inner());

        if reports.is_empty() {
            return Ok(());
        }

        match result.output_format() {
            OutputFormat::Text if self.interactive => Ok(()),
            OutputFormat::Text => {
                result.prepend_stderr(&render_plain(&reports, self.verbose));

                Ok(())
            }
            OutputFormat::Json => write_json_report(result, &reports),
        }
    }

    fn push(&self, report: BuildProgressReport) {
        self.reports
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .push(report);
    }
}

pub(crate) struct BuildProgressSession<'workflow> {
    workflow: &'workflow WorkflowProgress,
    plan: BuildProgressPlan,
    terminal: Option<TerminalBuildProgress>,
    started_at: Instant,
    package_states: Mutex<BTreeMap<String, PackageProgressState>>,
    package_reports: Mutex<Vec<PackageProgressReport>>,
    completed: bool,
}

impl BuildProgressSession<'_> {
    pub(crate) fn start_package(&self, identity: &str) {
        let Some(package) = self.package(identity) else {
            return;
        };

        self.package_states
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .entry(package.identity().to_owned())
            .or_insert_with(PackageProgressState::started);

        if let Some(terminal) = &self.terminal {
            terminal.start_package(identity);
        }
    }

    pub(crate) fn finish_package_work(&self, identity: &str, units: u64, success: bool) {
        let Some(package) = self.package(identity) else {
            return;
        };

        let (completed_units, total_completed_units, duration, finalized) = {
            let mut states = self
                .package_states
                .lock()
                .unwrap_or_else(|error| error.into_inner());

            let state = states
                .entry(identity.to_owned())
                .or_insert_with(PackageProgressState::started);

            if state.finished {
                return;
            }

            if success {
                state.completed_units = state
                    .completed_units
                    .saturating_add(units)
                    .min(package.units());
            }

            let finalized = !success || state.completed_units == package.units();

            if finalized {
                state.finished = true;
            }

            let completed_units = state.completed_units;
            let duration = state.started_at.elapsed();

            let total_completed_units = states.values().map(|state| state.completed_units).sum();

            (completed_units, total_completed_units, duration, finalized)
        };

        if let Some(terminal) = &self.terminal {
            terminal.set_package_units(identity, completed_units);
            terminal.set_completed_units(total_completed_units);
        }

        if !finalized {
            return;
        }

        let status = progress_status(success);

        let report = PackageProgressReport::new(package, status, completed_units, duration);

        self.package_reports
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .push(report);

        if let Some(terminal) = &self.terminal {
            terminal.finish_package(identity, status);
        }
    }

    pub(crate) fn finish(mut self, success: bool) {
        self.complete(success);
    }

    fn complete(&mut self, success: bool) {
        if self.completed {
            return;
        }

        let status = progress_status(success);

        let mut package_reports = std::mem::take(
            &mut *self
                .package_reports
                .lock()
                .unwrap_or_else(|error| error.into_inner()),
        );

        package_reports.sort_by_key(|report| {
            self.plan
                .packages()
                .iter()
                .position(|package| package.identity() == report.package())
                .unwrap_or(usize::MAX)
        });

        let report = BuildProgressReport::new(
            &self.plan,
            status,
            self.started_at.elapsed(),
            package_reports,
        );

        if let Some(terminal) = &self.terminal {
            terminal.finish(&self.plan, status, report.inspections());
        }

        self.workflow.push(report);
        self.completed = true;
    }

    fn package(&self, identity: &str) -> Option<&BuildProgressPackage> {
        self.plan
            .packages()
            .iter()
            .find(|package| package.identity() == identity)
    }
}

struct PackageProgressState {
    started_at: Instant,
    completed_units: u64,
    finished: bool,
}

impl PackageProgressState {
    fn started() -> Self {
        Self {
            started_at: Instant::now(),
            completed_units: 0,
            finished: false,
        }
    }
}

impl Drop for BuildProgressSession<'_> {
    fn drop(&mut self) {
        self.complete(false);
    }
}

fn render_plain(reports: &[BuildProgressReport], verbose: bool) -> String {
    let messages = BuildProgressMessageRenderer::english();
    let mut output = String::new();

    for report in reports {
        output.push_str(&messages.heading(
            report.product(),
            message_configuration(report.configuration()),
        ));

        output.push('\n');

        let subject_width = max_column_width(
            report
                .packages()
                .iter()
                .map(PackageProgressReport::package)
                .chain(std::iter::once(report.artifact()))
                .chain(
                    report
                        .inspections()
                        .iter()
                        .map(|inspection| messages.artifact(inspection.diagnostic_kind())),
                ),
        );

        let path_width = max_column_width(
            report
                .packages()
                .iter()
                .map(PackageProgressReport::path)
                .chain(std::iter::once(report.output_path())),
        );

        for package in report.packages() {
            let operation = match package.status() {
                BuildProgressStatus::Complete => BuildProgressOperation::Compiled,
                BuildProgressStatus::Failed => BuildProgressOperation::Failed,
            };

            let subject = format!("{:<subject_width$}", package.package());
            let path = format!("{:<path_width$}", package.path());

            let line = render_line(
                messages,
                BuildProgressLineKind::Package,
                package.status(),
                operation,
                &subject,
                &path,
                package.completed_units(),
                package.total_units(),
                package.duration(),
            );

            output.push_str(&line);
            output.push('\n');

            if verbose {
                output.push_str(&format!(
                    "      {}\n",
                    messages.action(message_action(package.action()))
                ));
            }
        }

        let operation = match report.status() {
            BuildProgressStatus::Complete => BuildProgressOperation::Finished,
            BuildProgressStatus::Failed => BuildProgressOperation::Failed,
        };

        let subject = format!("{:<subject_width$}", report.artifact());
        let path = format!("{:<path_width$}", report.output_path());

        let line = render_line(
            messages,
            BuildProgressLineKind::FinishedProduct,
            report.status(),
            operation,
            &subject,
            &path,
            report.completed_units(),
            report.total_units(),
            report.duration(),
        );

        output.push_str(&line);
        output.push('\n');

        for inspection in report.inspections() {
            let subject = messages.artifact(inspection.diagnostic_kind());

            output.push_str(&render_inspection_line(
                messages,
                &format!("{subject:<subject_width$}"),
                &path,
            ));

            output.push('\n');
        }
    }

    output
}

fn write_json_report(
    result: &mut TackRunResult,
    reports: &[BuildProgressReport],
) -> Result<(), DiagnosticDocumentParseKind> {
    let mut diagnostic_report = if result.diagnostics().is_empty() {
        None
    } else {
        let mut output = Vec::new();
        let mut error = Vec::new();

        write_diagnostic_groups(
            result.diagnostic_groups(),
            OutputFormat::Json,
            &mut output,
            &mut error,
        )
        .map_err(|_| DiagnosticDocumentParseKind::Serialization)?;

        Some(
            serde_json::from_slice::<serde_json::Value>(&output)
                .map_err(|_| DiagnosticDocumentParseKind::Schema)?,
        )
    };

    let has_child_report = !result.stdout().is_empty();

    let mut report = if has_child_report {
        serde_json::from_str::<serde_json::Value>(result.stdout())
            .map_err(|_| DiagnosticDocumentParseKind::Schema)?
    } else {
        diagnostic_report.take().unwrap_or_else(|| {
            serde_json::json!({
                "has_errors": false,
                "diagnostics": [],
            })
        })
    };

    let Some(report) = report.as_object_mut() else {
        return Err(DiagnosticDocumentParseKind::Schema);
    };

    if has_child_report {
        merge_diagnostic_report(report, diagnostic_report.as_ref())?;
    }

    let workflow =
        serde_json::to_value(reports).map_err(|_| DiagnosticDocumentParseKind::Serialization)?;

    report.insert(String::from("build_progress"), workflow);

    let output = serde_json::to_string_pretty(report)
        .map_err(|_| DiagnosticDocumentParseKind::Serialization)?;

    result.replace_stdout(format!("{output}\n"));
    result.clear_diagnostics();

    Ok(())
}

fn merge_diagnostic_report(
    report: &mut serde_json::Map<String, serde_json::Value>,
    additional: Option<&serde_json::Value>,
) -> Result<(), DiagnosticDocumentParseKind> {
    let Some(additional) = additional else {
        return Ok(());
    };

    let additional_has_errors = additional
        .get("has_errors")
        .and_then(serde_json::Value::as_bool)
        .ok_or(DiagnosticDocumentParseKind::Schema)?;

    let additional_diagnostics = additional
        .get("diagnostics")
        .and_then(serde_json::Value::as_array)
        .ok_or(DiagnosticDocumentParseKind::Schema)?;

    let diagnostics = report
        .get_mut("diagnostics")
        .and_then(serde_json::Value::as_array_mut)
        .ok_or(DiagnosticDocumentParseKind::Schema)?;

    diagnostics.extend(additional_diagnostics.iter().cloned());

    if additional_has_errors {
        report.insert(String::from("has_errors"), serde_json::Value::Bool(true));
    }

    Ok(())
}

const fn progress_status(success: bool) -> BuildProgressStatus {
    if success {
        BuildProgressStatus::Complete
    } else {
        BuildProgressStatus::Failed
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use bray_diagnostics::DiagnosticBag;
    use bray_tooling::OutputFormat;

    use super::super::model::{BuildProgressReport, BuildProgressStatus, PackageProgressReport};
    use super::{WorkflowProgress, render_plain};
    use crate::tack::model::TackBuildConfiguration;
    use crate::tack::progress::{BuildProgressAction, BuildProgressPackage, BuildProgressPlan};
    use crate::tack::result::TackRunResult;

    #[test]
    fn plain_progress_retains_precision_while_json_keeps_milliseconds() {
        for (duration, expected, milliseconds) in [
            (Duration::from_nanos(125_125), "125.125 us", 0),
            (Duration::from_nanos(1_234_567_890), "1.234 s", 1_234),
            (Duration::from_secs(60), "1 min", 60_000),
            (Duration::MAX, "307445734561825860.266 min", u64::MAX),
        ] {
            let plan = plan();

            let package = PackageProgressReport::new(
                &plan.packages()[0],
                BuildProgressStatus::Complete,
                12,
                duration,
            );

            let report = BuildProgressReport::new(
                &plan,
                BuildProgressStatus::Complete,
                Duration::from_millis(61_234),
                vec![package],
            );

            let rendered = render_plain(std::slice::from_ref(&report), false);

            assert!(
                rendered
                    .lines()
                    .nth(1)
                    .expect("package row must exist")
                    .ends_with(expected)
            );

            assert!(
                rendered
                    .lines()
                    .last()
                    .expect("product row must exist")
                    .ends_with("1.02 min")
            );

            let progress = WorkflowProgress::new(false, false);

            progress.push(report);

            let mut result = TackRunResult::new(
                std::process::ExitCode::SUCCESS,
                DiagnosticBag::new(),
                OutputFormat::Json,
            );

            assert_eq!(progress.write_to_result(&mut result), Ok(()));

            let json: serde_json::Value =
                serde_json::from_str(result.stdout()).expect("build report must be valid JSON");

            assert_eq!(json["build_progress"][0]["duration_milliseconds"], 61_234);

            assert_eq!(
                json["build_progress"][0]["packages"][0]["duration_milliseconds"],
                milliseconds
            );

            assert!(json["build_progress"][0].get("duration").is_none());

            assert!(
                json["build_progress"][0]["packages"][0]
                    .get("duration")
                    .is_none()
            );
        }
    }

    #[test]
    fn noninteractive_progress_keeps_one_summary_line_per_package() {
        let progress = WorkflowProgress::new(false, false);
        let session = progress.begin(plan());

        session.start_package("std");
        session.finish_package_work("std", 5, true);
        session.finish_package_work("std", 7, true);
        session.start_package("hello_world");
        session.finish_package_work("hello_world", 1, true);
        session.finish_package_work("hello_world", 2, true);
        session.finish(true);

        let mut result = TackRunResult::new(
            std::process::ExitCode::SUCCESS,
            DiagnosticBag::new(),
            OutputFormat::Text,
        );

        assert_eq!(progress.write_to_result(&mut result), Ok(()));

        let lines = result.stderr().lines().collect::<Vec<_>>();

        assert_eq!(lines.len(), 4, "{:#?}", result.stderr());
        assert!(lines[0].starts_with("Building hello_world/application [debug]"));
        assert!(lines[1].starts_with("   ✓ Compiled std"));
        assert!(lines[2].starts_with("   ✓ Compiled hello_world"));
        assert!(lines[3].starts_with("   ✓ Finished application.exe"));
    }

    #[test]
    fn successful_builds_report_retained_inspections_in_the_product_directory() {
        let inspections = vec![
            bray_emitter::ArtifactKind::BackendIr,
            bray_emitter::ArtifactKind::UnoptimizedBackendIr,
        ];

        let progress = WorkflowProgress::new(false, false);
        let session = progress.begin(plan().with_inspections(inspections.clone()));

        session.start_package("std");
        session.finish_package_work("std", 12, true);
        session.start_package("hello_world");
        session.finish_package_work("hello_world", 3, true);
        session.finish(true);

        let mut result = TackRunResult::new(
            std::process::ExitCode::SUCCESS,
            DiagnosticBag::new(),
            OutputFormat::Text,
        );

        assert_eq!(progress.write_to_result(&mut result), Ok(()));

        let lines = result.stderr().lines().collect::<Vec<_>>();

        assert_eq!(lines.len(), 6, "{:#?}", result.stderr());

        let directory = lines[3]
            .find("build/native/debug")
            .expect("the finished line names the output directory");

        for (line, subject) in [
            (lines[4], "backend IR"),
            (lines[5], "unoptimized backend IR"),
        ] {
            assert!(line.starts_with(&format!("   ✓ Retained {subject}")), "{line}");
            assert_eq!(line.find("build/native/debug"), Some(directory), "{line}");
        }

        for (success, expected) in [
            (
                true,
                serde_json::json!(["backend_ir", "unoptimized_backend_ir"]),
            ),
            (false, serde_json::Value::Null),
        ] {
            let progress = WorkflowProgress::new(false, false);
            let session = progress.begin(plan().with_inspections(inspections.clone()));

            session.finish(success);

            let mut result = TackRunResult::new(
                std::process::ExitCode::SUCCESS,
                DiagnosticBag::new(),
                OutputFormat::Json,
            );

            assert_eq!(progress.write_to_result(&mut result), Ok(()));

            let report: serde_json::Value = serde_json::from_str(result.stdout())
                .unwrap_or_else(|error| panic!("progress JSON must parse: {error:?}"));

            assert_eq!(report["build_progress"][0]["inspections"], expected);
        }
    }

    #[test]
    fn noninteractive_verbose_progress_retains_compiler_action_detail() {
        let progress = WorkflowProgress::new(false, true);
        let session = progress.begin(plan());

        session.start_package("std");
        session.finish_package_work("std", 12, true);
        session.finish(true);

        let mut result = TackRunResult::new(
            std::process::ExitCode::SUCCESS,
            DiagnosticBag::new(),
            OutputFormat::Text,
        );

        assert_eq!(progress.write_to_result(&mut result), Ok(()));
        assert!(result.stderr().contains("Checking dependency interface"));
    }

    #[test]
    fn json_progress_remains_structured_and_locale_neutral() {
        let progress = WorkflowProgress::new(false, false);
        let session = progress.begin(plan());

        session.start_package("std");
        session.finish_package_work("std", 12, true);
        session.finish(false);

        let mut result = TackRunResult::new(
            std::process::ExitCode::FAILURE,
            DiagnosticBag::new(),
            OutputFormat::Json,
        );

        assert_eq!(progress.write_to_result(&mut result), Ok(()));

        let report: serde_json::Value = serde_json::from_str(result.stdout())
            .unwrap_or_else(|error| panic!("progress JSON must parse: {error:?}"));

        assert_eq!(report["build_progress"][0]["status"], "failed");

        assert_eq!(
            report["build_progress"][0]["path"],
            "build/native/debug/application.exe"
        );

        assert_eq!(report["build_progress"][0]["packages"][0]["package"], "std");
        assert!(report["build_progress"][0].get("inspections").is_none());
        assert!(result.stdout().find("Compiling").is_none());
    }

    fn plan() -> BuildProgressPlan {
        BuildProgressPlan::new(
            "hello_world/application",
            TackBuildConfiguration::Debug,
            "application.exe",
            "build/native/debug",
            "build/native/debug/application.exe",
            vec![
                BuildProgressPackage::new(
                    "std",
                    "toolchain/standard-library",
                    12,
                    BuildProgressAction::CheckInterface,
                ),
                BuildProgressPackage::new(
                    "hello_world",
                    "examples/hello_world",
                    3,
                    BuildProgressAction::ProduceArtifacts,
                ),
            ],
        )
    }
}
