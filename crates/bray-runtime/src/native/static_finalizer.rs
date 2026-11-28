use crate::incident::OwnedCleanupIncident;

pub(crate) fn run_static_finalizer(
    task: bray_runtime_abi::NativeTaskHandle,
    frame: bray_runtime_abi::NativeInactiveFrame,
    resolve: bray_runtime_abi::NativeStaticFinalizerResolveCallback,
) -> [Option<OwnedCleanupIncident>; 4] {
    use bray_runtime_abi::{NativeRootHandle, NativeRunState};

    let mut rejected = bray_runtime_abi::NativeRunOutcome::new(NativeRunState::COMPLETED, 0);
    let address = std::ptr::from_ref(&frame).addr();

    if !super::export::bray_runtime_task_start(task, address, &mut rejected).is_success() {
        let status = super::export::bray_runtime_task_destruction(task);

        assert!(
            status.is_success(),
            "rejected finalizer admission releases its unstarted Source claim"
        );

        let incident = OwnedCleanupIncident::outcome(rejected)
            .unwrap_or_else(OwnedCleanupIncident::runtime_failure);

        let [broadcast, resolution] = dispose_inactive(frame);

        return [Some(incident), broadcast, resolution, None];
    }

    let root =
        NativeRootHandle::new(task.raw()).expect("an allocated Source claim has a nonzero handle");

    let mut outcome = super::export::bray_runtime_root_terminal_observation(root);

    let [first, second, third] = match outcome.state() {
        NativeRunState::COMPLETED => {
            crate::product::collect_finalizer_incidents(|incident, destination| {
                resolve(outcome.payload(), (&raw mut *incident).addr(), destination)
            })
        }
        NativeRunState::PANICKED => [
            Some(OwnedCleanupIncident::report_owner(outcome.take_report())),
            None,
            None,
        ],
        NativeRunState::CANCELLED | NativeRunState::PENDING | NativeRunState::RUNTIME_FAILURE => {
            [Some(OwnedCleanupIncident::runtime_failure()), None, None]
        }
        _ => [Some(OwnedCleanupIncident::runtime_failure()), None, None],
    };

    let resolution = (!super::export::bray_runtime_root_completion_resolution(root).is_success())
        .then(OwnedCleanupIncident::runtime_failure);

    [first, second, third, resolution]
}

fn dispose_inactive(
    frame: bray_runtime_abi::NativeInactiveFrame,
) -> [Option<OwnedCleanupIncident>; 2] {
    type Invoke = for<'a> extern "C" fn(&mut bray_runtime_abi::NativeActivationInvocation<'a>);

    #[expect(
        unsafe_code,
        reason = "Source consumes the retained inactive finalizer through its lifecycle ABI"
    )]
    unsafe extern "C" {
        safe fn bray_runtime_inactive_frame_broadcast(
            frame: &bray_runtime_abi::NativeInactiveFrame,
            invoke: Invoke,
            ready: Invoke,
            outcome: &mut bray_runtime_abi::NativeRunOutcome,
        );
        safe fn bray_runtime_inactive_frame_resolution(
            frame: &bray_runtime_abi::NativeInactiveFrame,
            invoke: Invoke,
            ready: Invoke,
            outcome: &mut bray_runtime_abi::NativeRunOutcome,
        );
    }

    let mut broadcast =
        bray_runtime_abi::NativeRunOutcome::new(bray_runtime_abi::NativeRunState::COMPLETED, 0);

    let mut resolution =
        bray_runtime_abi::NativeRunOutcome::new(bray_runtime_abi::NativeRunState::COMPLETED, 0);

    bray_runtime_inactive_frame_broadcast(
        &frame,
        super::export::bray_runtime_activation_callback,
        super::export::bray_runtime_activation_action_readiness,
        &mut broadcast,
    );

    bray_runtime_inactive_frame_resolution(
        &frame,
        super::export::bray_runtime_activation_callback,
        super::export::bray_runtime_activation_action_readiness,
        &mut resolution,
    );

    [
        OwnedCleanupIncident::outcome(broadcast),
        OwnedCleanupIncident::outcome(resolution),
    ]
}

pub(crate) fn with_static_cleanup_context<T>(
    runtime: Option<&super::state::RetainedRuntime>,
    callback: impl FnOnce() -> T,
) -> Result<(T, Option<OwnedCleanupIncident>), bray_runtime_abi::NativeRuntimeStatus> {
    let Some(runtime) = runtime else {
        let bridge = (!crate::bootstrap::in_thread_cleanup())
            .then(super::bridge::Scope::enter)
            .transpose()?;

        // A closing attachment already owns its cleanup driver and rejects a
        // context exchange. Borrow it through completion instead of reentering.
        let execution = super::scope::Scope::enter(!crate::bootstrap::in_thread_cleanup())?;
        let result = crate::context::with_independent_execution_context(callback);
        let execution_status = execution.finish();
        let incidents = bridge.map_or(0, super::bridge::Scope::finish);

        let incident = (incidents != 0 || !execution_status.is_success())
            .then(OwnedCleanupIncident::runtime_failure);

        return Ok((result, incident));
    };

    let ((result, reported), shutdown) = super::state::with_cleanup_runtime(runtime, || {
        let result = crate::context::with_independent_execution_context(callback);
        let reported = super::export::bray_runtime_cleanup_incident_reporting().is_success();

        (result, reported)
    })?;

    let incident =
        (!reported || !shutdown.is_success()).then(OwnedCleanupIncident::runtime_failure);

    Ok((result, incident))
}

#[cfg(test)]
mod tests {
    use bray_runtime_abi::{
        NativeFrameAffinity, NativeFrameExit, NativeFrameProgress, NativeFrameProgressKind,
        NativeFrameState, NativeInactiveFrame, NativeLaneRequirements, NativeStaticFinalizerStatus,
    };

    use super::run_static_finalizer;

    thread_local! {
        static RESOLUTIONS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    }

    static FRAME_DESTRUCTIONS: std::sync::atomic::AtomicUsize =
        std::sync::atomic::AtomicUsize::new(0);

    fn with_static_cleanup_runtime<T>(
        callback: impl FnOnce() -> T,
    ) -> (T, Option<crate::incident::OwnedCleanupIncident>) {
        let runtime = super::super::state::retain_runtime().expect("cleanup runtime forms");
        let result = super::with_static_cleanup_context(Some(&runtime), callback);

        drop(runtime);

        result.expect("cleanup context attaches")
    }

    #[test]
    fn synchronous_cleanup_is_attached_without_a_scheduler_and_restores_context() {
        let _isolation = super::super::state::test_runtime_isolation();
        let cancellation = crate::CancellationContext::root();

        assert!(cancellation.request());

        assert!(
            super::super::state::retain_current_runtime()
                .expect("fixture runtime must remain retained")
                .is_none()
        );

        assert!(crate::bootstrap::current_runtime_thread().is_none());

        crate::context::with_run_cancellation_context(cancellation, || {
            let ((), incident) = super::with_static_cleanup_context(None, || {
                assert!(crate::bootstrap::current_runtime_thread().is_some());

                assert!(
                    super::super::state::retain_current_runtime()
                        .expect("fixture static cleanup context must be installed")
                        .is_none()
                );

                assert!(!crate::current_run_cancellation_requested());
            })
            .expect("fixture static cleanup context must be installed");

            assert!(incident.is_none());
            assert!(crate::current_run_cancellation_requested());
        });

        assert!(crate::bootstrap::current_runtime_thread().is_none());

        assert!(
            super::super::state::retain_current_runtime()
                .expect("fixture runtime must remain retained")
                .is_none()
        );
    }

    #[test]
    fn synchronous_cleanup_bridge_isolates_nested_entry_from_a_body_installed_runtime() {
        let _isolation = super::super::state::test_runtime_isolation();

        use super::super::entry::bray_runtime_foreign_callback_execution;

        extern "C" fn nested(
            _: usize,
            outcome: &mut bray_runtime_abi::NativeRunOutcome,
            _: &mut bray_runtime_abi::NativeReportRecords,
        ) {
            let isolated = super::super::state::retain_current_runtime()
                .expect("Source owner query succeeds")
                .is_none();

            *outcome = bray_runtime_abi::NativeRunOutcome::new(
                bray_runtime_abi::NativeRunState::COMPLETED,
                usize::from(isolated),
            );
        }

        let ((), incident) = super::with_static_cleanup_context(None, || {
            assert!(
                super::super::state::initialize(bray_runtime_abi::NativeRuntimeConfiguration::new(
                    16, 16
                ))
                .is_success()
            );

            let mut outcome = bray_runtime_abi::NativeRunOutcome::new(
                bray_runtime_abi::NativeRunState::RUNTIME_FAILURE,
                0,
            );

            assert_eq!(
                bray_runtime_foreign_callback_execution(nested, 0, &mut outcome),
                0
            );

            assert_eq!(outcome.state(), bray_runtime_abi::NativeRunState::COMPLETED);
            assert_eq!(outcome.payload(), 1);

            assert!(
                super::super::state::retain_current_runtime()
                    .expect("Source owner query succeeds")
                    .is_some()
            );
        })
        .expect("fixture static cleanup context must be installed");

        assert!(incident.is_none());

        assert!(
            super::super::state::retain_current_runtime()
                .expect("Source owner query succeeds")
                .is_none()
        );

        assert!(crate::bootstrap::current_runtime_thread().is_none());
    }

    #[test]
    #[ignore = "BRA-696: Source cannot bind a retained execution during attachment teardown yet"]
    fn retained_cleanup_borrows_a_retiring_attachment_without_reacquiring_it() {
        let _isolation = super::super::state::test_runtime_isolation();

        extern "C" fn cleanup(identity: u64) -> u32 {
            crate::bootstrap::with_thread_cleanup(identity, || {
                let runtime = RETIRING_RUNTIME
                    .with_borrow(|runtime| runtime.clone())
                    .expect("fixture `with_borrow` call must succeed");

                let ((), incident) = super::with_static_cleanup_context(Some(&runtime), || {
                    assert_eq!(
                        crate::bootstrap::current_runtime_thread()
                            .expect("fixture static cleanup context must be installed")
                            .id()
                            .raw(),
                        identity
                    );
                })
                .expect("terminal cleanup borrows the established attachment");

                assert!(incident.is_none());
            });

            0
        }

        thread_local! {
            static RETIRING_RUNTIME: std::cell::RefCell<Option<super::super::state::RetainedRuntime>> = const { std::cell::RefCell::new(None) };
        }

        let runtime = super::super::state::retain_runtime()
            .expect("fixture `super::super::state::retain_runtime` call must succeed");

        let attachment = crate::bootstrap::RuntimeThreadScope::enter()
            .expect("fixture execution scope must admit entry");

        RETIRING_RUNTIME.set(Some(runtime.clone()));
        assert!(crate::bootstrap::register_thread_cleanup(cleanup));
        assert_eq!(attachment.finish(), 0);
        RETIRING_RUNTIME.set(None);
        drop(runtime);
    }

    #[test]
    fn admitted_finalizer_runs_after_further_outgoing_admission_is_rejected() {
        let _isolation = super::super::state::test_runtime_isolation();

        RESOLUTIONS.set(0);

        let (incidents, runtime_incident) = with_static_cleanup_runtime(|| {
            let admission = super::super::export::bray_runtime_task_allocation()
                .task()
                .expect("the finalizer reserves its actual Source claim");

            let frame = inactive_frame(NativeFrameAffinity::MOVABLE, NativeLaneRequirements::NONE);
            let _failure = crate::outgoing::tests::reject_admission();

            assert!(crate::outgoing::OutgoingRecords::admit(1).is_err());

            run_static_finalizer(admission, frame, resolve)
        });

        assert!(incidents.iter().all(Option::is_none));
        assert!(runtime_incident.is_none());
        assert_eq!(RESOLUTIONS.get(), 1);
    }

    #[test]
    fn cleanup_runtime_reuses_an_active_foreign_thread_attachment() {
        let _isolation = super::super::state::test_runtime_isolation();

        RESOLUTIONS.set(0);

        let _attachment = crate::bootstrap::RuntimeThreadScope::enter()
            .unwrap_or_else(|error| panic!("test thread must attach: {error:?}"));

        let (incidents, runtime_incidents) = with_static_cleanup_runtime(|| {
            run_static_finalizer(
                super::super::export::bray_runtime_task_allocation()
                    .task()
                    .expect("the finalizer reserves its Source claim"),
                inactive_frame(
                    NativeFrameAffinity::ORIGIN_THREAD,
                    NativeLaneRequirements::NONE,
                ),
                resolve,
            )
        });

        assert!(incidents.iter().all(Option::is_none));
        assert!(runtime_incidents.is_none());
        assert_eq!(RESOLUTIONS.get(), 1);
    }

    #[test]
    fn cleanup_runtime_services_every_owned_cleanup_lane() {
        let _isolation = super::super::state::test_runtime_isolation();

        let cases = [
            (NativeFrameAffinity::MOVABLE, NativeLaneRequirements::NONE),
            (
                NativeFrameAffinity::MOVABLE,
                NativeLaneRequirements::BLOCKING,
            ),
            (
                NativeFrameAffinity::MOVABLE,
                NativeLaneRequirements::COMPUTE,
            ),
        ];

        let ((), runtime_incidents) = with_static_cleanup_runtime(|| {
            for (affinity, requirements) in cases {
                RESOLUTIONS.set(0);

                let incidents = run_static_finalizer(
                        super::super::export::bray_runtime_task_allocation()
                            .task()
                            .expect("the finalizer reserves its Source claim"),
                        inactive_frame(affinity, requirements),
                        resolve,
                );

                assert!(incidents.iter().all(Option::is_none), "{requirements:?}");
                assert_eq!(RESOLUTIONS.get(), 1, "{requirements:?}");
            }
        });

        assert!(runtime_incidents.is_none());
    }

    #[test]
    fn cleanup_runtime_requires_a_retained_main_thread_identity() {
        let _isolation = super::super::state::test_runtime_isolation();

        FRAME_DESTRUCTIONS.store(0, std::sync::atomic::Ordering::Relaxed);

        let main_frame = || {
            inactive_frame(
                NativeFrameAffinity::MAIN_THREAD,
                NativeLaneRequirements::MAIN_THREAD,
            )
        };

        let (incidents, runtime_incidents) = with_static_cleanup_runtime(|| {
            run_static_finalizer(
                super::super::export::bray_runtime_task_allocation()
                    .task()
                    .expect("the finalizer reserves its Source claim"),
                main_frame(),
                resolve,
            )
        });

        assert_eq!(incidents.iter().flatten().count(), 1);

        assert_eq!(
            FRAME_DESTRUCTIONS.load(std::sync::atomic::Ordering::Relaxed),
            1
        );

        assert!(runtime_incidents.is_none());

        // Ordinary startup forms an Origin driver without Main authority. Only
        // the distinguished main-thread lane startup establishes that identity.
        assert!(
            super::super::fixtures::startup(bray_runtime_abi::NativeRuntimeConfiguration::new(
                16, 16,
            ))
            .is_success()
        );

        let (incidents, runtime_incidents) = with_static_cleanup_runtime(|| {
            run_static_finalizer(
                super::super::export::bray_runtime_task_allocation()
                    .task()
                    .expect("the finalizer reserves its Source claim"),
                main_frame(),
                resolve,
            )
        });

        assert!(incidents.iter().all(Option::is_none));
        assert!(runtime_incidents.is_none());
        assert!(super::super::state::shutdown().is_success());
    }

    fn inactive_frame(
        affinity: NativeFrameAffinity,
        requirements: NativeLaneRequirements,
    ) -> NativeInactiveFrame {
        let context =
            usize::try_from(u64::from(affinity.code()) | (u64::from(requirements.bits()) << 32))
                .unwrap_or_else(|_| panic!("native frame state must fit the test target"));

        move_before_start(context)
    }

    extern "C" fn move_before_start(context: usize) -> NativeInactiveFrame {
        super::super::fixtures::admit(
            context,
            bray_runtime_abi::NativeActivationDescriptor {
                storage: bray_runtime_abi::NativeCleanupStorageShape::new([9; 32], 1, 1),
                header: 0,
                completion: 0,
                completion_bytes: 1,
                completion_align: 1,
                states: 1,
                state,
                resume,
                cancel,
                broadcast: ignore_broadcast,
                resolve: ignore_resolution,
                move_completion: ignore_completion_move,
                destroy: ignore_action,
            },
        )
    }

    extern "C" fn state(context: usize, _: u32, operation: u32, _: usize) -> NativeFrameState {
        // These fixtures capture only an immutable scalar. Cleanup has no body
        // execution requirement or exact-thread dependency of its own.
        if operation >= 2 {
            return NativeFrameState::new(
                NativeFrameAffinity::MOVABLE,
                NativeLaneRequirements::NONE,
            );
        }

        let context = u64::try_from(context)
            .unwrap_or_else(|_| panic!("test frame context must fit the native ABI"));

        let affinity = match context as u32 {
            0 => NativeFrameAffinity::MOVABLE,
            1 => NativeFrameAffinity::ORIGIN_THREAD,
            2 => NativeFrameAffinity::MAIN_THREAD,
            _ => panic!("test frame affinity must be known"),
        };

        NativeFrameState::new(
            affinity,
            NativeLaneRequirements::from_bits((context >> 32) as u32),
        )
    }

    extern "C-unwind" fn resume(destination: &mut NativeFrameProgress, context: usize) {
        use crate::lane::{ExecutionLanePlacement, ExecutionWorkload};

        let required = state(context, 0, 0, 0);
        let lane = crate::context::current_task_execution_lane().expect("the finalizer has a lane");

        let workload = match required.lane_requirements() {
            NativeLaneRequirements::BLOCKING => ExecutionWorkload::Blocking,
            NativeLaneRequirements::COMPUTE => ExecutionWorkload::Compute,
            NativeLaneRequirements::NONE | NativeLaneRequirements::MAIN_THREAD => ExecutionWorkload::Cooperative,
            requirements => panic!("unexpected test frame lane requirements {requirements:?}"),
        };

        assert_eq!(lane.workload(), workload);

        if required.affinity() == NativeFrameAffinity::ORIGIN_THREAD {
            let attachment = crate::bootstrap::current_runtime_thread().expect("the origin thread is attached");

            assert_eq!(lane.placement(), ExecutionLanePlacement::OriginThread(attachment.id()));
        }

        *destination = NativeFrameProgress::new(NativeFrameProgressKind::COMPLETED, 0, 0);
    }

    extern "C-unwind" fn cancel(destination: &mut NativeFrameProgress, _: usize) {
        *destination = NativeFrameProgress::new(NativeFrameProgressKind::CANCELLED, 0, 0);
    }

    extern "C-unwind" fn ignore_broadcast(_: &mut NativeFrameProgress, _: usize) {}

    extern "C-unwind" fn ignore_action(_: usize) {
        FRAME_DESTRUCTIONS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    }

    extern "C-unwind" fn ignore_resolution(
        _: &mut bray_runtime_abi::NativeFrameProgress,
        _: usize,
        _: NativeFrameExit,
    ) {
    }

    extern "C-unwind" fn ignore_completion_move(_: usize, _: usize) {}

    extern "C" fn resolve(
        _: usize,
        _: usize,
        _: &mut bray_runtime_abi::NativeRunOutcome,
    ) -> NativeStaticFinalizerStatus {
        RESOLUTIONS.set(RESOLUTIONS.get() + 1);

        NativeStaticFinalizerStatus::SUCCESS
    }
}
