use std::fmt;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use bray_base::NonEmptySharedStr;
use bray_symbols::{NativeLinkKind, NativeLinkRequirement};
use bray_target::{NativeTarget, TargetOutputKind, TargetOutputName};
use object::macho;
use object::read::macho::{FatArch, MachOFatFile32};

pub(crate) struct RustStaticLibrary {
    archive: PathBuf,
    native_links: Vec<NativeLinkRequirement>,
}

impl RustStaticLibrary {
    pub(crate) fn archive(&self) -> &Path {
        &self.archive
    }

    pub(crate) fn native_links(&self) -> &[NativeLinkRequirement] {
        &self.native_links
    }
}

/// Renders one typed native library requirement for rustc and Cargo linking.
pub fn rust_native_link_argument(link: &NativeLinkRequirement) -> String {
    let kind = match link.kind() {
        NativeLinkKind::Framework => "framework",
        NativeLinkKind::Static => "static:-bundle",
        NativeLinkKind::Dynamic | NativeLinkKind::System => "dylib",
    };

    format!("{kind}={}", link.name())
}

/// Reads every member of a trusted producer archive, preserving repeated member names.
pub(crate) fn archive_members(bytes: &[u8]) -> Vec<Vec<u8>> {
    object::read::archive::ArchiveFile::parse(bytes)
        .expect("producer archive must parse")
        .members()
        .map(|member| {
            member
                .expect("producer archive member must parse")
                .data(bytes)
                .expect("producer archive member must be in bounds")
                .to_vec()
        })
        .collect()
}

/// Packs independently generated native members into one deterministic linker archive.
pub(crate) fn archive_bytes(tool: &Path, members: &[Vec<u8>], extension: &str) -> io::Result<Vec<u8>> {
    if members.is_empty() {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "archive requires members"));
    }

    let directory = xtask::workspace::scratch_directory("bray-native-archive-")?;

    let archive = directory.path().join("members.lib");
    let mut names = Vec::with_capacity(members.len());

    for (index, bytes) in members.iter().enumerate() {
        let name = format!("{index:04}.{extension}");

        fs::write(directory.path().join(&name), bytes)?;
        names.push(name);
    }

    let output = Command::new(tool)
        .current_dir(directory.path())
        .arg("crsD")
        .arg(&archive)
        .args(&names)
        .output()?;

    if !output.status.success() {
        return Err(io::Error::other(format!(
            "archive tool failed: {}",
            String::from_utf8_lossy(&output.stderr).trim(),
        )));
    }

    fs::read(archive)
}

pub(crate) fn build_rust_static_library(
    root: &Path,
    target: NativeTarget,
    package: &str,
    profile: &str,
) -> Result<RustStaticLibrary, BuildError> {
    build_rust_static_library_with_configuration(root, target, package, profile, NativeCompilation::Object)
}

pub(crate) fn build_thin_lto_rust_static_library(
    root: &Path,
    target: NativeTarget,
    package: &str,
    profile: &str,
) -> Result<RustStaticLibrary, BuildError> {
    build_rust_static_library_with_configuration(root, target, package, profile, NativeCompilation::ThinLto)
}

/// Reads the archive of LLVM compiler-rt builtins that implement the calls LLVM code generation emits.
pub(crate) fn target_compiler_support(target: NativeTarget) -> Result<Vec<u8>, BuildError> {
    let driver = bray_tooling::llvm_tool_path(bray_diagnostics::DiagnosticLlvmToolRole::CompilerDriver)
        .map_err(|error| BuildError::CompilerSupport(error.to_string()))?;

    let output = Command::new(driver)
        .arg(format!("--target={}", target.as_str()))
        .args(["--rtlib=compiler-rt", "-print-libgcc-file-name"])
        .output()
        .map_err(|error| BuildError::CompilerSupport(format!("could not query the compiler driver: {error}")))?;

    if !output.status.success() {
        return Err(BuildError::CompilerSupport(format!(
            "the compiler driver could not locate builtins for {}: {}",
            target.as_str(),
            String::from_utf8_lossy(&output.stderr).trim()
        )));
    }

    let archive = String::from_utf8(output.stdout).map_err(|error| {
        BuildError::CompilerSupport(format!("the compiler driver reported a non-UTF-8 path: {error}"))
    })?;

    let archive = PathBuf::from(archive.trim());

    let bytes = fs::read(&archive)
        .map_err(|error| BuildError::CompilerSupport(format!("could not read {}: {error}", archive.display())))?;

    match universal_member(&bytes, target) {
        Ok(None) => Ok(bytes),
        Ok(Some(member)) => Ok(member.to_vec()),
        Err(error) => Err(BuildError::CompilerSupport(format!("{} {error}", archive.display()))),
    }
}

/// Selects the archive of one macOS target from a universal file, which holds one archive for each architecture.
fn universal_member(bytes: &[u8], target: NativeTarget) -> Result<Option<&[u8]>, String> {
    let architecture = match target {
        NativeTarget::Aarch64MacOs => (macho::CPU_TYPE_ARM64, macho::CPU_SUBTYPE_ARM64_ALL),
        NativeTarget::X86_64MacOs => (macho::CPU_TYPE_X86_64, macho::CPU_SUBTYPE_X86_64_ALL),
        _ => return Ok(None),
    };

    if !bytes.starts_with(&macho::FAT_MAGIC.to_be_bytes()) {
        return Ok(None);
    }

    let universal = MachOFatFile32::parse(bytes).map_err(|error| format!("is not a universal file: {error}"))?;

    universal
        .arches()
        .iter()
        .find(|member| (member.cputype(), member.cpusubtype()) == architecture)
        .ok_or_else(|| format!("has no archive for {}", target.as_str()))?
        .data(bytes)
        .map(Some)
        .map_err(|error| format!("has an invalid archive for {}: {error}", target.as_str()))
}

#[derive(Clone, Copy)]
pub(crate) enum NativeCompilation {
    Object,
    ThinLto,
}

#[derive(Debug, Eq, PartialEq)]
struct NativeTools {
    compiler: &'static str,
    cpp_compiler: &'static str,
    archiver: &'static str,
}

fn build_rust_static_library_with_configuration(
    root: &Path,
    target: NativeTarget,
    package: &str,
    profile: &str,
    native_compilation: NativeCompilation,
) -> Result<RustStaticLibrary, BuildError> {
    let target_root = xtask::workspace::cargo_target(root).join("native").join(package);

    let target_directory = match native_compilation {
        NativeCompilation::Object => target_root.join("object"),
        NativeCompilation::ThinLto => target_root.join("thin-lto"),
    };

    let mut command = Command::new("cargo");

    command.current_dir(root).args([
        "rustc",
        "--color",
        "never",
        "--package",
        package,
        "--target",
        target.as_str(),
        "--profile",
        profile,
        "--no-default-features",
        "--target-dir",
    ]);

    command.arg(&target_directory);
    command.env("CARGO_BUILD_BUILD_DIR", target_directory.join("cargo"));

    command.args(["--", "--print", "native-static-libs"]);
    configure_c_toolchain(&mut command, root, target, native_compilation);

    let identity = crate::preparation_tools::provider_digest(root, target, native_compilation)
        .map_err(BuildError::CompilerSupport)?;

    command.env(crate::preparation_tools::PROVIDER_IDENTITY_ENVIRONMENT, identity);

    // Streams the nested build's warnings to the log while keeping them for the native-link query below.
    let output = xtask::command::output_with_streamed_stderr(&mut command).map_err(BuildError::Cargo)?;

    if !output.status.success() {
        let standard_output = String::from_utf8_lossy(&output.stdout);
        let standard_error = String::from_utf8_lossy(&output.stderr);

        let detail = [standard_output.trim(), standard_error.trim()]
            .into_iter()
            .filter(|text| !text.is_empty())
            .collect::<Vec<_>>()
            .join("\n");

        return Err(BuildError::BuildFailed { package: package.to_owned(), detail });
    }

    let native_links = native_link_requirements(&output, target)?;

    let archive = target_directory
        .join(target.as_str())
        .join(profile_directory(profile))
        .join(rust_static_library_file_name(target, package));

    if !archive.is_file() {
        return Err(BuildError::MissingArchive(archive));
    }

    Ok(RustStaticLibrary { archive, native_links })
}

fn rust_static_library_file_name(target: NativeTarget, package: &str) -> String {
    let crate_name = package.replace('-', "_");

    let name =
        TargetOutputName::for_native(target.object_format(), TargetOutputKind::StaticLibrary).file_name(&crate_name);

    let Some(name) = name else {
        panic!("Cargo package identities must form valid native output names")
    };

    name
}

pub(crate) fn configure_c_toolchain(
    command: &mut Command,
    root: &Path,
    target: NativeTarget,
    compilation: NativeCompilation,
) {
    if let Some(flags) = rust_compiler_flags(target, compilation) {
        command.env("CARGO_ENCODED_RUSTFLAGS", flags);
    }

    if matches!(compilation, NativeCompilation::ThinLto) || target.object_format() == bray_target::ObjectFormat::Coff {
        let tools = native_tools(target);
        let flags = c_compiler_flags(root, target, compilation);

        command
            .env(
                target_environment("CC", target),
                bray_llvm_toolchain::tool_path(root, tools.compiler),
            )
            .env(
                target_environment("CXX", target),
                bray_llvm_toolchain::tool_path(root, tools.cpp_compiler),
            )
            .env(
                target_environment("AR", target),
                bray_llvm_toolchain::tool_path(root, tools.archiver),
            )
            .env(target_environment("CFLAGS", target), &flags)
            .env(target_environment("CXXFLAGS", target), cpp_compiler_flags(flags, target));

        return;
    }

    if cfg!(windows) && target == NativeTarget::X86_64LinuxGnu {
        command
            .env("CC_x86_64_unknown_linux_gnu", bray_llvm_toolchain::tool_path(root, "clang"))
            .env("CXX_x86_64_unknown_linux_gnu", bray_llvm_toolchain::tool_path(root, "clang++"))
            .env("AR_x86_64_unknown_linux_gnu", bray_llvm_toolchain::tool_path(root, "llvm-ar"));
    }
}

fn rust_compiler_flags(target: NativeTarget, compilation: NativeCompilation) -> Option<String> {
    let mut flags = Vec::new();

    if matches!(compilation, NativeCompilation::ThinLto) {
        flags.push("-Clinker-plugin-lto".to_owned());
    }

    if target.object_format() == bray_target::ObjectFormat::Coff {
        flags.push(format!("-C{}", crate::windows_crt::RUST_DYNAMIC_TARGET_FEATURE));
    }

    (!flags.is_empty()).then(|| flags.join("\u{1f}"))
}

fn c_compiler_flags(root: &Path, target: NativeTarget, compilation: NativeCompilation) -> String {
    let mut flags = match compilation {
        NativeCompilation::Object => String::new(),
        NativeCompilation::ThinLto => thin_lto_flags(root, target),
    };

    if target.object_format() == bray_target::ObjectFormat::Coff {
        if !flags.is_empty() {
            flags.push(' ');
        }

        flags.push_str(crate::windows_crt::CLANG_CL_DYNAMIC_RUNTIME);
    }

    flags
}

/// Compiled products link the C++ library of the macOS SDK. The headers of the pinned toolchain are newer and use
/// functions that this library does not have, so the C++ sources take the headers of the same SDK.
fn cpp_compiler_flags(flags: String, target: NativeTarget) -> String {
    if target.object_format() != bray_target::ObjectFormat::MachO {
        return flags;
    }

    let Some(sdk) = std::env::var_os("SDKROOT") else {
        return flags;
    };

    let sdk = sdk.to_str().expect("the path of the macOS SDK must contain UTF-8");
    let headers = format_c_flags([format!("-stdlib++-isystem{sdk}/usr/include/c++/v1")]);

    format!("{flags} {headers}")
}

fn format_c_flags(flags: impl IntoIterator<Item = String>) -> String {
    flags
        .into_iter()
        .map(|argument| {
            if argument.contains(' ') {
                format!("\"{argument}\"")
            } else {
                argument
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

fn thin_lto_flags(root: &Path, target: NativeTarget) -> String {
    let clang_cl = target.object_format() == bray_target::ObjectFormat::Coff;

    format_c_flags(thin_lto_arguments(root).map(|argument| {
        // clang-cl ignores -ffile-prefix-map unless the argument passes through to the clang driver.
        if clang_cl && argument.starts_with("-ffile-prefix-map=") {
            format!("/clang:{argument}")
        } else {
            argument
        }
    }))
}

pub(crate) fn thin_lto_arguments(root: &Path) -> [String; 3] {
    let root = crate::path::slash_separated(root);

    [
        "-flto=thin".to_owned(),
        format!("-ffile-prefix-map={root}=."),
        "-fdebug-compilation-dir=.".to_owned(),
    ]
}

fn native_tools(target: NativeTarget) -> NativeTools {
    if target.object_format() == bray_target::ObjectFormat::Coff {
        NativeTools {
            compiler: "clang-cl",
            cpp_compiler: "clang-cl",
            archiver: "llvm-lib",
        }
    } else {
        NativeTools {
            compiler: "clang",
            cpp_compiler: "clang++",
            archiver: "llvm-ar",
        }
    }
}

pub(crate) fn target_environment(prefix: &str, target: NativeTarget) -> String {
    format!("{prefix}_{}", target.as_str().replace('-', "_"))
}

fn native_link_requirements(output: &Output, target: NativeTarget) -> Result<Vec<NativeLinkRequirement>, BuildError> {
    let standard_output = String::from_utf8_lossy(&output.stdout);
    let standard_error = String::from_utf8_lossy(&output.stderr);

    let Some(arguments) = standard_output
        .lines()
        .chain(standard_error.lines())
        .find_map(|line| line.trim().strip_prefix("note: native-static-libs:"))
    else {
        return Err(BuildError::MissingNativeLinks);
    };

    let requirements = parse_native_link_arguments(arguments.split_whitespace())?;

    Ok(requirements
        .into_iter()
        .map(|requirement| {
            if target.object_format() == bray_target::ObjectFormat::Elf {
                match requirement.name() {
                    "gcc_s" => {
                        return NativeLinkRequirement::new(
                            NonEmptySharedStr::try_new("gcc_eh").expect("unwind archive name is non-empty"),
                            NativeLinkKind::Static,
                        );
                    }
                    "stdc++" => {
                        return NativeLinkRequirement::new(
                            NonEmptySharedStr::try_new(requirement.name()).expect("runtime name is non-empty"),
                            NativeLinkKind::Static,
                        );
                    }
                    _ => {}
                }
            }

            requirement
        })
        .collect())
}

fn parse_native_link_arguments<'a>(
    mut arguments: impl Iterator<Item = &'a str>,
) -> Result<Vec<NativeLinkRequirement>, BuildError> {
    let mut requirements = Vec::new();

    while let Some(argument) = arguments.next() {
        let (name, kind) = if argument == "-framework" {
            (
                arguments.next().ok_or(BuildError::InvalidNativeLink)?,
                NativeLinkKind::Framework,
            )
        } else if let Some(name) = argument.strip_prefix("-l") {
            (name, NativeLinkKind::System)
        } else if let Some(name) = argument.strip_prefix("/defaultlib:") {
            (name, NativeLinkKind::System)
        } else if let Some(name) = argument.strip_suffix(".lib") {
            (name, NativeLinkKind::System)
        } else {
            return Err(BuildError::InvalidNativeLink);
        };

        let name = NonEmptySharedStr::try_new(name).ok_or(BuildError::InvalidNativeLink)?;

        requirements.push(NativeLinkRequirement::new(name, kind));
    }

    Ok(requirements)
}

fn profile_directory(profile: &str) -> &str {
    if profile == "dev" {
        "debug"
    } else {
        profile
    }
}

#[derive(Debug)]
pub(crate) enum BuildError {
    Cargo(std::io::Error),
    CompilerSupport(String),
    BuildFailed {
        package: String,
        detail: String,
    },
    MissingArchive(PathBuf),
    MissingNativeLinks,
    InvalidNativeLink,
}

impl fmt::Display for BuildError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Cargo(error) => write!(formatter, "could not run Cargo: {error}"),
            Self::CompilerSupport(detail) => write!(formatter, "compiler support {detail}"),
            Self::BuildFailed { package, detail } => {
                write!(formatter, "native archive build failed for {package}")?;

                if !detail.is_empty() {
                    write!(formatter, "\n{detail}")?;
                }

                Ok(())
            }
            Self::MissingArchive(path) => {
                write!(formatter, "native archive was not produced at {}", path.display())
            }
            Self::MissingNativeLinks => formatter.write_str("rustc did not report native link requirements"),
            Self::InvalidNativeLink => formatter.write_str("rustc reported an unsupported native link argument"),
        }
    }
}

#[cfg(test)]
mod tests {
    use bray_symbols::NativeLinkKind;

    use super::{
        NativeCompilation, NativeTools, c_compiler_flags, native_tools, parse_native_link_arguments,
        rust_compiler_flags, thin_lto_flags, universal_member,
    };

    #[test]
    fn optimization_native_tools_follow_the_target_object_format() {
        assert_eq!(
            native_tools(bray_target::NativeTarget::X86_64WindowsMsvc),
            NativeTools {
                compiler: "clang-cl",
                cpp_compiler: "clang-cl",
                archiver: "llvm-lib",
            }
        );

        assert_eq!(
            native_tools(bray_target::NativeTarget::X86_64LinuxGnu),
            NativeTools {
                compiler: "clang",
                cpp_compiler: "clang++",
                archiver: "llvm-ar",
            }
        );

        assert_eq!(
            native_tools(bray_target::NativeTarget::Aarch64MacOs),
            NativeTools {
                compiler: "clang",
                cpp_compiler: "clang++",
                archiver: "llvm-ar",
            }
        );
    }

    #[test]
    fn universal_files_supply_the_archive_of_the_target() {
        use bray_target::NativeTarget;

        // Each entry names the processor, its variant, the offset, the size and the alignment. The second variant of
        // Arm is arm64e, which Bray does not support.
        let words = [
            0xcafe_babe_u32,
            3,
            0x0100_000c,
            0x8000_0002,
            68,
            4,
            0,
            0x0100_000c,
            0,
            72,
            4,
            0,
            0x0100_0007,
            3,
            76,
            4,
            0,
        ];

        let mut universal = words.iter().flat_map(|word| word.to_be_bytes()).collect::<Vec<_>>();

        universal.extend_from_slice(b"arm!arm.x86.");

        assert_eq!(
            universal_member(&universal, NativeTarget::Aarch64MacOs),
            Ok(Some(b"arm.".as_slice()))
        );

        assert_eq!(
            universal_member(&universal, NativeTarget::X86_64MacOs),
            Ok(Some(b"x86.".as_slice()))
        );

        assert_eq!(universal_member(b"!<arch>\n", NativeTarget::Aarch64MacOs), Ok(None));
        assert!(universal_member(&universal[..60], NativeTarget::Aarch64MacOs).is_err());
    }

    #[test]
    fn optimization_native_flags_remove_checkout_identity() {
        assert_eq!(
            thin_lto_flags(
                std::path::Path::new("/work space/bray"),
                bray_target::NativeTarget::X86_64LinuxGnu
            ),
            "-flto=thin \"-ffile-prefix-map=/work space/bray=.\" -fdebug-compilation-dir=."
        );

        assert_eq!(
            thin_lto_flags(
                std::path::Path::new("C:\\work space\\bray"),
                bray_target::NativeTarget::X86_64WindowsMsvc
            ),
            "-flto=thin \"/clang:-ffile-prefix-map=C:/work space/bray=.\" -fdebug-compilation-dir=."
        );
    }

    #[test]
    fn windows_native_archives_use_the_dynamic_crt_for_rust_and_c_dependencies() {
        let target = bray_target::NativeTarget::X86_64WindowsMsvc;

        assert_eq!(
            rust_compiler_flags(target, NativeCompilation::Object),
            Some(format!("-C{}", crate::windows_crt::RUST_DYNAMIC_TARGET_FEATURE))
        );

        assert_eq!(
            rust_compiler_flags(target, NativeCompilation::ThinLto),
            Some(format!(
                "-Clinker-plugin-lto\u{1f}-C{}",
                crate::windows_crt::RUST_DYNAMIC_TARGET_FEATURE
            ))
        );

        assert_eq!(
            c_compiler_flags(std::path::Path::new("C:\\work"), target, NativeCompilation::Object,),
            crate::windows_crt::CLANG_CL_DYNAMIC_RUNTIME
        );

        assert_eq!(
            c_compiler_flags(std::path::Path::new("C:\\work"), target, NativeCompilation::ThinLto,),
            format!(
                "-flto=thin /clang:-ffile-prefix-map=C:/work=. -fdebug-compilation-dir=. {}",
                crate::windows_crt::CLANG_CL_DYNAMIC_RUNTIME
            )
        );
    }

    #[test]
    fn linux_archive_metadata_selects_static_language_and_unwind_libraries() {
        let output = std::process::Output {
            status: std::process::ExitStatus::default(),
            stdout: b"note: native-static-libs: -lstdc++ -lgcc_s -lc -ldl".to_vec(),
            stderr: Vec::new(),
        };

        let linux = super::native_link_requirements(&output, bray_target::NativeTarget::X86_64LinuxGnu)
            .expect("archive metadata");

        assert_eq!(
            linux.iter().map(|link| (link.name(), link.kind())).collect::<Vec<_>>(),
            [
                ("stdc++", NativeLinkKind::Static),
                ("gcc_eh", NativeLinkKind::Static),
                ("c", NativeLinkKind::System),
                ("dl", NativeLinkKind::System)
            ]
        );

        let mac =
            super::native_link_requirements(&output, bray_target::NativeTarget::X86_64MacOs).expect("archive metadata");

        assert_eq!(mac[0].kind(), NativeLinkKind::System);
        assert_eq!(mac[1].name(), "gcc_s");
    }

    #[test]
    fn rustc_native_link_arguments_preserve_platform_requirements_in_order() {
        let cases = [
            (
                "-lgcc_s -lutil -lrt -lpthread -lm -ldl -lc",
                vec![
                    ("gcc_s", NativeLinkKind::System),
                    ("util", NativeLinkKind::System),
                    ("rt", NativeLinkKind::System),
                    ("pthread", NativeLinkKind::System),
                    ("m", NativeLinkKind::System),
                    ("dl", NativeLinkKind::System),
                    ("c", NativeLinkKind::System),
                ],
            ),
            (
                "kernel32.lib ntdll.lib userenv.lib /defaultlib:msvcrt",
                vec![
                    ("kernel32", NativeLinkKind::System),
                    ("ntdll", NativeLinkKind::System),
                    ("userenv", NativeLinkKind::System),
                    ("msvcrt", NativeLinkKind::System),
                ],
            ),
            (
                "-framework Security -framework CoreFoundation -lSystem",
                vec![
                    ("Security", NativeLinkKind::Framework),
                    ("CoreFoundation", NativeLinkKind::Framework),
                    ("System", NativeLinkKind::System),
                ],
            ),
        ];

        for (arguments, expected) in cases {
            let requirements = parse_native_link_arguments(arguments.split_whitespace())
                .unwrap_or_else(|error| panic!("native links must parse: {error}"));

            assert_eq!(
                requirements
                    .iter()
                    .map(|requirement| (requirement.name(), requirement.kind()))
                    .collect::<Vec<_>>(),
                expected
            );
        }
    }
}
