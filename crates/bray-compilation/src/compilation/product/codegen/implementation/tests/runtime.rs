use super::support::artifacts::{generated_artifacts, generated_artifacts_of_kind};
use super::support::compilation::{
    codegen_compilation, source_request_with_runtime, test_product_identity,
};
use super::support::linker::{test_linked_product, test_linker};
use super::support::runtime::{
    runtime_artifact, runtime_artifact_with_roles, runtime_native_plan_for_product,
};
use crate::compilation::product::codegen::NativeProductPlanningError;
use crate::{CompilationOptions, SelectedTarget, WorkerBudget};
use bray_codegen::{BackendArtifactKind, CodegenLinkage};
use bray_ir::MirUnitKey;
use bray_runtime_interface::{RuntimeAbiRole, RuntimeCompatibilityError};
use bray_symbols::ProductKind;
use bray_testing::TemporaryFile;
use std::sync::Arc;

#[test]
#[ignore = "tier:native"]
fn demanded_runtime_roles_cannot_disappear_from_product_validation() {
    let (_, compilation) = codegen_compilation(source_request_with_runtime(
        &[include_str!(
            "../../../../../../../../xtask/fixtures/native-execution/sync-panic.bray"
        )],
        CompilationOptions::new(
            WorkerBudget::serial(),
            ProductKind::Executable,
            SelectedTarget::baseline(),
        ),
    ));

    let archive = TemporaryFile::write("libbray_runtime.a", b"!<arch>\n");

    let roles = RuntimeAbiRole::ALL
        .into_iter()
        .filter(|role| *role != RuntimeAbiRole::PanicPropagation);

    let runtime = runtime_artifact_with_roles(&compilation, archive.path(), roles);

    let product = test_product_identity();

    let result = compilation.native_product_plan(
        product,
        crate::BuildConfiguration::Development,
        Some(runtime),
        [],
        Some((&test_linker(), bray_linker::LinkedProductKind::Executable)),
    );

    let Err(error) = result else {
        panic!("incomplete runtime must fail product validation");
    };

    assert!(
        matches!(
            error.as_ref(),
            NativeProductPlanningError::InvalidRuntimeSelection(
                bray_runtime_interface::RuntimeArtifactSelectionError::IncompatibleRuntime(
                    RuntimeCompatibilityError::MissingRole(RuntimeAbiRole::PanicPropagation)
                )
            )
        ),
        "{error:?}"
    );
}

fn runtime_native_plan_with_source_roles(
    sources: &[&str],
    product_kind: ProductKind,
    target: SelectedTarget,
    runtime_roles: impl IntoIterator<Item = bray_runtime_interface::RuntimeRoleSourceBinding>,
) -> (
    Arc<bray_codegen_llvm::LlvmCodeGenerator>,
    Arc<crate::compilation::product::codegen::NativeProductPlan>,
) {
    let (backend, compilation) = codegen_compilation(
        source_request_with_runtime(
            sources,
            CompilationOptions::new(WorkerBudget::serial(), product_kind, target),
        )
        .with_runtime_roles(runtime_roles),
    );

    let archive = TemporaryFile::write("libbray_runtime.a", b"!<arch>\n");
    let runtime = runtime_artifact(&compilation, archive.path());

    let plan = compilation
        .native_product_plan(
            test_product_identity(),
            crate::BuildConfiguration::Development,
            Some(runtime),
            [],
            Some((&test_linker(), test_linked_product(product_kind))),
        )
        .unwrap_or_else(|error| panic!("runtime source-role plan must resolve: {error:?}"));

    (backend, plan)
}

#[test]
#[ignore = "tier:native"]
fn library_runtime_defaults_coalesce_with_consumer_generated_bodies() {
    let (backend, plan) = runtime_native_plan_for_product(
        "module app; public func answer(pos value: i32 = 42) -> i32 { return value; }",
        ProductKind::Library,
    );

    let defaults = plan
        .mappings()
        .iter()
        .flat_map(bray_codegen::CodegenMappings::symbols)
        .filter_map(|symbol| match symbol.key() {
            bray_codegen::CodegenSymbolKey::Instance(instance)
                if matches!(instance.template(), MirUnitKey::Bound(unit)
                        if unit.kind() == bray_bound_tree::BoundUnitKind::RuntimeDefault) =>
            {
                Some((symbol, instance))
            }
            _ => None,
        })
        .collect::<Vec<_>>();

    assert_eq!(defaults.len(), 1);

    let (symbol, instance) = defaults[0];

    assert_eq!(symbol.linkage(), CodegenLinkage::LinkOnce);

    let compatibility = plan
        .units()
        .iter()
        .find_map(|unit| unit.key().compatibility(instance))
        .expect("default body must retain its partition compatibility");

    assert_eq!(compatibility.linkage(), CodegenLinkage::LinkOnce);

    let backend_ir = generated_artifacts_of_kind(&backend, &plan, BackendArtifactKind::BackendIr);

    assert!(backend_ir.iter().any(|bytes| {
        String::from_utf8_lossy(bytes).lines().any(|line| {
            line.starts_with("define weak_odr ") && line.contains(symbol.name().as_str())
        })
    }));
}

#[test]
#[ignore = "tier:native"]
fn runtime_source_imports_share_generated_runtime_calls() {
    let source = r#"
            trusted module app;
            @abi(c)
            extern trusted internal func reserve(pos count: usize, pos outcome: DataPointer<u8>) uses(foreign_call);
            struct Guard { destruct() {} }
            public trusted func invoke(pos outcome: DataPointer<u8>) uses(foreign_call) {
                let guard = Guard {};
                reserve(1, outcome);
            }
        "#;

    let role = RuntimeAbiRole::OutgoingAdmission;

    let binding = bray_runtime_interface::RuntimeRoleSourceBinding::try_new(role, "app.reserve")
        .unwrap_or_else(|| panic!("runtime source binding must validate"));

    let (backend, plan) = runtime_native_plan_with_source_roles(
        &[source],
        ProductKind::Library,
        SelectedTarget::baseline(),
        [binding],
    );

    assert!(plan.mappings().iter().any(|mappings| mappings.symbols().iter().any(|symbol| matches!(symbol.key(), bray_codegen::CodegenSymbolKey::Runtime(reference) if reference.role() == role))));

    assert!(plan.mappings().iter().all(|mappings| {
        mappings
            .symbols()
            .iter()
            .filter(|symbol| {
                symbol.name().as_str()
                    == role
                        .native_symbol()
                        .expect("fixture runtime role must have a native symbol")
            })
            .count()
            <= 1
    }));

    assert!(
        generated_artifacts(&backend, &plan)
            .iter()
            .all(|artifact| !artifact.is_empty())
    );
}

#[test]
#[ignore = "tier:native"]
fn runtime_source_bindings_export_and_retain_the_canonical_role_symbol() {
    let source = concat!(
        "trusted module app;\n",
        "trusted predicate entry_live();\n",
        "@abi(c)\n",
        "trusted internal func attachment_identity(pos descriptor: DataPointer<u8>) -> u64\n",
        "    requires(trusted app.entry_live())\n",
        "{\n",
        "    _ = descriptor;\n",
        "    return 7;\n",
        "}\n",
    );

    let role = RuntimeAbiRole::ThreadAttachmentIdentity;

    let binding =
        bray_runtime_interface::RuntimeRoleSourceBinding::try_new(role, "app.attachment_identity")
            .unwrap_or_else(|| panic!("runtime source binding must validate"));

    let (backend, plan) = runtime_native_plan_with_source_roles(
        &[source],
        ProductKind::Library,
        SelectedTarget::baseline(),
        [binding],
    );

    let symbol = role
        .native_symbol()
        .unwrap_or_else(|| panic!("runtime role must have a native symbol"));

    assert!(plan.mappings().iter().any(|mappings| {
        mappings.symbols().iter().any(|mapping| {
            mapping
                .native_entry()
                .is_some_and(|entry| entry.name().as_str() == symbol)
        })
    }));

    assert!(
        plan.preservation_roots()
            .any(|root| root.as_str() == symbol)
    );

    assert!(
        generated_artifacts(&backend, &plan)
            .iter()
            .all(|artifact| !artifact.is_empty())
    );
}

#[test]
#[ignore = "tier:exhaustive"]
fn bootstrap_identity_entries_contain_abnormal_exits_without_attaching() {
    for target in bray_target::NativeTarget::ALL {
        for body in [
            "return 73;",
            "panic(\"lookup failed\");",
            "let outcome: RunResult<unit> = Cancelled; try outcome; return 0;",
        ] {
            let source = format!(
                r#"
                trusted module app;
                trusted predicate live();
                @abi(c)
                trusted internal func identity(pos descriptor: DataPointer<u8>) -> u64
                    requires(trusted app.live())
                {{ _ = descriptor; {body} }}
            "#
            );

            let role = RuntimeAbiRole::ThreadAttachmentIdentity;

            let binding =
                bray_runtime_interface::RuntimeRoleSourceBinding::try_new(role, "app.identity")
                    .expect("identity source binding is valid");

            let (backend, plan) = runtime_native_plan_with_source_roles(
                &[&source],
                ProductKind::Library,
                SelectedTarget::for_native(target),
                [binding],
            );

            let mapping = plan
                .mappings()
                .iter()
                .flat_map(bray_codegen::CodegenMappings::symbols)
                .find(|mapping| {
                    mapping.native_entry().is_some_and(|entry| {
                        entry.kind() == bray_runtime_interface::NativeEntryKind::RuntimeIdentity
                    })
                })
                .expect("identity lookup has a non-attaching containment boundary");

            assert!(mapping.signature().has_panic_report_context());

            let ir = generated_artifacts_of_kind(&backend, &plan, BackendArtifactKind::BackendIr)
                .iter()
                .map(|artifact| String::from_utf8_lossy(artifact))
                .collect::<String>();

            assert!(
                !ir.contains(
                    RuntimeAbiRole::ForeignCallbackExecution
                        .native_symbol()
                        .expect("callback role has a symbol")
                )
            );

            if body != "return 73;" {
                assert!(
                    ir.contains("ret i64 0"),
                    "abnormal identity lookup must return zero: {ir}"
                );
            }
        }
    }
}

#[test]
#[ignore = "tier:exhaustive"]
fn bootstrap_status_entries_contain_body_failures_without_attaching() {
    for target in bray_target::NativeTarget::ALL {
        for body in [
            "return 73;",
            "panic(\"registration failed\");",
            "let outcome: RunResult<unit> = Cancelled; try outcome; return 0;",
        ] {
            let source = format!(
                r#"
            trusted module app;
            @abi(c)
            trusted internal func register(pos callback: DataPointer<u8>) -> u32
            {{ _ = callback; {body} }}
        "#
            );

            let role = RuntimeAbiRole::ThreadAttachmentCleanup;

            let binding =
                bray_runtime_interface::RuntimeRoleSourceBinding::try_new(role, "app.register")
                    .expect("fixture runtime role source binding must be valid");

            let (backend, plan) = runtime_native_plan_with_source_roles(
                &[&source],
                ProductKind::Library,
                SelectedTarget::for_native(target),
                [binding],
            );

            let symbol = role
                .native_symbol()
                .expect("fixture runtime role must have a native symbol");

            let mapping = plan
                .mappings()
                .iter()
                .flat_map(bray_codegen::CodegenMappings::symbols)
                .find(|mapping| {
                    mapping
                        .native_entry()
                        .is_some_and(|entry| entry.name().as_str() == symbol)
                })
                .expect("bootstrap status operation has a native containment boundary");

            assert_eq!(
                mapping
                    .native_entry()
                    .expect("fixture `native_entry` call must succeed")
                    .kind(),
                bray_runtime_interface::NativeEntryKind::RuntimeStatus
            );

            assert!(mapping.signature().has_panic_report_context());

            let artifacts =
                generated_artifacts_of_kind(&backend, &plan, BackendArtifactKind::BackendIr);

            let ir = artifacts
                .iter()
                .map(|artifact| String::from_utf8_lossy(artifact))
                .collect::<String>();

            assert!(
                ir.lines()
                    .any(|line| line.starts_with("define ") && line.contains(symbol))
            );

            assert!(
                !ir.contains(
                    RuntimeAbiRole::ForeignCallbackExecution
                        .native_symbol()
                        .expect("fixture runtime role must have a native symbol")
                )
            );

            assert!(
                generated_artifacts(&backend, &plan)
                    .iter()
                    .all(|artifact| !artifact.is_empty())
            );
        }
    }
}

#[test]
#[cfg(all(windows, target_arch = "x86_64"))]
fn bootstrap_status_cancellation_returns_native_failure_without_reporting_a_panic() {
    let source = r#"
        trusted module app;
        @abi(c)
        trusted internal func register(pos callback: DataPointer<u8>) -> u32 {
            _ = callback;
            let outcome: RunResult<unit> = Cancelled;
            try outcome;
            return 0;
        }
    "#;

    let role = RuntimeAbiRole::ThreadAttachmentCleanup;

    let binding = bray_runtime_interface::RuntimeRoleSourceBinding::try_new(role, "app.register")
        .expect("fixture runtime role source binding must be valid");

    let (backend, plan) = runtime_native_plan_with_source_roles(
        &[source],
        ProductKind::Library,
        SelectedTarget::for_native(bray_target::NativeTarget::X86_64WindowsMsvc),
        [binding],
    );

    let caller = format!(
        r#"
        static unsigned reports;

        unsigned {report}(void* value)
        {{
            (void)value;
            ++reports;

            return 0;
        }}

        extern unsigned {entry}(void* callback);

        int main(void)
        {{
            unsigned status = {entry}(0);

            return status == {failure} && reports == 0 ? 0 : 1;
        }}
        "#,
        report = RuntimeAbiRole::PanicReporting
            .native_symbol()
            .expect("fixture runtime role must have a native symbol"),
        entry = role
            .native_symbol()
            .expect("fixture runtime role must have a native symbol"),
        failure = bray_runtime_abi::NativeRuntimeStatus::RUNTIME_FAILURE.code(),
    );

    super::support::linker::run_native_caller(&backend, &plan, &caller);
}

#[test]
#[ignore = "tier:native"]
fn runtime_static_with_inactive_represented_children_emits_its_accessor() {
    let source = r#"trusted module app;

using core.memory;

struct Resource
{
    destruct() {}
}

struct State
{
    items: Resource?;
}

internal static STATE: Uninit<State> = core.memory.uninit_from<State>({ items = none });

@abi(c)
trusted internal func initialize() -> u32
{
    let pointer = core.memory.uninit_pointer<State>(&STATE);

    if core.memory.is_null<State>(pointer)
    {
        return 1;
    }

    return 0;
}
"#;

    let role = RuntimeAbiRole::RuntimeInitialization;

    let binding = bray_runtime_interface::RuntimeRoleSourceBinding::try_new(role, "app.initialize")
        .expect("runtime source binding must validate");

    let (backend, plan) = runtime_native_plan_with_source_roles(
        &[source],
        ProductKind::Library,
        SelectedTarget::baseline(),
        [binding],
    );

    let accessor = plan
        .mappings()
        .iter()
        .flat_map(bray_codegen::CodegenMappings::static_storages)
        .find(|mapping| mapping.defines_storage())
        .expect("semantic static has a definition")
        .accessor_name();

    let definitions = generated_artifacts(&backend, &plan)
        .iter()
        .flat_map(|bytes| {
            bray_native_artifact::scan_object_unit_summary(bytes)
                .expect("generated object must scan")
                .defined_symbols()
                .cloned()
                .collect::<Vec<_>>()
        })
        .collect::<Vec<_>>();

    assert!(
        definitions
            .iter()
            .any(|symbol| symbol.name() == Some(accessor.as_str()))
    );
}

#[test]
#[ignore = "tier:native"]
fn runtime_source_bindings_retain_referenced_static_atomic_storage() {
    let source = r#"trusted module app;

using core.atomic;
internal static STATE: core.atomic.Atomic<u32> = core.atomic.initialize<u32>(0);
func observed() -> u32
{
    return core.atomic.fetch_add<u32, 3>(&STATE, 1);
}
@abi(c)
trusted internal func initialize() -> u32
{
    if observed() == 0
    {
        _ = observed();
    }
    return observed();
}
"#;

    let role = RuntimeAbiRole::RuntimeInitialization;

    let binding = bray_runtime_interface::RuntimeRoleSourceBinding::try_new(role, "app.initialize")
        .unwrap_or_else(|| panic!("runtime source binding must validate"));

    let (backend, plan) = runtime_native_plan_with_source_roles(
        &[source],
        ProductKind::Library,
        SelectedTarget::baseline(),
        [binding],
    );

    let symbol = role
        .native_symbol()
        .unwrap_or_else(|| panic!("runtime role must have a native symbol"));

    assert!(
        plan.preservation_roots()
            .any(|root| root.as_str() == symbol)
    );

    assert!(plan.mappings().iter().any(|mappings| {
        mappings
            .static_storages()
            .iter()
            .any(bray_codegen::CodegenStaticStorageMapping::defines_storage)
    }));

    assert!(
        generated_artifacts(&backend, &plan)
            .iter()
            .all(|artifact| !artifact.is_empty())
    );

    let definitions = generated_artifacts(&backend, &plan)
        .iter()
        .flat_map(|bytes| {
            bray_native_artifact::scan_object_unit_summary(bytes)
                .expect("generated object must scan")
                .defined_symbols()
                .cloned()
                .collect::<Vec<_>>()
        })
        .collect::<Vec<_>>();

    for mapping in plan
        .mappings()
        .iter()
        .flat_map(bray_codegen::CodegenMappings::static_storages)
        .filter(|mapping| mapping.defines_storage())
    {
        assert!(
            definitions
                .iter()
                .any(|symbol| symbol.name() == Some(mapping.accessor_name().as_str())),
            "a preceding reference declaration must not suppress its accessor definition"
        );
    }
}

#[test]
#[ignore = "tier:native"]
fn native_atomic_word_calls_survive_generic_specialization() {
    let source = r#"
        module app;

        using core.atomic;
        func generic<T>(pos word: &core.atomic.Atomic<T>, pos expected: T)
            requires(blocking_execution())
        {
            core.atomic.wait<T, 1>(word, expected);
            core.atomic.notify_one<T>(word);
            core.atomic.notify_all<T>(word);
        }
        public func direct(pos word: &core.atomic.Atomic<u32>, pos expected: u32)
            requires(blocking_execution())
        {
            core.atomic.wait<u32, 1>(word, expected);
            core.atomic.notify_one<u32>(word);
            core.atomic.notify_all<u32>(word);
        }
        public func specialized(pos word: &core.atomic.Atomic<u32>, pos expected: u32)
            requires(blocking_execution())
        {
            generic<u32>(word, expected);
        }
    "#;

    let (backend, plan) = runtime_native_plan_for_product(source, ProductKind::Library);

    let artifacts = generated_artifacts_of_kind(&backend, &plan, BackendArtifactKind::BackendIr);

    let ir = artifacts
        .iter()
        .map(|artifact| String::from_utf8_lossy(artifact))
        .collect::<String>();

    for role in [
        RuntimeAbiRole::AtomicWordWait,
        RuntimeAbiRole::AtomicWordNotifyOne,
        RuntimeAbiRole::AtomicWordNotifyAll,
    ] {
        let symbol = role
            .native_symbol()
            .expect("fixture runtime role must have a native symbol");

        let calls = ir
            .lines()
            .filter(|line| line.contains("call ") && line.contains(symbol))
            .count();

        assert_eq!(calls, 2, "direct and generic calls must use {symbol}: {ir}");
    }

    assert!(
        ir.contains("load atomic i32") && ir.contains("acquire"),
        "{ir}"
    );
}

#[test]
#[ignore = "tier:exhaustive"]
fn native_atomic_word_production_source_bindings_export() {
    use crate::test_support::source_input;
    use crate::{Compilation, CompilationOptions, CompilationRequest};
    use bray_codegen::{CodeGenerator, CodeGeneratorRegistry, CodegenConfiguration};
    use bray_symbols::{NativeLinkKind, NativeLinkRequirement, PackageIdentity, ProductIdentity};

    let native_apis = [
        include_str!(
            "../../../../../../../../standard-library/std/src/os/generated/x86_64_unknown_linux_gnu.bray"
        ),
        include_str!(
            "../../../../../../../../standard-library/std/src/os/generated/aarch64_unknown_linux_gnu.bray"
        ),
        include_str!(
            "../../../../../../../../standard-library/std/src/os/generated/x86_64_pc_windows_msvc.bray"
        ),
        include_str!(
            "../../../../../../../../standard-library/std/src/os/generated/aarch64_pc_windows_msvc.bray"
        ),
        include_str!(
            "../../../../../../../../standard-library/std/src/os/generated/x86_64_apple_darwin.bray"
        ),
        include_str!(
            "../../../../../../../../standard-library/std/src/os/generated/aarch64_apple_darwin.bray"
        ),
    ];

    // Retain real SDK declarations. Loader convenience bodies need a different library closure.
    let native_apis = native_apis.map(|source| {
        source
            .split_once("// Dynamic code symbol")
            .expect("generated SDK separates its loader helpers")
            .0
    });

    let sources = [
        include_str!("../../../../../../../../standard-library/std/src/std.bray"),
        include_str!("../../../../../../../../standard-library/std/src/numeric/policy.bray"),
        include_str!("../../../../../../../../standard-library/std/src/numeric/limits.bray"),
        include_str!("../../../../../../../../standard-library/std/src/os.bray"),
        include_str!("../../../../../../../../standard-library/std/src/os/windows.bray"),
        include_str!("../../../../../../../../runtime/bootstrap/src/atomic.bray"),
        include_str!("../../../../../../../../runtime/bootstrap/src/atomic/linux.bray"),
        include_str!("../../../../../../../../runtime/bootstrap/src/atomic/darwin.bray"),
        include_str!("../../../../../../../../runtime/bootstrap/src/atomic/windows.bray"),
    ];

    let roles = [
        RuntimeAbiRole::AtomicWordWait,
        RuntimeAbiRole::AtomicWordNotifyOne,
        RuntimeAbiRole::AtomicWordNotifyAll,
    ];

    for target in bray_target::NativeTarget::ALL {
        let backend = Arc::new(
            bray_codegen_llvm::LlvmCodeGenerator::try_new()
                .expect("fixture llvm code generator must be valid"),
        );

        let registry =
            CodeGeneratorRegistry::try_new([Arc::clone(&backend) as Arc<dyn CodeGenerator>])
                .expect("fixture code generator registry must be valid");

        let codegen = CodegenConfiguration::try_new(registry, backend.identity().clone())
            .expect("fixture codegen configuration must be valid");

        let request = CompilationRequest::with_options(
            PackageIdentity::try_new("std").expect("fixture package identity must be valid"),
            sources
                .iter()
                .chain(&native_apis)
                .enumerate()
                .map(|(index, source)| {
                    source_input(
                        source,
                        u32::try_from(index)
                            .expect("fixture value must fit the requested representation"),
                    )
                })
                .collect(),
            CompilationOptions::new(
                WorkerBudget::serial(),
                ProductKind::Library,
                SelectedTarget::for_native(target),
            )
            .with_native_link_inputs(
                [
                    ("c", NativeLinkKind::System),
                    ("pthread", NativeLinkKind::System),
                    ("dl", NativeLinkKind::Dynamic),
                    ("CoreFoundation", NativeLinkKind::Framework),
                    ("Kernel32", NativeLinkKind::System),
                    ("Bcrypt", NativeLinkKind::System),
                    ("Mincore", NativeLinkKind::System),
                    ("Shell32", NativeLinkKind::System),
                    ("ucrt", NativeLinkKind::System),
                ]
                .map(|(name, kind)| {
                    NativeLinkRequirement::new(
                        bray_base::NonEmptySharedStr::try_new(name)
                            .expect("fixture non empty shared str must be valid"),
                        kind,
                    )
                }),
            ),
        )
        .with_standard_library_source_authority()
        .with_runtime_roles(roles.into_iter().map(|role| {
            role.source_binding()
                .expect("fixture `source_binding` call must succeed")
        }));

        let compilation = Compilation::load_with_codegen(request, codegen)
            .expect("fixture compilation must load for code generation");

        let product = ProductIdentity::try_new(
            PackageIdentity::try_new("std").expect("fixture package identity must be valid"),
            "atomic",
        )
        .expect("fixture product identity must be valid");

        let plan = compilation
            .native_product_plan(
                product,
                crate::BuildConfiguration::Development,
                None,
                [],
                None,
            )
            .unwrap_or_else(|error| {
                panic!("actual native atomic source must export for {target:?}: {error:?}")
            });

        for role in roles {
            assert!(
                plan.mappings()
                    .iter()
                    .flat_map(bray_codegen::CodegenMappings::symbols)
                    .any(|mapping| mapping.name().as_str()
                        == role
                            .native_symbol()
                            .expect("fixture runtime role must have a native symbol")
                        && mapping.linkage() == CodegenLinkage::Export),
                "{target:?}: {role:?}"
            );
        }

        assert!(
            generated_artifacts(&backend, &plan)
                .iter()
                .all(|artifact| !artifact.is_empty()),
            "{target:?}"
        );
    }
}

#[test]
#[cfg(all(windows, target_arch = "x86_64"))]
fn foreign_callbacks_resolve_abnormal_outcomes_before_boundary_release() {
    let source = r#"
        trusted module app;
        @link(name = "native")
        @symbol(name = "record_cleanup")
        @abi(c)
        extern trusted func record_cleanup() executes(total) uses(foreign_call);
        struct Local {
            tag: u32;
            trusted destruct() executes(total) uses(foreign_call) {
                record_cleanup();
            }
        }
        @copy
        @layout(c)
        struct Aggregate
        {
            mut first: u64;
            second: u64;
            third: u64;
        }
        func carry<T>(pos value: T) -> T
        {
            return value;
        }
        @symbol(name = "snapshots")
        @abi(c)
        func snapshots(pos flag: u32) -> Aggregate
        {
            let mut original: Aggregate = { first = 17, second = 29, third = 41 };
            let saved = original;
            const EXPECTED: Aggregate = { first = 17, second = 29, third = 41 };

            if !(saved matches EXPECTED)
            {
                return { first = 0, second = 0, third = 0 };
            }

            original.first = 101;

            let mut left = if flag != 0
            {
                yield saved;
            }
            else
            {
                yield original;
            };
            let mut right = original;
            let mut iteration: usize = 0;

            while iteration < 3
            {
                let previous = left;

                left = right;
                right = previous;
                iteration += 1;
            }

            let (_, padded) = (7, carry<Aggregate>(right));
            let array: [Aggregate; 2] = [padded, left];
            let nullable: Aggregate? = array[0];

            if let ?result = nullable
            {
                return result;
            }

            return original;
        }
        @layout(c)
        struct Packed
        {
            first: u32;
            second: u32;
        }
        @link(name = "native")
        @symbol(name = "native_packed")
        @abi(c)
        extern trusted func native_packed(pos value: Packed) -> Packed uses(foreign_call);
        @abi(c)
        func packed(pos value: Packed) -> Packed
        {
            return { first = value.second, second = value.first };
        }
        callable PackedCallback = @abi(c) func(pos value: Packed) -> Packed;
        @symbol(name = "packed_round_trip")
        @abi(c)
        trusted func packed_round_trip(pos value: Packed) -> Packed
            uses(foreign_call)
        {
            let callback: PackedCallback = packed;
            let result = callback(value);

            return native_packed(result);
        }
        @symbol(name = "scalar")
        @abi(c)
        func scalar(pos mode: u32) -> u32 {
            if mode == 1 {
                let outcome: RunResult<unit> = Cancelled;
                try outcome;
            }
            if mode == 2 { panic("scalar"); }
            return 73;
        }
        @symbol(name = "aggregate")
        @abi(c)
        func aggregate(pos mode: u32) -> Aggregate {
            if mode == 1 {
                let outcome: RunResult<unit> = Cancelled;
                try outcome;
            }
            if mode == 2 { panic("aggregate"); }
            return { first = 17, second = 29, third = 41 };
        }
        @abi(c)
        func plain(pos mode: u32) -> u32 { return scalar(mode); }
        callable Callback = @abi(c) func(pos mode: u32) -> u32;
        @symbol(name = "through_pointer")
        @abi(c)
        trusted func through_pointer(pos mode: u32) -> u32 uses(foreign_call) {
            let callback: Callback = plain;
            return callback(mode);
        }
        @symbol(name = "through_lambda")
        @abi(c)
        func through_lambda(pos mode: u32) -> u32 {
            let callback = @abi(c) lambda(pos value: u32) -> u32 { return scalar(value); };
            return callback(mode);
        }
        @symbol(name = "nested")
        @abi(c)
        func nested(pos mode: u32) -> u32 {
            let local: Local = { tag = 1 };
            return plain(mode);
        }
    "#;

    let caller = format!(
        r#"
        #include <stdint.h>
        #include <stdlib.h>

        typedef struct
        {{
            _Alignas({report_align}) unsigned char source[{source_size}];
            uint32_t cause;
            uint32_t primary_present;
            uint32_t worker_stage;
            uint32_t worker_category;
            int64_t worker_native_code;
            uintptr_t message;
            uintptr_t message_length;
            void* copy_message;
            void* release_message;
            uintptr_t provider_context;
            const void* provider_callbacks;
            uintptr_t head;
            uintptr_t tail;
            uintptr_t count;
            uintptr_t reserved;
            void* consume;
        }} Report;

        typedef struct
        {{
            uint32_t state;
            uintptr_t payload;
            Report report;
        }} Outcome;

        typedef struct
        {{
            uint64_t first, second, third;
        }} Aggregate;

        typedef struct
        {{
            uint32_t first, second;
        }} Packed;

        Packed native_packed(Packed value)
        {{
            return (Packed){{ value.first ^ 1, value.second ^ 2 }};
        }}

        extern Packed packed_round_trip(Packed value);

        static unsigned cleanups;

        void record_cleanup(void)
        {{
            ++cleanups;
        }}

        static unsigned shield_depth;

        void {shield_enter}(void)
        {{
            ++shield_depth;
        }}

        void {shield_leave}(void)
        {{
            if (!shield_depth)
                _Exit(10);

            --shield_depth;
        }}

        void {propagate_panic}(Report* report)
        {{
            (void)report;
            _Exit(11);
        }}

        void {suppress}(Report* first, Report* second)
        {{
            (void)first;
            (void)second;
            _Exit(13);
        }}

        static unsigned reports;
        static unsigned cancelled;
        static unsigned terminal_status;
        static unsigned reject_entry;

        // The C final image supplies the descriptor consumed by this stubbed control.
        const unsigned char bray_linked_product_host = 0;

        typedef struct
        {{
            uint32_t status, state;
            uintptr_t entries, external, threads, initialized, cleaned, incidents;
            unsigned char identity[32];
        }} Observation;

        unsigned {control}(uintptr_t descriptor, unsigned operation, Observation* result)
        {{
            (void)descriptor;
            *result = (Observation){{0}};

            if (operation == {acquire} && reject_entry)
                result->status = {closed};

            return 0;
        }}

        unsigned {consumer}(Report* value, unsigned reporting)
        {{
            (void)value;
            (void)reporting;

            return 0;
        }}

        unsigned {boundary}(
            void (*callback)(uintptr_t, Outcome*, void*), uintptr_t context, Outcome* outcome)
        {{
            callback(context, outcome, NULL);

            if (outcome->state == {cancelled})
                ++cancelled;

            if (terminal_status == {represented})
                ++reports;

            return terminal_status;
        }}

        Report {construction}(uint32_t cause,
            uint32_t present,
            uint32_t identity,
            uint32_t start,
            uint32_t end,
            uint64_t version,
            uint64_t n0,
            uint64_t n1,
            uint64_t n2,
            uint64_t n3,
            const void* message,
            uintptr_t length, uintptr_t provider)
        {{
            Report report = {{0}};
            report.primary_present = 1;

            return report;
        }}

        unsigned {report}(Report* value)
        {{
            (void)value;
            ++reports;

            return 0;
        }}

        extern uint32_t scalar(uint32_t mode);
        extern uint32_t nested(uint32_t mode);
        extern uint32_t through_pointer(uint32_t mode);
        extern uint32_t through_lambda(uint32_t mode);
        extern Aggregate aggregate(uint32_t mode);
        extern Aggregate snapshots(uint32_t flag);

        int main(void)
        {{
            Aggregate preserved = snapshots(1);
            Aggregate replaced = snapshots(0);

            if (preserved.first != 17 || replaced.first != 101 ||
                preserved.second != 29 || replaced.second != 29 ||
                preserved.third != 41 || replaced.third != 41)
                return 41;

            Packed packed = packed_round_trip((Packed){{ 0x12345678, 0x9abcdef0 }});

            if (packed.first != 0x9abcdef1 || packed.second != 0x1234567a)
                return 40;

            if (scalar(0) != 73 || scalar(1) != 0 || scalar(2) != 0)
                return 1;

            Aggregate normal = aggregate(0), failure = aggregate(1), panic = aggregate(2);

            if (normal.first != 17 || normal.second != 29 || normal.third != 41)
                return 2;

            if (failure.first || failure.second || failure.third)
                return 3;

            if (panic.first || panic.second || panic.third)
                return 4;

            if (nested(0) != 73 || nested(1) != 0 || nested(2) != 0)
                return 6;

            if (through_pointer(0) != 73 || through_pointer(1) != 0 || through_pointer(2) != 0)
                return 7;

            if (through_lambda(0) != 73 || through_lambda(1) != 0 || through_lambda(2) != 0)
                return 8;

            if (reports != 5)
                return 31;

            if (cleanups != 3)
                return 32;

            if (shield_depth != 0)
                return 33;

            // The callback resolves its body outcome before releasing the entry.
            if (cancelled != 0)
                return 34;

            terminal_status = {represented};

            if (scalar(0) != 73 || reports != 6)
                return 14;

            terminal_status = {unrepresented};

            if (scalar(0) != 73 || reports != 7)
                return 15;

            terminal_status = {represented};
            normal = aggregate(0);

            if (normal.first != 17 || normal.second != 29 || normal.third != 41 || reports != 8)
                return 16;

            reject_entry = 1;

            if (nested(0) != 0 || cleanups != 3)
                return 17;

            failure = aggregate(0);

            if (failure.first || failure.second || failure.third || reports != 8)
                return 18;

            return 0;
        }}

    "#,
        shield_enter = RuntimeAbiRole::CleanupShieldEnter
            .native_symbol()
            .expect("fixture runtime role must have a native symbol"),
        shield_leave = RuntimeAbiRole::CleanupShieldLeave
            .native_symbol()
            .expect("fixture runtime role must have a native symbol"),
        propagate_panic = RuntimeAbiRole::PanicPropagation
            .native_symbol()
            .expect("fixture runtime role must have a native symbol"),
        construction = RuntimeAbiRole::PanicReportConstruction
            .native_symbol()
            .expect("fixture runtime role must have a native symbol"),
        suppress = RuntimeAbiRole::PanicReportSuppression
            .native_symbol()
            .expect("fixture runtime role must have a native symbol"),
        acquire = bray_runtime_abi::NativeProductHostOperation::ACQUIRE_ENTRY.code(),
        closed = bray_runtime_abi::NativeProductHostStatus::CLOSED.code(),
        represented = bray_runtime_abi::NativeRuntimeStatus::PANICKED.code(),
        unrepresented = bray_runtime_abi::NativeRuntimeStatus::RUNTIME_FAILURE.code(),
        report_align = std::mem::align_of::<bray_runtime_abi::NativePanicReport>(),
        source_size = std::mem::size_of::<bray_runtime_abi::NativeSourceAnchor>(),
        boundary = RuntimeAbiRole::ForeignCallbackExecution
            .native_symbol()
            .expect("fixture runtime role must have a native symbol"),
        cancelled = bray_runtime_abi::NativeRunState::CANCELLED.code(),
        control = RuntimeAbiRole::ProductHostControl
            .native_symbol()
            .expect("fixture runtime role must have a native symbol"),
        consumer = RuntimeAbiRole::ReportConsumer
            .native_symbol()
            .expect("fixture runtime role must have a native symbol"),
        report = RuntimeAbiRole::PanicReporting
            .native_symbol()
            .expect("fixture runtime role must have a native symbol"),
    );

    use super::support::dependencies::{
        GenericDependencyFixture, dependency_from_fixture_for_target,
    };

    use bray_codegen::{CodeGenerator, CodeGeneratorRegistry, CodegenConfiguration};

    let backend = std::sync::Arc::new(
        bray_codegen_llvm::LlvmCodeGenerator::try_new()
            .expect("fixture llvm code generator must be valid"),
    );

    let registry = CodeGeneratorRegistry::try_new([
        std::sync::Arc::clone(&backend) as std::sync::Arc<dyn CodeGenerator>
    ])
    .expect("fixture code generator registry must be valid");

    let codegen = CodegenConfiguration::try_new(registry, backend.identity().clone())
        .expect("fixture codegen configuration must be valid");

    let target = SelectedTarget::for_native(bray_target::NativeTarget::X86_64WindowsMsvc);

    for imported in [false, true] {
        let mut dependencies = vec![crate::test_support::runtime_standard_library_dependency(
            &target,
        )];

        let source = if imported {
            dependencies.push(dependency_from_fixture_for_target(
                true,
                false,
                GenericDependencyFixture {
                    source: r#"
                    module templates;
                    @abi(c)
                    func leaf(pos mode: u32) -> u32 {
                        if mode == 1 {
                            let outcome: RunResult<unit> = Cancelled;
                            try outcome;
                        }
                        if mode == 2 { panic("imported"); }
                        return 73;
                    }
                    @abi(c)
                    public func forwarded(pos mode: u32) -> u32 { return leaf(mode); }
                "#,
                    runtime_frames: &[],
                    executable_templates: 2,
                    platform_service: None,
                },
                None,
                target.clone(),
            ));

            source
                .replace(
                    "trusted module app;",
                    "trusted module app; using example.dependency.templates.forwarded;",
                )
                .replace(
                    "return scalar(mode);",
                    "return example.dependency.templates.forwarded(mode);",
                )
        } else {
            source.to_owned()
        };

        let request = crate::CompilationRequest::with_options(
            crate::test_support::package_identity(),
            vec![crate::test_support::source_input(&source, 0)],
            crate::CompilationOptions::new(
                crate::WorkerBudget::serial(),
                ProductKind::Library,
                target.clone(),
            )
            .with_native_link_inputs([bray_symbols::NativeLinkRequirement::new(
                bray_base::NonEmptySharedStr::try_new("native")
                    .expect("fixture non empty shared str must be valid"),
                bray_symbols::NativeLinkKind::Static,
            )]),
        )
        .with_dependency_interfaces(dependencies);

        let compilation = crate::Compilation::load_with_codegen(request, codegen.clone())
            .expect("fixture compilation must load for code generation");

        assert!(
            compilation.check_diagnostics().is_empty(),
            "{:?}",
            compilation.check_diagnostics()
        );

        let archive = bray_testing::TemporaryFile::write("libbray_runtime.a", b"!<arch>\n");
        let runtime = super::support::runtime::runtime_artifact(&compilation, archive.path());

        let plan = compilation
            .native_product_plan(
                super::support::compilation::test_product_identity(),
                crate::BuildConfiguration::Development,
                Some(runtime),
                [],
                Some((
                    &super::support::linker::test_linker(),
                    super::support::linker::test_linked_product(ProductKind::Library),
                )),
            )
            .expect("fixture product must reach native planning");

        super::support::linker::run_native_caller(&backend, &plan, &caller);
    }
}

#[test]
#[cfg(all(windows, target_arch = "x86_64"))]
fn entry_cleanup_panic_preserves_completion_or_appends_after_the_body_panic() {
    let source = r#"
        trusted module app;
        trusted internal predicate native_entry();
        @abi(c)
        trusted internal func invoke(pos callback: DataPointer<u8>, pos context: usize,
            pos main: u32, pos outcome: DataPointer<u8>) -> u32
            requires(trusted native_entry()) {
            _ = callback;
            _ = context;
            _ = main;
            _ = outcome;
            panic("entry cleanup");
        }
    "#;

    let role = RuntimeAbiRole::EntryContinuation;

    let binding = bray_runtime_interface::RuntimeRoleSourceBinding::try_new(role, "app.invoke")
        .expect("fixture runtime role source binding must be valid");

    let (backend, plan) = runtime_native_plan_with_source_roles(
        &[source],
        ProductKind::Library,
        SelectedTarget::for_native(bray_target::NativeTarget::X86_64WindowsMsvc),
        [binding],
    );

    let caller = format!(
        r#"
        #include <stdint.h>
        #include <stdlib.h>

        typedef struct
        {{
            _Alignas({align}) unsigned char source[{source_size}];
            uint32_t cause;
            uint32_t primary_present;
            uint32_t worker_stage;
            uint32_t worker_category;
            int64_t worker_native_code;
            uintptr_t message;
            uintptr_t message_length;
            void* copy_message;
            void* release_message;
            uintptr_t provider_context;
            const void* provider_callbacks;
            uintptr_t head;
            uintptr_t tail;
            uintptr_t count;
            uintptr_t reserved;
            void* consume;
        }} Report;

        typedef struct
        {{
            uint32_t state;
            uintptr_t payload;
            Report report;
        }} Outcome;

        static unsigned reported, merged, shield_depth;

        // The C final image supplies the descriptor that library panic reports name.
        const unsigned char bray_linked_product_host = 0;

        void {shield_enter}(void)
        {{
            ++shield_depth;
        }}

        void {shield_leave}(void)
        {{
            if (!shield_depth)
                _Exit(8);

            --shield_depth;
        }}

        void {propagate_panic}(Report* report)
        {{
            (void)report;
            _Exit(9);
        }}

        Report {construct}(uint32_t cause,
            uint32_t present,
            uint32_t identity,
            uint32_t start,
            uint32_t end,
            uint64_t version,
            uint64_t n0,
            uint64_t n1,
            uint64_t n2,
            uint64_t n3,
            const void* text,
            uintptr_t length, uintptr_t provider)
        {{
            Report result = {{0}};
            result.source[0] = 22;
            result.primary_present = 1;

            return result;
        }}

        unsigned {report}(Report* value)
        {{
            if (value->source[0] != 22)
                _Exit(1);

            ++reported;

            return 0;
        }}

        void {suppress}(Report* first, Report* second)
        {{
            if (second->source[0] != 22)
                _Exit(2);

            // Suppressing into an empty primary moves the incident, as the runtime does.
            if (!first->primary_present && !first->count)
            {{
                *first = *second;
                *second = (Report){{0}};
                return;
            }}

            if (first->source[0] != 11)
                _Exit(10);

            Report result = first->primary_present ? *first : *second;
            result.count = first->count;
            *second = (Report){{0}};
            result.source[1] = 22;
            *first = result;
            ++merged;
        }}

        extern unsigned {entry}(void*, uintptr_t, unsigned, Outcome*);

        int main(void)
        {{
            Outcome completed = {{0, 73, {{0}}}};

            if ({entry}(0, 0, 0, &completed) != {represented})
                return 3;

            if (completed.state || completed.payload != 73 || reported != 1 || merged)
                return 4;

            Outcome panicked = {{{panicked}, 0, {{0}}}};
            panicked.report.source[0] = 11;
            panicked.report.primary_present = 1;

            if ({entry}(0, 0, 0, &panicked) != {represented})
                return 5;

            if (panicked.state != {panicked} || panicked.report.source[0] != 11 ||
                panicked.report.source[1] != 22)
                return 6;

            Outcome cancelled = {{{cancelled}, 0, {{0}}}};
            cancelled.report.source[0] = 11;
            cancelled.report.count = 1;

            if ({entry}(0, 0, 0, &cancelled) != {represented})
                return 11;

            if (cancelled.state != {panicked} || cancelled.report.source[0] != 22 ||
                cancelled.report.count != 1 || !cancelled.report.primary_present)
                return 12;

            return reported == 1 && merged == 2 && shield_depth == 0 ? 0 : 7;
        }}

    "#,
        shield_enter = RuntimeAbiRole::CleanupShieldEnter
            .native_symbol()
            .expect("fixture runtime role must have a native symbol"),
        shield_leave = RuntimeAbiRole::CleanupShieldLeave
            .native_symbol()
            .expect("fixture runtime role must have a native symbol"),
        propagate_panic = RuntimeAbiRole::PanicPropagation
            .native_symbol()
            .expect("fixture runtime role must have a native symbol"),
        align = std::mem::align_of::<bray_runtime_abi::NativePanicReport>(),
        source_size = std::mem::size_of::<bray_runtime_abi::NativeSourceAnchor>(),
        construct = RuntimeAbiRole::PanicReportConstruction
            .native_symbol()
            .expect("fixture runtime role must have a native symbol"),
        report = RuntimeAbiRole::PanicReporting
            .native_symbol()
            .expect("fixture runtime role must have a native symbol"),
        suppress = RuntimeAbiRole::PanicReportSuppression
            .native_symbol()
            .expect("fixture runtime role must have a native symbol"),
        entry = role
            .native_symbol()
            .expect("fixture runtime role must have a native symbol"),
        represented = bray_runtime_abi::NativeRuntimeStatus::PANICKED.code(),
        panicked = bray_runtime_abi::NativeRunState::PANICKED.code(),
        cancelled = bray_runtime_abi::NativeRunState::CANCELLED.code(),
    );

    super::support::linker::run_native_caller(&backend, &plan, &caller);
}

#[test]
#[ignore = "tier:native"]
fn task_observation_callbacks_retain_the_existing_execution_boundary() {
    let source = r#"
        trusted module app;

        trusted predicate invocation(context: usize);

        @copy
        @layout(c)
        struct State
        {
            affinity: u32;
            lanes: u32;
        }

        @abi(c)
        trusted internal func resume(pos output: DataPointer<u8>, pos context: usize)
            requires(trusted invocation(context = context)) {}

        @abi(c)
        trusted internal func cancel(pos output: DataPointer<u8>, pos context: usize)
            requires(trusted invocation(context = context)) {}

        @abi(c)
        trusted internal func broadcast(pos output: DataPointer<u8>, pos context: usize)
            requires(trusted invocation(context = context)) {}

        @abi(c)
        trusted internal func resolve(pos output: DataPointer<u8>, pos context: usize, pos disposition: u32)
            requires(trusted invocation(context = context)) {}

        @abi(c)
        trusted internal func move_completion(pos context: usize, pos destination: usize)
            requires(trusted invocation(context = context)) {}

        @abi(c)
        trusted internal func destroy(pos context: usize)
            requires(trusted invocation(context = context)) {}

        @abi(c)
        trusted internal func query(pos context: usize, pos state: u32, pos operation: u32, pos argument: usize) -> State
            requires(trusted invocation(context = context))
        {
            return { affinity = 0, lanes = 0 };
        }

        @abi(c)
        public func ordinary() {}
    "#;

    let roles = [
        (RuntimeAbiRole::TaskObservationResume, "app.resume"),
        (RuntimeAbiRole::TaskObservationCancel, "app.cancel"),
        (RuntimeAbiRole::TaskObservationBroadcast, "app.broadcast"),
        (RuntimeAbiRole::TaskObservationResolve, "app.resolve"),
        (RuntimeAbiRole::TaskObservationMove, "app.move_completion"),
        (RuntimeAbiRole::TaskObservationDestroy, "app.destroy"),
        (RuntimeAbiRole::TaskObservationQuery, "app.query"),
    ];

    for target in bray_target::NativeTarget::ALL {
        let bindings = roles.map(|(role, name)| {
            bray_runtime_interface::RuntimeRoleSourceBinding::try_new(role, name)
                .expect("observer callback source binding is valid")
        });

        let (backend, plan) = runtime_native_plan_with_source_roles(
            &[source],
            ProductKind::Library,
            SelectedTarget::for_native(target),
            bindings,
        );

        for (role, _) in roles {
            let symbol = role.native_symbol().expect("callback role has a native symbol");

            let mapping = plan.mappings().iter()
                .flat_map(bray_codegen::CodegenMappings::symbols)
                .find(|mapping| mapping.name().as_str() == symbol)
                .expect("callback binding retains its native body");

            assert!(mapping.native_entry().is_none(), "{target:?}: {role:?}");
            assert!(!mapping.signature().has_panic_report_context());
        }

        assert!(plan.mappings().iter()
            .flat_map(bray_codegen::CodegenMappings::symbols)
            .any(|mapping| mapping.native_entry().is_some_and(|entry| {
                entry.kind() == bray_runtime_interface::NativeEntryKind::ForeignCallback
            })));

        assert!(!generated_artifacts(&backend, &plan).is_empty());
    }
}
