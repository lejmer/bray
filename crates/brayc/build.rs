use std::env;

/// Links the compiler for a fixed address on Linux.
///
/// The compiler's tables hold about 80,000 pointers. In a position-independent executable, the loader rewrites all of them on
/// every start, before the compiler does any work. Windows rewrites pages on demand, and macOS requires
/// position-independent executables.
fn main() {
    println!("cargo::rerun-if-changed=build.rs");

    let target = |name| env::var(name).expect("Cargo describes the target to build scripts");

    if target("CARGO_CFG_TARGET_OS") == "linux" && target("CARGO_CFG_TARGET_ENV") == "gnu" {
        println!("cargo::rustc-link-arg-bin=brayc=-no-pie");
    }
}
