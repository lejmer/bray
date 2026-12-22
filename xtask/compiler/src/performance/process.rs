use std::io::Read;
use std::process::{Child, Command, ExitStatus, Output, Stdio};
use std::time::{Duration, Instant};

/// The elapsed time of one measured interval and the processor time of the whole process that ran it, including the
/// processes that it started and waited for.
///
/// Processor time stays comparable while other programs use the machine. Windows counts it in steps of about 16
/// milliseconds, so a single short process can report none.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct Timing {
    pub(super) elapsed_nanoseconds: u64,
    pub(super) cpu_nanoseconds: u64,
}

/// Runs a command like [`xtask::command::require_success`] and measures it.
pub(super) fn require_success(command: Command, operation: &str) -> Result<(Timing, Output), String> {
    let (timing, output) = run(command).map_err(|error| format!("could not run {operation}: {error}"))?;

    if output.status.success() {
        Ok((timing, output))
    } else {
        Err(xtask::command::failure(operation, &output))
    }
}

/// Runs a command without standard input, captures its output and measures it.
pub(super) fn run(mut command: Command) -> std::io::Result<(Timing, Output)> {
    command.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());

    let accounting = Accounting::start()?;
    let started = Instant::now();
    let mut child = command.spawn()?;

    let stdout = child.stdout.take().expect("the child's standard output is piped");
    let stderr = child.stderr.take().expect("the child's standard error is piped");

    let (stdout, stderr) = std::thread::scope(|scope| {
        let stderr = scope.spawn(|| read(stderr));
        let stdout = read(stdout);

        let stderr = stderr.join().unwrap_or_else(|payload| std::panic::resume_unwind(payload));

        (stdout, stderr)
    });

    let (status, cpu) = accounting.wait(child)?;

    let elapsed = started.elapsed();

    let timing = Timing {
        elapsed_nanoseconds: nanoseconds(elapsed),
        cpu_nanoseconds: nanoseconds(cpu),
    };

    let output = Output { status, stdout: stdout?, stderr: stderr? };

    Ok((timing, output))
}

fn read(mut source: impl Read) -> std::io::Result<Vec<u8>> {
    let mut bytes = Vec::new();

    source.read_to_end(&mut bytes)?;

    Ok(bytes)
}

fn nanoseconds(duration: Duration) -> u64 {
    u64::try_from(duration.as_nanos()).unwrap_or(u64::MAX)
}

/// The operating system reports the processor time of a child and its descendants when the child is waited for.
#[cfg(unix)]
struct Accounting;

#[cfg(unix)]
impl Accounting {
    #[expect(clippy::unnecessary_wraps, reason = "the Windows implementation can fail here")]
    fn start() -> std::io::Result<Self> {
        Ok(Self)
    }

    fn wait(self, child: Child) -> std::io::Result<(ExitStatus, Duration)> {
        let used = wait4::Wait4::wait4(child)?;

        Ok((used.status, used.rusage.utime.saturating_add(used.rusage.stime)))
    }
}

/// Windows reports the processor time of a process without its descendants, but a job counts every process in it.
///
/// This process joins the job and its children inherit it. Adding a child after it started would miss a child that has
/// already ended. The job also counts this process, which only waits while a child runs.
#[cfg(windows)]
struct Accounting {
    before: Duration,
}

#[cfg(windows)]
impl Accounting {
    fn start() -> std::io::Result<Self> {
        job_time().map(|before| Self { before })
    }

    fn wait(self, mut child: Child) -> std::io::Result<(ExitStatus, Duration)> {
        let status = child.wait()?;

        Ok((status, job_time()?.saturating_sub(self.before)))
    }
}

#[cfg(windows)]
fn job_time() -> std::io::Result<Duration> {
    // rust-style: allow(global-mutable-state, reason = "a process joins its job once and can never leave it")
    static JOB: std::sync::Mutex<Option<win32job::Job>> = std::sync::Mutex::new(None);

    let mut job = JOB.lock().unwrap_or_else(std::sync::PoisonError::into_inner);

    if job.is_none() {
        let created = win32job::Job::create().map_err(std::io::Error::other)?;

        created.assign_current_process().map_err(std::io::Error::other)?;

        *job = Some(created);
    }

    let used = job
        .as_ref()
        .expect("the job was created above")
        .query_basic_and_io_accounting_info()
        .map_err(std::io::Error::other)?;

    Ok(used.total_user_time.saturating_add(used.total_kernel_time))
}

#[cfg(test)]
mod tests {
    use std::process::Command;
    use std::time::{Duration, Instant};

    use super::{nanoseconds, run};

    const BUSY_ENVIRONMENT: &str = "BRAY_PERFORMANCE_TEST_BUSY";
    const BUSY: Duration = Duration::from_millis(400);

    /// Does nothing by itself. The test below runs it in a child and in a grandchild.
    #[test]
    fn busy_child() {
        match std::env::var(BUSY_ENVIRONMENT).as_deref() {
            Ok("parent") => {
                let status = busy_command("child").status().expect("the grandchild runs");

                assert!(status.success());
            }
            Ok("child") => {
                let started = Instant::now();

                while started.elapsed() < BUSY {
                    std::hint::spin_loop();
                }
            }
            _ => {}
        }
    }

    #[test]
    fn processor_time_includes_the_processes_that_a_command_starts() {
        let (timing, output) = run(busy_command("parent")).expect("the child runs");

        assert!(output.status.success());
        assert!(String::from_utf8_lossy(&output.stdout).contains("1 passed"));
        assert!(timing.elapsed_nanoseconds >= nanoseconds(BUSY));

        // A busy machine gives the grandchild only part of the interval.
        assert!(timing.cpu_nanoseconds >= nanoseconds(BUSY / 20), "{timing:?}");
    }

    fn busy_command(role: &str) -> Command {
        let mut command = Command::new(std::env::current_exe().expect("the test executable has a path"));

        command
            .args(["--exact", "performance::process::tests::busy_child"])
            .env(BUSY_ENVIRONMENT, role);

        command
    }
}
