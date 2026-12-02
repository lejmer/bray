#[cfg(any(feature = "bundled-bootstrap", feature = "prebuilt-bootstrap"))]
use std::path::{Path, PathBuf};

#[cfg(feature = "bundled-bootstrap")]
use bray_target::{NativeTarget, TargetOutputKind, TargetOutputName};

#[cfg(all(feature = "bundled-bootstrap", feature = "prebuilt-bootstrap"))]
compile_error!("select either the bundled-bootstrap or the prebuilt-bootstrap feature, not both");

#[cfg(not(any(feature = "bundled-bootstrap", feature = "prebuilt-bootstrap")))]
fn main() {}

#[cfg(feature = "bundled-bootstrap")]
fn main() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let triple = std::env::var("TARGET").expect("Cargo supplies the target triple");

    let target = NativeTarget::ALL
        .into_iter()
        .find(|target| target.as_str() == triple)
        .expect("the runtime requires a supported native target");

    let output = PathBuf::from(std::env::var_os("OUT_DIR").expect("Cargo supplies OUT_DIR"));

    let archive =
        TargetOutputName::for_native(target.object_format(), TargetOutputKind::StaticLibrary)
            .file_name("bray_runtime_bootstrap")
            .expect("the bootstrap archive has a valid name");

    println!("cargo:rerun-if-changed={}", root.join("runtime").display());

    println!(
        "cargo:rerun-if-changed={}",
        root.join("standard-library").display()
    );

    let native_links = xtask_compiler::build_bootstrap(&root, target, &output.join(archive))
        .unwrap_or_else(|error| panic!("could not build the runtime bootstrap: {error}"));

    link_bootstrap(
        &output,
        native_links
            .iter()
            .map(xtask_compiler::rust_native_link_argument),
    );
}

/// Links the bootstrap that `cargo xtask runtime-artifact build --rust-host <directory>` published.
/// CI uses it so the runtime tests do not compile the compiler again as a build dependency.
#[cfg(all(feature = "prebuilt-bootstrap", not(feature = "bundled-bootstrap")))]
fn main() {
    const VARIABLE: &str = "BRAY_RUNTIME_BOOTSTRAP";

    println!("cargo:rerun-if-env-changed={VARIABLE}");

    let directory = std::env::var_os(VARIABLE).map(PathBuf::from).unwrap_or_else(|| {
        panic!("the prebuilt-bootstrap feature needs {VARIABLE} to name a Rust host bootstrap directory")
    });

    assert!(
        directory.is_absolute(),
        "{VARIABLE} must be an absolute path, found {}",
        directory.display()
    );

    println!("cargo:rerun-if-changed={}", directory.display());

    let links = directory.join("native-links");

    let links = std::fs::read_to_string(&links)
        .unwrap_or_else(|error| panic!("could not read {}: {error}", links.display()));

    link_bootstrap(&directory, links.lines().map(str::to_owned));
}

#[cfg(any(feature = "bundled-bootstrap", feature = "prebuilt-bootstrap"))]
fn link_bootstrap(directory: &Path, native_links: impl Iterator<Item = String>) {
    println!("cargo:rustc-link-search=native={}", directory.display());

    // Load the selected provider objects, including COFF fallback alias directives.
    // Native section collection still removes unreachable implementation code.
    println!("cargo:rustc-link-lib=static:-bundle,+whole-archive=bray_runtime_bootstrap");

    for link in native_links {
        println!("cargo:rustc-link-lib={link}");
    }
}
