//! Retries for files that another process briefly holds.

use std::io;
use std::time::Duration;

const ATTEMPTS: u32 = 8;
const DELAY: Duration = Duration::from_millis(100);

/// The error code of Windows for a file that another process has open.
const SHARING_VIOLATION: i32 = 32;

/// Runs a file operation, retrying while another process holds the files.
///
/// On Windows, scanning and indexing services open newly written files. Until they close them, an operation fails with
/// access denied or a sharing violation. When the attempts run out, the last failure is reported unchanged.
pub(crate) fn while_held(operation: impl FnMut() -> io::Result<()>) -> io::Result<()> {
    retry(ATTEMPTS, DELAY, operation)
}

/// Runs an operation up to `attempts` times while its files are held, pausing longer after each failure.
fn retry(attempts: u32, delay: Duration, mut operation: impl FnMut() -> io::Result<()>) -> io::Result<()> {
    let mut attempt = 1;

    loop {
        match operation() {
            Err(error) if is_held(&error) && attempt < attempts => {
                std::thread::sleep(delay * attempt);
                attempt += 1;
            }
            result => return result,
        }
    }
}

fn is_held(error: &io::Error) -> bool {
    error.kind() == io::ErrorKind::PermissionDenied || cfg!(windows) && error.raw_os_error() == Some(SHARING_VIOLATION)
}

#[cfg(test)]
mod tests {
    use super::retry;
    use std::io;
    use std::time::Duration;

    #[test]
    fn operations_retry_until_the_holder_releases_the_files() {
        let mut calls = 0;

        let result = retry(4, Duration::ZERO, || {
            calls += 1;

            match calls {
                1 | 2 => Err(io::Error::from(io::ErrorKind::PermissionDenied)),
                _ => Ok(()),
            }
        });

        assert!(result.is_ok(), "{result:?}");
        assert_eq!(calls, 3);
    }

    #[test]
    fn exhausted_retries_report_the_last_exact_failure() {
        let mut calls = 0;

        let result = retry(4, Duration::ZERO, || {
            calls += 1;

            Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                format!("denied on attempt {calls}"),
            ))
        });

        let error = result.expect_err("every attempt is denied");

        assert_eq!(calls, 4);
        assert_eq!(error.kind(), io::ErrorKind::PermissionDenied);
        assert_eq!(error.to_string(), "denied on attempt 4");
    }

    #[test]
    fn other_failures_are_not_retried() {
        let mut calls = 0;

        let result = retry(4, Duration::ZERO, || {
            calls += 1;

            Err(io::Error::from(io::ErrorKind::NotFound))
        });

        assert_eq!(result.map_err(|error| error.kind()), Err(io::ErrorKind::NotFound));
        assert_eq!(calls, 1);
    }
}
