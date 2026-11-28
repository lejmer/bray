use std::cell::Cell;
use std::sync::Arc;

use bray_runtime_abi::{
    NativeActivationDescriptor, NativeCleanupStorageShape, NativeFrameAffinity, NativeFrameExit,
    NativeFrameProgress, NativeFrameProgressKind, NativeFrameState, NativeLaneRequirements,
    NativeRunState, NativeRuntimeConfiguration, NativeRuntimeStatus,
};

use crate::native::{activation, fixtures, implementation, state};
use crate::report_provider;
use crate::{TaskExecutionContext, context};

use crate::event::Resources;

thread_local! {
    static CALLBACK_ADMISSION: Cell<Option<bray_runtime_abi::NativeTaskHandle>> = const { Cell::new(None) };
}

#[test]
fn cancellation_before_dispatch_is_idempotent_and_does_not_publish_completion() {
    let _isolation = state::test_runtime_isolation();

    startup();

    let task = start();

    assert!(task.cancellation().request());
    assert!(!task.cancellation().request());
    assert_eq!(fixtures::snapshot(&task).phase, 1);
    assert!(task.cancellation().observation().requested());

    finish(&task);
    assert!(!task.cancellation().request());
    assert!(!task.cancellation().is_requested());
    drop(task);

    assert_eq!(
        implementation::bray_runtime_execution_shutdown(),
        NativeRuntimeStatus::SUCCESS
    );
}

#[test]
fn cancellation_requested_by_a_running_callback_survives_dispatch_release() {
    let _isolation = state::test_runtime_isolation();

    extern "C-unwind" fn request(output: &mut NativeFrameProgress, context: usize) {
        let current = crate::current_task_execution_context().expect("producer has a task context");

        assert!(current.cancellation().request());
        assert!(!current.cancellation().request());
        suspend(output, context);
    }

    startup();

    let task = start_with_resume(request);

    assert_eq!(
        implementation::bray_runtime_main_thread_lane_drive(),
        NativeRuntimeStatus::SUCCESS
    );

    assert_eq!(fixtures::snapshot(&task).phase, 1);
    assert!(task.cancellation().is_requested());

    finish(&task);
    drop(task);

    assert_eq!(
        implementation::bray_runtime_execution_shutdown(),
        NativeRuntimeStatus::SUCCESS
    );
}

#[test]
fn nested_native_shields_preserve_requests_until_the_outer_leave() {
    let _isolation = state::test_runtime_isolation();

    startup();

    let task = start();

    assert_eq!(
        implementation::bray_runtime_main_thread_lane_drive(),
        NativeRuntimeStatus::SUCCESS
    );

    let outer = task.cancellation().shield();
    let inner = task.cancellation().shield();

    assert!(task.cancellation().request());
    assert!(task.cancellation().observation().requested());
    assert!(!task.cancellation().is_requested());
    assert_eq!(fixtures::snapshot(&task).phase, 1);

    assert_eq!(
        implementation::bray_runtime_main_thread_lane_drive(),
        NativeRuntimeStatus::PENDING
    );

    drop(inner);
    assert!(!task.cancellation().is_requested());

    assert_eq!(
        implementation::bray_runtime_main_thread_lane_drive(),
        NativeRuntimeStatus::PENDING
    );

    drop(outer);
    assert!(task.cancellation().is_requested());

    finish(&task);
    drop(task);

    assert_eq!(
        implementation::bray_runtime_execution_shutdown(),
        NativeRuntimeStatus::SUCCESS
    );
}

#[test]
fn terminal_delivery_between_registration_and_suspension_retains_the_wake() {
    let _isolation = state::test_runtime_isolation();

    extern "C-unwind" fn register_then_resolve(output: &mut NativeFrameProgress, context: usize) {
        if let Some(handle) = CALLBACK_ADMISSION.take() {
            let parent = crate::current_task_execution_context()
                .expect("producer retains its parent context");

            let child = fixtures::task(handle);

            assert_eq!(
                report_provider::bray_runtime_task_control_wait(
                    child.reference(),
                    parent
                        .native_owner()
                        .expect("Source native task is retained")
                        .reference(),
                    0
                ),
                NativeRuntimeStatus::PENDING
            );

            finish(&child);
        }

        suspend(output, context);
    }

    startup();

    let child = start();

    CALLBACK_ADMISSION.set(Some(child.reference().task()));

    let parent = start_with_resume(register_then_resolve);

    for _ in 0..2 {
        assert_eq!(
            implementation::bray_runtime_main_thread_lane_drive(),
            NativeRuntimeStatus::SUCCESS
        );
    }

    assert_eq!(fixtures::snapshot(&parent).phase, 1);
    assert!(!parent.cancellation().is_requested());

    assert_eq!(
        implementation::bray_runtime_main_thread_lane_drive(),
        NativeRuntimeStatus::SUCCESS
    );

    assert_eq!(
        implementation::bray_runtime_main_thread_lane_drive(),
        NativeRuntimeStatus::PENDING
    );

    finish(&parent);
    drop(parent);
    drop(child);

    assert_eq!(
        implementation::bray_runtime_execution_shutdown(),
        NativeRuntimeStatus::SUCCESS
    );
}

#[test]
fn committed_delivery_prevents_an_unpopped_waiter_from_withdrawing() {
    let _isolation = state::test_runtime_isolation();

    extern "C" fn reenter_dispatch(identity: u64) {
        let Some(waiter) = CALLBACK_ADMISSION.take() else {
            return;
        };

        assert_ne!(identity, waiter.raw());

        let parent = fixtures::task(waiter);

        // Another notification is already committed to this parent. Its
        // registration must survive this attempted resumption until its pop.
        let (status, _) = dispatch(
            &parent,
            reenter_dispatch,
            &mut bray_runtime_abi::NativeWorkerFailure::default(),
        );

        assert_eq!(status, NativeRuntimeStatus::PENDING.code());
        assert_eq!(fixtures::snapshot(&parent).phase, 1);

        let shield = parent.cancellation().shield();

        let mut failure = bray_runtime_abi::NativeWorkerFailure {
            stage: 1,
            category: 1,
            native_code: 0,
        };

        let (status, _) = dispatch(&parent, reenter_dispatch, &mut failure);

        assert_eq!(status, NativeRuntimeStatus::PENDING.code());
        assert_eq!(fixtures::snapshot(&parent).phase, 1);

        assert_eq!(
            failure.stage, 1,
            "an unacquired dispatch cannot consume failure"
        );

        drop(shield);
    }

    startup();

    let child = start();
    let parents = [start(), start()];

    for _ in 0..3 {
        assert_eq!(
            implementation::bray_runtime_main_thread_lane_drive(),
            NativeRuntimeStatus::SUCCESS
        );
    }

    for parent in &parents {
        assert_eq!(
            report_provider::bray_runtime_task_control_wait(
                child.reference(),
                parent.reference(),
                0
            ),
            NativeRuntimeStatus::PENDING
        );
    }

    CALLBACK_ADMISSION.set(Some(parents[0].reference().task()));
    assert!(child.cancellation().request());
    drive_with_wake(&child, reenter_dispatch);
    assert!(CALLBACK_ADMISSION.get().is_none());

    for parent in &parents {
        finish(parent);
    }

    finish(&child);
    drop(parents);
    drop(child);

    assert_eq!(
        implementation::bray_runtime_execution_shutdown(),
        NativeRuntimeStatus::SUCCESS
    );
}

#[test]
fn unobserved_retirement_does_not_claim_the_parents_wait_link() {
    let _isolation = state::test_runtime_isolation();

    startup();

    let child = start();
    let parent = start();

    for _ in 0..2 {
        assert_eq!(
            implementation::bray_runtime_main_thread_lane_drive(),
            NativeRuntimeStatus::SUCCESS
        );
    }

    assert_eq!(
        report_provider::bray_runtime_task_control_wait(child.reference(), parent.reference(), 1),
        NativeRuntimeStatus::PENDING
    );

    assert_eq!(
        report_provider::bray_runtime_task_control_wait(child.reference(), parent.reference(), 0),
        NativeRuntimeStatus::PENDING
    );

    finish(&child);
    finish(&parent);
    drop(child);
    drop(parent);

    assert_eq!(
        implementation::bray_runtime_execution_shutdown(),
        NativeRuntimeStatus::SUCCESS
    );
}

#[test]
fn resumption_withdraws_head_middle_and_tail_links_before_reusing_the_owner() {
    let _isolation = state::test_runtime_isolation();

    startup();

    let first = start();
    let second = start();
    let parents = [start(), start(), start(), start()];

    for _ in 0..6 {
        assert_eq!(
            implementation::bray_runtime_main_thread_lane_drive(),
            NativeRuntimeStatus::SUCCESS
        );
    }

    for parent in &parents {
        assert_eq!(
            report_provider::bray_runtime_task_control_wait(
                first.reference(),
                parent.reference(),
                0
            ),
            NativeRuntimeStatus::PENDING
        );
    }

    // Remove a middle link, the tail and the head. Every released owner can
    // immediately wait on a different child, while the remaining link delivers.
    for index in [2, 0, 3] {
        assert_eq!(
            implementation::bray_runtime_wake(parents[index].reference().task()),
            NativeRuntimeStatus::SUCCESS
        );

        assert_eq!(
            implementation::bray_runtime_main_thread_lane_drive(),
            NativeRuntimeStatus::SUCCESS
        );

        assert_eq!(
            report_provider::bray_runtime_task_control_wait(
                second.reference(),
                parents[index].reference(),
                0
            ),
            NativeRuntimeStatus::PENDING
        );
    }

    finish(&first);
    finish(&second);

    for parent in &parents {
        finish(parent);
    }

    drop(parents);
    drop(first);
    drop(second);

    assert_eq!(
        implementation::bray_runtime_execution_shutdown(),
        NativeRuntimeStatus::SUCCESS
    );
}

#[test]
fn committed_delivery_retains_the_cell_after_reentrant_source_resolution() {
    let _isolation = state::test_runtime_isolation();

    extern "C" fn resolve_during_wake(identity: u64) {
        let handle =
            bray_runtime_abi::NativeTaskHandle::new(identity).expect("waiter identity is live");

        let task = fixtures::task(handle);

        finish(&task);
        drop(task);

        let replacement = implementation::bray_runtime_task_allocation()
            .task()
            .expect("callback can admit another task");

        // A task handle is its stable cell address. The committed delivery still
        // retains the waiter's cell, so this admission must use other storage.
        assert_ne!(replacement.raw(), identity);
        CALLBACK_ADMISSION.set(Some(replacement));
    }

    startup();
    CALLBACK_ADMISSION.set(None);

    let child = start();
    let parent = start();
    let parent_handle = parent.reference().task();

    for _ in 0..2 {
        assert_eq!(
            implementation::bray_runtime_main_thread_lane_drive(),
            NativeRuntimeStatus::SUCCESS
        );
    }

    assert_eq!(
        report_provider::bray_runtime_task_control_wait(child.reference(), parent.reference(), 0),
        NativeRuntimeStatus::PENDING
    );

    drop(parent);
    assert!(child.cancellation().request());
    drive_with_wake(&child, resolve_during_wake);

    let replacement = implementation::bray_runtime_task_allocation()
        .task()
        .expect("returned delivery releases its last cell reference");

    // Returning the delivery releases the last cell reference. The next admission
    // reuses that storage, and its generation keeps the old reference stale.
    assert_eq!(replacement, parent_handle);
    assert!(implementation::bray_runtime_task_destruction(replacement).is_success());

    let admitted = CALLBACK_ADMISSION
        .take()
        .expect("callback records its temporary admission");

    assert!(implementation::bray_runtime_task_destruction(admitted).is_success());

    finish(&child);
    drop(child);

    assert_eq!(
        implementation::bray_runtime_execution_shutdown(),
        NativeRuntimeStatus::SUCCESS
    );
}

// Exercise the Source task-control boundary with a deliberately reentrant wake
// service. The complete retained Source resource owns the native callback context.
fn dispatch(
    task: &Arc<Resources>,
    wake: extern "C" fn(u64),
    failure: &mut bray_runtime_abi::NativeWorkerFailure,
) -> (u32, NativeFrameProgress) {
    thread_local! { static WAKE: Cell<Option<extern "C" fn(u64)>> = const { Cell::new(None) }; }

    extern "C" fn invoke(invocation: &mut bray_runtime_abi::NativeActivationInvocation<'_>) {
        activation::invoke_producer(invocation);
    }

    extern "C" fn ready(invocation: &mut bray_runtime_abi::NativeActivationInvocation<'_>) {
        invocation.admission = 0;
    }

    extern "C" fn transfer(
        _: &bray_runtime_abi::NativeActivationExecution,
        unused: &mut bray_runtime_abi::NativeReportRecords,
        incidents: &mut bray_runtime_abi::NativeReportRecords,
    ) {
        assert_eq!(
            incidents.count, 0,
            "these cancellation callbacks emit no incidents"
        );

        let records = std::mem::take(unused);

        drop(crate::outgoing::OutgoingRecords::from_parts(
            records.head,
            records.tail,
            records.count,
        ));
    }

    extern "C" fn deliver(reference: &bray_runtime_abi::NativeTaskReference, _: u32) -> u32 {
        WAKE.get().expect("dispatch retains its wake service")(reference.task().raw());

        0
    }

    extern "C" fn cancel_wait() {}

    let previous = WAKE.replace(Some(wake));

    let services = bray_runtime_abi::NativeTaskDispatchServices {
        invoke,
        ready,
        transfer,
        wake: deliver,
        cancel_wait,
    };

    let thread =
        crate::bootstrap::current_runtime_thread().expect("fixture retains its Main attachment");

    let lane = crate::ExecutionLane::new(
        crate::ExecutionLanePlacement::MainThread(thread.id()),
        crate::ExecutionWorkload::Cooperative,
    );

    let context = TaskExecutionContext::source(
        Arc::clone(task),
        bray_runtime_model::ProtectedFrameStateId::new(fixtures::snapshot(task).execution.state),
        lane,
    );

    let mut progress = NativeFrameProgress::new(NativeFrameProgressKind::RUNTIME_FAILURE, 0, 0);
    let mut execution = bray_runtime_abi::NativeActivationExecution::default();

    let status = context::with_task_execution_context(context, || {
        report_provider::bray_runtime_task_control_dispatch(
            task.reference(),
            &services,
            failure,
            &mut progress,
            &mut execution,
        )
    });

    WAKE.set(previous);

    (status, progress)
}

fn drive_with_wake(task: &Arc<Resources>, wake: extern "C" fn(u64)) {
    let (status, progress) = dispatch(
        task,
        wake,
        &mut bray_runtime_abi::NativeWorkerFailure::default(),
    );

    assert_eq!(status, 1);
    assert_eq!(progress.kind(), NativeFrameProgressKind::CANCELLED);
}

fn startup() {
    assert_eq!(
        fixtures::startup(NativeRuntimeConfiguration::new(8, 1)),
        NativeRuntimeStatus::SUCCESS
    );
}

fn start() -> Arc<Resources> {
    start_with_resume(suspend)
}

fn start_with_resume(
    resume: extern "C-unwind" fn(&mut NativeFrameProgress, usize),
) -> Arc<Resources> {
    let frame = fixtures::admit(
        0,
        NativeActivationDescriptor {
            storage: NativeCleanupStorageShape::new([91; 32], 8, 8),
            header: 0,
            completion: 0,
            completion_bytes: 0,
            completion_align: 1,
            states: 2,
            state: frame_state,
            resume,
            cancel,
            broadcast,
            resolve,
            move_completion,
            destroy,
        },
    );

    let handle = implementation::bray_runtime_task_allocation()
        .task()
        .expect("fixture task admission succeeds");

    let mut outcome = bray_runtime_abi::NativeRunOutcome::new(NativeRunState::PENDING, 0);

    assert!(
        implementation::bray_runtime_task_start(
            handle,
            std::ptr::from_ref(&frame).addr(),
            &mut outcome
        )
        .is_success()
    );

    fixtures::task(handle)
}

fn finish(task: &Resources) {
    task.cancellation().request();

    assert_eq!(
        fixtures::observe(task.reference().task()).state(),
        NativeRunState::CANCELLED
    );

    assert!(fixtures::complete(task.reference().task()).is_success());
}

extern "C" fn frame_state(_: usize, _: u32, _: u32, _: usize) -> NativeFrameState {
    NativeFrameState::new(
        NativeFrameAffinity::MAIN_THREAD,
        NativeLaneRequirements::MAIN_THREAD,
    )
}

extern "C-unwind" fn suspend(output: &mut NativeFrameProgress, _: usize) {
    *output = NativeFrameProgress::new(NativeFrameProgressKind::SUSPENDED, 1, 0);
}

extern "C-unwind" fn cancel(output: &mut NativeFrameProgress, _: usize) {
    *output = NativeFrameProgress::new(NativeFrameProgressKind::CANCELLED, 0, 0);
}

extern "C-unwind" fn broadcast(_: &mut NativeFrameProgress, _: usize) {}
extern "C-unwind" fn resolve(_: &mut NativeFrameProgress, _: usize, _: NativeFrameExit) {}
extern "C-unwind" fn move_completion(_: usize, _: usize) {}
extern "C-unwind" fn destroy(_: usize) {}
