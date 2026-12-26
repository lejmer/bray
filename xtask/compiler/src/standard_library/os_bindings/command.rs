use std::path::{Path, PathBuf};
use std::process::Command;

use bray_diagnostics::DiagnosticLlvmToolRole;
use bray_target::{NativeTarget, TargetOutputKind, TargetOutputName};

use super::files;
use super::model::TargetDescription;
use super::sdk::{self, SdkSelection};
use xtask::command::require_success;

pub(in crate::standard_library) fn run(mut arguments: impl Iterator<Item = String>) -> Result<(), String> {
    match arguments.next().as_deref() {
        Some("generate") => generate(arguments),
        Some("probe") => probe(arguments),
        _ => Err("expected `os-bindings <generate [--check] | probe [--target <triple>] --sdk-root <path> [--compiler-root <path>] [--compile-only]>`".to_owned()),
    }
}

pub(in crate::standard_library) fn verify() -> Result<(), String> {
    files::generate(true)
}

fn generate(mut arguments: impl Iterator<Item = String>) -> Result<(), String> {
    let check = match arguments.next().as_deref() {
        None => false,
        Some("--check") => true,
        Some(argument) => return Err(format!("unexpected argument: {argument}")),
    };

    xtask::command::reject_trailing_argument(arguments)?;

    files::generate(check)
}

fn probe(mut arguments: impl Iterator<Item = String>) -> Result<(), String> {
    let mut requested = None;
    let mut sdk_root = None;
    let mut compiler_root = None;
    let mut compile_only = false;

    while let Some(argument) = arguments.next() {
        match argument.as_str() {
            "--target" => {
                let value = arguments.next().ok_or_else(|| "missing value for --target".to_owned())?;

                set_once(&mut requested, value, "--target")?;
            }
            "--sdk-root" => {
                let value = arguments.next().ok_or_else(|| "missing value for --sdk-root".to_owned())?;

                set_once(&mut sdk_root, PathBuf::from(value), "--sdk-root")?;
            }
            "--compiler-root" => {
                let value = arguments.next().ok_or_else(|| "missing value for --compiler-root".to_owned())?;

                set_once(&mut compiler_root, PathBuf::from(value), "--compiler-root")?;
            }
            "--compile-only" => compile_only = true,
            _ => return Err(format!("unexpected argument: {argument}")),
        }
    }

    let sdk_root = sdk_root.ok_or_else(|| "missing required --sdk-root".to_owned())?;

    let host =
        NativeTarget::current().ok_or_else(|| "the current host has no supported native target profile".to_owned())?;

    let requested = match requested {
        Some(name) => NativeTarget::ALL
            .into_iter()
            .find(|target| target.as_str() == name)
            .ok_or_else(|| format!("unsupported native target {name}"))?,
        None => host,
    };

    if !compile_only && requested != host {
        return Err(format!(
            "native OS binding probes run on their exact target host, requested {}, current host {}",
            requested.as_str(),
            host.as_str()
        ));
    }

    files::generate(true)?;

    let loaded = files::load()?;

    let probe = loaded
        .probe(requested.as_str())
        .ok_or_else(|| format!("no OS binding probe exists for {}", requested.as_str()))?;

    let sdk = SdkSelection {
        root: &sdk_root,
        compiler_root: compiler_root.as_deref(),
        compile_only,
    };

    let mut command = compiler_command(&probe.source, requested, probe.target, &sdk)?;

    if compile_only {
        command.args(["-fsyntax-only", "-DBRAY_PROBE_COMPILE_ONLY"]);

        return require_success(command, "compiling the native OS binding probe").map(|_| ());
    }

    let directory = xtask::workspace::scratch_directory("bray-os-binding-probe-")
        .map_err(|error| format!("could not create native probe directory: {error}"))?;

    let executable_name = TargetOutputName::for_native(host.object_format(), TargetOutputKind::Executable)
        .file_name("os_binding_probe")
        .ok_or_else(|| "could not name the native probe executable".to_owned())?;

    let executable = directory.path().join(executable_name);

    command.arg("-o").arg(&executable);

    for link in &probe.target.links {
        command.arg(format!("-l{}", link.name));
    }

    require_success(command, "compiling the native OS binding probe")?;

    xtask::validation_process::success(subprocess::Exec::cmd(&executable), xtask::validation_process::TIMEOUT)
        .map(|_| ())
        .map_err(|error| format!("running the native OS binding probe: {error}"))
}

fn set_once<T>(slot: &mut Option<T>, value: T, option: &str) -> Result<(), String> {
    if slot.replace(value).is_some() {
        return Err(format!("{option} may be specified once"));
    }

    Ok(())
}

fn compiler_command(
    source: &Path,
    target: NativeTarget,
    description: &TargetDescription,
    sdk: &SdkSelection<'_>,
) -> Result<Command, String> {
    let compiler = bray_tooling::llvm_tool_path(DiagnosticLlvmToolRole::CompilerDriver)
        .map_err(|error| format!("the provisioned C compiler is unavailable: {error}"))?;

    let mut command = Command::new(&compiler);

    command
        .args(["-std=c11", "-Wall", "-Wextra", "-Werror"])
        .arg(format!("--target={}", target.as_str()))
        .env_remove("INCLUDE")
        .env_remove("LIB")
        .env_remove("SDKROOT");

    sdk::configure(&mut command, &compiler, target, description, sdk)?;

    command.arg(source);

    Ok(command)
}

#[cfg(test)]
mod tests {
    use super::run;

    #[test]
    fn command_requires_a_known_operation() {
        assert!(run(["unknown".to_owned()].into_iter()).is_err());
    }
}
