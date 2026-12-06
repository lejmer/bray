use std::fs;
use std::io;
use std::num::NonZeroUsize;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc;
use std::thread;

use bray_base::write_file_durably;
use bray_source::{
    SourceIdentity, SourceLoadError, SourceLoader, SourceOrigin, SourceVersion,
    leading_utf8_bom_len,
};

use crate::format::format_snapshot;
use crate::{FormattedSource, FormatterConfiguration, SourceSyntaxErrors};

/// Failure to format one raw Bray source input.
#[derive(Debug)]
pub enum FormatBytesError {
    /// Source bytes were not valid UTF-8 from the given byte offset.
    InvalidUtf8 { valid_up_to: u32 },
    /// Source text exceeded the formatter's compact source range.
    SourceTooLarge { byte_count: usize },
    /// Source has syntax errors and was left unformatted.
    SyntaxErrors(SourceSyntaxErrors),
}

/// Filesystem behavior selected for a formatting operation.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum FormatMode {
    /// Report whether formatting is needed without changing the file.
    Check,
    /// Write changed formatted source back to the file.
    Write,
}

/// Result of formatting one source file.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum FormatFileOutcome {
    /// The file already matched the formatter output.
    Unchanged,
    /// The file needs formatting and check mode left it unchanged.
    WouldChange,
    /// The formatter wrote changed source to the file.
    Written,
}

impl FormatFileOutcome {
    /// Returns whether the input file differed from formatted output.
    pub const fn changed(self) -> bool {
        matches!(self, Self::WouldChange | Self::Written)
    }
}

/// Cause of a source-file formatting failure.
#[derive(Debug)]
pub enum FormatFileFailure {
    /// Source bytes could not be read.
    Read(io::ErrorKind),
    /// Source bytes could not be formatted.
    Source(FormatBytesError),
    /// Formatted source bytes could not be written.
    Write(io::ErrorKind),
}

/// Typed source-file formatting failure.
#[derive(Debug)]
pub struct FormatFileError {
    path: PathBuf,
    failure: FormatFileFailure,
}

impl FormatFileError {
    /// Returns the file path associated with the failure.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Returns the cause of the failure.
    pub const fn failure(&self) -> &FormatFileFailure {
        &self.failure
    }

    /// Consumes the error and returns its file path and cause.
    pub fn into_parts(self) -> (PathBuf, FormatFileFailure) {
        (self.path, self.failure)
    }

    fn new(path: &Path, failure: FormatFileFailure) -> Self {
        Self {
            path: path.to_path_buf(),
            failure,
        }
    }
}

/// Formats one raw Bray source input.
///
/// Source bytes must be UTF-8. An accepted leading UTF-8 byte order mark is
/// retained in the formatted output and excluded from reported byte offsets.
/// The origin names the input in parser diagnostics for source with syntax
/// errors, which is left unformatted.
pub fn format_bytes(
    bytes: &[u8],
    origin: SourceOrigin,
    configuration: &FormatterConfiguration,
) -> Result<FormattedSource, FormatBytesError> {
    let byte_order_mark_len = leading_utf8_bom_len(bytes);
    let has_byte_order_mark = byte_order_mark_len > 0;
    let byte_count = bytes.len() - byte_order_mark_len;

    let mut loader = SourceLoader::new();

    let snapshot = loader
        .load_bytes(
            SourceIdentity::new(0),
            origin,
            SourceVersion::new(0),
            bytes.to_vec(),
        )
        .map_err(|error| match error {
            SourceLoadError::InvalidUtf8(error) => FormatBytesError::InvalidUtf8 {
                valid_up_to: error.valid_up_to().bytes(),
            },
            SourceLoadError::TextTooLarge(_) => FormatBytesError::SourceTooLarge { byte_count },
            SourceLoadError::TooManySources { .. } => {
                unreachable!("a fresh formatter source loader must accept its first source")
            }
        })?;

    let formatted =
        format_snapshot(&snapshot, configuration).map_err(FormatBytesError::SyntaxErrors)?;

    Ok(if has_byte_order_mark {
        formatted.with_leading_byte_order_mark()
    } else {
        formatted
    })
}

/// Formats one UTF-8 Bray source file in check or write mode.
///
/// A leading UTF-8 byte order mark is retained when write mode changes the
/// file. Unchanged files and files with syntax errors are never rewritten.
pub fn format_file(
    path: impl AsRef<Path>,
    mode: FormatMode,
    configuration: &FormatterConfiguration,
) -> Result<FormatFileOutcome, FormatFileError> {
    let path = path.as_ref();

    let bytes = fs::read(path)
        .map_err(|error| FormatFileError::new(path, FormatFileFailure::Read(error.kind())))?;

    let formatted = format_bytes(&bytes, SourceOrigin::file(path), configuration)
        .map_err(|error| FormatFileError::new(path, FormatFileFailure::Source(error)))?;

    if !formatted.changed() {
        return Ok(FormatFileOutcome::Unchanged);
    }

    if mode == FormatMode::Check {
        return Ok(FormatFileOutcome::WouldChange);
    }

    write_file_durably(path, formatted.text().as_bytes())
        .map_err(|error| FormatFileError::new(path, FormatFileFailure::Write(error.kind())))?;

    Ok(FormatFileOutcome::Written)
}

/// Formats source files concurrently and returns results in input order.
pub fn format_files(
    paths: &[PathBuf],
    mode: FormatMode,
    configuration: &FormatterConfiguration,
    worker_count: NonZeroUsize,
) -> Vec<Result<FormatFileOutcome, FormatFileError>> {
    if paths.len() < 2 || worker_count.get() == 1 {
        return paths
            .iter()
            .map(|path| format_file(path, mode, configuration))
            .collect();
    }

    let worker_count = worker_count.get().min(paths.len());
    let next_index = AtomicUsize::new(0);

    let (sender, receiver) = mpsc::channel();

    thread::scope(|scope| {
        let workers = (0..worker_count)
            .map(|_| {
                let sender = sender.clone();
                let next_index = &next_index;

                scope.spawn(move || {
                    loop {
                        let index = next_index.fetch_add(1, Ordering::Relaxed);

                        let Some(path) = paths.get(index) else {
                            break;
                        };

                        let result = format_file(path, mode, configuration);

                        if sender.send((index, result)).is_err() {
                            break;
                        }
                    }
                })
            })
            .collect::<Vec<_>>();

        drop(sender);

        let mut results = std::iter::repeat_with(|| None)
            .take(paths.len())
            .collect::<Vec<_>>();

        for (index, result) in receiver {
            results[index] = Some(result);
        }

        for worker in workers {
            if let Err(error) = worker.join() {
                std::panic::resume_unwind(error);
            }
        }

        results
            .into_iter()
            .map(|result| {
                result.unwrap_or_else(|| unreachable!("every claimed format operation must finish"))
            })
            .collect()
    })
}
