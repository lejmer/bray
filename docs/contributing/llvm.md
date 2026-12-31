# LLVM Toolchain

Bray's first code generation backend targets LLVM 23.1.5. Compiler development, continuous integration, and release
builds must use the exact host package recorded in `toolchains/llvm.json`.

See [Repository tasks](xtask.md) for common commands and specialized workflows.

Provision the supported package for the active Rust host:

```text
cargo llvm fetch
```

The LLVM command is dependency-light, so it remains available before LLVM-dependent compiler crates can be built.

The command downloads the official LLVM development archive with `curl`, verifies its exact byte length and SHA-256
digest, extracts it with `tar`, and validates the LLVM version, C headers, and static core and target libraries.
Provisioned files remain under Cargo's ignored `target/toolchains/llvm` directory. Repeated commands reuse a valid
archive and installation.

Compiler-test CI caches the complete prepared toolchain, including Bray's native linker instrumentation. The cache key
covers the runner platform, pinned distribution manifest, provisioning sources, and foundational digest implementation.
The provisioning command checks the restored toolchain's version and identity before reusing it. A prepared-cache hit
skips the download, archive extraction, and instrumentation rebuilding. Only runs on `develop` save the prepared toolchain,
before any test runs, so test failures preserve reusable setup work. Pull requests only restore it. A miss downloads
and prepares the toolchain again.

Cargo receives the provisioned prefix through `BRAY_LLVM_PREFIX` in `.cargo/config.toml`. The configuration also
supplies the versioned environment name consumed by the upstream `llvm-sys` build script, but Bray-owned code does not
use that external crate's name. Set both variables before invoking Cargo to use a separately managed LLVM installation.
Validate an external installation before building:

```text
cargo llvm validate --root <directory>
```

An external installation must provide the exact pinned version and the same development surface. The build does not
search `PATH` for another LLVM installation.

The supported Rust host triples are listed in `toolchains/llvm.json`. Adding another host requires an official LLVM
development archive, its exact release metadata, and CI coverage for provisioning and backend compilation on that host.

## Select the macOS SDK

The compiler driver of the pinned LLVM does not search for Apple's SDK. On macOS, name the SDK of the selected Xcode
before provisioning LLVM or running Bray:

```text
export SDKROOT="$(xcrun --sdk macosx --show-sdk-path)"
```

The LLVM libraries for macOS contain bitcode that Apple's own compiler driver can't read. After provisioning LLVM, name
the pinned driver as the linker for Cargo:

```text
export CARGO_TARGET_AARCH64_APPLE_DARWIN_LINKER="$PWD/target/toolchains/llvm/active/bin/clang"
```

## Build programs for Intel Macs

An ARM Mac can build Bray programs for `x86_64-apple-darwin`. The LLVM package for ARM Macs has the functions that
generated code calls only for ARM, so provisioning compiles them for x86-64 from the pinned LLVM source and adds them to
the installed library. The platform providers also need Rust's standard library for that target:

```text
rustup target add x86_64-apple-darwin
```

The programs run on the ARM Mac too if [Rosetta](https://support.apple.com/en-us/102527) is installed. The compiler
itself doesn't run on an Intel Mac, because LLVM publishes no package for that host.

## Validate or inspect the selected host

```text
cargo llvm validate
cargo llvm host
```

Validation checks the provisioned toolchain. `host` prints the supported Rust host identity selected by the LLVM
manifest. Provisioning installs the executable's pinned distribution and native instrumentation into the selected
checkout. Rebuild the provisioning executable after changing its pinned distribution or native sources.

## Missing `LLVM-C.dll` on Windows

On Windows, the compiler loads LLVM from `LLVM-C.dll`. If a program exits with `STATUS_DLL_NOT_FOUND` (`0xc0000135`),
Windows could not find that file.

`cargo run` and `cargo test` add the folder that contains the DLL to `PATH`. An executable that you start without Cargo
can fail this way.

Add LLVM to `PATH` in the current PowerShell session, from the repository root:

```powershell
$env:PATH = "$PWD\target\toolchains\llvm\active\bin;$env:PATH"
```

If you use a separately managed LLVM installation, add its `bin` folder instead.

`cargo install` copies only the executables. Put the DLL beside an installed `brayc`, and copy it again when the LLVM
package moves to another version:

```powershell
Copy-Item target\toolchains\llvm\active\bin\LLVM-C.dll "$env:USERPROFILE\.cargo\bin"
```

## Rust toolchain

`rust-toolchain.toml` pins the Rust release, so that local builds and CI use the same compiler. The platform providers
are Rust crates that reach a Bray link as native objects, so the Rust pin and the LLVM package can move independently.

A change that moves the LLVM package also moves the `inkwell` features and the versioned `llvm-sys` prefix variable in
`.cargo/config.toml` to the new LLVM major version.
