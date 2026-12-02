#[cfg(feature = "bundled-bootstrap")]
use std::path::PathBuf;

#[cfg(feature = "bundled-bootstrap")]
use bray_target::{NativeTarget, TargetOutputKind, TargetOutputName};

#[cfg(not(feature = "bundled-bootstrap"))]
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

    println!("cargo:rustc-link-search=native={}", output.display());

    // Load the selected provider objects, including COFF fallback alias directives.
    // Native section collection still removes unreachable implementation code.
    println!("cargo:rustc-link-lib=static:-bundle,+whole-archive=bray_runtime_bootstrap");

    for link in native_links {
        println!(
            "cargo:rustc-link-lib={}",
            xtask_compiler::rust_native_link_argument(&link)
        );
    }
}
