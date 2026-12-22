use bray_compiler_known::RepresentationRole;
use bray_ir::{
    MirBlockKind, MirCleanupPhase, MirHelperReference, MirOperationKind, MirProjectionKind, MirTerminatorKind,
};
use bray_symbols::TypeData;

use super::lifecycle_fixtures::{generated_lifecycle, reachable_cleanup_operations};
use super::targets::codegen_target;

use crate::test_support::compilation;

#[test]
fn string_release_collects_deallocation_failure_before_returning() {
    let compilation = compilation("module app; func main() {}");
    let target = codegen_target(&compilation);

    let string = compilation
        .compiler_known_type(RepresentationRole::String)
        .expect("string representation must resolve");

    let generated = generated_lifecycle(
        &compilation,
        &target,
        MirHelperReference::Destroy(string, bray_ir::MirDestructionDisposition::Dynamic),
        79,
    );

    assert_eq!(generated.validate(), Ok(()));

    let release = generated
        .blocks()
        .iter()
        .find(|block| {
            block.operations().last().is_some_and(|id| {
                matches!(
                    generated.operation(*id).map(|operation| operation.kind()),
                    Some(MirOperationKind::Text(operation))
                        if operation.kind() == bray_ir::MirTextOperationKind::Release
                )
            })
        })
        .expect("string destruction must release its backing");

    assert!(matches!(
        release.terminator().kind(),
        MirTerminatorKind::CheckCallOutcome { .. }
    ));

    assert!(generated.blocks().iter().all(|block| !matches!(
        block.terminator().kind(),
        MirTerminatorKind::PropagatePanic { .. } | MirTerminatorKind::PropagateCancellation { .. }
    )));
}

#[test]
fn inactive_frame_broadcast_and_destruction_keep_valid_outcome_checks() {
    let compilation = compilation("module app; func main() {}");
    let target = codegen_target(&compilation);

    let values = compilation
        .semantic_value_store()
        .expect("fixture compilation must provide its semantic value store");

    let unit = compilation
        .compiler_known_type(RepresentationRole::Unit)
        .expect("fixture compiler-known type must resolve");

    let future = compilation
        .available_compiler_known_symbols()
        .unary_representation_type(values, RepresentationRole::Future, unit)
        .expect("fixture unary representation must resolve")
        .expect("successful fixture query must contain its expected result");

    for reference in [
        MirHelperReference::Cleanup {
            phase: MirCleanupPhase::TaskCancellation,
            ty: future,
        },
        MirHelperReference::Destroy(future, bray_ir::MirDestructionDisposition::Abandoned),
    ] {
        let generated = generated_lifecycle(&compilation, &target, reference, 130);

        assert_eq!(
            generated.validate(),
            Ok(()),
            "inactive frame cleanup preserves its checked failure continuation"
        );
    }
}

#[test]
fn nullable_cancellation_branches_within_the_cleanup_phase() {
    let compilation = compilation("module app; func main() {}");
    let target = codegen_target(&compilation);

    let values = compilation.semantic_value_store().expect("semantic values must resolve");

    let unit = compilation
        .compiler_known_type(RepresentationRole::Unit)
        .expect("fixture compiler-known type must resolve");

    let payload = compilation
        .available_compiler_known_symbols()
        .unary_representation_type(values, RepresentationRole::Future, unit)
        .expect("fixture unary representation must resolve")
        .expect("successful fixture query must contain its expected result");

    let nullable = values
        .intern_type(TypeData::Nullable(payload))
        .expect("nullable type must intern");

    let generated = generated_lifecycle(
        &compilation,
        &target,
        MirHelperReference::Cleanup {
            phase: MirCleanupPhase::TaskCancellation,
            ty: nullable,
        },
        82,
    );

    let branch = bray_testing::nullable_presence_branch(&generated).expect("nullable cleanup must branch on presence");

    let present = generated.block(branch.0).expect("present cleanup block must exist");

    let absent = generated.block(branch.1).expect("absent cleanup block must exist");

    assert_eq!(present.kind(), MirBlockKind::CleanupBroadcast);

    let operations = reachable_cleanup_operations(&generated, branch.0);

    assert_eq!(operations.len(), 1);
    assert!(absent.operations().is_empty());

    assert!(matches!(
        operations[0],
        MirOperationKind::Cleanup {
            phase: MirCleanupPhase::TaskCancellation,
            place, .. } if matches!(
            place.projections().last().map(|projection| projection.kind()),
            Some(MirProjectionKind::NullableValue)
        )
    ));
}

#[test]
fn generator_cleanup_broadcast_reaches_exact_element_cleanup() {
    let compilation = compilation("module app; func main() {}");
    let target = codegen_target(&compilation);

    let values = compilation.semantic_value_store().expect("semantic values must resolve");

    let unit = compilation
        .compiler_known_type(RepresentationRole::Unit)
        .expect("generator leaf retains its completion type");

    let leaf = compilation
        .available_compiler_known_symbols()
        .unary_representation_type(values, RepresentationRole::Future, unit)
        .expect("cancellable generator leaf type must intern")
        .expect("compiler-known Future retains its representation");

    let element = values
        .intern_type(TypeData::Generator(leaf))
        .expect("nontrivial generator element type must intern");

    let generator = values
        .intern_type(TypeData::Generator(element))
        .expect("outer generator type must intern");

    let generated = generated_lifecycle(
        &compilation,
        &target,
        MirHelperReference::Cleanup {
            phase: MirCleanupPhase::TaskCancellation,
            ty: generator,
        },
        83,
    );

    assert!(generated.operations().iter().any(|operation| matches!(operation.kind(),
        MirOperationKind::Memory(memory) if matches!(memory.kind(),
            bray_bound_tree::CheckedMemoryOperationKind::RawBufferInitializedSliceMut))));

    assert!(generated.operations().iter().any(|operation| matches!(operation.kind(),
        MirOperationKind::Cleanup { phase: MirCleanupPhase::TaskCancellation, place, .. }
            if place.ty() == element)));
}

#[test]
fn task_cleanup_checks_completed_payload_before_releasing_the_task() {
    let compilation = compilation("module app;");
    let target = codegen_target(&compilation);

    let values = compilation
        .semantic_value_store()
        .expect("fixture compilation must provide its semantic value store");

    let unit = compilation
        .compiler_known_type(RepresentationRole::Unit)
        .expect("fixture compiler-known type must resolve");

    let task = compilation
        .available_compiler_known_symbols()
        .unary_representation_type(values, RepresentationRole::Task, unit)
        .expect("fixture unary representation must resolve")
        .expect("successful fixture query must contain its expected result");

    let generated = generated_lifecycle(
        &compilation,
        &target,
        MirHelperReference::Cleanup {
            phase: bray_ir::MirCleanupPhase::LifecycleResolution,
            ty: task,
        },
        97,
    );

    assert_eq!(generated.validate(), Ok(()));

    let operations = generated.operations();

    let payload = operations
        .iter()
        .position(|operation| {
            matches!(
                operation.kind(),
                MirOperationKind::Cleanup {
                    phase: MirCleanupPhase::LifecycleResolution,
                    collection: Some(_),
                    ..
                }
            )
        })
        .expect("completed task payload borrows the enclosing cleanup collection");

    let release = operations
        .iter()
        .position(|operation| {
            matches!(
                operation.kind(),
                MirOperationKind::Async(bray_ir::MirAsyncOperation::DestroyTerminalTask { .. })
            )
        })
        .expect("the resolved task retains one terminal release");

    assert!(
        payload < release,
        "payload cleanup finishes before its task storage is released"
    );

    assert_eq!(
        operations
            .iter()
            .filter(|operation| matches!(
                operation.kind(),
                MirOperationKind::Async(bray_ir::MirAsyncOperation::DestroyTerminalTask { .. })
            ))
            .count(),
        1
    );
}

#[test]
fn source_standard_buffer_cleanup_uses_the_imported_structural_allowance() {
    use crate::{Compilation, CompilationRequest};

    let compilation = Compilation::load(
        CompilationRequest::new(
            bray_symbols::PackageIdentity::try_new("std").expect("standard package is valid"),
            crate::test_support::source_inputs(&[
                include_str!("../../../../../../../../standard-library/std/src/std.bray"),
                include_str!("../../../../../../../../standard-library/std/src/memory/pointer.bray"),
                include_str!("../../../../../../../../standard-library/std/src/memory/storage.bray"),
                include_str!("../../../../../../../../standard-library/std/src/memory/allocation.bray"),
                include_str!("../../../../../../../../standard-library/std/src/numeric/policy.bray"),
                include_str!("../../../../../../../../standard-library/std/src/numeric/limits.bray"),
                include_str!("../../../../../../../../standard-library/std/src/memory/buffer.bray"),
                include_str!("../../../../../../../../standard-library/std/src/memory/function.bray"),
                r#"module std.test;

using std.memory;

 func dispose(pos buffer: std.memory.RawBuffer<u8>)
 {
 }"#,
            ]),
        )
        .with_standard_library_source_authority(),
    )
    .expect("actual standard memory source must load");

    let lowered = crate::test_support::source_function_lowering(&compilation, "dispose");

    assert!(lowered.diagnostics().is_empty(), "{:?}", lowered.diagnostics());

    let ty = crate::test_support::lowered_mir(&lowered)
        .storages()
        .iter()
        .find(|storage| matches!(storage.kind(), bray_ir::MirStorageKind::Parameter(0)))
        .expect("consumer has its owned buffer parameter")
        .ty();

    let cancellation = crate::CancellationToken::new();

    assert_eq!(
        compilation
            .owner_outgoing_capacity(ty, &cancellation)
            .expect("buffer allowance must resolve"),
        0
    );

    let cleanup = generated_lifecycle(
        &compilation,
        &codegen_target(&compilation),
        MirHelperReference::Destroy(ty, bray_ir::MirDestructionDisposition::Dynamic),
        83,
    );

    assert!(cleanup.operations().iter().any(|operation| matches!(operation.kind(),
        MirOperationKind::Memory(memory)
            if matches!(memory.kind(), bray_bound_tree::CheckedMemoryOperationKind::RawBufferRelease { .. }))));

    assert!(!cleanup.operations().iter().any(|operation| matches!(operation.kind(),
        MirOperationKind::Call(call) if call.is_cleanup())));
}

#[test]
fn imported_standard_buffer_cleanup_uses_structural_allowance() {
    use crate::{Compilation, CompilationRequest};

    let dependency = super::lifecycle_fixtures::standard_memory_dependency();

    let compilation = Compilation::load(
        CompilationRequest::new(
            crate::test_support::package_identity(),
            crate::test_support::source_inputs(&[r#"
            module app;

            using internal std.memory;

            func dispose(pos buffer: std.memory.RawBuffer<u8>)
            {
            }
        "#]),
        )
        .with_dependency_interfaces([dependency]),
    )
    .expect("imported storage consumer must load");

    let lowered = crate::test_support::source_function_lowering(&compilation, "dispose");

    assert!(lowered.diagnostics().is_empty(), "{:?}", lowered.diagnostics());

    let ty = crate::test_support::lowered_mir(&lowered)
        .storages()
        .iter()
        .find(|storage| matches!(storage.kind(), bray_ir::MirStorageKind::Parameter(0)))
        .expect("consumer retains its owned buffer parameter")
        .ty();

    assert_eq!(
        compilation
            .owner_outgoing_capacity(ty, &crate::CancellationToken::new())
            .expect("buffer allowance must resolve"),
        0
    );

    let cleanup = generated_lifecycle(
        &compilation,
        &codegen_target(&compilation),
        MirHelperReference::Destroy(ty, bray_ir::MirDestructionDisposition::Dynamic),
        84,
    );

    assert!(cleanup.operations().iter().any(|operation| matches!(operation.kind(),
        MirOperationKind::Memory(memory)
            if matches!(memory.kind(), bray_bound_tree::CheckedMemoryOperationKind::RawBufferRelease { .. }))));
}

#[test]
fn imported_raw_storage_formation_requires_allocation_ownership() {
    use crate::test_support::source_input;
    use crate::{Compilation, CompilationRequest};

    let dependency = super::lifecycle_fixtures::standard_memory_dependency();

    for source in [
        r#"trusted module app;

using core.memory;

 using internal std.memory; func forge() -> std.memory.RawAllocation { return { pointer = { address = core.memory.null<u8>() }, bytes = 8, align = 8 }; }"#,
        r#"trusted module app;

using core.memory;

 using internal std.memory; func forge() -> std.memory.RawBuffer<u8> { return { pointer = { address = core.memory.null<u8>() }, capacity = 1, initialized = 0 }; }"#,
    ] {
        let compilation = Compilation::load(
            CompilationRequest::new(crate::test_support::package_identity(), vec![source_input(source, 0)])
                .with_dependency_interfaces([dependency.clone()]),
        )
        .expect("imported storage consumer must load");

        bray_testing::assert_goal_state_diagnostic_kind(
            compilation.check_diagnostics(),
            bray_diagnostics::DiagnosticKind::CheckingTrustedObligationNotProven,
        );
    }

    let compilation = Compilation::load(
        CompilationRequest::new(
            crate::test_support::package_identity(),
            vec![source_input(
                r#"
            trusted module app;

            using core.memory;
            using internal std.memory;
            func pack(pointer: DataPointer<u8>, bytes: usize, align: usize) -> std.memory.RawAllocation
                requires(
                    trusted core.memory.owned_allocation(pointer = pointer, bytes = bytes, align = align),
                    trusted core.memory.cleanup_resolved(pointer = pointer, count = bytes),
                    trusted core.memory.sole_ownership<u8>(pointer = pointer),
                )
            {
                return { pointer = { address = pointer }, bytes = bytes, align = align };
            }
        "#,
                0,
            )],
        )
        .with_dependency_interfaces([dependency]),
    )
    .expect("imported storage consumer must load");

    assert!(
        compilation.check_diagnostics().is_empty(),
        "{:?}",
        compilation.check_diagnostics()
    );
}

#[test]
fn imported_standard_buffer_accepts_live_generic_storage() {
    use crate::test_support::source_input;
    use crate::{Compilation, CompilationRequest};

    let dependency = super::lifecycle_fixtures::standard_memory_dependency();

    let compilation = Compilation::load(CompilationRequest::new(
        crate::test_support::package_identity(), vec![source_input(r"
            trusted module app;

            using std.numeric;

            using core.memory;
            using internal std.memory;
            func pack<T>(pointer: DataPointer<T>, capacity: usize) -> std.memory.RawBuffer<T>
                requires(
                    std.memory.stride_of<T>() * capacity <= std.numeric.USIZE_MAX,
                    trusted core.memory.owned_allocation(pointer = std.memory.byte_address<T>(pointer), bytes = std.memory.stride_of<T>() * capacity, align = std.memory.align_of<T>()),
                    trusted core.memory.valid_write<T>(pointer = pointer, count = capacity),
                    trusted core.memory.aligned_for<T>(pointer = pointer),
                    trusted core.memory.initialized_range_as<T>(pointer = pointer, count = 0),
                    trusted core.memory.sole_ownership<T>(pointer = pointer),
                )
            {
                return { pointer = { address = pointer }, capacity = capacity, initialized = 0 };
            }
        ", 0)],
    ).with_dependency_interfaces([dependency])).expect("imported storage consumer must load");

    assert!(
        compilation.check_diagnostics().is_empty(),
        "{:?}",
        compilation.check_diagnostics()
    );
}

#[test]
fn imported_standard_buffer_requires_bounded_initialized_prefix() {
    use crate::test_support::source_input;
    use crate::{Compilation, CompilationRequest};

    let dependency = super::lifecycle_fixtures::standard_memory_dependency();

    for (bound, valid) in [("initialized <= capacity,", true), ("", false)] {
        let source = format!(
            r"
            trusted module app;

            using std.numeric;

            using core.memory;
            using internal std.memory;
            func pack<T>(pointer: DataPointer<T>, capacity: usize, initialized: usize) -> std.memory.RawBuffer<T>
                requires(
                    {bound}
                    std.memory.stride_of<T>() * capacity <= std.numeric.USIZE_MAX,
                    trusted core.memory.owned_allocation(pointer = std.memory.byte_address<T>(pointer), bytes = std.memory.stride_of<T>() * capacity, align = std.memory.align_of<T>()),
                    trusted core.memory.valid_write<T>(pointer = pointer, count = capacity),
                    trusted core.memory.aligned_for<T>(pointer = pointer),
                    trusted core.memory.initialized_range_as<T>(pointer = pointer, count = initialized),
                    trusted core.memory.sole_ownership<T>(pointer = pointer),
                )
            {{
                return {{ pointer = {{ address = pointer }}, capacity = capacity, initialized = initialized }};
            }}
        "
        );

        let compilation = Compilation::load(
            CompilationRequest::new(crate::test_support::package_identity(), vec![source_input(&source, 0)])
                .with_dependency_interfaces([dependency.clone()]),
        )
        .expect("imported storage consumer must load");

        if valid {
            assert!(
                compilation.check_diagnostics().is_empty(),
                "{:?}",
                compilation.check_diagnostics()
            );
        } else {
            // The buffer's own bound is an ordinary type requirement.
            bray_testing::assert_goal_state_diagnostic_kind(
                compilation.check_diagnostics(),
                bray_diagnostics::DiagnosticKind::CheckingRequirementNotProven,
            );
        }
    }
}

#[test]
fn imported_raw_storage_cannot_adopt_an_allocation_twice() {
    use crate::test_support::source_input;
    use crate::{Compilation, CompilationRequest};

    let dependency = super::lifecycle_fixtures::standard_memory_dependency();

    for owner in [
        "let first: std.memory.RawBuffer<u8> = { pointer = { address = pointer }, capacity = capacity, initialized = 0 };",
        "let first: std.memory.RawAllocation = { pointer = { address = pointer }, bytes = std.memory.stride_of<u8>() * capacity, align = std.memory.align_of<u8>() };",
    ] {
        let source = format!(
            r"
            trusted module app;

            using core.memory;
            using internal std.memory;
            func duplicate(pointer: DataPointer<u8>, capacity: usize) -> std.memory.RawBuffer<u8>
                requires(
                    trusted core.memory.owned_allocation(pointer = pointer, bytes = std.memory.stride_of<u8>() * capacity, align = std.memory.align_of<u8>()),
                    trusted core.memory.valid_write<u8>(pointer = pointer, count = capacity),
                    trusted core.memory.aligned_for<u8>(pointer = pointer),
                    trusted core.memory.initialized_range_as<u8>(pointer = pointer, count = 0),
                    trusted core.memory.sole_ownership<u8>(pointer = pointer),
                )
            {{
                {owner}
                return {{ pointer = {{ address = pointer }}, capacity = capacity, initialized = 0 }};
            }}
        "
        );

        let compilation = Compilation::load(
            CompilationRequest::new(crate::test_support::package_identity(), vec![source_input(&source, 0)])
                .with_dependency_interfaces([dependency.clone()]),
        )
        .expect("imported storage consumer must load");

        bray_testing::assert_goal_state_diagnostic_kind(
            compilation.check_diagnostics(),
            bray_diagnostics::DiagnosticKind::CheckingTrustedObligationNotProven,
        );
    }
}

#[test]
fn cancellation_and_quiescence_retain_terminal_task_ownership() {
    let compilation = compilation("module app; func main() {}");
    let target = codegen_target(&compilation);

    let values = compilation
        .semantic_value_store()
        .expect("fixture compilation must provide its semantic value store");

    let unit = compilation
        .codegen_representation_type(RepresentationRole::Unit)
        .expect("fixture type must have a code-generation representation");

    let task = compilation
        .available_compiler_known_symbols()
        .unary_representation_type(values, RepresentationRole::Task, unit)
        .expect("fixture unary representation must resolve")
        .expect("successful fixture query must contain its expected result");

    for reference in [
        MirHelperReference::Quiesce(task),
        MirHelperReference::Cleanup {
            phase: bray_ir::MirCleanupPhase::TaskCancellation,
            ty: task,
        },
    ] {
        let generated = generated_lifecycle(&compilation, &target, reference, 92);

        let resolved = generated
            .operations()
            .iter()
            .filter_map(|operation| match operation.kind() {
                MirOperationKind::Async(
                    bray_ir::MirAsyncOperation::ResolveTask { task, .. }
                    | bray_ir::MirAsyncOperation::RequestTaskCancellation { task, .. },
                ) => Some(task),
                _ => None,
            })
            .collect::<Vec<_>>();

        assert_eq!(resolved.len(), 1);
        assert_eq!(resolved[0].ty(), task);

        for operation in generated.operations() {
            operation.kind().for_each_operand(|operand| {
                assert!(!matches!(operand, bray_ir::MirOperand::Move(place) if place == resolved[0]));
            });
        }

        assert!(!generated.operations().iter().any(|operation| matches!(
            operation.kind(),
            MirOperationKind::Async(bray_ir::MirAsyncOperation::DestroyTerminalTask { .. })
                | MirOperationKind::DischargeOutgoing { .. }
        )));

        assert_eq!(generated.validate(), Ok(()));
    }
}

#[test]
fn resolved_task_results_receive_their_cancellation_broadcast_first() {
    // A resolved run result can own an inactive future, which must be broadcast before
    // its lifecycle resolution or the runtime rejects it.
    let compilation = compilation("module app; func main() {}");
    let target = codegen_target(&compilation);

    let values = compilation
        .semantic_value_store()
        .expect("fixture compilation must provide its semantic value store");

    let symbols = compilation.available_compiler_known_symbols();

    let unit = compilation
        .codegen_representation_type(RepresentationRole::Unit)
        .expect("fixture type must have a code-generation representation");

    let future = symbols
        .unary_representation_type(values, RepresentationRole::Future, unit)
        .expect("fixture unary representation must resolve")
        .expect("successful fixture query must contain its expected result");

    let task = symbols
        .unary_representation_type(values, RepresentationRole::Task, future)
        .expect("fixture unary representation must resolve")
        .expect("successful fixture query must contain its expected result");

    let result = symbols
        .unary_representation_type(values, RepresentationRole::RunResult, future)
        .expect("fixture unary representation must resolve")
        .expect("successful fixture query must contain its expected result");

    let generated = generated_lifecycle(
        &compilation,
        &target,
        MirHelperReference::Cleanup {
            phase: bray_ir::MirCleanupPhase::LifecycleResolution,
            ty: task,
        },
        93,
    );

    let phases = generated
        .operations()
        .iter()
        .filter_map(|operation| match operation.kind() {
            MirOperationKind::Cleanup { phase, place, .. } if place.ty() == result => Some(*phase),
            _ => None,
        })
        .collect::<Vec<_>>();

    assert_eq!(
        phases,
        [
            bray_ir::MirCleanupPhase::TaskCancellation,
            bray_ir::MirCleanupPhase::LifecycleResolution,
        ]
    );

    assert_eq!(generated.validate(), Ok(()));
}

#[test]
fn implicit_task_resolution_propagates_an_unobserved_child_panic() {
    // An unobserved child panic must reach the cleanup outcome instead of being
    // destroyed with the run result.
    let compilation = compilation("module app; func main() {}");
    let target = codegen_target(&compilation);

    let values = compilation
        .semantic_value_store()
        .expect("fixture compilation must provide its semantic value store");

    let symbols = compilation.available_compiler_known_symbols();

    let representation = symbols
        .run_result_representation()
        .expect("fixture compiler-known symbols must provide the run-result representation");

    let unit = compilation
        .codegen_representation_type(RepresentationRole::Unit)
        .expect("fixture type must have a code-generation representation");

    let task = symbols
        .unary_representation_type(values, RepresentationRole::Task, unit)
        .expect("fixture unary representation must resolve")
        .expect("successful fixture query must contain its expected result");

    let result = symbols
        .unary_representation_type(values, RepresentationRole::RunResult, unit)
        .expect("fixture unary representation must resolve")
        .expect("successful fixture query must contain its expected result");

    let generated = generated_lifecycle(
        &compilation,
        &target,
        MirHelperReference::Cleanup {
            phase: MirCleanupPhase::LifecycleResolution,
            ty: task,
        },
        94,
    );

    assert_eq!(generated.validate(), Ok(()));

    let branch = generated
        .blocks()
        .iter()
        .find_map(|block| match block.terminator().kind() {
            MirTerminatorKind::PatternBranch {
                subject: bray_ir::MirOperand::Copy(subject),
                predicate: bray_ir::MirPatternPredicate::ActiveUnionVariant(variant),
                matched,
                ..
            } if subject.ty() == result && *variant == representation.panicked_variant() => Some(matched.target()),
            _ => None,
        })
        .expect("task resolution must select the panicked run result");

    let panicked = generated
        .block(branch)
        .expect("the panicked branch belongs to the generated lifecycle");

    let report = panicked
        .operations()
        .iter()
        .filter_map(|id| generated.operation(*id))
        .find_map(|operation| match operation.kind() {
            MirOperationKind::Store { value: bray_ir::MirOperand::Move(report), .. } => {
                report.projections().last().map(|projection| projection.kind().clone())
            }
            _ => None,
        });

    assert_eq!(
        report,
        Some(MirProjectionKind::ActiveUnionPayloadField {
            variant: representation.panicked_variant(),
            field: representation.panicked_field(),
        })
    );
}

#[test]
fn incident_quiescence_visits_children_without_parent_finalization_or_destruction() {
    let compilation = compilation("module app; func main() {}");
    let target = codegen_target(&compilation);

    let values = compilation
        .semantic_value_store()
        .expect("fixture compilation must provide its semantic value store");

    let unit = compilation
        .codegen_representation_type(RepresentationRole::Unit)
        .expect("fixture type must have a code-generation representation");

    let task = compilation
        .available_compiler_known_symbols()
        .unary_representation_type(values, RepresentationRole::Task, unit)
        .expect("fixture unary representation must resolve")
        .expect("successful fixture query must contain its expected result");

    let nullable = values
        .intern_type(TypeData::Nullable(task))
        .expect("fixture type must be interned");

    let pair = values
        .intern_type(TypeData::tuple([task, nullable]))
        .expect("fixture type must be interned");

    let generated = generated_lifecycle(&compilation, &target, MirHelperReference::Quiesce(pair), 93);

    let report = compilation
        .codegen_representation_type(RepresentationRole::PanicReport)
        .expect("fixture type must have a code-generation representation");

    assert!(
        generated.storages().iter().all(|storage| storage.ty() != report),
        "structural traversal borrows report storage without a local report temporary"
    );

    let children = generated
        .operations()
        .iter()
        .filter_map(|operation| match operation.kind() {
            MirOperationKind::Quiesce { place, .. } => Some(place),
            _ => None,
        })
        .collect::<Vec<_>>();

    assert_eq!(children.len(), 2);
    assert_eq!(children[0].ty(), nullable);
    assert_eq!(children[1].ty(), task);

    assert!(!generated.operations().iter().any(|operation| matches!(
        operation.kind(),
        MirOperationKind::Destroy { .. } | MirOperationKind::DischargeOutgoing { .. }
    )));

    assert!(
        !compilation
            .codegen_lifecycle_is_trivial(&MirHelperReference::Quiesce(pair), &crate::CancellationToken::new())
            .expect("fixture lifecycle triviality must resolve")
    );

    assert_eq!(generated.validate(), Ok(()));
}

#[test]
fn incident_quiescence_does_not_select_declared_graceful_or_destructive_calls() {
    let compilation = compilation(
        r"
        module app;
        struct Error {
            finalize() {}
            destruct() {}
        }
    ",
    );

    assert!(!compilation.check_diagnostics().has_errors());

    let symbols = compilation
        .symbol_graph()
        .expect("fixture compilation must build its symbol graph");

    let definition = symbols
        .structures()
        .iter()
        .find(|value| value.origin() == bray_symbols::SymbolOrigin::Source)
        .expect("fixture lookup must find its expected value");

    let ty = crate::compilation::substitution::named_type(
        compilation
            .semantic_value_store()
            .expect("fixture compilation must provide its semantic value store"),
        bray_symbols::NamedTypeSymbolId::Struct(definition.id()),
    )
    .expect("fixture `crate::compilation::substitution::named_type` call must succeed");

    let target = codegen_target(&compilation);
    let generated = generated_lifecycle(&compilation, &target, MirHelperReference::Quiesce(ty), 94);

    assert!(generated.operations().is_empty());
    assert_eq!(generated.validate(), Ok(()));
}

#[test]
fn synchronous_incident_quiescence_retains_the_inactive_future() {
    // A synchronous panic cleanup quiesces a finalizer error that owns an inactive future.
    // The helper has no frame to suspend, so the runtime quiesces the retained captures.
    let compilation = compilation("module app; func main() {}");
    let target = codegen_target(&compilation);

    let values = compilation
        .semantic_value_store()
        .expect("fixture compilation must provide its semantic value store");

    let unit = compilation
        .codegen_representation_type(RepresentationRole::Unit)
        .expect("fixture type must have a code-generation representation");

    let future = compilation
        .available_compiler_known_symbols()
        .unary_representation_type(values, RepresentationRole::Future, unit)
        .expect("fixture unary representation must resolve")
        .expect("successful fixture query must contain its expected result");

    let generated = generated_lifecycle(&compilation, &target, MirHelperReference::Quiesce(future), 95);

    let quiescence = generated
        .operations()
        .iter()
        .filter_map(|operation| match operation.kind() {
            MirOperationKind::Async(bray_ir::MirAsyncOperation::QuiesceInactiveFrame { frame, runtime }) => {
                Some((frame, runtime))
            }
            _ => None,
        })
        .collect::<Vec<_>>();

    let [(frame, runtime)] = quiescence.as_slice() else {
        panic!("one synchronous quiescence: {:?}", generated.operations());
    };

    assert!(
        matches!(frame, bray_ir::MirOperand::Copy(_)),
        "quiescence retains the future for its later destruction"
    );

    assert_eq!(runtime.role(), bray_runtime_interface::RuntimeAbiRole::InactiveFrameQuiescence);

    assert!(generated.frame_descriptor().is_none());
    assert_eq!(generated.validate(), Ok(()));
}

#[test]
fn synchronous_resolution_runs_only_an_async_finalizer_in_its_own_frame() {
    let compilation = compilation(
        r#"
        module app;
        struct Waiting { async finalize() {} }
        struct Graceful { finalize() {} }
        struct Pair { first: Waiting; second: Waiting; }
        func waiting(pos value: Waiting) { panic(""); }
        func graceful(pos value: Graceful) { panic(""); }
        func pair(pos value: Pair) { panic(""); }
    "#,
    );

    let target = codegen_target(&compilation);

    // The parts of a pair wait in the cleanup that each of them selects.
    for (function, waits, requirements) in [("waiting", 1, 2), ("graceful", 0, 1), ("pair", 0, 0)] {
        let ty = crate::test_support::source_function_parameter_type(&compilation, function);

        let generated = generated_lifecycle(
            &compilation,
            &target,
            MirHelperReference::Cleanup { phase: MirCleanupPhase::LifecycleResolution, ty },
            96,
        );

        assert!(generated.frame_descriptor().is_none(), "{function} has no caller to suspend");
        assert_eq!(generated.validate(), Ok(()), "{function}");

        let runs = generated.operations().iter().filter(|operation| {
            matches!(
                operation.kind(),
                MirOperationKind::Async(bray_ir::MirAsyncOperation::RunInactiveFrame { .. })
            )
        });

        assert_eq!(runs.count(), waits, "{function}: {:?}", generated.operations());

        // Admission holds the frame of the wait, so a failing exit never allocates it.
        assert_eq!(
            compilation
                .owner_outgoing_capacity(ty, &crate::fact::CancellationToken::new())
                .expect("fixture owner has its cleanup requirements"),
            requirements,
            "{function}"
        );
    }
}

#[test]
fn incident_quiescence_keeps_erased_capture_work_nontrivial() {
    let compilation = compilation("module app; func main() {}");

    let values = compilation
        .semantic_value_store()
        .expect("fixture compilation must provide its semantic value store");

    let unit = compilation
        .codegen_representation_type(RepresentationRole::Unit)
        .expect("fixture type must have a code-generation representation");

    let future = compilation
        .available_compiler_known_symbols()
        .unary_representation_type(values, RepresentationRole::Future, unit)
        .expect("fixture unary representation must resolve")
        .expect("successful fixture query must contain its expected result");

    let nullable = values
        .intern_type(TypeData::Nullable(future))
        .expect("fixture type must be interned");

    let pair = values
        .intern_type(TypeData::tuple([future, nullable]))
        .expect("fixture type must be interned");

    for ty in [future, nullable, pair] {
        assert!(
            !compilation
                .codegen_lifecycle_is_trivial(&MirHelperReference::Quiesce(ty), &crate::CancellationToken::new())
                .expect("fixture lifecycle triviality must resolve")
        );
    }
}

#[test]
fn buffer_child_cleanup_uses_the_retained_initialized_prefix() {
    use crate::{Compilation, CompilationRequest};
    use bray_bound_tree::CheckedMemoryOperationKind;

    let source = r"
        module app;
        using internal std.memory;

        func inspect(pos buffer: std.memory.RawBuffer<Task<u8>>) -> std.memory.RawBuffer<Task<u8>> {
            return buffer;
        }

        async func dispose(pos buffer: std.memory.RawBuffer<Task<u8>>) {}
    ";

    let imported = CompilationRequest::new(
        crate::test_support::package_identity(),
        crate::test_support::source_inputs(&[source]),
    )
    .with_dependency_interfaces([super::lifecycle_fixtures::standard_memory_dependency()]);

    let source_authority = CompilationRequest::new(
        bray_symbols::PackageIdentity::try_new("std").expect("fixture package identity must be valid"),
        crate::test_support::source_inputs(&[
            include_str!("../../../../../../../../standard-library/std/src/std.bray"),
            include_str!("../../../../../../../../standard-library/std/src/memory/pointer.bray"),
            include_str!("../../../../../../../../standard-library/std/src/memory/storage.bray"),
            include_str!("../../../../../../../../standard-library/std/src/memory/allocation.bray"),
            include_str!("../../../../../../../../standard-library/std/src/numeric/policy.bray"),
            include_str!("../../../../../../../../standard-library/std/src/numeric/limits.bray"),
            include_str!("../../../../../../../../standard-library/std/src/memory/buffer.bray"),
            include_str!("../../../../../../../../standard-library/std/src/memory/function.bray"),
            source,
        ]),
    )
    .with_standard_library_source_authority();

    for request in [source_authority, imported] {
        let compilation = Compilation::load(request).expect("fixture input must load");

        let lowered = crate::test_support::source_function_lowering(&compilation, "inspect");

        assert!(!lowered.diagnostics().has_errors(), "{:?}", lowered.diagnostics());

        let mir = crate::test_support::lowered_mir(&lowered);

        let parameter = mir
            .storages()
            .iter()
            .find(|storage| matches!(storage.kind(), bray_ir::MirStorageKind::Parameter(0)))
            .expect("fixture lookup must find its expected value");

        let buffer = parameter.ty();

        let disposed = crate::test_support::source_function_lowering(&compilation, "dispose");

        assert!(!disposed.diagnostics().has_errors(), "{:?}", disposed.diagnostics());

        assert!(
            crate::test_support::lowered_mir(&disposed)
                .operations()
                .iter()
                .any(|operation| matches!(operation.kind(),
            MirOperationKind::Cleanup { phase: MirCleanupPhase::TaskCancellation, place, .. } if place.ty() == buffer)),
            "scope broadcast must include task obligations stored in the buffer"
        );

        let target = codegen_target(&compilation);
        let cancellation = crate::CancellationToken::new();

        for reference in [
            MirHelperReference::Quiesce(buffer),
            MirHelperReference::Cleanup {
                phase: MirCleanupPhase::TaskCancellation,
                ty: buffer,
            },
        ] {
            assert!(
                !compilation
                    .codegen_lifecycle_is_trivial(&reference, &cancellation)
                    .expect("fixture lifecycle triviality must resolve"),
                "{reference:?}"
            );

            let generated = generated_lifecycle(&compilation, &target, reference.clone(), 97);

            assert_eq!(generated.validate(), Ok(()), "{generated:?}");

            let memory = generated
                .operations()
                .iter()
                .filter_map(|operation| match operation.kind() {
                    MirOperationKind::Memory(memory) => Some(memory.kind()),
                    _ => None,
                })
                .collect::<Vec<_>>();

            assert_eq!(
                memory,
                [
                    &CheckedMemoryOperationKind::RawBufferInitializedSliceMut,
                    &CheckedMemoryOperationKind::SequenceLength
                ]
            );

            let children = generated
                .operations()
                .iter()
                .filter_map(|operation| match operation.kind() {
                    MirOperationKind::Quiesce { place, .. } => {
                        assert!(matches!(reference, MirHelperReference::Quiesce(_)));

                        Some(place)
                    }
                    MirOperationKind::Cleanup { phase, place, .. } => {
                        assert_eq!(*phase, MirCleanupPhase::TaskCancellation);
                        assert!(matches!(reference, MirHelperReference::Cleanup { .. }));

                        Some(place)
                    }
                    MirOperationKind::Destroy { .. } | MirOperationKind::DischargeOutgoing { .. } => {
                        panic!("prefix traversal must retain its owner and elements")
                    }
                    _ => None,
                })
                .collect::<Vec<_>>();

            assert_eq!(children.len(), 1, "one indexed body serves every initialized element");

            assert!(matches!(
                children[0]
                    .projections()
                    .last()
                    .expect("fixture sequence must contain its last item")
                    .kind(),
                MirProjectionKind::Index(_)
            ));

            assert!(
                generated.operations().iter().any(|operation| matches!(
                    operation.kind(),
                    MirOperationKind::Binary { operator: bray_ir::MirBinaryOperator::Subtract, .. }
                )),
                "prefix traversal follows reverse destruction order"
            );
        }
    }
}

#[test]
fn task_resolution_continues_the_region_that_requested_it() {
    // An async scope resolves an owned task during lifecycle resolution. The resolved
    // result's two cleanup phases must return to that region, not to ordinary code.
    let compilation = compilation(
        r#"
        module app;
        async func pending() {}
        async func child() -> Future<unit> { return pending(); }
        async func main() { let task = child().start(); }
    "#,
    );

    assert!(
        !compilation.check_diagnostics().has_errors(),
        "{:?}",
        compilation.check_diagnostics()
    );

    let lowered = crate::test_support::source_function_lowering(&compilation, "main");

    let mir = crate::test_support::lowered_mir(&lowered);

    let cancellation = crate::CancellationToken::new();

    let context = crate::compilation::product::realization::synthetic::CompilationSyntheticLoweringContext::new(
        &compilation,
        None,
        &cancellation,
    )
    .expect("task lifecycle context must resolve");

    let expanded = bray_lowering::expand_lifecycle_continuations(&context, mir)
        .expect("task cleanup must expand into its enclosing frame");

    assert_eq!(
        expanded.as_ref().map(bray_ir::MirUnit::validate),
        expanded.as_ref().map(|_| Ok(()))
    );
}
