use std::sync::Once;

use inkwell::targets::{InitializationConfig, Target};

// rust-style: allow(global-mutable-state, reason = "LLVM keeps its targets in process-wide state that is initialized once")
static INITIALIZE_LLVM: Once = Once::new();

/// Prepares LLVM for the architectures that Bray supports. Other targets would only make the compiler larger.
pub(crate) fn initialize() {
    INITIALIZE_LLVM.call_once(|| {
        let config = InitializationConfig {
            disassembler: false,
            ..InitializationConfig::default()
        };

        Target::initialize_aarch64(&config);
        Target::initialize_x86(&config);
    });
}

#[cfg(test)]
mod tests {
    use std::thread;

    use super::initialize;

    #[test]
    fn llvm_initialization_is_safe_from_concurrent_workers() {
        thread::scope(|scope| {
            for _ in 0..8 {
                scope.spawn(initialize);
            }
        });
    }
}
