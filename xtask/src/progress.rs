use std::sync::mpsc::{self, RecvTimeoutError};
use std::time::{Duration, Instant};

const PREFIX: &str = "[xtask]";

/// Runs `operation` while reporting its start, completion and elapsed time on standard error.
pub fn run<T, E>(label: &str, operation: impl FnOnce() -> Result<T, E>) -> Result<T, E> {
    eprintln!("{}", start_message(label));

    let started = Instant::now();

    let result = std::thread::scope(|scope| {
        let (done, receiver) = mpsc::channel::<()>();

        let reporter = scope.spawn(move || {
            while let Err(RecvTimeoutError::Timeout) =
                receiver.recv_timeout(Duration::from_secs(30))
            {
                eprintln!("{PREFIX} {label} (still running after {}s)", started.elapsed().as_secs());
            }
        });

        let result = operation();

        drop(done);

        // The scope alone does not wait for the thread to exit. On Windows, a process with LLVM loaded can hang if it
        // exits while another thread is still exiting.
        reporter
            .join()
            .unwrap_or_else(|panic| std::panic::resume_unwind(panic));

        result
    });

    finish(label, started, result)
}

fn finish<T, E>(label: &str, started: Instant, result: Result<T, E>) -> Result<T, E> {
    let outcome = if result.is_ok() { "completed" } else { "failed" };

    eprintln!("{}", finish_message(label, outcome, started.elapsed()));

    result
}

/// Reports progress through a numbered list of items.
pub fn item(index: usize, total: usize, label: &str) {
    eprintln!("{PREFIX} [{index}/{total}] {label}");
}

/// Reports a progress message on standard error.
pub fn message(label: &str) {
    eprintln!("{PREFIX} {label}");
}

fn start_message(label: &str) -> String {
    format!("{PREFIX} {label}")
}

fn finish_message(label: &str, outcome: &str, elapsed: Duration) -> String {
    format!(
        "{PREFIX} {outcome} {label} in {:.1}s",
        elapsed.as_secs_f64()
    )
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::{finish_message, start_message};

    #[test]
    fn phase_messages_include_identity_outcome_and_elapsed_time() {
        assert_eq!(
            start_message("Building compiler tools"),
            "[xtask] Building compiler tools"
        );

        assert_eq!(
            finish_message(
                "Building compiler tools",
                "completed",
                Duration::from_millis(1250)
            ),
            "[xtask] completed Building compiler tools in 1.2s"
        );
    }
}
