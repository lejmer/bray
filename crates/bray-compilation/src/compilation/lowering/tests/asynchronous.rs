use bray_ir::{MirOperand, MirOperationKind, MirTerminatorKind};
use bray_runtime_interface::ExecutionLaneRequirement;
use bray_symbols::TypeData;

use super::support::lowered_mir;
use crate::test_support::{compilation, source_callable_body_key};

const ASYNC_LOWERING_SOURCE: &str = r#"
module app;

async func main() -> i32
{
    let retained: i32 = 1;
    let pending = child();
    let ignored: i32 = await pending;

    return retained;
}

async func child() -> i32
{
    return 1;
}
"#;

#[test]
fn construction_inputs_survive_a_later_await() {
    for (input_type, initializer, result_type) in [
        ("i32", "Value { first = 17, second = await pending }", "Value"),
        ("Guard", "Value { first = Guard {}, second = await pending }", "Value"),
        ("Guard?", "Value { first = Guard {}, second = await pending }", "Value"),
        ("i32", "(17, await pending)", "(i32, i32)"),
        ("Guard", "(Guard {}, await pending)", "(Guard, i32)"),
        ("i32", "[17, await pending]", "[i32; 2]"),
    ] {
        let source = format!(
            "module app; struct Guard {{ destruct() {{}} }} struct Value {{ first: {input_type}; second: i32; }} \
                 async func build(pos pending: Future<i32>) -> {result_type} {{ return {initializer}; }}"
        );

        let compilation = compilation(&source);

        assert!(
            compilation.check_diagnostics().is_empty(),
            "{:?}",
            compilation.check_diagnostics()
        );

        let result = crate::test_support::source_function_lowering(&compilation, "build");

        let mir = lowered_mir(&result);

        let (constructed, first) = mir
            .operations_with_ids()
            .find_map(|(id, operation)| {
                let first = match operation.kind() {
                    MirOperationKind::Construct(construction) if construction.inputs().len() == 2 => {
                        construction.inputs()[0].value()
                    }
                    MirOperationKind::Aggregate(aggregate) if aggregate.operands().len() == 2 => {
                        &aggregate.operands()[0]
                    }
                    _ => return None,
                };

                let MirOperand::Move(first) = first else {
                    return None;
                };

                Some((id, first.storage()))
            })
            .expect("the final construction must consume its retained input");

        let evaluated = mir
            .operations_with_ids()
            .find(|(_, operation)| {
                matches!(operation.kind(), MirOperationKind::Store { destination, .. } if destination.storage() == first)
            })
            .map(|(id, _)| id)
            .expect("the first input is stored once it is evaluated");

        let block_of = |operation| {
            mir.blocks()
                .iter()
                .position(|block| block.operations().contains(&operation))
                .expect("an operation belongs to a block")
        };

        assert_ne!(
            block_of(evaluated),
            block_of(constructed),
            "the initialized {input_type} input must survive the later await"
        );
    }
}

#[test]
fn async_callables_lower_to_protected_frames_and_explicit_suspension() {
    let compilation = compilation(ASYNC_LOWERING_SOURCE);
    let key = source_callable_body_key(&compilation);

    let result = compilation
        .lowered_unit(key)
        .unwrap_or_else(|error| panic!("async MIR must publish: {error:?}"));

    let mir = lowered_mir(&result);

    assert!(matches!(mir.kind(), bray_ir::MirUnitKind::ProtectedAsyncFrame(_)));

    let Some(frame) = mir.frame_descriptor() else {
        panic!("async callable MIR must carry a protected-frame descriptor");
    };

    assert_eq!(frame.states().len(), 2);
    assert!(frame.completion_state().is_none());

    assert!(mir.operations().iter().any(|operation| matches!(
        operation.kind(),
        MirOperationKind::Async(bray_ir::MirAsyncOperation::CreateFrame { .. })
    )));

    let mut compositions = Vec::new();

    for block in mir.blocks() {
        let MirTerminatorKind::Suspend { resume_state, .. } = block.terminator().kind() else {
            continue;
        };

        for operation in block.operations() {
            if let MirOperationKind::Async(bray_ir::MirAsyncOperation::ComposeAwaitedFrame {
                resume_state: admitted,
                ..
            }) = mir.operation(*operation).expect("fixture MIR operation must exist").kind()
            {
                compositions.push((admitted, resume_state));
            }
        }
    }

    let [(admitted, resume_state)] = compositions.as_slice() else {
        panic!("the single await must compose its frame before suspension: {mir:?}");
    };

    assert_eq!(admitted, resume_state, "composition checks the suspended parent's continuation");

    assert!(mir.operations().iter().any(|operation| matches!(
        operation.kind(),
        MirOperationKind::Async(bray_ir::MirAsyncOperation::PublishTerminalState {
            state: bray_ir::MirTaskTerminalState::Cancelled(_),
            ..
        })
    )));
}

#[test]
fn partial_array_cleanup_flags_survive_suspension() {
    let compilation = compilation(
        r#"module app;
struct Guard { destruct() {} }
func take(pos value: Guard) {}
async func partial(pos values: [[Guard; 2]; 2], pos index: usize, pos pending: Future<i32>)
{
    take(values[index][0]);
    _ = await pending;
}
"#,
    );

    assert!(
        compilation.check_diagnostics().is_empty(),
        "{:?}",
        compilation.check_diagnostics()
    );

    let result = crate::test_support::source_function_lowering(&compilation, "partial");

    let mir = lowered_mir(&result);

    let values = compilation
        .semantic_value_store()
        .expect("fixture compilation must provide its semantic value store");

    let boolean = compilation
        .available_compiler_known_symbols()
        .representation_symbol::<bray_symbols::StructSymbolId>(bray_compiler_known::RepresentationRole::ScalarBool)
        .expect("fixture `representation_symbol` call must succeed");

    let initialized_at_entry = mir
        .block(mir.entry())
        .expect("fixture MIR block must exist")
        .operations()
        .iter()
        .filter_map(
            |id| match mir.operation(*id).expect("fixture MIR operation must exist").kind() {
                MirOperationKind::Store {
                    kind: bray_ir::MirStoreKind::Initialize,
                    destination,
                    ..
                } => Some(destination.storage()),
                _ => None,
            },
        )
        .collect::<std::collections::BTreeSet<_>>();

    // The moved guard sits two arrays deep, so its drop flag holds one entry for each guard. Every storage of an async
    // body lives in its frame, so the entries survive the suspension.
    let flags = mir
        .storages_with_ids()
        .filter(|(id, storage)| {
            if storage.kind() != &bray_ir::MirStorageKind::Temporary || !initialized_at_entry.contains(id) {
                return false;
            }

            let mut ty = storage.ty();
            let mut dimensions = 0;

            loop {
                match values.type_data(ty) {
                    TypeData::Array { element, .. } => {
                        ty = *element;
                        dimensions += 1;
                    }
                    TypeData::Named {
                        definition: bray_symbols::NamedTypeSymbolId::Struct(definition),
                        ..
                    } => return *definition == boolean && dimensions == 2,
                    _ => return false,
                }
            }
        })
        .map(|(id, _)| id)
        .collect::<Vec<_>>();

    let [flag] = flags.as_slice() else {
        panic!("the guards have one drop flag with an entry for each guard: {mir:?}");
    };

    // Each guard ends only where its entry, picked by the two element loops, says it is still there.
    assert!(
        mir.blocks().iter().any(|block| matches!(
            block.terminator().kind(),
            MirTerminatorKind::Branch { condition: MirOperand::Copy(entry), .. }
                if entry.storage() == *flag
                    && entry.projections().len() == 2
                    && entry
                        .projections()
                        .iter()
                        .all(|projection| matches!(projection.kind(), bray_ir::MirProjectionKind::Index(_)))
        )),
        "a guard's end reads its flag entry: {mir:?}"
    );

    assert!(
        mir.blocks()
            .iter()
            .any(|block| matches!(block.terminator().kind(), MirTerminatorKind::Suspend { .. }))
    );

    for block in mir.blocks().iter().filter(|block| {
        block.kind() != bray_ir::MirBlockKind::Ordinary
            && matches!(block.terminator().kind(), MirTerminatorKind::Suspend { .. })
    }) {
        assert!(block.operations().iter().any(|id| matches!(mir.operation(*id).expect("fixture MIR operation must exist").kind(),
            MirOperationKind::Async(bray_ir::MirAsyncOperation::ComposeAwaitedFrame {
                frame: MirOperand::Move(place), composition: bray_ir::MirFrameComposition::Abandon, ..
            }) if mir.storage(place.storage()).expect("fixture `MirOperationKind::Async` call must succeed").kind() == &bray_ir::MirStorageKind::Parameter(2))),
            "only pending-future disposal may suspend, not the array cleanup loop: {mir:?}");
    }
}

#[test]
fn async_callable_frames_retain_declared_execution_requirements() {
    for (clause, expected) in [
        ("", &[][..]),
        ("requires(main_thread_execution())", &[ExecutionLaneRequirement::MainThread]),
        ("requires(same_thread_execution())", &[ExecutionLaneRequirement::SameThread]),
    ] {
        let function = compilation(&format!("module app; async func work() {clause} {{}}"));

        let lambda = compilation(&format!(
            "module app; func make() {{ let work = async lambda() {clause} {{}}; }}"
        ));

        let body = lambda
            .bound_unit(source_callable_body_key(&lambda))
            .expect("the body of the lambda's owner binds");

        for (compilation, key) in [
            (&function, source_callable_body_key(&function)),
            (&lambda, body.value().nested_units()[0].clone()),
        ] {
            let result = compilation.lowered_unit(key).expect("the async body lowers");
            let frame = lowered_mir(&result).frame_descriptor().expect("an async callable has a frame");

            for state in frame.states() {
                assert_eq!(state.retention().lane_requirements(), expected, "{clause}");
            }
        }
    }
}

#[test]
fn task_operations_retain_normal_completion_before_await() {
    for observation in ["join", "cancel"] {
        let source = format!(
            r#"
            module app;

            async func work() -> i32
            {{
                return 13;
            }}

            async func caller() -> RunResult<i32>
            {{
                let task = work().start();

                return await task.{observation}();
            }}
        "#
        );

        let application = compilation(&source);
        let diagnostics = application.check_diagnostics();

        assert!(!diagnostics.has_errors(), "{observation}: {diagnostics:?}");

        let result = crate::test_support::source_function_lowering(&application, "caller");

        let mir = lowered_mir(&result);

        assert!(mir.operations().iter().any(|operation| matches!(
            operation.kind(),
            MirOperationKind::Async(bray_ir::MirAsyncOperation::StartTask { .. })
        )));

        let admissions = mir
            .blocks()
            .iter()
            .filter(|block| {
                block.operations().iter().any(|id| {
                    mir.operation(*id)
                        .expect("task operation belongs to its block")
                        .kind()
                        .input_preserved_on_rejection()
                        .is_some()
                })
            })
            .collect::<Vec<_>>();

        assert_eq!(admissions.len(), 2, "start and observation both admit owned inputs");

        assert!(
            admissions
                .iter()
                .all(|block| matches!(block.terminator().kind(), MirTerminatorKind::CheckCallOutcome { .. })),
            "rejected admission must enter typed input cleanup: {mir:?}"
        );

        for admission in admissions {
            let MirTerminatorKind::CheckCallOutcome { panicked, returned_input, .. } = admission.terminator().kind()
            else {
                unreachable!("every admission checks its outcome");
            };

            let input = returned_input.expect("a rejected admission hands its input back");

            let ends_input = bray_ir::reachable_blocks(mir, [panicked.target()], &Default::default())
                .into_iter()
                .flat_map(|block| mir.block(block).expect("fixture MIR block must exist").operations())
                .any(|operation| {
                    matches!(
                        mir.operation(*operation).expect("fixture MIR operation must exist").kind(),
                        MirOperationKind::Cleanup { phase: bray_ir::MirCleanupPhase::LifecycleResolution, place, .. }
                            if place.storage() == input
                    )
                });

            assert!(ends_input, "{observation}: the input that a rejected admission hands back ends");
        }

        let observed_operation = mir
            .operations()
            .iter()
            .find(|operation| {
                matches!(
                    operation.kind(),
                    MirOperationKind::Async(bray_ir::MirAsyncOperation::CreateFrame {
                        initializer: bray_ir::MirFrameInitializer::TaskObservation { .. },
                        ..
                    })
                )
            })
            .expect("join and cancel construct lazy observations");

        let MirOperationKind::Async(bray_ir::MirAsyncOperation::CreateFrame {
            initializer: bray_ir::MirFrameInitializer::TaskObservation { request_cancellation, .. },
            ..
        }) = observed_operation.kind()
        else {
            unreachable!("the selected operation constructs a task observation");
        };

        assert_eq!(*request_cancellation, observation == "cancel");

        let helpers = observed_operation.kind().helper_references();

        assert!(
            helpers.iter().any(|helper| matches!(
                helper,
                bray_ir::MirHelperReference::LifecycleFrame {
                    role: bray_ir::MirGeneratedLifecycleRole::Cleanup(bray_ir::MirCleanupPhase::LifecycleResolution),
                    ..
                }
            )),
            "an observation in async code ends its result in a frame"
        );

        assert!(
            helpers.iter().any(|helper| matches!(
                helper,
                bray_ir::MirHelperReference::Cleanup {
                    phase: bray_ir::MirCleanupPhase::LifecycleResolution,
                    ..
                }
            )),
            "synchronous disposal ends the result without a frame"
        );

        assert!(
            mir.operations().iter().any(|operation| matches!(
                operation.kind(),
                MirOperationKind::Async(bray_ir::MirAsyncOperation::ComposeAwaitedFrame { .. })
            )),
            "{observation} must remain reachable after task construction: {mir:?}"
        );

        assert!(
            mir.operations().iter().any(|operation| matches!(
                operation.kind(),
                MirOperationKind::Async(bray_ir::MirAsyncOperation::CommitAwaitedCompletion { .. })
            )),
            "{observation} must resume and transfer its result: {mir:?}"
        );
    }
}

#[test]
fn run_result_retains_implicit_panic_report_cleanup() {
    for (result_type, lifecycle) in [
        ("RunResult<unit>", true),
        ("Result<unit, unit>", false),
        ("Result<unit, PanicReport>", true),
    ] {
        for body in ["_ = await pending();", "let result = await pending();"] {
            let application = compilation(&format!(
                r#"
                module app;

                @link(name = "native")
                @symbol(name = "pending")
                extern async func pending() -> {result_type};

                async func caller()
                {{
                    {body}
                }}
            "#
            ));

            assert!(
                !application.check_diagnostics().has_errors(),
                "{:?}",
                application.check_diagnostics()
            );

            let lowered = crate::test_support::source_function_lowering(&application, "caller");

            let mir = lowered_mir(&lowered);

            let completion = mir
                .operations()
                .iter()
                .find(|operation| {
                    matches!(
                        operation.kind(),
                        MirOperationKind::Async(bray_ir::MirAsyncOperation::CommitAwaitedCompletion { .. })
                    )
                })
                .expect("await commits its completed value");

            let completed_type = completion
                .result()
                .map(|value| mir.value(value).expect("completed value belongs to the MIR").ty());

            for (phase, required) in [
                (bray_ir::MirCleanupPhase::LifecycleResolution, lifecycle),
                (bray_ir::MirCleanupPhase::TaskCancellation, false),
            ] {
                assert_eq!(
                    mir.operations().iter().any(|operation| matches!(operation.kind(),
                        MirOperationKind::Cleanup { phase: actual, place, .. }
                            if *actual == phase && Some(place.ty()) == completed_type
                    )),
                    required,
                    "{result_type}: {body}, {phase:?}"
                );
            }
        }
    }
}

#[test]
fn await_takes_the_child_outcome_before_cancellation_and_cleans_its_result() {
    let application = compilation(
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
        async func caller() -> Guard
        {
            return await child();
        }
        "#,
    );

    let lowered = crate::test_support::source_function_lowering(&application, "caller");

    let mir = lowered_mir(&lowered);

    let resumed = mir
        .block(
            mir.frame_descriptor()
                .expect("fixture `frame_descriptor` call must succeed")
                .states()[1]
                .entry(),
        )
        .expect("fixture MIR block must exist");

    let committed = resumed
        .operations()
        .iter()
        .find_map(|id| {
            let operation = mir.operation(*id).expect("fixture MIR operation must exist");

            matches!(
                operation.kind(),
                MirOperationKind::Async(bray_ir::MirAsyncOperation::CommitAwaitedCompletion { .. })
            )
            .then(|| operation.result().expect("child completion produces its value"))
        })
        .expect("resume must take the child outcome");

    assert!(!resumed.operations().iter().any(|id| matches!(
        mir.operation(*id).expect("fixture MIR operation must exist").kind(),
        MirOperationKind::Async(bray_ir::MirAsyncOperation::ObserveFrameCancellation)
    )));

    let MirTerminatorKind::CheckCallOutcome { completed, .. } = resumed.terminator().kind() else {
        panic!("child panic and cancellation must transfer before checking a new request");
    };

    assert_eq!(completed.arguments(), [MirOperand::Value(committed)]);

    let completed = mir.block(completed.target()).expect("fixture MIR block must exist");

    let [child_result] = completed.parameters() else {
        panic!("normal resumption receives the committed child value");
    };

    let (store_index, result) = completed
        .operations()
        .iter()
        .enumerate()
        .find_map(
            |(index, id)| match mir.operation(*id).expect("fixture MIR operation must exist").kind() {
                MirOperationKind::Store { destination, value: MirOperand::Value(value), .. }
                    if value == child_result =>
                {
                    Some((index, destination.storage()))
                }
                _ => None,
            },
        )
        .expect("the completed result must become an initialized cleanup owner");

    let cancellation_index = completed
        .operations()
        .iter()
        .position(|id| {
            matches!(
                mir.operation(*id).expect("fixture MIR operation must exist").kind(),
                MirOperationKind::Async(bray_ir::MirAsyncOperation::ObserveFrameCancellation)
            )
        })
        .expect("normal resumption observes cancellation");

    assert!(
        store_index < cancellation_index,
        "the actual completed value owns cleanup before a new request"
    );

    let MirTerminatorKind::Branch { then_edge, .. } = completed.terminator().kind() else {
        panic!("completed await observes cancellation before source continuation");
    };

    let mut pending = vec![then_edge.target()];
    let mut seen = std::collections::BTreeSet::new();
    let mut disposes_result = false;

    while let Some(id) = pending.pop() {
        if !seen.insert(id) {
            continue;
        }

        let block = mir.block(id).expect("fixture MIR block must exist");

        disposes_result |= block.operations().iter().any(|id| {
            matches!(
                mir.operation(*id).expect("fixture `iter` call must succeed").kind(),
                MirOperationKind::Cleanup { phase: bray_ir::MirCleanupPhase::LifecycleResolution, place, .. }
                    if place.storage() == result
            )
        });

        block.terminator().kind().for_each_successor(|target| pending.push(target));
    }

    assert!(disposes_result, "cancelled await must dispose its transferred result");
}

#[test]
fn unfinished_arrays_of_nullable_elements_end_their_elements_on_cancellation() {
    let application = compilation(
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

        async func collect()
        {
            let guards: [Guard?; 2] = [each index in 0..2 { yield await child(); }];
        }
        "#,
    );

    assert!(
        !application.check_diagnostics().has_errors(),
        "{:?}",
        application.check_diagnostics()
    );

    let result = crate::test_support::source_function_lowering(&application, "collect");

    let mir = lowered_mir(&result);

    let values = application.semantic_value_store().expect("semantic values must be available");

    assert!(mir.operations().iter().any(|operation| matches!(operation.kind(),
        MirOperationKind::Cleanup { phase: bray_ir::MirCleanupPhase::LifecycleResolution, place, .. }
            if matches!(place.projections().last().map(|projection| projection.kind()), Some(bray_ir::MirProjectionKind::Index(_)))
                && matches!(values.type_data(place.ty()), bray_symbols::TypeData::Nullable(_)))));
}

#[test]
fn completed_frame_result_has_its_own_cleanup_state() {
    let application = compilation(
        r#"
        module app;

        struct Guard
        {
            destruct() {}
        }

        async func produce() -> Guard
        {
            return Guard {};
        }
        "#,
    );

    assert!(
        application.check_diagnostics().is_empty(),
        "{:?}",
        application.check_diagnostics()
    );

    let result = crate::test_support::source_function_lowering(&application, "produce");

    let mir = lowered_mir(&result);

    let frame = mir.frame_descriptor().expect("producer has a protected frame");

    let state = frame.completion_state().expect("owned result needs abandonment cleanup");

    let completion = frame
        .states()
        .iter()
        .find(|entry| entry.state() == state)
        .expect("fixture lookup must find its expected value");

    let (storage, _) = mir
        .storages_with_ids()
        .find(|(_, storage)| matches!(storage.kind(), bray_ir::MirStorageKind::FrameCompletion))
        .expect("the frame keeps its completed result");

    assert!(
        matches!(mir.block(completion.entry()).expect("fixture MIR block must exist").terminator().kind(),
        MirTerminatorKind::ContinueCleanup(edge) if edge.phase() == bray_ir::MirCleanupPhase::LifecycleResolution)
    );

    assert!(mir.operations().iter().any(|operation| matches!(operation.kind(),
        MirOperationKind::Cleanup { phase: bray_ir::MirCleanupPhase::LifecycleResolution, place, .. }
            if place.storage() == storage)));
}

#[test]
fn completed_result_cleanup_retains_its_separate_execution_phase() {
    let application = compilation(
        r#"
        module app;

        struct Guard
            requires(same_thread_execution())
        {
            destruct()
                requires(same_thread_execution())
            {
            }
        }

        async func produce() -> Guard
        {
            return Guard {};
        }
        "#,
    );

    assert!(
        application.check_diagnostics().is_empty(),
        "{:?}",
        application.check_diagnostics()
    );

    let result = crate::test_support::source_function_lowering(&application, "produce");

    let frame = lowered_mir(&result)
        .frame_descriptor()
        .expect("fixture `frame_descriptor` call must succeed");

    let completion = frame.completion_state().expect("fixture `completion_state` call must succeed");

    assert!(frame.states()[0].retention().lane_requirements().is_empty());

    let cleanup = frame
        .states()
        .iter()
        .find(|state| state.state() == completion)
        .expect("fixture lookup must find its expected value");

    assert!(cleanup.retention().is_completion_cleanup());

    assert!(
        cleanup.retention().lane_requirements().is_empty(),
        "concrete lifecycle realization owns this requirement"
    );
}

#[test]
fn an_awaited_call_keeps_its_promises_and_forgets_what_it_may_change() {
    for (outer, accepted) in [
        // What the callee promises holds once the body awaits it.
        (
            "mut async func outer() ensures(self.length == 0) { self.length = 5; await self.reset(); }",
            true,
        ),
        (
            "async func outer() -> bool ensures(result) { let mut counter: Counter = { length = 1 }; return await counter.check(); }",
            true,
        ),
        // The awaited call may change what it borrows, beyond what it promises.
        (
            "mut async func outer() ensures(self.length == 5) { self.length = 5; await self.clear(); }",
            false,
        ),
    ] {
        let source = format!(
            r#"
            module app;

            struct Counter
            {{
                mut length: usize;
            }}

            impl Counter
            {{
                mut async func reset() ensures(self.length == 0) {{ self.length = 0; }}
                mut async func clear() {{ self.length = 0; }}
                mut async func check() -> bool ensures(result) {{ return true; }}
                {outer}
            }}
            "#
        );

        let compilation = compilation(&source);

        bray_testing::assert_goal_state_diagnostic_outcome(
            compilation.check_diagnostics(),
            (!accepted).then_some(bray_diagnostics::DiagnosticKind::CheckingPostconditionNotProven),
            &source,
        );
    }
}

#[test]
fn a_task_stays_on_its_thread_while_cleanup_waits_for_an_async_finalizer() {
    let application = compilation(
        r#"
        module app;
        @link(name = "native")
        @symbol(name = "pause")
        extern async func pause();
        struct Owner
        {
            value: u32;
            async finalize() { await pause(); }
        }
        async func caller()
        {
            let owner = Owner { value = 1 };

            await pause();
        }
        "#,
    );

    assert!(
        !application.check_diagnostics().has_errors(),
        "{:?}",
        application.check_diagnostics()
    );

    let lowered = crate::test_support::source_function_lowering(&application, "caller");
    let mir = lowered_mir(&lowered);
    let frame = mir.frame_descriptor().expect("an async function has a frame");
    let mut waits = Vec::new();
    let mut awaits = Vec::new();

    for block in mir.blocks() {
        for id in block.operations() {
            let operation = mir.operation(*id).expect("a block's operation exists");

            if let Some(retention) = operation
                .kind()
                .cleanup_collection()
                .and_then(|collection| collection.retention())
            {
                waits.push(retention.stays_on_one_thread());
            }
        }

        if let MirTerminatorKind::Suspend { resume_state, .. } = block.terminator().kind() {
            let state = frame
                .states()
                .iter()
                .find(|state| state.state() == *resume_state)
                .expect("a suspension resumes in a state of its frame");

            awaits.push(state.retention().stays_on_one_thread());
        }
    }

    assert!(!waits.is_empty() && waits.iter().all(|pinned| *pinned), "{waits:?}");
    assert!(awaits.contains(&false), "the await of `pause` can change thread: {awaits:?}");
}
