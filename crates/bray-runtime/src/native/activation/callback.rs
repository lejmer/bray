use std::panic::{AssertUnwindSafe, catch_unwind};

use bray_runtime_abi::{
    NativeActivationInvocation, NativeActivationOperation, NativeFrameProgress, NativeFrameProgressKind,
    NativeReportRecords,
};

use crate::{RuntimePanic, outgoing::OutgoingRecords};

// The caller owns the result destination and admitted records throughout the
// callback. A native unwind must not discard an already published Bray report.
pub(in crate::native) fn invoke(
    destination: &mut NativeFrameProgress,
    outgoing: &mut OutgoingRecords,
    callback: impl FnOnce(&mut NativeFrameProgress),
) {
    if let Err(payload) = catch_unwind(AssertUnwindSafe(|| callback(destination))) {
        let mut report = (destination.kind() == NativeFrameProgressKind::PANICKED)
            .then(|| RuntimePanic::from_native(destination.take_report()));

        RuntimePanic::record(&mut report, payload, outgoing);

        *destination = NativeFrameProgress::panicked(
            report.expect("a caught native unwind supplies its owned report").into_native(),
        );
    }

    if destination.kind() == NativeFrameProgressKind::PANICKED {
        let mut report = RuntimePanic::from_native(destination.take_report());

        report.reserve_from(outgoing);
        *destination = NativeFrameProgress::panicked(report.into_native());
    }
}

/// Reserves report records and native unwind payload slots before accepting a callback owner.
/// The caller retains an empty, exclusive destination and transfers the resulting chain
/// to activation initialization. Execution and retirement need no fresh reservation.
pub extern "C" fn bray_runtime_activation_callback_admission(
    count: usize,
    destination: &mut NativeReportRecords,
) -> u32 {
    assert!(
        destination.head == 0 && destination.tail == 0 && destination.count == 0,
        "native callback admission requires an empty record destination"
    );

    let records = match OutgoingRecords::admit(count) {
        Ok(records) => records,
        Err(crate::TaskStartError::OutgoingStorageUnavailable) => {
            return bray_runtime_abi::NativeRuntimeStatus::RUNTIME_FAILURE.code();
        }
        Err(crate::TaskStartError::IdentityExhausted) => unreachable!("record admission allocates no task identity"),
    };

    let (head, tail, count) = records.into_parts();

    *destination = NativeReportRecords { head, tail, count };

    bray_runtime_abi::NativeRuntimeStatus::SUCCESS.code()
}

/// Invokes a producer callback with exclusive destinations supplied by the Bray dispatcher.
/// The caller supplies the matching provider context and disjoint initialized
/// output slots, with an empty destination report and exclusively owned records.
/// Retaining operations keep their frame live. Destruction may release it, while
/// the descriptor and provider code remain live until the callback returns.
/// Admission retains the selected task execution context through this call.
/// Like the production entry, this stand-in is a C boundary that cannot unwind.
#[cfg(test)]
extern "C" fn bray_runtime_activation_callback(invocation: &mut NativeActivationInvocation<'_>) {
    let execution = invocation.execution;

    if invocation.operation.is_resumable() || crate::context::current_task_execution_lane().is_some() {
        super::execution::with_execution(execution, || invoke_producer(invocation));
    } else {
        invoke_producer(invocation);
    }
}

// Source owns callback entry and restoration. Native dispatch lends the same
// packet after installing its actual retained task context exactly once.
pub(in crate::native) fn invoke_producer(invocation: &mut NativeActivationInvocation<'_>) {
    let descriptor = invocation.descriptor;
    let context = invocation.context;
    let selected = invocation.operation;
    let destination = &mut *invocation.progress;
    let records = &mut *invocation.records;

    let initial = match selected {
        NativeActivationOperation::Resume | NativeActivationOperation::Cancel => {
            NativeFrameProgressKind::RUNTIME_FAILURE
        }
        _ => NativeFrameProgressKind::COMPLETED,
    };

    let NativeReportRecords { head, tail, count } = std::mem::take(records);
    let mut outgoing = OutgoingRecords::from_parts(head, tail, count);

    *destination = NativeFrameProgress::new(initial, 0, 0);

    // Only producer execution may unwind into an owned source report.
    invoke(destination, &mut outgoing, |destination| match selected {
        NativeActivationOperation::Resume => (descriptor.resume)(destination, context),
        NativeActivationOperation::Cancel => (descriptor.cancel)(destination, context),
        NativeActivationOperation::Broadcast => (descriptor.broadcast)(destination, context),
        NativeActivationOperation::Resolve(exit) => (descriptor.resolve)(destination, context, exit),
        NativeActivationOperation::Move(address) => (descriptor.move_completion)(context, address),
        NativeActivationOperation::Destroy => (descriptor.destroy)(context),
    });

    let (head, tail, count) = outgoing.into_parts();

    *records = NativeReportRecords { head, tail, count };
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };

    use crate::{RuntimePanic, outgoing::OutgoingRecords};
    use bray_runtime_abi::{
        NativeActivationDescriptor, NativeActivationInvocation, NativeActivationOperation, NativeCleanupStorageShape,
        NativeFrameAffinity, NativeFrameExit, NativeFrameProgress, NativeFrameProgressKind, NativeFrameState,
        NativeLaneRequirements, NativeReportRecords, NativeRuntimeStatus,
    };

    thread_local! {
        static CALLS: RefCell<Vec<(u32, usize, usize)>> = const { RefCell::new(Vec::new()) };
    }

    #[test]
    fn callbacks_keep_explicit_progress_and_do_not_admit_storage() {
        extern "C" fn state(_: usize, _: u32, _: u32, _: usize) -> NativeFrameState {
            NativeFrameState::new(NativeFrameAffinity::MOVABLE, NativeLaneRequirements::NONE)
        }

        extern "C-unwind" fn resume(destination: &mut NativeFrameProgress, context: usize) {
            assert_eq!(
                crate::current_task_execution_context()
                    .expect("fixture `crate::current_task_execution_context` call must succeed")
                    .state()
                    .raw(),
                0
            );

            let nested = bray_runtime_abi::NativeActivationExecution {
                address: 23,
                identity: [1; 32],
                state: 8,
                requirements: state(23, 8, 0, 0),
                origin: 0,
            };

            let nested_panic = std::panic::catch_unwind(|| {
                super::super::execution::with_execution(&nested, || {
                    assert_eq!(
                        crate::current_task_execution_context()
                            .expect("fixture `crate::current_task_execution_context` call must succeed")
                            .state()
                            .raw(),
                        8
                    );

                    panic!("nested callback unwind");
                });
            });

            let panic = nested_panic.expect_err("the nested callback must unwind");

            assert_eq!(bray_testing::panic_payload_text(panic.as_ref()), "nested callback unwind");

            assert_eq!(
                crate::current_task_execution_context()
                    .expect("fixture `crate::current_task_execution_context` call must succeed")
                    .state()
                    .raw(),
                0
            );

            CALLS.with_borrow_mut(|calls| calls.push((0, context, 0)));
            *destination = NativeFrameProgress::new(NativeFrameProgressKind::SUSPENDED, 7, 0);
        }

        extern "C-unwind" fn cancel(destination: &mut NativeFrameProgress, context: usize) {
            CALLS.with_borrow_mut(|calls| calls.push((1, context, 0)));
            *destination = NativeFrameProgress::new(NativeFrameProgressKind::CANCELLED, 0, 0);
        }

        extern "C-unwind" fn broadcast(_: &mut NativeFrameProgress, context: usize) {
            CALLS.with_borrow_mut(|calls| calls.push((2, context, 0)));
        }

        extern "C-unwind" fn resolve(destination: &mut NativeFrameProgress, context: usize, exit: NativeFrameExit) {
            CALLS.with_borrow_mut(|calls| calls.push((3, context, usize::from(exit == NativeFrameExit::PANICKED))));

            if exit != NativeFrameExit::RETAINED_DESTRUCTION
                && exit != NativeFrameExit::SYNCHRONOUS_DISPOSAL
                && exit != NativeFrameExit::SYNCHRONOUS_QUIESCENCE
            {
                *destination = NativeFrameProgress::new(NativeFrameProgressKind::SUSPENDED, 9, 0);
            }
        }

        extern "C-unwind" fn completion(context: usize, destination: usize) {
            CALLS.with_borrow_mut(|calls| calls.push((4, context, destination)));
        }

        extern "C-unwind" fn destroy(context: usize) {
            CALLS.with_borrow_mut(|calls| calls.push((5, context, 0)));
        }

        let execution = bray_runtime_abi::NativeActivationExecution {
            address: 17,
            identity: [0; 32],
            state: 0,
            requirements: state(17, 0, 0, 0),
            origin: 1,
        };

        CALLS.with_borrow_mut(Vec::clear);

        let descriptor = NativeActivationDescriptor {
            storage: NativeCleanupStorageShape::new([0; 32], 512, 8),
            header: 0,
            completion: 400,
            completion_bytes: 8,
            completion_align: 8,
            states: 10,
            state,
            resume,
            cancel,
            broadcast,
            resolve,
            move_completion: completion,
            destroy,
        };

        const INVALID_CONTEXT: &str = "BRAY_TEST_CALLBACK_WITHOUT_EXECUTION_CONTEXT";

        if std::env::var_os(INVALID_CONTEXT).is_some() {
            let mut records = NativeReportRecords::default();

            assert_eq!(super::bray_runtime_activation_callback_admission(4, &mut records), 0);

            let mut progress = NativeFrameProgress::new(NativeFrameProgressKind::COMPLETED, 0, 0);

            super::bray_runtime_activation_callback(&mut NativeActivationInvocation {
                admission: 0,
                thread: 0,
                execution: &bray_runtime_abi::NativeActivationExecution::default(),
                descriptor: &descriptor,
                context: 17,
                operation: NativeActivationOperation::Resume,
                progress: &mut progress,
                records: &mut records,
            });

            panic!("missing native execution context must abort before invoking the producer");
        }

        crate::test_support::assert_native_abort(
            "native::activation::callback::tests::callbacks_keep_explicit_progress_and_do_not_admit_storage",
            INVALID_CONTEXT,
        );

        let _isolation = crate::native::test_runtime_isolation();

        let thread = crate::bootstrap::RuntimeThreadScope::enter().expect("fixture execution scope must admit entry");

        let task = crate::TaskControlBlock::start(
            crate::test_support::admit_task(),
            crate::test_support::TestFrame::completing(1),
        );

        let scheduler = crate::Scheduler::new(
            [bray_runtime_model::RuntimeCapability::CooperativeExecution],
            thread.runtime().id(),
            crate::SchedulerLimits::new(
                std::num::NonZeroUsize::new(1).expect("fixture non zero usize must be valid"),
                std::num::NonZeroUsize::new(1).expect("fixture non zero usize must be valid"),
            ),
        )
        .expect("scheduler backing must be admitted");

        let registration = crate::test_support::register_task(&scheduler, &task, thread.runtime().id());

        let lane = registration.lane().expect("fixture `lane` call must succeed");

        let native_context = crate::TaskExecutionContext::new(
            task.id(),
            bray_runtime_model::ProtectedFrameStateId::new(99),
            task.cancellation_context().clone(),
            task.output_context(),
            lane,
            registration.wake_handle(),
        );

        let mut records = NativeReportRecords::default();
        let _denied = crate::outgoing::tests::reject_admission();
        let mut observed = Vec::new();

        crate::context::with_task_execution_context(native_context, || {
            for operation in [
                NativeActivationOperation::Resume,
                NativeActivationOperation::Cancel,
                NativeActivationOperation::Broadcast,
                NativeActivationOperation::Resolve(NativeFrameExit::PANICKED),
                NativeActivationOperation::Move(37),
                NativeActivationOperation::Destroy,
            ] {
                let mut progress = NativeFrameProgress::new(NativeFrameProgressKind::COMPLETED, 0, 0);

                super::bray_runtime_activation_callback(&mut NativeActivationInvocation {
                    admission: 0,
                    thread: 0,
                    execution: &execution,
                    descriptor: &descriptor,
                    context: 17,
                    operation,
                    progress: &mut progress,
                    records: &mut records,
                });

                assert_eq!(
                    crate::current_task_execution_context()
                        .expect("fixture `crate::current_task_execution_context` call must succeed")
                        .state()
                        .raw(),
                    99,
                );

                assert_eq!(crate::context::current_task_execution_lane(), Some(lane));
                observed.push((progress.kind(), progress.state()));
            }
        });

        assert_eq!(
            observed,
            [
                (NativeFrameProgressKind::SUSPENDED, 7),
                (NativeFrameProgressKind::CANCELLED, 0),
                (NativeFrameProgressKind::COMPLETED, 0),
                (NativeFrameProgressKind::SUSPENDED, 9),
                (NativeFrameProgressKind::COMPLETED, 0),
                (NativeFrameProgressKind::COMPLETED, 0),
            ]
        );

        CALLS.with_borrow(|calls| {
            assert_eq!(
                calls.as_slice(),
                [
                    (0, 17, 0),
                    (1, 17, 0),
                    (2, 17, 0),
                    (3, 17, 1),
                    (4, 17, 37),
                    (5, 17, 0)
                ]
            )
        });

        assert_eq!((records.head, records.tail, records.count), (0, 0, 0));

        CALLS.with_borrow_mut(Vec::clear);

        for operation in [
            NativeActivationOperation::Broadcast,
            NativeActivationOperation::Resolve(NativeFrameExit::RETAINED_DESTRUCTION),
            NativeActivationOperation::Resolve(NativeFrameExit::SYNCHRONOUS_DISPOSAL),
            NativeActivationOperation::Resolve(NativeFrameExit::SYNCHRONOUS_QUIESCENCE),
            NativeActivationOperation::Move(37),
            NativeActivationOperation::Destroy,
        ] {
            let mut progress = NativeFrameProgress::new(NativeFrameProgressKind::COMPLETED, 0, 0);

            super::bray_runtime_activation_callback(&mut NativeActivationInvocation {
                admission: 0,
                thread: 0,
                execution: &execution,
                descriptor: &descriptor,
                context: 17,
                operation,
                progress: &mut progress,
                records: &mut records,
            });

            assert_eq!(progress.kind(), NativeFrameProgressKind::COMPLETED);
            assert!(crate::current_task_execution_context().is_none());
        }

        CALLS.with_borrow(|calls| {
            assert_eq!(
                calls.as_slice(),
                [
                    (2, 17, 0),
                    (3, 17, 0),
                    (3, 17, 0),
                    (3, 17, 0),
                    (4, 17, 37),
                    (5, 17, 0)
                ]
            );
        });

        assert_eq!((records.head, records.tail, records.count), (0, 0, 0));
    }

    #[test]
    fn callback_unwind_keeps_a_previously_published_report() {
        struct Payload(Arc<AtomicUsize>);

        impl Drop for Payload {
            fn drop(&mut self) {
                self.0.fetch_add(1, Ordering::SeqCst);
            }
        }

        let released = Arc::new(AtomicUsize::new(0));
        let mut records = NativeReportRecords::default();

        {
            let _denied = crate::outgoing::tests::reject_admission();

            assert_eq!(
                super::bray_runtime_activation_callback_admission(2, &mut records),
                NativeRuntimeStatus::RUNTIME_FAILURE.code()
            );

            assert_eq!((records.head, records.tail, records.count), (0, 0, 0));
        }

        assert_eq!(
            super::bray_runtime_activation_callback_admission(2, &mut records),
            NativeRuntimeStatus::SUCCESS.code()
        );

        let mut outgoing = OutgoingRecords::from_parts(records.head, records.tail, records.count);
        let first = RuntimePanic::new(Payload(Arc::clone(&released)), &mut outgoing).into_native();
        let mut progress = NativeFrameProgress::new(NativeFrameProgressKind::COMPLETED, 0, 0);
        let _denied = crate::outgoing::tests::reject_admission();

        super::invoke(&mut progress, &mut outgoing, |destination| {
            *destination = NativeFrameProgress::panicked(first);
            std::panic::panic_any(Payload(Arc::clone(&released)));
        });

        assert_eq!(progress.kind(), NativeFrameProgressKind::PANICKED);
        assert_eq!(released.load(Ordering::SeqCst), 0);

        let mut report = RuntimePanic::from_native(progress.take_report());

        assert_eq!(report.consume(false), NativeRuntimeStatus::SUCCESS);
        assert_eq!(released.load(Ordering::SeqCst), 2);
    }
}
