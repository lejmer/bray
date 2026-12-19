use std::sync::atomic::Ordering;
use std::time::Duration;

use bray_runtime_abi::{
    NativeActivationDescriptor, NativeCleanupStorageShape, NativeFrameExit, NativeFrameProgress,
    NativeFrameProgressKind, NativeInactiveFrame, NativeRunOutcome,
};

// Bray code reaches this through `std.run.blocking()`.
#[expect(unsafe_code, reason = "the bootstrap exports the blocking announcement with a by-value flag")]
unsafe extern "C" {
    safe fn bray_runtime_blocking_announcement(blocking: u8);
}

extern "C-unwind" fn ignore(_: usize) {}
extern "C-unwind" fn broadcast(_: &mut NativeFrameProgress, _: usize) {}
extern "C-unwind" fn completion(_: usize, _: usize) {}

extern "C-unwind" fn resolve(progress: &mut NativeFrameProgress, _: usize, _: NativeFrameExit) {
    *progress = NativeFrameProgress::new(NativeFrameProgressKind::COMPLETED, 0, 0);
}

fn frame(
    state: bray_runtime_abi::NativeFrameStateCallback,
    resume: bray_runtime_abi::NativeFrameResumeCallback,
) -> NativeInactiveFrame {
    super::fixtures::admit(
        0,
        NativeActivationDescriptor {
            storage: NativeCleanupStorageShape::new([92; 32], 8, 8),
            header: 0,
            completion: 0,
            completion_bytes: 8,
            completion_align: 8,
            states: 2,
            state,
            resume,
            cancel: resume,
            broadcast,
            resolve,
            move_completion: completion,
            destroy: ignore,
        },
    )
}

#[test]
fn concurrent_first_demands_share_one_worker_owner() {
    use crate::native::{export, fixtures, state};

    use bray_runtime_abi::{
        NativeFrameAffinity, NativeFrameState, NativeLaneRequirements, NativeRunState, NativeRuntimeConfiguration,
    };

    use std::collections::BTreeSet;
    use std::sync::{Barrier, Mutex};

    static THREADS: Mutex<BTreeSet<u64>> = Mutex::new(BTreeSet::new());

    extern "C" fn requirements(_: usize, _: u32, _: u32, _: usize) -> NativeFrameState {
        NativeFrameState::new(NativeFrameAffinity::MOVABLE, NativeLaneRequirements::NONE)
    }

    extern "C-unwind" fn resume(progress: &mut NativeFrameProgress, _: usize) {
        THREADS.lock().expect("fixture thread set is available").insert(
            crate::bootstrap::current_runtime_thread()
                .expect("worker retains its attachment")
                .id()
                .raw(),
        );

        *progress = NativeFrameProgress::new(NativeFrameProgressKind::COMPLETED, 0, 0);
    }

    let _isolation = crate::native::test_runtime_isolation();

    THREADS.lock().expect("fixture thread set is available").clear();

    assert!(fixtures::startup(NativeRuntimeConfiguration::new(8, 1)).is_success());

    let owner = state::retain_current_runtime()
        .expect("owner query succeeds")
        .expect("Main owns its execution");

    let barrier = Barrier::new(8);

    std::thread::scope(|scope| {
        let mut joins = Vec::new();

        for _ in 0..8 {
            let owner = &owner;
            let barrier = &barrier;

            joins.push(scope.spawn(move || {
                barrier.wait();

                let ((), status) = state::with_cleanup_runtime(owner, || {
                    let task = export::bray_runtime_task_allocation()
                        .task()
                        .expect("concurrent task admission succeeds");

                    let token = frame(requirements, resume);
                    let mut outcome = NativeRunOutcome::new(NativeRunState::PENDING, 0);

                    assert!(
                        export::bray_runtime_task_start(task, std::ptr::from_ref(&token).addr(), &mut outcome)
                            .is_success()
                    );

                    assert_eq!(fixtures::observe(task).state(), NativeRunState::COMPLETED);
                    assert!(fixtures::complete(task).is_success());
                })
                .expect("the actual retained owner admits its cleanup scope");

                assert!(status.is_success());
            }));
        }

        for join in joins {
            join.join().expect("concurrent native entry finishes");
        }
    });

    assert_eq!(THREADS.lock().expect("fixture thread set is available").len(), 1);

    drop(owner);
    assert!(export::bray_runtime_execution_shutdown().is_success());
}

#[test]
fn exact_thread_tasks_keep_their_worker_until_resolution() {
    use crate::native::{export, fixtures};

    use bray_runtime_abi::{
        NativeFrameAffinity, NativeFrameState, NativeLaneRequirements, NativeRunState, NativeRuntimeConfiguration,
        NativeTaskHandle,
    };

    use std::sync::atomic::AtomicU64;

    static CHILD: AtomicU64 = AtomicU64::new(0);
    static ORIGIN: AtomicU64 = AtomicU64::new(0);
    static RESUMES: AtomicU64 = AtomicU64::new(0);

    extern "C" fn requirements(_: usize, _: u32, _: u32, _: usize) -> NativeFrameState {
        NativeFrameState::new(NativeFrameAffinity::ORIGIN_THREAD, NativeLaneRequirements::NONE)
    }

    extern "C" fn movable(_: usize, _: u32, _: u32, _: usize) -> NativeFrameState {
        NativeFrameState::new(NativeFrameAffinity::MOVABLE, NativeLaneRequirements::NONE)
    }

    extern "C-unwind" fn child(progress: &mut NativeFrameProgress, _: usize) {
        let thread = crate::bootstrap::current_runtime_thread()
            .expect("the worker remains attached")
            .id()
            .raw();

        assert_eq!(thread, ORIGIN.load(Ordering::Acquire));

        *progress = if RESUMES.fetch_add(1, Ordering::AcqRel) == 0 {
            NativeFrameProgress::new(NativeFrameProgressKind::YIELDED, 1, 0)
        } else {
            NativeFrameProgress::new(NativeFrameProgressKind::COMPLETED, 1, 0)
        };
    }

    extern "C-unwind" fn parent(progress: &mut NativeFrameProgress, _: usize) {
        ORIGIN.store(
            crate::bootstrap::current_runtime_thread()
                .expect("parent retains its worker attachment")
                .id()
                .raw(),
            Ordering::Release,
        );

        let task = export::bray_runtime_task_allocation()
            .task()
            .expect("the independent exact-thread task is admitted");

        let token = frame(requirements, child);
        let mut outcome = NativeRunOutcome::new(NativeRunState::PENDING, 0);

        assert!(export::bray_runtime_task_start(task, std::ptr::from_ref(&token).addr(), &mut outcome).is_success());

        CHILD.store(task.raw(), Ordering::Release);

        *progress = NativeFrameProgress::new(NativeFrameProgressKind::COMPLETED, 0, 0);
    }

    let _isolation = crate::native::test_runtime_isolation();

    CHILD.store(0, Ordering::Relaxed);
    ORIGIN.store(0, Ordering::Relaxed);
    RESUMES.store(0, Ordering::Relaxed);

    assert!(fixtures::startup(NativeRuntimeConfiguration::new(1, 1)).is_success());

    let parent_task = export::bray_runtime_task_allocation().task().expect("the parent is admitted");

    let mut admitted = NativeRunOutcome::new(NativeRunState::PENDING, 0);

    assert!(
        export::bray_runtime_task_start(parent_task, std::ptr::from_ref(&frame(movable, parent)).addr(), &mut admitted)
            .is_success()
    );

    let deadline = std::time::Instant::now() + Duration::from_secs(5);

    let child = loop {
        if let Some(child) = NativeTaskHandle::new(CHILD.load(Ordering::Acquire))
            && fixtures::poll(&fixtures::task(child)).state() == NativeRunState::COMPLETED
        {
            break child;
        }

        assert!(
            std::time::Instant::now() < deadline,
            "the exact-thread child must resume on its original worker"
        );

        std::thread::yield_now();
    };

    assert_eq!(RESUMES.load(Ordering::Acquire), 2);

    assert_eq!(fixtures::observe(parent_task).state(), NativeRunState::COMPLETED);

    for task in [child, parent_task] {
        assert!(fixtures::complete(task).is_success());
    }

    assert!(export::bray_runtime_execution_shutdown().is_success());
}

#[test]
fn blocked_worker_hands_its_movable_tasks_to_another_worker() {
    use crate::native::{export, fixtures};

    use bray_runtime_abi::{
        NativeFrameAffinity, NativeFrameState, NativeLaneRequirements, NativeRunState, NativeRuntimeConfiguration,
    };

    use std::sync::atomic::AtomicBool;

    static RELEASED: AtomicBool = AtomicBool::new(false);

    extern "C" fn movable(_: usize, _: u32, _: u32, _: usize) -> NativeFrameState {
        NativeFrameState::new(NativeFrameAffinity::MOVABLE, NativeLaneRequirements::NONE)
    }

    // Without the announcement, the only worker would wait here for a task that can't run.
    extern "C-unwind" fn blocked(progress: &mut NativeFrameProgress, _: usize) {
        bray_runtime_blocking_announcement(1);

        let deadline = std::time::Instant::now() + Duration::from_secs(5);

        while !RELEASED.load(Ordering::Acquire) {
            assert!(
                std::time::Instant::now() < deadline,
                "another worker must run the releasing task"
            );

            std::thread::yield_now();
        }

        bray_runtime_blocking_announcement(0);

        *progress = NativeFrameProgress::new(NativeFrameProgressKind::COMPLETED, 0, 0);
    }

    extern "C-unwind" fn release(progress: &mut NativeFrameProgress, _: usize) {
        RELEASED.store(true, Ordering::Release);

        *progress = NativeFrameProgress::new(NativeFrameProgressKind::COMPLETED, 0, 0);
    }

    let _isolation = crate::native::test_runtime_isolation();

    RELEASED.store(false, Ordering::Relaxed);

    assert!(fixtures::startup(NativeRuntimeConfiguration::new(2, 1)).is_success());

    let mut tasks = Vec::new();

    for resume in [
        blocked as bray_runtime_abi::NativeFrameResumeCallback,
        release,
    ] {
        let task = export::bray_runtime_task_allocation().task().expect("the task is admitted");
        let mut outcome = NativeRunOutcome::new(NativeRunState::PENDING, 0);

        assert!(
            export::bray_runtime_task_start(task, std::ptr::from_ref(&frame(movable, resume)).addr(), &mut outcome)
                .is_success()
        );

        tasks.push(task);
    }

    for task in tasks {
        assert_eq!(fixtures::observe(task).state(), NativeRunState::COMPLETED);
        assert!(fixtures::complete(task).is_success());
    }

    assert!(export::bray_runtime_execution_shutdown().is_success());
}
