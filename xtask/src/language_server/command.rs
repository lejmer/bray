use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};

use super::benchmark::{Benchmark, measure};
use crate::{command, json, progress, workspace};

const USAGE: &str = "usage: cargo xtask language-server benchmark [--check] [--output <file.json>] [--samples <count>]";

const DEFAULT_SAMPLES: usize = 10;

pub(crate) fn run(mut arguments: impl Iterator<Item = String>) -> ExitCode {
    let result = match arguments.next().as_deref() {
        Some("benchmark") => Options::parse(arguments).and_then(|options| benchmark(&options)),
        Some(action) => Err(format!("unexpected language server command: {action}\n{USAGE}")),
        None => Err(USAGE.to_owned()),
    };

    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{error}");

            ExitCode::FAILURE
        }
    }
}

#[derive(Debug, Eq, PartialEq)]
struct Options {
    check: bool,
    output: Option<PathBuf>,
    samples: usize,
}

impl Options {
    fn parse(mut arguments: impl Iterator<Item = String>) -> Result<Self, String> {
        let mut options = Self {
            check: false,
            output: None,
            samples: DEFAULT_SAMPLES,
        };

        while let Some(argument) = arguments.next() {
            let mut value = || arguments.next().ok_or_else(|| format!("{argument} needs a value\n{USAGE}"));

            match argument.as_str() {
                "--check" => options.check = true,
                "--output" => options.output = Some(PathBuf::from(value()?)),
                "--samples" => {
                    let count = value()?;

                    options.samples = count
                        .parse()
                        .ok()
                        .filter(|count| *count > 0)
                        .ok_or_else(|| format!("--samples needs a positive number, got {count}\n{USAGE}"))?;
                }
                _ => return Err(format!("unexpected argument: {argument}\n{USAGE}")),
            }
        }

        Ok(options)
    }
}

/// Builds `bray-lsp` in the Cargo profile of this executable and measures it.
fn benchmark(options: &Options) -> Result<(), String> {
    let root = workspace::root()?;

    let server = progress::run("Building bray-lsp", || build_server(&root))?;

    let report = progress::run("Measuring the language server", || {
        measure(&Benchmark {
            server: &server,
            workspace: &root.join("standard-library"),
            samples: options.samples,
        })
    })?;

    println!("{}", report.table());

    if let Some(output) = &options.output {
        json::write_pretty(output, &report)?;

        println!("wrote {}", output.display());
    }

    if options.check {
        report.check()
    } else {
        Ok(())
    }
}

fn build_server(root: &Path) -> Result<PathBuf, String> {
    let mut cargo = Command::new("cargo");

    cargo.current_dir(root).args([
        "build",
        "--profile",
        &workspace::task_profile(),
        "--package",
        "bray-lsp",
    ]);

    command::require_status(cargo, "cargo build")?;

    Ok(workspace::task_directory().join(format!("bray-lsp{}", std::env::consts::EXE_SUFFIX)))
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::{DEFAULT_SAMPLES, Options};

    #[test]
    fn options_default_to_a_printed_report() {
        assert_eq!(
            parse(&[]),
            Ok(Options {
                check: false,
                output: None,
                samples: DEFAULT_SAMPLES,
            })
        );
    }

    #[test]
    fn options_select_the_check_the_report_file_and_the_sample_count() {
        assert_eq!(
            parse(&["--check", "--output", "report.json", "--samples", "3"]),
            Ok(Options {
                check: true,
                output: Some(PathBuf::from("report.json")),
                samples: 3,
            })
        );
    }

    #[test]
    fn a_benchmark_without_samples_is_rejected() {
        let error = parse(&["--samples", "0"]).expect_err("zero samples measure nothing");

        assert!(error.starts_with("--samples needs a positive number, got 0"), "{error}");
    }

    fn parse(arguments: &[&str]) -> Result<Options, String> {
        Options::parse(arguments.iter().map(|argument| (*argument).to_owned()))
    }
}
