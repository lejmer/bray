use std::process::ExitStatus;

use super::core::{NativeAuditTarget, build_host_fixture, product_output};
use super::fixtures::{DEBUGGER_TRAP_FIXTURE, TARGET_ABORT_FIXTURE};

/// Requires both target controls to stop the process at once, without a panic report or cleanup.
pub(super) fn audit_catastrophic_termination(native: NativeAuditTarget<'_>) -> Result<(), String> {
    for (name, fixture) in [
        ("target abort", TARGET_ABORT_FIXTURE),
        ("debugger trap without a debugger", DEBUGGER_TRAP_FIXTURE),
    ] {
        let product = build_host_fixture(native, "bray-native-termination-", fixture, false)?;
        let output = product_output(product.executable(), name)?;

        if !stopped_by_trap(output.status) || !output.stdout.is_empty() || !output.stderr.is_empty() {
            return Err(xtask::command::failure(
                &format!("{name} ({})", product.executable().display()),
                &output,
            ));
        }
    }

    Ok(())
}

/// Whether an illegal instruction or a breakpoint ended the process. The target decides which of them a trap raises.
#[cfg(unix)]
fn stopped_by_trap(status: ExitStatus) -> bool {
    use std::os::unix::process::ExitStatusExt;

    const ILLEGAL_INSTRUCTION: i32 = 4;
    const TRACE_TRAP: i32 = 5;

    matches!(status.signal(), Some(ILLEGAL_INSTRUCTION | TRACE_TRAP))
}

/// Whether an illegal instruction or a breakpoint ended the process. The target decides which of them a trap raises.
#[cfg(windows)]
fn stopped_by_trap(status: ExitStatus) -> bool {
    const BREAKPOINT: u32 = 0x8000_0003;
    const ILLEGAL_INSTRUCTION: u32 = 0xC000_001D;

    matches!(status.code().map(i32::cast_unsigned), Some(BREAKPOINT | ILLEGAL_INSTRUCTION))
}
