#![forbid(unsafe_code)]

// Builds of the standard library compile inside this process, on every worker.
#[global_allocator]
static ALLOCATOR: mimalloc::MiMalloc = mimalloc::MiMalloc;

fn main() -> std::process::ExitCode {
    xtask_compiler::run()
}
