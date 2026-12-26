use std::path::{Path, PathBuf};
use std::process::Command;

use bray_target::NativeTarget;

use super::model::{SdkRevision, TargetDescription};
use xtask::command::require_success;

/// The headers and libraries that a probe uses. A probe that is only compiled accepts other revisions than the pinned
/// ones, because the declarations that it checks are the same in all of them.
pub(super) struct SdkSelection<'a> {
    pub(super) root: &'a Path,
    pub(super) compiler_root: Option<&'a Path>,
    pub(super) compile_only: bool,
}

pub(super) fn configure(
    command: &mut Command,
    compiler: &Path,
    target: NativeTarget,
    description: &TargetDescription,
    sdk: &SdkSelection<'_>,
) -> Result<(), String> {
    let root = sdk
        .root
        .canonicalize()
        .map_err(|error| format!("could not resolve SDK root {}: {error}", sdk.root.display()))?;

    match &description.sdk.revision {
        SdkRevision::Linux { distribution, release, .. } => {
            if !sdk.compile_only {
                verify_linux_release(&root, distribution, release)?;
            }

            configure_linux(command, compiler, target, &root)
        }
        SdkRevision::MacOs { version } => {
            if !sdk.compile_only {
                verify_macos_version(&root, version)?;
            }

            command.arg("-isysroot").arg(root);

            Ok(())
        }
        SdkRevision::Windows { version } => {
            configure_windows(command, compiler, target, &root, version, sdk, description)
        }
    }
}

fn configure_linux(command: &mut Command, compiler: &Path, target: NativeTarget, root: &Path) -> Result<(), String> {
    let resource_include = compiler_resource_include(compiler)?;
    let system_include = required_directory(root.join("usr/include"), "Linux SDK include root")?;

    let architecture = match target {
        NativeTarget::X86_64LinuxGnu => "x86_64-linux-gnu",
        NativeTarget::Aarch64LinuxGnu => "aarch64-linux-gnu",
        _ => return Err(format!("{} is not a Linux SDK target", target.as_str())),
    };

    let architecture_include = required_directory(system_include.join(architecture), "Linux target include root")?;

    command
        .arg(format!("--sysroot={}", root.display()))
        .arg("-nostdinc")
        .arg("-isystem")
        .arg(resource_include)
        .arg("-isystem")
        .arg(architecture_include)
        .arg("-isystem")
        .arg(system_include);

    Ok(())
}

fn verify_linux_release(root: &Path, distribution: &str, release: &str) -> Result<(), String> {
    let os_release = root.join("etc/os-release");

    let contents = std::fs::read_to_string(&os_release)
        .map_err(|error| format!("could not read {}: {error}", os_release.display()))?;

    let expected_id = distribution.to_ascii_lowercase();
    let actual_id = release_field(&contents, "ID");
    let actual_version = release_field(&contents, "VERSION_ID");

    if actual_id.as_deref() != Some(expected_id.as_str()) || actual_version.as_deref() != Some(release) {
        return Err(format!("{} is not a {distribution} {release} sysroot", root.display()));
    }

    Ok(())
}

fn release_field(contents: &str, name: &str) -> Option<String> {
    contents.lines().find_map(|line| {
        let value = line.strip_prefix(name)?.strip_prefix('=')?;

        Some(value.trim_matches('"').to_owned())
    })
}

fn verify_macos_version(root: &Path, version: &str) -> Result<(), String> {
    let settings = root.join("SDKSettings.json");

    let bytes = std::fs::read(&settings).map_err(|error| format!("could not read {}: {error}", settings.display()))?;

    let settings: serde_json::Value =
        serde_json::from_slice(&bytes).map_err(|error| format!("could not parse {}: {error}", settings.display()))?;

    if settings.get("Version").and_then(serde_json::Value::as_str) != Some(version) {
        return Err(format!("{} is not macOS SDK revision {version}", root.display()));
    }

    Ok(())
}

fn configure_windows(
    command: &mut Command,
    compiler: &Path,
    target: NativeTarget,
    root: &Path,
    version: &str,
    sdk: &SdkSelection<'_>,
    description: &TargetDescription,
) -> Result<(), String> {
    let architecture = match target {
        NativeTarget::X86_64WindowsMsvc => "x64",
        NativeTarget::Aarch64WindowsMsvc => "arm64",
        _ => return Err(format!("{} is not a Windows SDK target", target.as_str())),
    };

    let include = if sdk.compile_only {
        newest_windows_include(root)?
    } else {
        root.join("Include").join(version)
    };

    // Model validation requires one compiler runtime for every Windows SDK.
    let runtime = description
        .sdk
        .compiler_runtime
        .as_ref()
        .expect("validated Windows SDKs identify a compiler runtime");

    let compiler_root = sdk
        .compiler_root
        .ok_or_else(|| "Windows SDK probes require --compiler-root".to_owned())?
        .canonicalize()
        .map_err(|error| format!("could not resolve compiler root: {error}"))?;

    if !sdk.compile_only && compiler_root.file_name().and_then(|name| name.to_str()) != Some(&runtime.revision) {
        return Err(format!(
            "{} is not compiler runtime revision {}",
            compiler_root.display(),
            runtime.revision
        ));
    }

    let resource_include = compiler_resource_include(compiler)?;

    let runtime_include = required_directory(compiler_root.join("include"), "Visual C++ include root")?;

    let shared = required_directory(include.join("shared"), "Windows shared include root")?;
    let ucrt = required_directory(include.join("ucrt"), "Windows UCRT include root")?;
    let um = required_directory(include.join("um"), "Windows UM include root")?;
    let winrt = required_directory(include.join("winrt"), "Windows WinRT include root")?;

    command
        .arg(crate::windows_crt::CLANG_DYNAMIC_RUNTIME)
        .arg("-nostdinc")
        .arg("-isystem")
        .arg(resource_include)
        .arg("-isystem")
        .arg(runtime_include)
        .arg("-isystem")
        .arg(ucrt)
        .arg("-isystem")
        .arg(shared)
        .arg("-isystem")
        .arg(um)
        .arg("-isystem")
        .arg(winrt);

    if sdk.compile_only {
        return Ok(());
    }

    let library = root.join("Lib").join(version);
    let ucrt_library = required_directory(library.join("ucrt").join(architecture), "Windows UCRT library root")?;
    let um_library = required_directory(library.join("um").join(architecture), "Windows UM library root")?;
    let runtime_library = required_directory(compiler_root.join("lib").join(architecture), "Visual C++ library root")?;

    command
        .arg("-L")
        .arg(runtime_library)
        .arg("-L")
        .arg(ucrt_library)
        .arg("-L")
        .arg(um_library);

    Ok(())
}

fn newest_windows_include(root: &Path) -> Result<PathBuf, String> {
    let include = root.join("Include");

    let entries =
        std::fs::read_dir(&include).map_err(|error| format!("could not list {}: {error}", include.display()))?;

    // Every Windows SDK version has the same number of digits, so the text order is the version order.
    entries
        .filter_map(|entry| entry.ok().map(|entry| entry.path()))
        .filter(|path| path.join("um").is_dir())
        .max()
        .ok_or_else(|| format!("{} contains no Windows SDK", include.display()))
}

fn compiler_resource_include(compiler: &Path) -> Result<PathBuf, String> {
    let output = require_success(
        {
            let mut command = Command::new(compiler);

            command.arg("--print-resource-dir");

            command
        },
        "locating the provisioned C compiler resource directory",
    )?;

    let directory = String::from_utf8(output.stdout)
        .map_err(|error| format!("the C compiler resource directory is not UTF-8: {error}"))?;

    required_directory(
        PathBuf::from(directory.trim()).join("include"),
        "C compiler resource include root",
    )
}

fn required_directory(path: PathBuf, role: &str) -> Result<PathBuf, String> {
    if path.is_dir() {
        return Ok(path);
    }

    Err(format!("{role} {} does not exist", path.display()))
}
