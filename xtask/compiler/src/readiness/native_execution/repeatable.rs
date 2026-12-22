use super::built_fixture::BuiltFixture;

use super::core::{
    BuildMode, NativeAuditTarget, build_fixtures, execute_product, inspect_objects, product_output,
    require_equal_artifacts, require_equal_files, require_evidence,
};

pub(super) fn audit_repeatable_fixture(
    native: NativeAuditTarget<'_>,
    prefix: &str,
    fixture: &str,
    expected: i32,
    name: &str,
    required_object_evidence: &[&str],
) -> Result<(), String> {
    audit_repeatable_fixtures(
        native,
        prefix,
        RepeatableFixtureAudit::new(&[fixture], expected, name, required_object_evidence),
    )
}

/// Inputs that distinguish one repeatable native fixture audit.
pub(super) struct RepeatableFixtureAudit<'fixture> {
    fixtures: &'fixture [&'fixture str],
    expected: i32,
    name: &'fixture str,
    required_object_evidence: &'fixture [&'fixture str],
    stdout: Option<&'fixture str>,
}

impl<'fixture> RepeatableFixtureAudit<'fixture> {
    /// Creates one native fixture audit from its sources and expected evidence.
    pub(super) const fn new(
        fixtures: &'fixture [&'fixture str],
        expected: i32,
        name: &'fixture str,
        required_object_evidence: &'fixture [&'fixture str],
    ) -> Self {
        Self {
            fixtures,
            expected,
            name,
            required_object_evidence,
            stdout: None,
        }
    }

    /// Requires this exact output from the executable, including cleanup.
    pub(super) const fn with_stdout(mut self, stdout: &'fixture str) -> Self {
        self.stdout = Some(stdout);

        self
    }
}

pub(super) fn audit_repeatable_fixtures(
    native: NativeAuditTarget<'_>,
    prefix: &str,
    audit: RepeatableFixtureAudit<'_>,
) -> Result<(), String> {
    let first = BuiltFixture::build_command_line(&format!("{prefix}first-"), native.target, |output| {
        build_fixtures(native, output, BuildMode::Debug, None, audit.fixtures)
    })?;

    let second = BuiltFixture::build_command_line(&format!("{prefix}second-"), native.target, |output| {
        build_fixtures(native, output, BuildMode::Debug, None, audit.fixtures)
    })?;

    require_equal_files(first.executable(), second.executable(), &format!("{} executable", audit.name))?;

    require_equal_artifacts(first.objects(), second.objects())?;

    if !audit.required_object_evidence.is_empty() {
        let report = inspect_objects(native.root, first.objects())?;

        require_evidence(&report, audit.required_object_evidence)?;
    }

    let operation = format!("executing {}", audit.name);
    let executable = first.executable();

    if let Some(expected) = audit.stdout {
        let output = product_output(executable, &operation)?;
        let stdout = String::from_utf8_lossy(&output.stdout).replace("\r\n", "\n");

        if output.status.code() == Some(audit.expected) && stdout == expected && output.stderr.is_empty() {
            return Ok(());
        }

        return Err(xtask::command::failure(&operation, &output));
    }

    execute_product(executable, audit.expected, &operation)
}
