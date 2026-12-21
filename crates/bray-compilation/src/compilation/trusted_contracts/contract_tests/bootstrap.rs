use bray_bound_tree::BoundUnitKind;
use bray_target::NativeTarget;

use super::fixtures::production_host_compilation_for_target;
use crate::SelectedTarget;

#[test]
#[ignore = "tier:proof"]
fn linux_native_bootstrap_preserves_owner_and_registration_contracts() {
    assert_bootstrap_contracts(NativeTarget::X86_64LinuxGnu);
}

#[test]
#[ignore = "tier:proof"]
fn windows_native_bootstrap_preserves_owner_and_registration_contracts() {
    assert_bootstrap_contracts(NativeTarget::X86_64WindowsMsvc);
}

#[test]
#[ignore = "tier:proof"]
fn aarch64_linux_native_bootstrap_preserves_owner_and_registration_contracts() {
    assert_bootstrap_contracts(NativeTarget::Aarch64LinuxGnu);
}

#[test]
#[ignore = "tier:proof"]
fn aarch64_windows_native_bootstrap_preserves_owner_and_registration_contracts() {
    assert_bootstrap_contracts(NativeTarget::Aarch64WindowsMsvc);
}

/// Checks the body of every runtime declaration for a target, so new and renamed declarations are always part of it.
fn assert_bootstrap_contracts(target: NativeTarget) {
    let compilation = production_host_compilation_for_target("module app;", SelectedTarget::for_native(target));
    let symbols = compilation.symbol_graph().expect("the runtime has a symbol graph");

    let bodies = compilation
        .declared_unit_keys_for_test()
        .expect("runtime declarations resolve their units")
        .into_iter()
        .filter(|key| key.kind() == BoundUnitKind::CallableBody)
        .filter(|key| {
            let symbol = symbols
                .symbol_for_key(key.declared_owner())
                .expect("a declared body retains its symbol");

            let module = symbols.containing_module(symbol).expect("a declared body belongs to a module");

            module.path().segments().take(2).eq(["bray", "runtime"])
        })
        .collect::<Vec<_>>();

    assert!(!bodies.is_empty(), "{} has no runtime bodies", target.as_str());

    let mut failures = Vec::new();

    for key in bodies {
        let lowered = compilation.lowered_unit(key).expect("a runtime body reaches lowering");

        if lowered.diagnostics().has_errors() {
            failures.push(format!("{:#?}", lowered.diagnostics()));
        }
    }

    assert!(failures.is_empty(), "{}: {}", target.as_str(), failures.join("\n"));
}
