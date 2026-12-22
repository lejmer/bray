use super::built_fixture::BuiltFixture;
use super::core::{BuildMode, NativeAuditTarget, build_fixtures, product_output};

const FIXTURE: &str = "xtask/fixtures/native-execution/sync-index-checks.bray";

/// Checks in both build modes that an index or a range outside its array or slice panics, that the panic runs cleanup and
/// that a catch block receives it.
pub(super) fn audit_index_checks(native: NativeAuditTarget<'_>) -> Result<(), String> {
    for mode in [BuildMode::Debug, BuildMode::Release] {
        let fixture = BuiltFixture::build_command_line("bray-native-index-checks-", native.target, |output| {
            build_fixtures(native, output, mode, None, &[FIXTURE])
        })?;

        let output = product_output(fixture.executable(), "running the index check fixture")?;

        if !output.status.success() {
            return Err(xtask::command::failure(
                &format!("index checks in a {mode:?} build ({})", fixture.executable().display()),
                &output,
            ));
        }
    }

    Ok(())
}
