use super::support::artifacts::{
    generated_artifacts, generated_artifacts_of_kind, generated_artifacts_of_kind_with_options,
};
use super::support::compilation::{
    codegen_compilation, development_native_plan, source_request_with_runtime, test_product_identity,
};
use super::support::linker::test_linker;
use super::support::runtime::{
    runtime_artifact, runtime_native_plan, runtime_native_plan_for_sources_target,
    runtime_native_plan_for_sources_target_with_platform_overrides,
};
use crate::{CompilationOptions, SelectedTarget, WorkerBudget};
use bray_base::NonEmptySharedStr;
use bray_codegen::{BackendArtifactKind, CodegenResultMapping, OptimizationLevel};
use bray_ir::MirHelperReference;
use bray_runtime_interface::{
    ExecutableEntryResult, ProtectedFrameOperation, RootExecution, RuntimeAbiRole, RuntimeRoleBinding,
    RuntimeRoleImplementation,
};
use bray_symbols::{NativeLinkKind, NativeLinkRequirement, ProductKind};
use bray_target::NativeTarget;
use bray_testing::TemporaryFile;

#[test]
#[ignore = "tier:native"]
fn asynchronous_executable_hosts_emit_complete_deterministic_native_units() {
    let (backend, plan) = runtime_native_plan(include_str!(
        "../../../../../../../../xtask/fixtures/native-execution/async-i32.bray"
    ));

    let host = plan
        .executable_host()
        .unwrap_or_else(|| panic!("async executable must own a host"));

    let RootExecution::Asynchronous { frame } = host.entries()[0].root() else {
        panic!("async executable host must retain a protected root frame");
    };

    assert_eq!(host.entries()[0].result(), ExecutableEntryResult::I32);

    // The selected runtime may bind a provider. This product must not require one.
    assert!(
        !host.requirements().roles().contains(&RuntimeAbiRole::ProductExecutionProvider),
        "{:?}",
        host.requirements().roles()
    );

    let frame_unit = plan
        .units()
        .iter()
        .find(|unit| {
            unit.instances()
                .iter()
                .any(|instance| instance.protected_frame_identity() == Some(frame))
        })
        .unwrap_or_else(|| panic!("concrete root frame unit must be retained"));

    let frame_mapping = plan
        .units()
        .iter()
        .zip(plan.mappings())
        .find_map(|(unit, mappings)| (unit.key() == frame_unit.key()).then_some(mappings))
        .unwrap_or_else(|| panic!("root frame mappings must be retained"));

    for operation in ProtectedFrameOperation::ALL {
        assert!(
            frame_mapping
                .symbol(&bray_codegen::CodegenSymbolKey::ProtectedFrame { frame, operation })
                .is_some()
        );
    }

    for role in [
        RuntimeAbiRole::RootExecution,
        RuntimeAbiRole::InactiveFrameBroadcast,
        RuntimeAbiRole::InactiveFrameResolution,
        RuntimeAbiRole::ActivationCallback,
        RuntimeAbiRole::ActivationActionReadiness,
        RuntimeAbiRole::RootCancellationRequest,
        RuntimeAbiRole::RootTerminalObservation,
        RuntimeAbiRole::RootCompletionResolution,
        RuntimeAbiRole::PanicReporting,
        RuntimeAbiRole::EntryFailureReporting,
        RuntimeAbiRole::StructuredShutdown,
        RuntimeAbiRole::ExecutionShutdown,
    ] {
        assert_eq!(
            host.role_binding(role).map(RuntimeRoleBinding::implementation),
            Some(RuntimeRoleImplementation::BrayRuntime)
        );
    }

    let first = generated_artifacts(&backend, &plan);
    let second = generated_artifacts(&backend, &plan);

    assert_eq!(first, second);
    assert_eq!(first.len(), plan.units().len());
    assert!(first.iter().all(|artifact| !artifact.is_empty()));
}

#[test]
#[ignore = "tier:native"]
fn independently_started_tasks_emit_native_units() {
    let source = concat!(
        "module async_tasks;\n",
        "\n",
        "async func complete()\n",
        "{\n",
        "    return unit;\n",
        "}\n",
        "\n",
        "async func main()\n",
        "{\n",
        "    let first: Task<unit> = complete().start();\n",
        "    let second: Task<unit> = complete().start();\n",
        "\n",
        "    try await first.join();\n",
        "    try await second.join();\n",
        "}\n",
    );

    let (backend, compilation) = codegen_compilation(source_request_with_runtime(
        &[source],
        CompilationOptions::new(WorkerBudget::serial(), ProductKind::Executable, SelectedTarget::baseline()),
    ));

    let archive = TemporaryFile::write("libbray_runtime.a", b"!<arch>\n");
    let runtime = runtime_artifact(&compilation, archive.path());

    let plan = compilation
        .native_product_plan(
            test_product_identity(),
            crate::BuildConfiguration::Development,
            Some(runtime),
            [],
            Some((&test_linker(), bray_linker::LinkedProductKind::Executable)),
        )
        .unwrap_or_else(|error| panic!("started tasks must realize: {error:?}"));

    assert!(generated_artifacts(&backend, &plan).iter().all(|artifact| !artifact.is_empty()));

    let options = plan.options().with_optimization(OptimizationLevel::None);

    let ir = generated_artifacts_of_kind_with_options(&backend, &plan, BackendArtifactKind::BackendIr, &options)
        .into_iter()
        .map(|bytes| String::from_utf8(bytes).expect("fixture text must be valid UTF-8"))
        .collect::<String>();

    assert!(
        ir.contains("frame.terminal.broadcast:"),
        "completed source frames skip retained-state broadcast"
    );

    let callbacks = ir
        .split("define ")
        .filter(|body| body.lines().next().is_some_and(|line| line.contains(".frame.cleanup(")))
        .collect::<Vec<_>>();

    assert!(
        !callbacks.is_empty(),
        "task observation must retain explicit-outcome cleanup callbacks"
    );

    for callback in callbacks {
        assert_eq!(
            callback
                .lines()
                .next()
                .expect("fixture iterator must provide its expected item")
                .matches("ptr ")
                .count(),
            2
        );

        let body = callback
            .split("\n}")
            .next()
            .expect("fixture iterator must provide its expected item");

        assert!(!body.contains("@bray_runtime_panic_propagation("));
        assert!(body.contains("@bray_runtime_cleanup_shield_enter("));
        assert!(body.contains("@bray_runtime_cleanup_shield_leave("));

        let invocation = body
            .lines()
            .find(|line| line.contains("call void @bray_lifecycle_"))
            .expect("fixture lookup must find its expected value");

        assert_eq!(invocation.matches("ptr ").count(), 3);
    }
}

#[test]
#[ignore = "tier:native"]
fn asynchronous_unit_and_result_error_roots_emit_native_hosts() {
    let cases = [
        (
            include_str!("../../../../../../../../xtask/fixtures/native-execution/async-unit.bray"),
            false,
        ),
        (
            include_str!("../../../../../../../../xtask/fixtures/native-execution/async-result-error.bray"),
            true,
        ),
    ];

    for (source, fallible) in cases {
        let (backend, plan) = runtime_native_plan(source);

        let host = plan
            .executable_host()
            .unwrap_or_else(|| panic!("async executable must own a host"));

        assert!(matches!(host.entries()[0].root(), RootExecution::Asynchronous { .. }));

        if fallible {
            let ExecutableEntryResult::Fallible { error, .. } = host.entries()[0].result() else {
                panic!("Result root must retain its concrete error type");
            };

            let helper_references = plan
                .mappings()
                .iter()
                .flat_map(bray_codegen::CodegenMappings::operations)
                .flat_map(bray_codegen::CodegenOperationMapping::helpers)
                .map(bray_codegen::CodegenHelperMapping::reference)
                .collect::<Vec<_>>();

            assert!(helper_references.contains(&&MirHelperReference::Cleanup {
                phase: bray_ir::MirCleanupPhase::LifecycleResolution,
                ty: error,
            }));

            let ir = generated_artifacts_of_kind(&backend, &plan, BackendArtifactKind::BackendIr)
                .into_iter()
                .flatten()
                .collect::<Vec<_>>();

            let ir = String::from_utf8(ir).unwrap_or_else(|error| panic!("LLVM IR must be UTF-8: {error}"));

            assert!(ir.contains("entry.failure"));
            assert!(ir.contains("bray_runtime_entry_failure_reporting"));
        } else {
            assert_eq!(host.entries()[0].result(), ExecutableEntryResult::Unit);
        }

        assert!(generated_artifacts(&backend, &plan).iter().all(|artifact| !artifact.is_empty()));
    }
}

#[test]
#[ignore = "tier:exhaustive"]
fn synchronous_panics_emit_a_runtime_owned_host_boundary() {
    for target in [
        SelectedTarget::baseline(),
        SelectedTarget::for_native(NativeTarget::X86_64WindowsMsvc),
    ] {
        let (backend, plan) = runtime_native_plan_for_sources_target(
            &[include_str!(
                "../../../../../../../../xtask/fixtures/native-execution/sync-panic.bray"
            )],
            ProductKind::Executable,
            target,
            &[],
        );

        let host = plan.executable_host().unwrap_or_else(|| panic!("executable must own a host"));

        assert_eq!(host.entries()[0].root(), RootExecution::Synchronous);

        for role in [
            RuntimeAbiRole::UnattachedRootExecution,
            RuntimeAbiRole::PanicReporting,
            RuntimeAbiRole::PanicPropagation,
            RuntimeAbiRole::ReportShutdown,
        ] {
            assert_eq!(
                host.role_binding(role).map(RuntimeRoleBinding::implementation),
                Some(RuntimeRoleImplementation::BrayRuntime)
            );
        }

        // Reporting a panic needs no host, so the program neither attaches its thread nor shuts a host down.
        assert!(!host.requirements().requires_role(RuntimeAbiRole::SynchronousRootExecution));

        assert_eq!(
            host.role_binding(RuntimeAbiRole::StructuredShutdown)
                .map(RuntimeRoleBinding::implementation),
            Some(RuntimeRoleImplementation::CompilerLowering)
        );

        assert!(generated_artifacts(&backend, &plan).iter().all(|artifact| !artifact.is_empty()));
    }
}

/// Checks that a failed call reaches the caller with its report where the callee left it.
fn assert_failures_stay_in_place(ir: &str) {
    for label in ["call.panicked", "call.cancelled"] {
        for route in super::support::artifacts::ir_blocks(ir, label) {
            assert_eq!(route.lines().count(), 2, "direct propagation must only branch: {route}");
        }
    }
}

#[test]
#[ignore = "tier:native"]
fn direct_checked_calls_forward_outcomes_without_copying_reports() {
    let source = r#"
            module app;

            func checked(pos value: i32) -> i32
            {
                assert(value != 0);

                return value;
            }

            func void_result(pos value: i32)
            {
                _ = checked(value);
            }

            func scalar_result(pos value: i32) -> i32
            {
                return checked(value);
            }

            func indirect_result(pos value: i32) -> [i32; 8]
            {
                _ = checked(value);

                return [value; 8];
            }
        "#;

    let (backend, compilation) = codegen_compilation(source_request_with_runtime(
        &[source],
        CompilationOptions::new(WorkerBudget::serial(), ProductKind::Library, SelectedTarget::baseline()),
    ));

    let plan = development_native_plan(&compilation)
        .unwrap_or_else(|error| panic!("direct checked calls must realize: {error:?}"));

    let artifacts = generated_artifacts_of_kind(&backend, &plan, BackendArtifactKind::BackendIr);

    let ir = artifacts
        .iter()
        .map(|artifact| std::str::from_utf8(artifact).expect("fixture text must be valid UTF-8"))
        .collect::<String>();

    assert!(
        ir.contains("call.outcome.state"),
        "checked calls must remain in the emitted IR: {ir}"
    );

    assert_failures_stay_in_place(&ir);

    let options = plan.options().with_optimization(OptimizationLevel::None);

    let artifacts = generated_artifacts_of_kind_with_options(&backend, &plan, BackendArtifactKind::BackendIr, &options);

    let ir = artifacts
        .iter()
        .map(|artifact| std::str::from_utf8(artifact).expect("fixture text must be valid UTF-8"))
        .collect::<String>();

    assert_failures_stay_in_place(&ir);

    assert!(
        !ir.lines().any(|line| line.trim() == "unreachable"),
        "bypassed propagation blocks must not be emitted: {ir}"
    );

    let mut shared_returns = 0;

    for function in ir.split("\ndefine ").skip(1) {
        let count = function
            .lines()
            .take_while(|line| *line != "}")
            .filter(|line| line.starts_with("outcome.propagated:"))
            .count();

        assert!(count <= 1, "propagation exits must share one epilogue: {function}");

        shared_returns += count;
    }

    assert!(
        shared_returns >= 3,
        "void, scalar and indirect callers must emit their shared epilogues: {ir}"
    );

    assert!(
        plan.mappings()
            .iter()
            .flat_map(|mappings| mappings.symbols())
            .any(|symbol| { matches!(symbol.signature().result(), CodegenResultMapping::Indirect { .. }) }),
        "the fixture must exercise an indirect result"
    );
}

#[test]
#[ignore = "tier:native"]
fn timed_synchronous_entries_repeat_inside_one_runtime_root() {
    let source = concat!(
        "trusted module app;\n",
        "@link(name = \"native\")\n",
        "@symbol(name = \"native_status\")\n",
        "@abi(c)\n",
        "extern trusted func native_status() -> i32 uses(foreign_call);\n",
        "trusted func main() -> i32 uses(foreign_call)\n",
        "{\n",
        "    let status: i32 = trusted native_status();\n",
        "    if status < 0 { panic(\"negative native status\"); }\n",
        "    return status;\n",
        "}\n",
    );

    let native_link = NativeLinkRequirement::new(
        NonEmptySharedStr::try_new("native").unwrap_or_else(|| panic!("native link name must be valid")),
        NativeLinkKind::Dynamic,
    );

    let (backend, plan) = runtime_native_plan_for_sources_target_with_platform_overrides(
        &[source],
        ProductKind::Executable,
        SelectedTarget::baseline(),
        &[native_link],
        [],
        [],
        crate::BuildConfiguration::TimedRelease {
            inner_iterations: std::num::NonZeroU64::new(3)
                .unwrap_or_else(|| panic!("timed test iteration count must be nonzero")),
        },
    );

    let backend_ir = generated_artifacts_of_kind(&backend, &plan, BackendArtifactKind::BackendIr)
        .into_iter()
        .map(|artifact| String::from_utf8_lossy(&artifact).into_owned())
        .collect::<String>();

    let callback = backend_ir
        .split("define private void @bray_host_synchronous_root_callback_0")
        .nth(1)
        .and_then(|tail| tail.split("\n}").next())
        .unwrap_or_else(|| panic!("timed executable must define its synchronous callback"));

    assert!(callback.contains(bray_runtime_abi::PERFORMANCE_INTERVAL_BEGIN_SYMBOL));
    assert!(callback.contains(bray_runtime_abi::PERFORMANCE_INTERVAL_END_SYMBOL));
    assert!(callback.contains("performance.iteration"));
    assert!(callback.contains("root.performance.succeeded"));
    assert!(callback.contains("root.performance.state.value"));

    let interval_end = callback
        .find(bray_runtime_abi::PERFORMANCE_INTERVAL_END_SYMBOL)
        .expect("timed callback ends its interval");

    let result_stores = callback
        .match_indices("store i32 ")
        .filter(|(offset, _)| {
            callback[*offset..]
                .lines()
                .next()
                .is_some_and(|line| line.contains("ptr %root.result.storage,"))
        })
        .map(|(offset, _)| offset)
        .collect::<Vec<_>>();

    assert!(!result_stores.is_empty(), "{callback}");

    assert!(result_stores.iter().all(|offset| *offset > interval_end), "{callback}");

    let root_execution_symbol = RuntimeAbiRole::UnattachedRootExecution
        .native_symbol()
        .unwrap_or_else(|| panic!("synchronous root execution must have a native symbol"));

    assert!(!callback.contains(root_execution_symbol));

    let root_executions = backend_ir
        .lines()
        .filter(|line| line.contains(" call ") && line.contains(root_execution_symbol))
        .count();

    assert_eq!(root_executions, 1);
}

#[test]
#[ignore = "tier:native"]
fn frame_constructors_claim_admitted_aligned_backing() {
    let (backend, plan) = runtime_native_plan(
        "module app; async func child() -> i32 { return 7; } async func main() -> i32 { return await child(); }",
    );

    let artifacts = generated_artifacts_of_kind(&backend, &plan, BackendArtifactKind::BackendIr);

    let ir = artifacts
        .iter()
        .map(|bytes| std::str::from_utf8(bytes).expect("fixture text must be valid UTF-8"))
        .collect::<Vec<_>>()
        .join("\n");

    assert!(ir.contains("bray_runtime_outgoing_activation"));
    assert!(ir.contains("frame.outgoing"));
    assert!(ir.contains("bray_runtime_activation_publication"));
    assert!(ir.contains("bray_runtime_cleanup_storage_release"));
    assert!(ir.contains("bray_runtime_outgoing_admission"));
    assert!(!ir.contains("@calloc("));
    assert!(!ir.contains("@free("));
}

#[test]
#[ignore = "tier:native"]
fn erased_async_factories_preserve_constructor_backing() {
    let (backend, plan) = runtime_native_plan(
        r#"
        module app;
        callable Worker = async func(pos value: i32) -> i32;
        async func first(pos value: i32) -> i32 { return value + 1; }
        async func second(pos value: i32) -> i32 { return value + 2; }
        async func invoke(pos worker: Worker, pos value: i32) -> i32 { return await worker(value); }
        async func main() -> i32 {
            let worker: Worker = if true { yield first; } else { yield second; };
            return await invoke(worker, 6);
        }
    "#,
    );

    let artifacts = generated_artifacts_of_kind(&backend, &plan, BackendArtifactKind::BackendIr);

    let ir = artifacts
        .iter()
        .map(|bytes| std::str::from_utf8(bytes).expect("fixture text must be valid UTF-8"))
        .collect::<Vec<_>>()
        .join("\n");

    assert!(ir.contains("frame.factory.member"));
    assert!(ir.contains("frame_factory"));
    assert!(ir.contains("bray_runtime_outgoing_admission"));

    assert!(!plan.mappings().iter().flat_map(|mapping| mapping.symbols()).any(|symbol| {
        matches!(symbol.key(), bray_codegen::CodegenSymbolKey::Runtime(runtime)
            if runtime.role() == RuntimeAbiRole::FrameCreation)
    }));
}

#[test]
#[ignore = "tier:native"]
fn frame_backing_and_adapter_preserve_concrete_specialization_identity() {
    let (backend, plan) = runtime_native_plan(
        r#"
        module app;
        async func identity<T>(pos value: T) -> T { return value; }
        async func main() -> i32 {
            let first = await identity<i32>(7);
            let second = await identity<u32>(8);
            return first;
        }
    "#,
    );

    let artifacts = generated_artifacts_of_kind(&backend, &plan, BackendArtifactKind::BackendIr);
    let mut specializations = std::collections::BTreeMap::new();

    for ((unit, mappings), artifact) in plan.units().iter().zip(plan.mappings()).zip(&artifacts) {
        let ir = std::str::from_utf8(artifact).expect("fixture text must be valid UTF-8");

        for instance in unit.instances() {
            let Some(identity) = instance.protected_frame_identity() else {
                continue;
            };

            specializations
                .entry(instance.key().template())
                .or_insert_with(Vec::new)
                .push(identity);

            let bytes = identity
                .digest()
                .iter()
                .map(|byte| {
                    if *byte == b'\\' {
                        "\\\\".to_owned()
                    } else if (b' '..=b'~').contains(byte) && *byte != b'"' {
                        char::from(*byte).to_string()
                    } else {
                        format!("\\{byte:02X}")
                    }
                })
                .collect::<String>();

            let encoded = format!("c\"{bytes}\"");

            let backing = mappings
                .symbol(&bray_codegen::CodegenSymbolKey::CleanupStorage(instance.key().clone()))
                .expect("fixture `symbol` call must succeed");

            let declaration = ir
                .lines()
                .find(|line| line.starts_with(&format!("@{} =", backing.name().as_str())))
                .expect("fixture lookup must find its expected value");

            assert!(
                declaration.contains(&encoded),
                "backing must identify its concrete specialization: {declaration}"
            );

            let descriptor = ir
                .lines()
                .find(|line| line.starts_with(&format!("@{}.activation =", backing.name().as_str())))
                .expect("fixture lookup must find its expected value");

            assert!(
                descriptor.contains(&encoded),
                "activation must preserve the admitted concrete identity: {descriptor}"
            );
        }
    }

    let siblings = specializations
        .values()
        .find(|identities| identities.len() == 2)
        .expect("fixture lookup must find its expected value");

    assert_ne!(
        siblings[0], siblings[1],
        "same-sized specializations need distinct authority identities"
    );
}

#[test]
#[ignore = "tier:native"]
fn failed_frame_resolution_selects_cancellation_before_source_entry() {
    let (backend, plan) = runtime_native_plan(
        r#"
        module app;
        struct Guard { destruct() {} }
        async func child(pos guard: Guard) -> i32 { return 7; }
        async func main() -> i32 { return await child(Guard {}); }
        "#,
    );

    let artifacts = generated_artifacts_of_kind(&backend, &plan, BackendArtifactKind::BackendIr);
    let mut checked = 0;

    for ((unit, mappings), artifact) in plan.units().iter().zip(plan.mappings()).zip(&artifacts) {
        let ir = std::str::from_utf8(artifact).expect("fixture text must be valid UTF-8");

        for instance in unit.instances() {
            let Some(frame) = instance.protected_frame_identity() else {
                continue;
            };

            let symbol = |operation| {
                mappings
                    .symbol(&bray_codegen::CodegenSymbolKey::ProtectedFrame { frame, operation })
                    .expect("fixture `symbol` call must succeed")
                    .name()
                    .as_str()
            };

            let resolution = format!("@{}(", symbol(ProtectedFrameOperation::LifecycleResolution));

            let body = ir
                .split("define ")
                .find(|body| body.lines().next().is_some_and(|line| line.contains(&resolution)))
                .expect("fixture lookup must find its expected value")
                .split("\n}")
                .next()
                .expect("fixture iterator must provide its expected item");

            let cancellation = format!("@{}(", symbol(ProtectedFrameOperation::CancellationEntry));

            if !body.contains(&cancellation) {
                // LLVM may inline the small cancellation adapter. Its flag must
                // still be established before resuming the checked state entry.
                let request = body.find("store i8 1,").expect("inlined cancellation requests delivery");

                let resume = body
                    .find(&format!("@{}(", symbol(ProtectedFrameOperation::Resume)))
                    .expect("inlined cancellation enters the checked continuation");

                assert!(request < resume, "{body}");
            }

            checked += 1;
        }
    }

    assert!(checked >= 2, "both parent and child failure entries must be checked");
}

#[test]
#[ignore = "tier:native"]
fn owned_completion_emits_a_resumable_disposal_entry() {
    let (backend, plan) = runtime_native_plan(
        r#"
        module app;

        struct Guard
        {
            destruct() {}
        }

        async func child() -> Guard
        {
            return Guard {};
        }

        async func main() -> i32
        {
            let value = await child();

            return 0;
        }
        "#,
    );

    let artifacts = generated_artifacts_of_kind(&backend, &plan, BackendArtifactKind::BackendIr);

    assert!(!artifacts.is_empty());

    let completions = plan
        .units()
        .iter()
        .flat_map(|unit| unit.instances())
        .filter_map(|instance| instance.mir().frame_descriptor())
        .filter(|frame| frame.completion_state().is_some())
        .count();

    assert_eq!(completions, 1, "only the owned child result requires disposal");
}
#[test]
#[ignore = "tier:native"]
fn generic_completed_results_retain_concrete_cleanup_lanes() {
    for (ty, value) in [("Guard", "Guard {}"), ("(Guard, i32)", "(Guard {}, 7)")] {
        let (_, plan) = runtime_native_plan(
            &r#"
        module app;

        struct Guard
            requires(main_thread_execution())
        {
            destruct()
                requires(main_thread_execution())
            {
            }
        }

        async func identity<T>(pos value: T) -> T
        {
            return value;
        }

        async func run() -> i32
            requires(main_thread_execution())
        {
            let value = await identity<RESULT>(VALUE);

            return 0;
        }

        async func main() -> i32
        {
            return try await run().start().join();
        }
        "#
            .replace("RESULT", ty)
            .replace("VALUE", value),
        );

        let completions = plan
            .units()
            .iter()
            .flat_map(|unit| unit.instances())
            .filter_map(|instance| instance.mir().frame_descriptor())
            .filter_map(|frame| {
                frame.completion_state().map(|completion| {
                    frame
                        .states()
                        .iter()
                        .find(|state| state.state() == completion)
                        .expect("fixture lookup must find its expected value")
                })
            })
            .collect::<Vec<_>>();

        assert_eq!(completions.len(), 1, "the concrete owned result must retain its disposal state");

        assert_eq!(
            completions[0].retention().lane_requirements(),
            [
                bray_runtime_interface::ExecutionLaneRequirement::MainThread,
                bray_runtime_interface::ExecutionLaneRequirement::SameThread
            ]
        );

        assert_eq!(
            completions[0].retention().operation_requirements()[1],
            [
                bray_runtime_interface::ExecutionLaneRequirement::MainThread,
                bray_runtime_interface::ExecutionLaneRequirement::SameThread
            ]
        );

        // Releasing the completed result runs no lifecycle operation, so it needs no lane beyond staying on its thread.
        assert_eq!(
            completions[0].retention().operation_requirements()[2],
            [bray_runtime_interface::ExecutionLaneRequirement::SameThread]
        );

        let frame = plan
            .units()
            .iter()
            .flat_map(|unit| unit.instances())
            .filter_map(|instance| instance.mir().frame_descriptor())
            .find(|frame| frame.completion_state().is_some())
            .expect("fixture lookup must find its expected value");

        assert_eq!(
            frame.states()[0].retention().operation_requirements()[1],
            [bray_runtime_interface::ExecutionLaneRequirement::MainThread],
            "abandoning the generic capture runs its concrete destructor before body entry"
        );
    }
}

#[test]
#[ignore = "tier:native"]
fn inactive_cancellation_does_not_require_unentered_body_lanes() {
    let (_, plan) = runtime_native_plan(
        r#"
        module app;

        async func child() -> i32
            requires(main_thread_execution())
        {
            return 7;
        }

        async func parent() -> i32
            requires(main_thread_execution())
        {
            return await child();
        }

        async func main() -> i32
        {
            return try await parent().start().join();
        }
        "#,
    );

    let states = plan
        .units()
        .iter()
        .flat_map(|unit| unit.instances())
        .filter_map(|instance| instance.mir().frame_descriptor())
        .map(|frame| &frame.states()[0])
        .collect::<Vec<_>>();

    // The root starts the main-thread work and declares no lane of its own.
    let main_thread = states
        .iter()
        .filter(|state| {
            state.retention().lane_requirements() == [bray_runtime_interface::ExecutionLaneRequirement::MainThread]
        })
        .count();

    assert_eq!(main_thread, 2, "the child and its awaiting parent run on the main-thread lane");

    for state in states {
        assert!(state.retention().operation_requirements()[1].is_empty());
        assert!(state.retention().operation_requirements()[2].is_empty());
    }
}

#[test]
#[ignore = "tier:native"]
fn a_pinned_computation_is_resumed_cancelled_and_cleaned_up_on_its_thread() {
    let (_, plan) = runtime_native_plan(
        r#"
            module app;

            async func pause() {}

            async func pinned()
                requires(same_thread_execution())
            {
                await pause();
            }

            async func main() -> i32
            {
                try await pinned().start().join();

                return 0;
            }
        "#,
    );

    let frames = plan
        .units()
        .iter()
        .flat_map(|unit| unit.instances())
        .filter_map(|instance| instance.mir().frame_descriptor())
        .filter(|frame| {
            frame.states()[0].retention().operation_requirements()[0]
                .contains(&bray_runtime_interface::ExecutionLaneRequirement::SameThread)
        })
        .collect::<Vec<_>>();

    let [pinned] = frames.as_slice() else {
        panic!("only the declaring computation stays on its thread: {frames:?}");
    };

    assert!(pinned.states().len() > 1, "the computation suspends");

    for state in pinned.states() {
        let [resume, cancellation, broadcast] = state
            .retention()
            .operation_requirements()
            .each_ref()
            .map(|lanes| lanes.contains(&bray_runtime_interface::ExecutionLaneRequirement::SameThread));

        // Before it starts, the computation keeps nothing that belongs to a thread.
        let started = state.state().raw() != 0;

        assert_eq!((resume, cancellation, broadcast), (true, started, started), "{state:?}");
    }
}

#[test]
#[ignore = "tier:native"]
fn a_computation_whose_inputs_cant_move_stays_on_its_thread() {
    let (_, plan) = runtime_native_plan(
        r#"
            module app;

            using core.memory;

            struct Raw { address: DataPointer<u8>; }

            async func pause() {}

            async func pinned(pos raw: Raw)
            {
                await pause();
                _ = raw;
            }

            async func unused(pos raw: Raw)
            {
                await pause();
            }

            async func free(pos count: u64)
            {
                await pause();
                _ = count;
            }

            async func main() -> i32
            {
                try await pinned({ address = core.memory.null<u8>() }).start().join();
                try await unused({ address = core.memory.null<u8>() }).start().join();
                try await free(3).start().join();

                return 0;
            }
        "#,
    );

    let frames = plan
        .units()
        .iter()
        .flat_map(|unit| unit.instances())
        .filter_map(|instance| instance.mir().frame_descriptor())
        .filter(|frame| {
            frame.states()[0].retention().operation_requirements()[0]
                .contains(&bray_runtime_interface::ExecutionLaneRequirement::SameThread)
        })
        .collect::<Vec<_>>();

    assert_eq!(
        frames.len(),
        2,
        "only the computations with an input that can't move stay on their thread, also when they don't use it"
    );

    for state in frames.iter().flat_map(|frame| frame.states()) {
        assert!(
            state.retention().operation_requirements()[0]
                .contains(&bray_runtime_interface::ExecutionLaneRequirement::SameThread),
            "{state:?}"
        );
    }
}

#[test]
#[ignore = "tier:native"]
fn started_task_lanes_reach_the_scheduler_without_binding_the_root() {
    let (_, plan) = runtime_native_plan(
        r#"
        module app;

        async func on_main()
            requires(main_thread_execution())
        {
        }

        async func main()
        {
            _ = await on_main().start().join();
        }
        "#,
    );

    let host = plan
        .executable_host()
        .unwrap_or_else(|| panic!("async executable must own a host"));

    // The root's cleanup can wait for the started task to end, and a task stays on its thread while cleanup waits.
    assert_eq!(
        host.lane_requirements(),
        [
            bray_runtime_interface::ExecutionLaneRequirement::MainThread,
            bray_runtime_interface::ExecutionLaneRequirement::SameThread,
        ]
    );

    let RootExecution::Asynchronous { frame } = host.entries()[0].root() else {
        panic!("async executable host must retain a protected root frame");
    };

    let root = plan
        .units()
        .iter()
        .flat_map(|unit| unit.instances())
        .find(|instance| instance.protected_frame_identity() == Some(frame))
        .and_then(|instance| instance.mir().frame_descriptor())
        .unwrap_or_else(|| panic!("the root frame must be reachable"));

    assert!(
        root.states()
            .iter()
            .flat_map(|state| state.retention().operation_requirements())
            .all(|lanes| !lanes.contains(&bray_runtime_interface::ExecutionLaneRequirement::MainThread)),
        "starting a main-thread task must not require a main-thread root lane"
    );
}

#[test]
#[ignore = "tier:native"]
fn task_observation_retains_concrete_cleanup_lanes_without_executing_them_at_construction() {
    let (backend, plan) = runtime_native_plan(
        r#"
        module app;

        struct Guard
            requires(main_thread_execution())
        {
            destruct()
                requires(main_thread_execution())
            {
            }
        }

        async func identity<T>(pos value: T) -> T
        {
            return value;
        }

        async func observe() -> i32
            requires(main_thread_execution())
        {
            let task = identity<Guard>(Guard {}).start();
            let result = await task.join();
            return 0;
        }

        async func main() -> i32
        {
            return try await observe().start().join();
        }
    "#,
    );

    let observations = plan
        .mappings()
        .iter()
        .flat_map(bray_codegen::CodegenMappings::operations)
        .filter(|operation| {
            operation.helpers().iter().any(|helper| {
                matches!(
                    helper.symbol(), Some(bray_codegen::CodegenSymbolKey::Runtime(reference))
                        if reference.role() == bray_runtime_interface::RuntimeAbiRole::TaskObservationCreation
                )
            })
        })
        .collect::<Vec<_>>();

    // Only observing the task that owns a Guard result retains its main-thread cleanup lane.
    let main_thread = observations
        .iter()
        .filter(|observation| {
            observation.helpers().iter().any(|helper| {
                helper
                    .execution_requirements()
                    .is_some_and(|lanes| lanes.contains(&bray_runtime_interface::ExecutionLaneRequirement::MainThread))
            })
        })
        .count();

    assert_eq!((observations.len(), main_thread), (2, 1));

    assert!(!generated_artifacts_of_kind(&backend, &plan, BackendArtifactKind::BackendIr).is_empty());
}

#[test]
#[ignore = "tier:native"]
fn task_observation_resolves_returned_futures_through_cleanup_frames() {
    let (backend, plan) = runtime_native_plan(
        r#"
            module app;

            async func inactive() {}

            async func child() -> Future<unit>
            {
                return inactive();
            }

            async func main()
            {
                let task = child().start();
                let result = await task.join();
            }
        "#,
    );

    assert!(
        plan.mappings()
            .iter()
            .flat_map(bray_codegen::CodegenMappings::operations)
            .flat_map(|operation| operation.helpers())
            .any(|helper| matches!(
                helper.reference(),
                MirHelperReference::LifecycleFrame {
                    role: bray_ir::MirGeneratedLifecycleRole::Cleanup(bray_ir::MirCleanupPhase::LifecycleResolution),
                    ..
                }
            ))
    );

    assert!(!generated_artifacts_of_kind(&backend, &plan, BackendArtifactKind::BackendIr).is_empty());
}

#[test]
#[ignore = "tier:native"]
fn task_admission_failure_retains_cleanup_after_a_suspension() {
    let (backend, plan) = runtime_native_plan(
        r#"
            module app;

            async func inactive() {}

            async func child() -> Future<unit>
            {
                return inactive();
            }

            struct Owner
            {
                pending: Future<RunResult<Future<unit>>>;
            }

            async func main()
                requires(same_thread_execution())
            {
                let task = child().start();

                await inactive();

                let owner = Owner { pending = task.join() };

                panic("");
            }
        "#,
    );

    assert!(!generated_artifacts_of_kind(&backend, &plan, BackendArtifactKind::BackendIr).is_empty());
}
