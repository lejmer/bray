use std::collections::BTreeMap;
use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};

use bray_target::{LLVM_IMPORT_OPTION, LLVM_UNROLLING_OPTION, NativeTarget, RelocationModel, TargetArchitecture};

use crate::LldFlavor;
use crate::SystemLinkerFamily;
use crate::{
    DeadStripPolicy, DebugLinkPolicy, LinkInput, LinkInputKind, LinkInputMode, LinkInputSource, LinkModel, LinkPlan,
    LinkPolicy, LinkSearchPath, LinkSearchPathKind, LinkShape, LinkSubsystem, LinkTimeOptimizationPolicy,
    LinkedArtifactKind, LinkedProductKind, PlannedLinkedArtifact, SectionGarbageCollectionPolicy,
};

pub(super) fn system_arguments_for(
    plan: &LinkPlan,
    family: SystemLinkerFamily,
    current_directory: Option<&Path>,
) -> Result<Vec<OsString>, NonUnicodeArgument> {
    match family {
        SystemLinkerFamily::Gnu | SystemLinkerFamily::Microsoft | SystemLinkerFamily::Apple => {
            Ok(arguments_for_with_directory(plan, family.flavor(), current_directory))
        }
        SystemLinkerFamily::GnuCompiler => gnu_linker_arguments(plan, current_directory),
        SystemLinkerFamily::WslGnuCompiler => wsl_gnu_compiler_arguments(plan, current_directory),
        SystemLinkerFamily::MicrosoftCompiler => microsoft_compiler_arguments(plan, current_directory),
        SystemLinkerFamily::MicrosoftLld => Ok(microsoft_lld_arguments(plan, current_directory)),
        SystemLinkerFamily::AppleCompiler => apple_compiler_arguments(plan, current_directory),
    }
}

/// The options of the GNU compiler driver itself.
/// The library search paths are among them, because the driver searches its own paths after them.
pub(super) fn gnu_driver_options(shape: LinkShape<'_>, through_wsl: bool) -> Vec<OsString> {
    let mut options = vec![OsString::from("-pthread"), "-static-libgcc".into()];

    let thin_lto = matches!(shape.optimization, LinkTimeOptimizationPolicy::ThinLto { .. });

    // The toolchain ships LLD beside its compiler driver. The driver inside WSL may only have the linker of its system.
    if !through_wsl || thin_lto {
        options.push("-fuse-ld=lld".into());
    }

    if thin_lto {
        options.push("-flto=thin".into());
    }

    match shape.product_kind {
        LinkedProductKind::Executable if shape.target.relocation_model() == RelocationModel::PositionIndependent => {
            options.push("-pie".into());
        }
        LinkedProductKind::Executable => {}
        LinkedProductKind::SharedLibrary => options.push("-shared".into()),
        LinkedProductKind::StaticLibrary => {
            panic!("capability validation admits only executable and shared library products to a compiler driver")
        }
    }

    if shape.target.link_model() == LinkModel::Static {
        options.push("-static".into());
    }

    push_search_paths(&mut options, shape.search_paths, LldFlavor::Elf, None);

    options
}

/// The arguments that the GNU compiler driver passes on to the linker unchanged.
fn gnu_linker_arguments(
    plan: &LinkPlan,
    current_directory: Option<&Path>,
) -> Result<Vec<OsString>, NonUnicodeArgument> {
    let flavor = LldFlavor::Elf;
    let mut arguments = Vec::new();

    push_determinism_arguments(&mut arguments, flavor);
    push_output_arguments(&mut arguments, plan, flavor, current_directory);
    push_policy_arguments(&mut arguments, plan.policy(), flavor);
    push_optimization_options(&mut arguments, plan, flavor);
    push_symbol_arguments(&mut arguments, plan, flavor);
    push_inputs(&mut arguments, plan, flavor, current_directory);

    // The startup files of the system call `main`.
    arguments.retain(|argument| argument != "--entry=main");

    match arguments.iter().position(|argument| argument.to_str().is_none()) {
        Some(position) => Err(NonUnicodeArgument(arguments.swap_remove(position))),
        None => Ok(arguments),
    }
}

fn wsl_gnu_compiler_arguments(
    plan: &LinkPlan,
    current_directory: Option<&Path>,
) -> Result<Vec<OsString>, NonUnicodeArgument> {
    let input_kinds = ordinary_file_input_kinds(plan, current_directory);

    let mut arguments = vec!["--exec".into(), "cc".into()];

    for option in gnu_driver_options(plan.shape(), true) {
        match option.to_str() {
            Some(option) => arguments.push(wsl_path(option).into()),
            None => return Err(NonUnicodeArgument(option)),
        }
    }

    for argument in gnu_linker_arguments(plan, current_directory)? {
        let Some(text) = argument.to_str() else {
            return Err(NonUnicodeArgument(argument));
        };

        if input_kinds.get(OsStr::new(text)) == Some(&LinkInputKind::Bitcode) {
            arguments.push("-Xlinker".into());
        }

        arguments.push(if text.starts_with("--") {
            format!("-Wl,{text}").into()
        } else {
            wsl_path(text).into()
        });
    }

    Ok(arguments)
}

pub(crate) fn wsl_path(argument: &str) -> String {
    let bytes = argument.as_bytes();

    if bytes.len() < 3 || !bytes[0].is_ascii_alphabetic() || bytes[1] != b':' || !matches!(bytes[2], b'\\' | b'/') {
        return argument.replace('\\', "/");
    }

    let drive = char::from(bytes[0]).to_ascii_lowercase();
    let suffix = argument[3..].replace('\\', "/");

    format!("/mnt/{drive}/{suffix}")
}

fn microsoft_compiler_arguments(
    plan: &LinkPlan,
    current_directory: Option<&Path>,
) -> Result<Vec<OsString>, NonUnicodeArgument> {
    let raw = arguments_for_with_directory(plan, LldFlavor::Coff, current_directory);
    let input_kinds = ordinary_file_input_kinds(plan, current_directory);
    let mut arguments = Vec::with_capacity(raw.len() * 2 + 3);

    arguments.push(format!("--target={}", plan.target().triple()).into());
    arguments.push("-fuse-ld=lld".into());
    arguments.push("-nostdlib".into());

    if matches!(plan.policy().optimization(), LinkTimeOptimizationPolicy::ThinLto { .. }) {
        arguments.push("-flto=thin".into());
    }

    for argument in raw {
        let Some(text) = argument.to_str() else {
            return Err(NonUnicodeArgument(argument));
        };

        if text.starts_with("/entry:") {
            continue;
        }

        if let Some(output) = text.strip_prefix("/out:") {
            arguments.push("-o".into());
            arguments.push(output.into());
        } else if text == "/dll" {
            arguments.push("-shared".into());
        } else if input_kinds
            .get(argument.as_os_str())
            .is_some_and(|kind| *kind != LinkInputKind::Bitcode)
        {
            arguments.push(argument);
        } else {
            arguments.push("-Xlinker".into());
            arguments.push(argument);
        }
    }

    Ok(arguments)
}

/// The `lld-link` command that the Microsoft-compatible compiler driver forms.
/// The C runtime startup selects the entry point, as it does through the driver.
fn microsoft_lld_arguments(plan: &LinkPlan, current_directory: Option<&Path>) -> Vec<OsString> {
    let mut arguments = vec![OsString::from("/nologo")];

    arguments.extend(
        arguments_for_with_directory(plan, LldFlavor::Coff, current_directory)
            .into_iter()
            .filter(|argument| !argument.to_str().is_some_and(|text| text.starts_with("/entry:"))),
    );

    // In place of the driver, supply the dynamic C runtime that provides the startup
    // routine. Bray-produced library units name the same runtime.
    if plan.startup_mode() == crate::LinkStartupMode::PlatformCompilerDriver {
        arguments.push(OsString::from("/defaultlib:msvcrt"));
    }

    arguments
}

fn ordinary_file_input_kinds<'plan>(
    plan: &'plan LinkPlan,
    current_directory: Option<&Path>,
) -> BTreeMap<&'plan OsStr, LinkInputKind> {
    plan.inputs()
        .iter()
        .filter_map(|input| match (input.mode(), input.source()) {
            (LinkInputMode::Ordinary, LinkInputSource::File(path)) => {
                Some((linker_visible_path(path, current_directory).as_os_str(), input.kind()))
            }
            _ => None,
        })
        .collect()
}

fn apple_compiler_arguments(
    plan: &LinkPlan,
    current_directory: Option<&Path>,
) -> Result<Vec<OsString>, NonUnicodeArgument> {
    let raw = arguments_for_with_directory(plan, LldFlavor::MachO, current_directory);
    let input_kinds = ordinary_file_input_kinds(plan, current_directory);
    let mut arguments = Vec::with_capacity(raw.len());
    let mut raw = raw.into_iter();

    if matches!(plan.policy().optimization(), LinkTimeOptimizationPolicy::ThinLto { .. }) {
        arguments.push("-fuse-ld=lld".into());
        arguments.push("-flto=thin".into());
    }

    while let Some(argument) = raw.next() {
        let Some(text) = argument.to_str() else {
            return Err(NonUnicodeArgument(argument));
        };

        // The argument builder follows each of these options with its value, which is never itself an option.
        let mut value = || {
            raw.next()
                .unwrap_or_else(|| panic!("the argument builder follows {text} with its value"))
        };

        match text {
            "-e" => {
                value();
            }
            "-dylib" => arguments.push("-dynamiclib".into()),
            "-reproducible" | "-dead_strip" | "-S" | "-x" => {
                arguments.push(OsString::from(format!("-Wl,{text}")));
            }
            text if text.starts_with("--thinlto-") || text == "--disable_verify" => {
                arguments.push(OsString::from(format!("-Wl,{text}")));
            }
            "-exported_symbol" | "-u" | "-U" | "-force_load" | "-oso_prefix" | "-mllvm" => {
                let value = value();

                arguments.push(OsString::from(format!("-Wl,{text}")));
                arguments.push(prefixed("-Wl,", value));
            }
            "-platform_version" => {
                let _platform = value();
                let minimum = value();
                let _sdk = value();

                arguments.push(prefixed("-mmacos-version-min=", minimum));
            }
            "-o" | "-L" | "-F" | "-framework" | "-arch" | "-install_name" => {
                let value = value();

                arguments.push(argument);
                arguments.push(value);
            }
            _ if input_kinds.get(argument.as_os_str()) == Some(&LinkInputKind::Bitcode) => {
                arguments.push("-Xlinker".into());
                arguments.push(argument);
            }
            _ => arguments.push(argument),
        }
    }

    Ok(arguments)
}

pub(super) fn arguments_for(plan: &LinkPlan, flavor: LldFlavor) -> Vec<OsString> {
    arguments_for_with_directory(plan, flavor, None)
}

fn arguments_for_with_directory(plan: &LinkPlan, flavor: LldFlavor, current_directory: Option<&Path>) -> Vec<OsString> {
    let mut arguments = Vec::new();

    push_determinism_arguments(&mut arguments, flavor);
    push_target_arguments(&mut arguments, plan, flavor);
    push_output_arguments(&mut arguments, plan, flavor, current_directory);
    push_policy_arguments(&mut arguments, plan.policy(), flavor);
    push_optimization_options(&mut arguments, plan, flavor);
    push_symbol_arguments(&mut arguments, plan, flavor);
    push_search_paths(&mut arguments, plan.search_paths(), flavor, current_directory);
    push_inputs(&mut arguments, plan, flavor, current_directory);

    arguments
}

fn push_inputs(arguments: &mut Vec<OsString>, plan: &LinkPlan, flavor: LldFlavor, current_directory: Option<&Path>) {
    let rescan_archives = flavor == LldFlavor::Elf
        && plan
            .inputs()
            .iter()
            .any(|input| matches!(input.kind(), LinkInputKind::Archive | LinkInputKind::NativeLibrary));

    if rescan_archives {
        // Dependency cycles have no one-pass archive order. Rescan required members
        // while preserving ordinary archive extraction and the planned input order.
        arguments.push("--start-group".into());
    }

    for input in plan.inputs() {
        push_input(arguments, input, plan, flavor, current_directory);
    }

    if rescan_archives {
        arguments.push("--end-group".into());
    }
}

fn push_determinism_arguments(arguments: &mut Vec<OsString>, flavor: LldFlavor) {
    match flavor {
        LldFlavor::Elf => arguments.push("--build-id=none".into()),
        LldFlavor::Coff => arguments.push("/brepro".into()),
        // The output keeps its UUID, because macOS doesn't load a library without one.
        LldFlavor::MachO => arguments.push("-reproducible".into()),
    }
}

fn push_target_arguments(arguments: &mut Vec<OsString>, plan: &LinkPlan, flavor: LldFlavor) {
    match plan.product_kind() {
        LinkedProductKind::Executable => {
            if flavor == LldFlavor::Elf && plan.target().relocation_model() == RelocationModel::PositionIndependent {
                arguments.push("--pie".into());
            }
        }
        LinkedProductKind::SharedLibrary => arguments.push(match flavor {
            LldFlavor::Elf => "--shared".into(),
            LldFlavor::Coff => "/dll".into(),
            LldFlavor::MachO => "-dylib".into(),
        }),
        LinkedProductKind::StaticLibrary => {
            panic!("capability validation admits only executable and shared library products to an LLD link")
        }
    }

    if plan.target().link_model() == LinkModel::Static {
        match flavor {
            LldFlavor::Elf => arguments.push("--static".into()),
            LldFlavor::Coff => {}
            LldFlavor::MachO => panic!("capability validation admits no static link model for Mach-O"),
        }
    }

    match flavor {
        LldFlavor::Elf => {}
        LldFlavor::Coff => {
            arguments.push(prefixed("/machine:", coff_machine(plan.target().architecture())));

            if plan.product_kind() == LinkedProductKind::Executable {
                arguments.push("/noimplib".into());
            }
        }
        LldFlavor::MachO => {
            arguments.push("-arch".into());
            arguments.push(macho_architecture(plan.target().architecture()).into());

            if let Some(version) =
                NativeTarget::for_identity(plan.target().identity()).and_then(NativeTarget::minimum_system_version)
            {
                // The versions are the oldest supported system and the SDK. Bray needs nothing newer than the first.
                arguments.extend(["-platform_version", "macos", version, version].map(OsString::from));
            }
        }
    }

    push_subsystem(arguments, plan, flavor)
}

fn push_subsystem(arguments: &mut Vec<OsString>, plan: &LinkPlan, flavor: LldFlavor) {
    let Some(subsystem) = plan.policy().subsystem() else {
        return;
    };

    match (flavor, subsystem) {
        (LldFlavor::Coff, LinkSubsystem::Console) => {
            arguments.push("/subsystem:console".into());
        }
        (LldFlavor::Coff, LinkSubsystem::Windowed) => {
            arguments.push("/subsystem:windows".into());
        }
        (LldFlavor::Coff, LinkSubsystem::Native) => {
            arguments.push("/subsystem:native".into());
        }
        (LldFlavor::Elf | LldFlavor::MachO, LinkSubsystem::Console) => {}
        (
            LldFlavor::Elf | LldFlavor::Coff | LldFlavor::MachO,
            LinkSubsystem::WasiCommand | LinkSubsystem::WasiReactor | LinkSubsystem::Windowed | LinkSubsystem::Native,
        ) => panic!("capability validation admits {subsystem:?} for no {flavor:?} link"),
    }
}

fn push_output_arguments(
    arguments: &mut Vec<OsString>,
    plan: &LinkPlan,
    flavor: LldFlavor,
    current_directory: Option<&Path>,
) {
    let primary = plan.primary_output().expect("link plan construction requires a primary output");

    push_output_path(
        arguments,
        flavor,
        linker_visible_path(primary.destination().path(), current_directory),
    );

    if flavor == LldFlavor::MachO && plan.product_kind() == LinkedProductKind::SharedLibrary {
        let name = primary
            .destination()
            .path()
            .file_name()
            .expect("a link destination must name a file");

        // Without a name the library records its output path, which differs between equal builds.
        arguments.push("-install_name".into());
        arguments.push(prefixed("@rpath/", name));
    }

    for output in plan.outputs() {
        if output.destination().id() == primary.destination().id() {
            continue;
        }

        push_companion_output(arguments, output, flavor, current_directory);
    }
}

fn push_output_path(arguments: &mut Vec<OsString>, flavor: LldFlavor, path: &Path) {
    match flavor {
        LldFlavor::Elf | LldFlavor::MachO => {
            arguments.push("-o".into());
            arguments.push(path.as_os_str().to_owned());
        }
        LldFlavor::Coff => arguments.push(prefixed("/out:", path)),
    }
}

fn push_companion_output(
    arguments: &mut Vec<OsString>,
    output: &PlannedLinkedArtifact,
    flavor: LldFlavor,
    current_directory: Option<&Path>,
) {
    let path = linker_visible_path(output.destination().path(), current_directory);

    match (flavor, output.kind()) {
        (LldFlavor::Coff, LinkedArtifactKind::ImportLibrary) => {
            arguments.push(prefixed("/implib:", path));
        }
        (LldFlavor::Coff, LinkedArtifactKind::DebugCompanion) => {
            arguments.push("/debug".into());
            arguments.push(prefixed("/pdb:", path));
            arguments.push("/pdbaltpath:%_PDB%".into());
            arguments.push(r"/pdbsourcepath:X:\bray".into());
        }
        // The debug linker writes this output after the link.
        (LldFlavor::MachO, LinkedArtifactKind::DebugCompanion) => {}
        (
            LldFlavor::Elf | LldFlavor::Coff | LldFlavor::MachO,
            LinkedArtifactKind::Executable
            | LinkedArtifactKind::SharedLibrary
            | LinkedArtifactKind::StaticLibrary
            | LinkedArtifactKind::ImportLibrary
            | LinkedArtifactKind::DebugCompanion
            | LinkedArtifactKind::PlatformCompanion,
        ) => panic!(
            "plan construction and capability validation admit only COFF import library outputs and COFF or Mach-O \
             debug companions beside the primary output, not {:?} for {flavor:?}",
            output.kind()
        ),
    }
}

fn push_policy_arguments(arguments: &mut Vec<OsString>, policy: LinkPolicy, flavor: LldFlavor) {
    let remove_unreachable = policy.dead_strip() == DeadStripPolicy::RemoveUnreachable
        || policy.section_garbage_collection() == SectionGarbageCollectionPolicy::RemoveUnreferenced;

    if remove_unreachable {
        arguments.push(match flavor {
            LldFlavor::Elf => "--gc-sections".into(),
            LldFlavor::Coff => "/opt:ref".into(),
            LldFlavor::MachO => "-dead_strip".into(),
        });
    } else if flavor == LldFlavor::Coff {
        arguments.push("/opt:noref".into());
    }

    match (flavor, policy.debug()) {
        // COFF links keep symbol names only in a companion.
        (LldFlavor::Coff, DebugLinkPolicy::None | DebugLinkPolicy::Companion)
        | (LldFlavor::Elf, DebugLinkPolicy::Embedded) => {}
        (LldFlavor::Elf, DebugLinkPolicy::None) => arguments.push("--strip-all".into()),
        (LldFlavor::MachO, DebugLinkPolicy::None) => arguments.extend(["-S".into(), "-x".into()]),
        // The debug linker finds the objects through paths that the linker records. A path relative to the staging
        // directory keeps the name of that directory out of the product.
        (LldFlavor::MachO, DebugLinkPolicy::Companion) => arguments.extend(["-oso_prefix".into(), ".".into()]),
        (LldFlavor::Elf, DebugLinkPolicy::Companion)
        | (LldFlavor::Coff | LldFlavor::MachO, DebugLinkPolicy::Embedded) => {
            panic!("capability validation admits only the debug policies of the {flavor:?} object format")
        }
    }

    if let LinkTimeOptimizationPolicy::ThinLto { jobs, .. } = policy.optimization() {
        arguments.push(match flavor {
            LldFlavor::Elf => format!("--thinlto-jobs={jobs}").into(),
            LldFlavor::Coff => format!("/opt:lldltojobs={jobs}").into(),
            LldFlavor::MachO => format!("--thinlto-jobs={jobs}").into(),
        });

        // CI finds invalid IR, because it builds the compiler with debug assertions. The linker for COFF always checks.
        if !cfg!(debug_assertions) {
            match flavor {
                LldFlavor::Elf => arguments.push("--disable-verify".into()),
                LldFlavor::MachO => arguments.push("--disable_verify".into()),
                LldFlavor::Coff => {}
            }
        }
    }
}

/// Lets the linker unroll and align loops as the compiler does in the code that it optimizes itself, and look at larger
/// functions of other units.
fn push_optimization_options(arguments: &mut Vec<OsString>, plan: &LinkPlan, flavor: LldFlavor) {
    if matches!(plan.policy().optimization(), LinkTimeOptimizationPolicy::None) {
        return;
    }

    let alignment = plan.target().architecture().llvm_loop_alignment_option();

    for option in [LLVM_UNROLLING_OPTION, LLVM_IMPORT_OPTION].into_iter().chain(alignment) {
        match flavor {
            LldFlavor::Elf => arguments.push(format!("--mllvm={option}").into()),
            LldFlavor::Coff => arguments.push(format!("/mllvm:{option}").into()),
            LldFlavor::MachO => arguments.extend(["-mllvm".into(), option.into()]),
        }
    }
}

fn push_symbol_arguments(arguments: &mut Vec<OsString>, plan: &LinkPlan, flavor: LldFlavor) {
    if let Some(entry_point) = plan.entry_point() {
        push_symbol(arguments, flavor, SymbolArgument::Entry, entry_point.as_str());
    }

    for symbol in plan.exported_symbols() {
        push_symbol(arguments, flavor, SymbolArgument::Export, symbol.as_str());
    }

    for symbol in plan.retained_symbols() {
        push_symbol(arguments, flavor, SymbolArgument::Retain, symbol.as_str());
    }

    // For ELF and COFF the reference in the object file is enough. A Mach-O link also needs the name.
    if flavor == LldFlavor::MachO {
        for symbol in plan.optional_symbols() {
            arguments.push("-U".into());
            arguments.push(macho_symbol(symbol.as_str()));
        }
    }
}

fn push_symbol(arguments: &mut Vec<OsString>, flavor: LldFlavor, kind: SymbolArgument, symbol: &str) {
    match (flavor, kind) {
        (LldFlavor::Elf, SymbolArgument::Entry) => {
            arguments.push(prefixed("--entry=", symbol));
        }
        (LldFlavor::Elf, SymbolArgument::Export) => {
            arguments.push(prefixed("--export-dynamic-symbol=", symbol));
        }
        (LldFlavor::Elf, SymbolArgument::Retain) => {
            arguments.push(prefixed("--undefined=", symbol));
        }
        (LldFlavor::Coff, SymbolArgument::Entry) => {
            arguments.push(prefixed("/entry:", symbol));
        }
        (LldFlavor::Coff, SymbolArgument::Export) => {
            arguments.push(prefixed("/export:", symbol));
        }
        (LldFlavor::Coff, SymbolArgument::Retain) => {
            arguments.push(prefixed("/include:", symbol));
        }
        (LldFlavor::MachO, SymbolArgument::Entry) => {
            arguments.push("-e".into());
            arguments.push(macho_symbol(symbol));
        }
        (LldFlavor::MachO, SymbolArgument::Export) => {
            arguments.push("-exported_symbol".into());
            arguments.push(macho_symbol(symbol));
        }
        (LldFlavor::MachO, SymbolArgument::Retain) => {
            arguments.push("-u".into());
            arguments.push(macho_symbol(symbol));
        }
    }
}

fn macho_symbol(symbol: &str) -> OsString {
    prefixed("_", symbol)
}

fn push_search_paths(
    arguments: &mut Vec<OsString>,
    search_paths: &[LinkSearchPath],
    flavor: LldFlavor,
    current_directory: Option<&Path>,
) {
    for search_path in search_paths {
        let path = linker_visible_path(search_path.path(), current_directory);

        match (flavor, search_path.kind()) {
            (LldFlavor::Elf | LldFlavor::MachO, LinkSearchPathKind::Library) => {
                arguments.push("-L".into());
                arguments.push(path.as_os_str().to_owned());
            }
            (LldFlavor::Coff, LinkSearchPathKind::Library) => {
                arguments.push(prefixed("/libpath:", path));
            }
            (LldFlavor::MachO, LinkSearchPathKind::Framework) => {
                arguments.push("-F".into());
                arguments.push(path.as_os_str().to_owned());
            }
            (LldFlavor::Elf | LldFlavor::Coff, LinkSearchPathKind::Framework) => {
                panic!("capability validation admits framework search paths only for Mach-O")
            }
        }
    }
}

fn push_input(
    arguments: &mut Vec<OsString>,
    input: &LinkInput,
    plan: &LinkPlan,
    flavor: LldFlavor,
    current_directory: Option<&Path>,
) {
    match input.source() {
        LinkInputSource::File(path) => {
            let path = linker_visible_path(path, current_directory);

            if input.mode() == LinkInputMode::WholeArchive {
                push_whole_archive(arguments, path, flavor);
            } else {
                arguments.push(path.as_os_str().to_owned());
            }
        }
        LinkInputSource::NativeLibrary(name) => match flavor {
            LldFlavor::Elf | LldFlavor::MachO => {
                arguments.push(prefixed("-l", name.as_str()));
            }
            LldFlavor::Coff => {
                arguments.push(prefixed("/defaultlib:", name.as_str()));
            }
        },
        LinkInputSource::StaticNativeLibrary(name) => match flavor {
            LldFlavor::Elf => arguments.push(format!("-l:lib{}.a", name.as_str()).into()),
            LldFlavor::Coff => arguments.push(prefixed("/defaultlib:", name.as_str())),
            LldFlavor::MachO => {
                // Mach-O has no exact-filename -l form. Select the archive from the
                // supplied library paths instead of allowing a dylib to take precedence.
                let file_name = format!("lib{}.a", name.as_str());
                let directory = current_directory.unwrap_or_else(|| Path::new("."));

                let archive = plan
                    .search_paths()
                    .iter()
                    .filter(|search| search.kind() == LinkSearchPathKind::Library)
                    .map(|search| directory.join(search.path()).join(&file_name))
                    .find(|path| path.is_file())
                    .unwrap_or_else(|| PathBuf::from(file_name));

                arguments.push(linker_visible_path(&archive, current_directory).into());
            }
        },
        LinkInputSource::Framework(name) => {
            assert!(
                flavor == LldFlavor::MachO,
                "capability validation admits framework inputs only for Mach-O"
            );

            arguments.push("-framework".into());
            arguments.push(name.as_str().into());
        }
    }
}

pub(super) fn linker_visible_path<'path>(path: &'path Path, current_directory: Option<&Path>) -> &'path Path {
    let Some(current_directory) = current_directory else {
        return path;
    };

    // A relative path that starts with `-` would read as an option, so such a path stays absolute.
    path.strip_prefix(current_directory)
        .ok()
        .filter(|relative| {
            !relative.as_os_str().is_empty() && !relative.as_os_str().as_encoded_bytes().starts_with(b"-")
        })
        .unwrap_or(path)
}

fn push_whole_archive(arguments: &mut Vec<OsString>, path: &Path, flavor: LldFlavor) {
    match flavor {
        LldFlavor::Elf => {
            arguments.push("--whole-archive".into());
            arguments.push(path.as_os_str().to_owned());
            arguments.push("--no-whole-archive".into());
        }
        LldFlavor::Coff => arguments.push(prefixed("/wholearchive:", path)),
        LldFlavor::MachO => {
            arguments.push("-force_load".into());
            arguments.push(path.as_os_str().to_owned());
        }
    }
}

fn coff_machine(architecture: TargetArchitecture) -> &'static str {
    match architecture {
        TargetArchitecture::X86 => "x86",
        TargetArchitecture::X86_64 => "x64",
        TargetArchitecture::Arm => "arm",
        TargetArchitecture::Aarch64 => "arm64",
        TargetArchitecture::Riscv32
        | TargetArchitecture::Riscv64
        | TargetArchitecture::PowerPc64
        | TargetArchitecture::Wasm32
        | TargetArchitecture::Wasm64 => {
            panic!("capability validation admits only the architectures that LldFlavor::TARGETS pairs with COFF")
        }
    }
}

fn macho_architecture(architecture: TargetArchitecture) -> &'static str {
    match architecture {
        TargetArchitecture::X86_64 => "x86_64",
        TargetArchitecture::Aarch64 => "arm64",
        TargetArchitecture::X86
        | TargetArchitecture::Arm
        | TargetArchitecture::Riscv32
        | TargetArchitecture::Riscv64
        | TargetArchitecture::PowerPc64
        | TargetArchitecture::Wasm32
        | TargetArchitecture::Wasm64 => {
            panic!("capability validation admits only the architectures that LldFlavor::TARGETS pairs with Mach-O")
        }
    }
}

fn prefixed(prefix: &str, value: impl AsRef<OsStr>) -> OsString {
    let mut argument = OsString::from(prefix);

    argument.push(value);

    argument
}

/// A compiler-driver argument that is not valid Unicode, which the driver's argument rewriting requires.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) struct NonUnicodeArgument(pub(super) OsString);

#[derive(Clone, Copy)]
enum SymbolArgument {
    Entry,
    Export,
    Retain,
}

#[cfg(test)]
mod tests {
    use std::ffi::OsString;
    use std::num::NonZeroUsize;
    use std::path::{Path, PathBuf};

    use bray_runtime_interface::{BinarySymbolName, RuntimeArtifactId};
    use bray_target::{CodeModel, NativeTarget, ObjectFormat, RelocationModel, TargetArchitecture, TargetIdentity};

    use super::{LldFlavor, arguments_for, gnu_driver_options, system_arguments_for};
    use crate::test_support::{link_input, link_plan_builder, planned_output, product};
    use crate::{
        DebugLinkPolicy, LinkInput, LinkInputId, LinkInputKind, LinkInputMode, LinkInputProvenance, LinkInputSource,
        LinkModel, LinkPlan, LinkPlanBuilder, LinkPolicy, LinkSearchPath, LinkSearchPathKind, LinkTarget,
        LinkTimeOptimizationPolicy, LinkedArtifactKind, LinkedArtifactRequirement, LinkedProductKind,
        LinkerDriverIdentity, LinkerDriverKind, SystemLinkerFamily,
    };

    #[test]
    fn macho_static_libraries_select_archives_even_when_a_dylib_has_search_precedence() {
        let root = bray_testing::temporary_directory();
        let directory = root.path();
        let shared = directory.join("shared").join("libfixture.dylib");
        let archive = directory.join("archive").join("libfixture.a");

        for file in [&shared, &archive] {
            std::fs::create_dir_all(file.parent().expect("library directory"))
                .expect("library directory must be created");

            std::fs::write(file, []).expect("library fixture must be written");
        }

        let mut builder = link_plan_builder();

        builder.push_input(
            crate::LinkInputSpec::try_static_native_library("fixture", LinkInputProvenance::HostConfiguration)
                .expect("static library")
                .with_id(LinkInputId::new(0)),
        );

        for file in [&shared, &archive] {
            let path = file
                .parent()
                .expect("library directory")
                .strip_prefix(directory)
                .expect("relative library search path");

            builder.push_search_path(
                crate::LinkSearchPath::try_new(crate::LinkSearchPathKind::Library, path).expect("search path"),
            );
        }

        builder.push_output(planned_output(
            0,
            LinkedArtifactKind::Executable,
            LinkedArtifactRequirement::Required,
            "application.stage",
        ));

        builder.set_entry_point(crate::test_support::executable_host_contract().native_entry().clone());

        let plan = builder.finish().expect("link plan");

        for (name, expected) in [
            ("fixture", archive.strip_prefix(directory).expect("relative archive")),
            ("missing", std::path::Path::new("libmissing.a")),
        ] {
            let input = crate::LinkInputSpec::try_static_native_library(name, LinkInputProvenance::HostConfiguration)
                .expect("static library")
                .with_id(LinkInputId::new(0));

            let mut arguments = Vec::new();

            super::push_input(&mut arguments, &input, &plan, LldFlavor::MachO, Some(directory));

            assert_eq!(arguments, [expected.as_os_str().to_owned()]);
        }
    }

    #[test]
    fn static_native_requirements_select_exact_archives_for_raw_and_compiler_linkers() {
        let mut builder = link_plan_builder();

        builder.push_input(
            crate::LinkInputSpec::try_static_native_library("stdc++", LinkInputProvenance::HostConfiguration)
                .expect("static library")
                .with_id(LinkInputId::new(0)),
        );

        builder.push_input(
            LinkInput::try_native_library(LinkInputId::new(1), "c", LinkInputProvenance::TargetProfile)
                .expect("OS library"),
        );

        builder.push_output(planned_output(
            0,
            LinkedArtifactKind::Executable,
            LinkedArtifactRequirement::Required,
            "application.stage",
        ));

        builder.set_entry_point(crate::test_support::executable_host_contract().native_entry().clone());

        let plan = builder.finish().expect("link plan");

        for arguments in [
            Ok(arguments_for(&plan, LldFlavor::Elf)),
            system_arguments_for(&plan, SystemLinkerFamily::GnuCompiler, None),
            system_arguments_for(&plan, SystemLinkerFamily::WslGnuCompiler, None),
        ] {
            let arguments = arguments.expect("linker arguments");

            assert!(arguments.contains(&OsString::from("-l:libstdc++.a")));
            assert!(arguments.contains(&OsString::from("-lc")));
            assert!(!arguments.contains(&OsString::from("-lstdc++")));
        }
    }

    // Needs clang++, readelf and native process execution.
    #[test]
    #[cfg(target_os = "linux")]
    #[ignore = "tier:native"]
    fn linux_static_runtime_link_preserves_exception_cleanup_without_dynamic_runtime_dependencies() {
        use std::process::Command;

        use crate::{ResponseFileEncoding, encode_response_arguments};

        let source = bray_testing::TemporaryFile::write(
            "probe.cpp",
            br#"
                #include <stdexcept>

                int cleaned = 0;

                struct Guard
                {
                    ~Guard()
                    {
                        ++cleaned;
                    }
                };

                int main()
                {
                    try
                    {
                        Guard guard;
                        throw std::runtime_error("probe");
                    }
                    catch (...)
                    {
                        return cleaned == 1 ? 0 : 1;
                    }
                }
            "#,
        );

        let dynamic = crate::test_support::TestOutput::new("probe-dynamic");

        assert!(
            Command::new("clang++")
                .arg(source.path())
                .arg("-o")
                .arg(dynamic.path())
                .status()
                .expect("reproduce dynamic runtime link")
                .success()
        );

        let dynamic_dependencies = Command::new("readelf")
            .arg("-d")
            .arg(dynamic.path())
            .output()
            .expect("inspect regression reproducer");

        assert!(dynamic_dependencies.status.success());

        let dynamic_dependencies = String::from_utf8(dynamic_dependencies.stdout).expect("ELF dependency text");

        assert!(dynamic_dependencies.contains("libstdc++"));
        assert!(dynamic_dependencies.contains("libgcc_s"));

        let object = crate::test_support::TestOutput::new("probe.o");
        let output = crate::test_support::TestOutput::new("probe");

        assert!(
            Command::new("clang++")
                .args(["-c", "-O2"])
                .arg(source.path())
                .arg("-o")
                .arg(object.path())
                .status()
                .expect("compile exception fixture")
                .success()
        );

        let mut builder = link_plan_builder();

        builder.push_input(link_input(0, object.path().to_str().expect("native object path")));

        for (index, library) in ["stdc++", "gcc_eh"].into_iter().enumerate() {
            builder.push_input(
                crate::LinkInputSpec::try_static_native_library(library, LinkInputProvenance::HostConfiguration)
                    .expect("runtime library")
                    .with_id(LinkInputId::new(u32::try_from(index + 1).expect("input ordinal"))),
            );
        }

        builder.push_input(
            LinkInput::try_native_library(LinkInputId::new(3), "m", LinkInputProvenance::TargetProfile)
                .expect("OS library"),
        );

        builder.push_output(planned_output(
            0,
            LinkedArtifactKind::Executable,
            LinkedArtifactRequirement::Required,
            output.path().to_str().expect("native executable path"),
        ));

        builder.set_entry_point(
            bray_runtime_interface::BinarySymbolName::try_new("main").expect("C compiler-driver entry"),
        );

        let plan = builder.finish().expect("link plan");

        let arguments =
            system_arguments_for(&plan, SystemLinkerFamily::GnuCompiler, None).expect("production linker arguments");

        let arguments = bray_testing::TemporaryFile::write(
            "arguments",
            &encode_response_arguments(&arguments, ResponseFileEncoding::Utf8).expect("Unicode linker arguments"),
        );

        assert!(
            Command::new("clang")
                .args(gnu_driver_options(plan.shape(), false))
                .arg(format!("-Wl,@{}", arguments.path().display()))
                .status()
                .expect("link static runtime")
                .success()
        );

        assert!(
            Command::new(output.path())
                .status()
                .expect("execute exception cleanup")
                .success()
        );

        let dependencies = Command::new("readelf")
            .arg("-d")
            .arg(output.path())
            .output()
            .expect("inspect actual ELF dependencies");

        assert!(dependencies.status.success());

        let dependencies = String::from_utf8(dependencies.stdout).expect("ELF dependency text");

        assert!(dependencies.contains("libc.so"));
        assert!(!dependencies.contains("libstdc++"), "{dependencies}");
        assert!(!dependencies.contains("libgcc_s"), "{dependencies}");
    }

    #[test]
    fn elf_arguments_preserve_deterministic_plan_order() {
        let mut builder = link_plan_builder();

        builder.push_input(link_input(0, "first.o"));
        builder.push_input(link_input(1, "second.o"));

        builder.push_input(
            LinkInput::try_native_library(LinkInputId::new(2), "pthread", LinkInputProvenance::HostConfiguration)
                .unwrap_or_else(|| panic!("test native library name must be valid")),
        );

        builder.push_output(planned_output(
            0,
            LinkedArtifactKind::Executable,
            LinkedArtifactRequirement::Required,
            "application.stage",
        ));

        builder.set_entry_point(crate::test_support::executable_host_contract().native_entry().clone());

        builder.push_exported_symbol(symbol("bray_export"));
        builder.push_retained_symbol(symbol("bray_keep"));

        builder.push_search_path(
            LinkSearchPath::try_new(LinkSearchPathKind::Library, "native/lib")
                .unwrap_or_else(|error| panic!("test search path must be valid: {error:?}")),
        );

        let plan = builder
            .finish()
            .unwrap_or_else(|error| panic!("test link plan must be valid: {error:?}"));

        assert_eq!(
            arguments_for(&plan, LldFlavor::Elf),
            vec![
                OsString::from("--build-id=none"),
                OsString::from("--pie"),
                OsString::from("-o"),
                OsString::from("application.stage"),
                OsString::from("--strip-all"),
                OsString::from("--entry=_bray_host_start"),
                OsString::from("--export-dynamic-symbol=bray_export"),
                OsString::from("--undefined=bray_keep"),
                OsString::from("-L"),
                OsString::from("native/lib"),
                OsString::from("--start-group"),
                OsString::from("first.o"),
                OsString::from("second.o"),
                OsString::from("-lpthread"),
                OsString::from("--end-group"),
            ]
        );
    }

    #[test]
    fn programs_with_embedded_debug_information_keep_their_symbol_names() {
        let mut arguments = Vec::new();

        let policy = LinkPolicy::new(
            crate::DeadStripPolicy::Preserve,
            crate::SectionGarbageCollectionPolicy::Preserve,
            DebugLinkPolicy::Embedded,
            None,
        );

        super::push_policy_arguments(&mut arguments, policy, LldFlavor::Elf);

        assert_eq!(arguments, Vec::<OsString>::new());
    }

    // Needs cc, GNU ld, ar and native process execution.
    #[test]
    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    #[ignore = "tier:native"]
    fn cyclic_archive_dependencies_link_without_retaining_unused_members() {
        use crate::test_support::TestOutput;
        use std::process::Command;

        let mut objects = Vec::new();

        for (name, source) in [
            ("main", "int first(void); int main(void) { return first() != 42; }"),
            ("first", "int second(void); int first(void) { return second(); }"),
            ("second", "int tail(void); int second(void) { return tail(); }"),
            ("tail", "int tail(void) { return 42; }"),
            (
                "unused",
                "const char bray_unused_archive_member[] = \"bray unused archive member\";",
            ),
        ] {
            let source = bray_testing::TemporaryFile::write(&format!("{name}.c"), source.as_bytes());

            let object = TestOutput::new(&format!("{name}.o"));

            let compiled = Command::new("cc")
                .arg("-c")
                .arg(source.path())
                .arg("-o")
                .arg(object.path())
                .output()
                .expect("compile archive fixture");

            assert!(compiled.status.success(), "{compiled:?}");
            objects.push(object);
        }

        let first = TestOutput::new("first.a");
        let second = TestOutput::new("second.a");

        for (archive, members) in [(&first, [1, 3]), (&second, [2, 4])] {
            let archived = Command::new("ar")
                .arg("crs")
                .arg(archive.path())
                .args(members.map(|index| objects[index].path()))
                .output()
                .expect("archive fixture members");

            assert!(archived.status.success(), "{archived:?}");
        }

        let output = TestOutput::new("application");
        let mut builder = link_plan_builder();

        builder.push_input(link_input(
            0,
            objects[0].path().to_str().expect("fixture path must contain UTF-8"),
        ));

        for (index, archive) in [&first, &second].into_iter().enumerate() {
            builder.push_input(
                LinkInput::try_new(
                    LinkInputId::new(
                        u32::try_from(index + 1).expect("fixture value must fit the requested representation"),
                    ),
                    LinkInputKind::Archive,
                    LinkInputSource::file(archive.path()),
                    LinkInputProvenance::HostConfiguration,
                    LinkInputMode::Ordinary,
                )
                .expect("fixture link input must be valid"),
            );
        }

        builder.push_output(planned_output(
            0,
            LinkedArtifactKind::Executable,
            LinkedArtifactRequirement::Required,
            output.path().to_str().expect("fixture path must contain UTF-8"),
        ));

        builder.set_entry_point(symbol("main"));

        let plan = builder.finish().expect("fixture operation must finish successfully");

        // Only a link inside WSL uses GNU ld. Its arguments start with the ones that run `cc` there.
        let arguments = system_arguments_for(&plan, SystemLinkerFamily::WslGnuCompiler, None)
            .expect("fixture `system_arguments_for` call must succeed");

        assert_eq!(arguments[..2], ["--exec", "cc"].map(OsString::from));

        let linked = Command::new("cc")
            .arg("-fuse-ld=bfd")
            .args(&arguments[2..])
            .output()
            .expect("link cyclic archives");

        assert!(linked.status.success(), "{linked:?}");

        assert!(
            Command::new(output.path())
                .status()
                .expect("execute cyclic archive fixture")
                .success()
        );

        let image = std::fs::read(output.path()).expect("read linked archive fixture");
        let unused = b"bray unused archive member";

        assert!(!image.windows(unused.len()).any(|bytes| bytes == unused));
    }

    #[test]
    fn runtime_dependency_archives_reach_linker_arguments_after_their_owners() {
        let runtime =
            RuntimeArtifactId::try_new("runtime.test").unwrap_or_else(|| panic!("test runtime identity must be valid"));

        let mut builder = link_plan_builder();

        for (ordinal, path) in ["runtime-owner.lib", "runtime-support.lib"].into_iter().enumerate() {
            builder.push_input(
                LinkInput::try_new(
                    LinkInputId::new(ordinal as u32),
                    LinkInputKind::Archive,
                    LinkInputSource::file(path),
                    LinkInputProvenance::Runtime(runtime.clone()),
                    LinkInputMode::Ordinary,
                )
                .unwrap_or_else(|error| panic!("runtime input must be valid: {error:?}")),
            );
        }

        builder.push_output(planned_output(
            0,
            LinkedArtifactKind::Executable,
            LinkedArtifactRequirement::Required,
            "application.stage",
        ));

        builder.set_runtime_artifact(runtime);

        let plan = builder
            .finish()
            .unwrap_or_else(|error| panic!("runtime link plan must be valid: {error:?}"));

        let arguments = arguments_for(&plan, LldFlavor::Coff);

        let owner = arguments
            .iter()
            .position(|argument| argument == "runtime-owner.lib")
            .unwrap_or_else(|| panic!("runtime owner must reach linker arguments"));

        let support = arguments
            .iter()
            .position(|argument| argument == "runtime-support.lib")
            .unwrap_or_else(|| panic!("runtime support must reach linker arguments"));

        assert!(owner < support);
    }

    #[test]
    fn coff_and_macho_arguments_use_target_specific_command_languages() {
        let cases = [
            (
                LldFlavor::Coff,
                shared_library_plan(
                    TargetArchitecture::X86_64,
                    ObjectFormat::Coff,
                    "library.dll",
                    Some(("library.lib", LinkedArtifactKind::ImportLibrary)),
                ),
                vec![
                    OsString::from("/brepro"),
                    OsString::from("/dll"),
                    OsString::from("/machine:x64"),
                    OsString::from("/out:library.dll"),
                    OsString::from("/implib:library.lib"),
                    OsString::from("/opt:noref"),
                    OsString::from("crt/start.o"),
                    OsString::from("member.o"),
                ],
            ),
            (
                LldFlavor::MachO,
                shared_library_plan(TargetArchitecture::Aarch64, ObjectFormat::MachO, "staging/library.dylib", None),
                vec![
                    OsString::from("-reproducible"),
                    OsString::from("-dylib"),
                    OsString::from("-arch"),
                    OsString::from("arm64"),
                    OsString::from("-o"),
                    OsString::from("staging/library.dylib"),
                    OsString::from("-install_name"),
                    OsString::from("@rpath/library.dylib"),
                    OsString::from("-S"),
                    OsString::from("-x"),
                    OsString::from("crt/start.o"),
                    OsString::from("member.o"),
                ],
            ),
        ];

        for (flavor, plan, expected) in cases {
            assert_eq!(arguments_for(&plan, flavor), expected);
        }
    }

    #[test]
    fn coff_debug_companions_embed_output_independent_pdb_references() {
        let plan = shared_library_plan(
            TargetArchitecture::X86_64,
            ObjectFormat::Coff,
            "staging/application.dll",
            Some(("staging/application.pdb", LinkedArtifactKind::DebugCompanion)),
        );

        let arguments = arguments_for(&plan, LldFlavor::Coff);

        let debug = arguments
            .iter()
            .position(|argument| argument == "/debug")
            .unwrap_or_else(|| panic!("COFF debug arguments must request linked debug data"));

        assert_eq!(
            &arguments[debug..debug + 4],
            [
                OsString::from("/debug"),
                OsString::from("/pdb:staging/application.pdb"),
                OsString::from("/pdbaltpath:%_PDB%"),
                OsString::from(r"/pdbsourcepath:X:\bray"),
            ]
        );

        let stable_arguments = system_arguments_for(
            &plan,
            SystemLinkerFamily::MicrosoftCompiler,
            Some(std::path::Path::new("staging")),
        )
        .unwrap_or_else(|error| panic!("COFF compiler arguments must be valid: {error:?}"));

        assert!(stable_arguments.contains(&OsString::from("application.dll")));
        assert!(stable_arguments.contains(&OsString::from("/pdb:application.pdb")));

        assert!(
            !stable_arguments
                .iter()
                .any(|argument| { argument.to_string_lossy().contains("staging/application") })
        );
    }

    #[test]
    fn compiler_driver_arguments_keep_option_like_paths_as_values() {
        // The input lies in the invocation directory, so only an option-like name keeps it absolute.
        let directory = Path::new("/work");
        let plan = executable_plan(TargetArchitecture::Aarch64, ObjectFormat::MachO, "-u", directory.join("-e"));

        assert_eq!(
            system_arguments_for(&plan, SystemLinkerFamily::AppleCompiler, Some(directory)),
            Ok(vec![
                OsString::from("-Wl,-reproducible"),
                OsString::from("-arch"),
                OsString::from("arm64"),
                OsString::from("-o"),
                OsString::from("-u"),
                OsString::from("-Wl,-S"),
                OsString::from("-Wl,-x"),
                directory.join("-e").into_os_string(),
            ])
        );
    }

    #[test]
    fn compiler_drivers_report_the_argument_that_is_not_unicode() {
        let input = non_unicode_path("main");

        let cases = [
            (SystemLinkerFamily::GnuCompiler, ObjectFormat::Elf),
            (SystemLinkerFamily::MicrosoftCompiler, ObjectFormat::Coff),
            (SystemLinkerFamily::AppleCompiler, ObjectFormat::MachO),
        ];

        for (family, format) in cases {
            let plan = executable_plan(TargetArchitecture::Aarch64, format, "application", input.clone());

            assert_eq!(
                system_arguments_for(&plan, family, None),
                Err(super::NonUnicodeArgument(input.clone().into_os_string())),
                "{family:?}"
            );
        }
    }

    #[cfg(unix)]
    fn non_unicode_path(text: &str) -> PathBuf {
        use std::os::unix::ffi::OsStringExt;

        let mut bytes = text.as_bytes().to_vec();

        bytes.push(0xff);

        OsString::from_vec(bytes).into()
    }

    #[cfg(windows)]
    fn non_unicode_path(text: &str) -> PathBuf {
        use std::os::windows::ffi::OsStringExt;

        let mut wide = text.encode_utf16().collect::<Vec<_>>();

        // An unpaired surrogate is not valid Unicode.
        wide.push(0xd800);

        OsString::from_wide(&wide).into()
    }

    #[test]
    fn only_the_toolchain_driver_links_ordinary_elf_products_with_lld() {
        let plan = executable_plan(TargetArchitecture::X86_64, ObjectFormat::Elf, "application", "main.o");

        for (through_wsl, expected) in [(false, true), (true, false)] {
            let options = gnu_driver_options(plan.shape(), through_wsl);

            assert_eq!(options.contains(&OsString::from("-fuse-ld=lld")), expected, "{through_wsl}");
        }
    }

    #[test]
    fn the_driver_gets_the_search_paths_before_its_own() {
        let library = |path| LinkSearchPath::try_new(LinkSearchPathKind::Library, path).expect("search path");

        let mut builder = link_plan_builder();

        builder.push_input(link_input(0, "main.o"));
        builder.push_search_path(library("first"));
        builder.push_search_path(library("second"));

        builder.push_output(planned_output(
            0,
            LinkedArtifactKind::Executable,
            LinkedArtifactRequirement::Required,
            "application",
        ));

        builder.set_entry_point(crate::test_support::executable_host_contract().native_entry().clone());

        let plan = builder.finish().expect("link plan");

        assert!(
            gnu_driver_options(plan.shape(), false).ends_with(&["-L", "first", "-L", "second"].map(OsString::from))
        );

        let arguments =
            system_arguments_for(&plan, SystemLinkerFamily::GnuCompiler, None).expect("Unicode test arguments");

        assert!(!arguments.contains(&OsString::from("-L")), "{arguments:?}");
    }

    #[test]
    fn native_compiler_drivers_preserve_typed_link_plans() {
        let cases = [
            (
                SystemLinkerFamily::MicrosoftCompiler,
                executable_plan(TargetArchitecture::X86_64, ObjectFormat::Coff, "application.exe", "main.obj"),
                vec![
                    OsString::from("--target=test-target-triple"),
                    OsString::from("-fuse-ld=lld"),
                    OsString::from("-nostdlib"),
                    OsString::from("-Xlinker"),
                    OsString::from("/brepro"),
                    OsString::from("-Xlinker"),
                    OsString::from("/machine:x64"),
                    OsString::from("-Xlinker"),
                    OsString::from("/noimplib"),
                    OsString::from("-o"),
                    OsString::from("application.exe"),
                    OsString::from("-Xlinker"),
                    OsString::from("/opt:noref"),
                    OsString::from("main.obj"),
                ],
            ),
            (
                SystemLinkerFamily::MicrosoftLld,
                executable_plan(TargetArchitecture::X86_64, ObjectFormat::Coff, "application.exe", "main.obj"),
                vec![
                    OsString::from("/nologo"),
                    OsString::from("/brepro"),
                    OsString::from("/machine:x64"),
                    OsString::from("/noimplib"),
                    OsString::from("/out:application.exe"),
                    OsString::from("/opt:noref"),
                    OsString::from("main.obj"),
                    // The startup routine comes from the runtime that the driver would supply.
                    OsString::from("/defaultlib:msvcrt"),
                ],
            ),
            (
                SystemLinkerFamily::AppleCompiler,
                executable_plan(TargetArchitecture::Aarch64, ObjectFormat::MachO, "application", "main.o"),
                vec![
                    OsString::from("-Wl,-reproducible"),
                    OsString::from("-arch"),
                    OsString::from("arm64"),
                    OsString::from("-o"),
                    OsString::from("application"),
                    OsString::from("-Wl,-S"),
                    OsString::from("-Wl,-x"),
                    OsString::from("main.o"),
                ],
            ),
        ];

        for (family, plan, expected) in cases {
            assert_eq!(system_arguments_for(&plan, family, None), Ok(expected));
        }
    }

    #[test]
    fn thin_lto_uses_each_linker_backend_job_contract() {
        let jobs = NonZeroUsize::new(3).unwrap_or_else(|| panic!("test worker budget must be nonzero"));

        let cases = [
            (
                TargetArchitecture::X86_64,
                ObjectFormat::Elf,
                LldFlavor::Elf,
                SystemLinkerFamily::WslGnuCompiler,
                "--thinlto-jobs=3",
                "-Wl,--thinlto-jobs=3",
            ),
            (
                TargetArchitecture::X86_64,
                ObjectFormat::Coff,
                LldFlavor::Coff,
                SystemLinkerFamily::MicrosoftCompiler,
                "/opt:lldltojobs=3",
                "/opt:lldltojobs=3",
            ),
            (
                TargetArchitecture::Aarch64,
                ObjectFormat::MachO,
                LldFlavor::MachO,
                SystemLinkerFamily::AppleCompiler,
                "--thinlto-jobs=3",
                "-Wl,--thinlto-jobs=3",
            ),
        ];

        for (architecture, format, flavor, family, raw_job, compiler_job) in cases {
            let plan = executable_plan_with_startup(
                architecture,
                format,
                "application",
                "native-unit.payload",
                LinkInputKind::Bitcode,
                crate::LinkStartupMode::PlatformCompilerDriver,
                LinkTimeOptimizationPolicy::ThinLto { jobs, report: false },
            );

            let raw = arguments_for(&plan, flavor);

            assert!(raw.contains(&OsString::from(raw_job)), "{family:?}");

            let compiler = system_arguments_for(&plan, family, None)
                .unwrap_or_else(|error| panic!("ThinLTO compiler plan must be valid: {error:?}"));

            assert!(compiler.contains(&OsString::from("-flto=thin")), "{family:?}");

            assert!(compiler.contains(&OsString::from("-fuse-ld=lld")), "{family:?}");

            if flavor == LldFlavor::Elf {
                let options = gnu_driver_options(plan.shape(), false);

                assert!(options.contains(&OsString::from("-flto=thin")));
            }

            assert!(compiler.contains(&OsString::from(compiler_job)), "{family:?}");

            assert!(
                compiler.windows(2).any(|arguments| arguments
                    == [
                        OsString::from("-Xlinker"),
                        OsString::from("native-unit.payload"),
                    ]),
                "typed bitcode must bypass compiler frontend: {family:?}"
            );
        }
    }

    #[test]
    fn the_linker_optimizes_with_the_options_of_bray() {
        let jobs = NonZeroUsize::MIN;
        let thin = LinkTimeOptimizationPolicy::ThinLto { jobs, report: false };
        let unrolling = "-unroll-threshold-default=275";
        let importing = "-import-instr-limit=150";
        let alignment = "-x86-experimental-pref-innermost-loop-alignment=5";

        type Spelling = fn(&str) -> Vec<OsString>;

        let families: [(_, _, Spelling); 3] = [
            (ObjectFormat::Elf, SystemLinkerFamily::GnuCompiler, |option| {
                vec![format!("--mllvm={option}").into()]
            }),
            (ObjectFormat::Coff, SystemLinkerFamily::MicrosoftCompiler, |option| {
                vec!["-Xlinker".into(), format!("/mllvm:{option}").into()]
            }),
            (ObjectFormat::MachO, SystemLinkerFamily::AppleCompiler, |option| {
                vec!["-Wl,-mllvm".into(), format!("-Wl,{option}").into()]
            }),
        ];

        for (format, family, spelled) in families {
            for (architecture, optimization, expected) in [
                (TargetArchitecture::X86_64, thin, vec![unrolling, importing, alignment]),
                (TargetArchitecture::Aarch64, thin, vec![unrolling, importing]),
                (TargetArchitecture::X86_64, LinkTimeOptimizationPolicy::None, vec![]),
            ] {
                let plan = executable_plan_with_startup(
                    architecture,
                    format,
                    "application",
                    "native-unit.payload",
                    LinkInputKind::Bitcode,
                    crate::LinkStartupMode::PlatformCompilerDriver,
                    optimization,
                );

                let arguments = system_arguments_for(&plan, family, None)
                    .unwrap_or_else(|error| panic!("the compiler plan must be valid: {error:?}"));

                let options = [unrolling, importing, alignment]
                    .into_iter()
                    .filter(|option| {
                        let spelled = spelled(option);

                        arguments.windows(spelled.len()).any(|arguments| arguments == spelled)
                    })
                    .collect::<Vec<_>>();

                assert_eq!(options, expected, "{family:?} {architecture:?} {optimization:?}: {arguments:?}");
            }
        }
    }

    #[test]
    fn native_link_plans_cover_every_supported_platform_and_architecture() {
        for native in NativeTarget::ALL {
            let plan = native_executable_plan(native);

            let flavor = match native.object_format() {
                ObjectFormat::Coff => LldFlavor::Coff,
                ObjectFormat::Elf => LldFlavor::Elf,
                ObjectFormat::MachO => LldFlavor::MachO,
                ObjectFormat::WebAssembly | ObjectFormat::Xcoff => {
                    unreachable!("native target matrix excludes non-native object formats")
                }
            };

            let first = arguments_for(&plan, flavor);

            let second = arguments_for(&plan, flavor);

            assert_eq!(first, second, "{}", native.as_str());
            assert!(!first.is_empty(), "{}", native.as_str());

            if let Some(version) = native.minimum_system_version() {
                let platform = ["-platform_version", "macos", version, version].map(OsString::from);

                assert!(first.windows(4).any(|arguments| arguments == platform));

                let compiler = system_arguments_for(&plan, SystemLinkerFamily::AppleCompiler, None)
                    .expect("Unicode test arguments");

                let minimum = OsString::from(format!("-mmacos-version-min={version}"));

                assert!(compiler.contains(&minimum));
                assert!(!platform.iter().any(|argument| compiler.contains(argument)));
            }
        }
    }

    #[test]
    fn raw_macho_arguments_use_object_symbol_spelling() {
        let mut plan = executable_plan_with_startup(
            TargetArchitecture::X86_64,
            ObjectFormat::MachO,
            "application",
            "main.o",
            LinkInputKind::RelocatableObject,
            crate::LinkStartupMode::ExplicitInputs,
            LinkTimeOptimizationPolicy::None,
        );

        let mut builder = LinkPlanBuilder::new(
            plan.product().clone(),
            plan.product_kind(),
            plan.target().clone(),
            plan.driver().clone(),
            plan.startup_mode(),
            plan.policy(),
        );

        for input in plan.inputs() {
            builder.push_input(input.clone());
        }

        for output in plan.outputs() {
            builder.push_output(output.clone());
        }

        builder.set_entry_point(
            plan.entry_point()
                .cloned()
                .unwrap_or_else(|| panic!("test executable plan must retain its entry point")),
        );

        builder.push_exported_symbol(symbol("bray_export"));
        builder.push_optional_symbol(symbol("bray_optional"));

        plan = builder
            .finish()
            .unwrap_or_else(|error| panic!("test Mach-O plan must be valid: {error:?}"));

        let arguments = arguments_for(&plan, LldFlavor::MachO);

        assert!(arguments.contains(&OsString::from("__bray_host_start")));
        assert!(arguments.contains(&OsString::from("_bray_export")));

        let optional = ["-U", "_bray_optional"].map(OsString::from);

        assert!(arguments.windows(2).any(|arguments| arguments == optional));

        let compiler =
            system_arguments_for(&plan, SystemLinkerFamily::AppleCompiler, None).expect("Unicode test arguments");

        let optional = ["-Wl,-U", "-Wl,_bray_optional"].map(OsString::from);

        assert!(compiler.windows(2).any(|arguments| arguments == optional));
    }

    fn symbol(name: &str) -> BinarySymbolName {
        BinarySymbolName::try_new(name).unwrap_or_else(|| panic!("test binary symbol name must be valid"))
    }

    fn shared_library_plan(
        architecture: TargetArchitecture,
        object_format: ObjectFormat,
        output: &str,
        companion: Option<(&str, LinkedArtifactKind)>,
    ) -> LinkPlan {
        let identity =
            TargetIdentity::try_new("test-target").unwrap_or_else(|| panic!("test target identity must be valid"));

        let target = LinkTarget::try_new(
            identity,
            "test-target-triple",
            architecture,
            object_format,
            RelocationModel::PositionIndependent,
            CodeModel::Small,
            LinkModel::Dynamic,
        )
        .unwrap_or_else(|error| panic!("test link target must be valid: {error:?}"));

        let driver = LinkerDriverIdentity::try_new(LinkerDriverKind::EmbeddedLld, "lld", "1", "20")
            .unwrap_or_else(|| panic!("test linker identity must be valid"));

        let debug = if matches!(companion, Some((_, LinkedArtifactKind::DebugCompanion))) {
            DebugLinkPolicy::Companion
        } else {
            DebugLinkPolicy::None
        };

        let mut builder = LinkPlanBuilder::new(
            product(),
            LinkedProductKind::SharedLibrary,
            target,
            driver,
            crate::LinkStartupMode::ExplicitInputs,
            LinkPolicy::new(
                crate::DeadStripPolicy::Preserve,
                crate::SectionGarbageCollectionPolicy::Preserve,
                debug,
                None,
            ),
        );

        builder.push_input(startup_input(1, "crt/start.o"));

        builder.push_input(link_input(0, "member.o"));

        builder.push_output(planned_output(
            0,
            LinkedArtifactKind::SharedLibrary,
            LinkedArtifactRequirement::Required,
            output,
        ));

        if let Some((path, kind)) = companion {
            builder.push_output(planned_output(1, kind, LinkedArtifactRequirement::Required, path));
        }

        builder
            .finish()
            .unwrap_or_else(|error| panic!("test link plan must be valid: {error:?}"))
    }

    fn executable_plan(
        architecture: TargetArchitecture,
        object_format: ObjectFormat,
        output: &str,
        input: impl Into<PathBuf>,
    ) -> LinkPlan {
        executable_plan_with_startup(
            architecture,
            object_format,
            output,
            input,
            LinkInputKind::RelocatableObject,
            crate::LinkStartupMode::PlatformCompilerDriver,
            LinkTimeOptimizationPolicy::None,
        )
    }

    fn executable_plan_with_startup(
        architecture: TargetArchitecture,
        object_format: ObjectFormat,
        output: &str,
        input: impl Into<PathBuf>,
        input_kind: LinkInputKind,
        startup_mode: crate::LinkStartupMode,
        optimization: LinkTimeOptimizationPolicy,
    ) -> LinkPlan {
        let identity =
            TargetIdentity::try_new("test-target").unwrap_or_else(|| panic!("test target identity must be valid"));

        let target = LinkTarget::try_new(
            identity,
            "test-target-triple",
            architecture,
            object_format,
            RelocationModel::PositionIndependent,
            CodeModel::Small,
            LinkModel::Dynamic,
        )
        .unwrap_or_else(|error| panic!("test link target must be valid: {error:?}"));

        let driver = LinkerDriverIdentity::try_new(LinkerDriverKind::System, "system", "1", "1")
            .unwrap_or_else(|| panic!("test linker identity must be valid"));

        let mut builder = LinkPlanBuilder::new(
            product(),
            LinkedProductKind::Executable,
            target.clone(),
            driver,
            startup_mode,
            LinkPolicy::new(
                crate::DeadStripPolicy::Preserve,
                crate::SectionGarbageCollectionPolicy::Preserve,
                crate::DebugLinkPolicy::None,
                None,
            )
            .with_optimization(optimization),
        );

        if startup_mode == crate::LinkStartupMode::ExplicitInputs {
            builder.push_input(startup_input(1, "crt/start.o"));
        }

        builder.push_input(
            LinkInput::try_new(
                LinkInputId::new(0),
                input_kind,
                LinkInputSource::file(input),
                LinkInputProvenance::Product,
                LinkInputMode::Ordinary,
            )
            .expect("test executable input must match its native kind"),
        );

        builder.push_output(planned_output(
            0,
            LinkedArtifactKind::Executable,
            LinkedArtifactRequirement::Required,
            output,
        ));

        builder.set_entry_point(
            bray_testing::test_executable_host_contract_for(product(), target.identity().clone())
                .native_entry()
                .clone(),
        );

        builder
            .finish()
            .unwrap_or_else(|error| panic!("test executable plan must be valid: {error:?}"))
    }

    fn native_executable_plan(native: NativeTarget) -> LinkPlan {
        let target = LinkTarget::try_new(
            native.identity(),
            native.as_str(),
            native.architecture(),
            native.object_format(),
            RelocationModel::PositionIndependent,
            CodeModel::Small,
            if native.object_format() == ObjectFormat::MachO {
                LinkModel::Dynamic
            } else {
                LinkModel::Static
            },
        )
        .unwrap_or_else(|error| panic!("native link target must be valid: {error:?}"));

        let driver = LinkerDriverIdentity::try_new(LinkerDriverKind::System, "system", "1", "1")
            .unwrap_or_else(|| panic!("test linker identity must be valid"));

        let mut builder = LinkPlanBuilder::new(
            product(),
            LinkedProductKind::Executable,
            target.clone(),
            driver,
            crate::LinkStartupMode::ExplicitInputs,
            LinkPolicy::new(
                crate::DeadStripPolicy::Preserve,
                crate::SectionGarbageCollectionPolicy::Preserve,
                crate::DebugLinkPolicy::None,
                None,
            ),
        );

        builder.push_input(startup_input(1, "crt/start.o"));

        let object_name = bray_target::TargetOutputName::for_native(
            native.object_format(),
            bray_target::TargetOutputKind::RelocatableObject,
        )
        .file_name("main")
        .unwrap_or_else(|| panic!("native object name must be valid"));

        let executable_name = bray_target::TargetOutputName::for_native(
            native.object_format(),
            bray_target::TargetOutputKind::Executable,
        )
        .file_name("application")
        .unwrap_or_else(|| panic!("native executable name must be valid"));

        builder.push_input(link_input(0, &object_name));

        builder.push_output(planned_output(
            0,
            LinkedArtifactKind::Executable,
            LinkedArtifactRequirement::Required,
            &executable_name,
        ));

        builder.set_entry_point(
            bray_testing::test_executable_host_contract_for(product(), target.identity().clone())
                .native_entry()
                .clone(),
        );

        builder
            .finish()
            .unwrap_or_else(|error| panic!("native executable plan must be valid: {error:?}"))
    }

    fn startup_input(ordinal: u32, path: &str) -> LinkInput {
        LinkInput::try_new(
            LinkInputId::new(ordinal),
            LinkInputKind::StartupObject,
            LinkInputSource::file(path),
            LinkInputProvenance::TargetProfile,
            LinkInputMode::Ordinary,
        )
        .unwrap_or_else(|error| panic!("test startup input must be valid: {error:?}"))
    }
}
