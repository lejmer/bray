//! Test driver for cleanup failure reports, which calls the runtime's report consumer the way generated cleanup code
//! does.

use bray_runtime_abi::{NativeCleanupIncident, NativeRuntimeStatus};

/// Reports the failure that `incident` describes. The caller keeps the failure.
pub(crate) fn report(incident: &NativeCleanupIncident) -> NativeRuntimeStatus {
    crate::report_provider::bray_runtime_cleanup_incident_consumer(incident)
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::panic::panic_any;
    use std::sync::{Arc, Mutex};

    use bray_runtime_abi::{NativeCleanupIncident, NativeRuntimeStatus, NativeSourceAnchor, NativeTypeIdentity};

    use crate::RuntimePanic;

    thread_local! {
        static EVENTS: RefCell<Vec<(&'static str, usize)>> = const { RefCell::new(Vec::new()) };
    }

    fn record(event: &'static str, payload: usize) {
        EVENTS.with_borrow_mut(|events| events.push((event, payload)));
    }

    fn events() -> Vec<(&'static str, usize)> {
        EVENTS.with_borrow_mut(std::mem::take)
    }

    extern "C" fn report(payload: usize, _: &mut bray_runtime_abi::NativeRunOutcome) -> NativeRuntimeStatus {
        record("report", payload);

        NativeRuntimeStatus::SUCCESS
    }

    fn native(payload: usize, report: bray_runtime_abi::NativeCleanupIncidentReportCallback) -> NativeCleanupIncident {
        NativeCleanupIncident::new(
            payload,
            NativeTypeIdentity::new([7; 32]),
            NativeSourceAnchor::unavailable(),
            report,
        )
    }

    extern "C" fn release_published_panic(payload: usize, _: usize, _: &mut bray_runtime_abi::NativeRunOutcome) {
        record("native release", payload);
    }

    fn published_panic(payload: usize) -> bray_runtime_abi::NativeRunOutcome {
        let mut reserved = bray_runtime_abi::NativeReportRecords::default();

        assert_eq!(crate::report_provider::bray_runtime_report_records_admit(1, &mut reserved), 0);

        let mut report = crate::frame::native_report(bray_runtime_abi::NativePanicPrimary::new(
            bray_runtime_abi::NativePanicCause::MESSAGE,
            NativeSourceAnchor::unavailable(),
            bray_runtime_abi::NativePanicMessage::new(payload, 0, None, Some(release_published_panic)),
        ));

        report.set_reserved(reserved.head);

        bray_runtime_abi::NativeRunOutcome::panicked(report)
    }

    extern "C" fn failing_report(
        payload: usize,
        outcome: &mut bray_runtime_abi::NativeRunOutcome,
    ) -> NativeRuntimeStatus {
        record("report", payload);
        *outcome = published_panic(1);

        NativeRuntimeStatus::PANICKED
    }

    #[test]
    fn reporting_reads_the_borrowed_failure_and_leaves_it_to_the_caller() {
        assert!(super::report(&native(3, report)).is_success());
        assert_eq!(events(), [("report", 3)]);
    }

    #[test]
    fn a_report_failure_is_reported_without_new_admission_and_later_reports_continue() {
        let _failure = crate::outgoing::tests::reject_admission();

        assert_eq!(super::report(&native(7, failing_report)), NativeRuntimeStatus::PANICKED);
        assert!(super::report(&native(8, report)).is_success());

        assert_eq!(events(), [("report", 7), ("native release", 1), ("report", 8)]);
    }

    #[test]
    fn reporting_status_keeps_its_cause() {
        extern "C" fn rejected(_: usize, _: &mut bray_runtime_abi::NativeRunOutcome) -> NativeRuntimeStatus {
            NativeRuntimeStatus::INVALID_ARGUMENT
        }

        assert_eq!(super::report(&native(1, rejected)), NativeRuntimeStatus::INVALID_ARGUMENT);
        assert!(events().is_empty());
    }

    struct Release(usize);

    impl Drop for Release {
        fn drop(&mut self) {
            record("panic release", self.0);
        }
    }

    struct FailingCompletion;

    impl Drop for FailingCompletion {
        fn drop(&mut self) {
            panic_any(Release(2));
        }
    }

    struct FailingCleanupFrame(crate::test_support::TestFrame);

    impl crate::ProtectedFrame for FailingCleanupFrame {
        type Output = FailingCompletion;

        fn frame(&self) -> bray_runtime_model::ProtectedAsyncFrameId {
            self.0.frame()
        }

        fn execution_state(
            &self,
            state: bray_runtime_model::ProtectedFrameStateId,
        ) -> Option<crate::FrameExecutionState> {
            self.0.execution_state(state)
        }

        fn resume(self: std::pin::Pin<&mut Self>, _: crate::FrameContext) -> crate::FrameProgress<Self::Output> {
            crate::FrameProgress::Completed(FailingCompletion)
        }

        fn broadcast_tasks(self: std::pin::Pin<&mut Self>) {
            panic_any(Release(1));
        }

        fn resolve_lifecycle(self: std::pin::Pin<&mut Self>, _: crate::FrameExit) {
            panic_any(Release(3));
        }
    }

    impl Drop for FailingCleanupFrame {
        fn drop(&mut self) {
            panic_any(Release(4));
        }
    }

    #[test]
    fn admitted_task_retains_every_cleanup_failure_after_further_admission_fails() {
        let task = crate::TaskControlBlock::start(
            crate::test_support::admit_task(),
            FailingCleanupFrame(crate::test_support::TestFrame::completing(0)),
        );

        let _failure = crate::outgoing::tests::reject_admission();

        assert!(matches!(
            crate::TaskAdmission::new(),
            Err(crate::TaskStartError::OutgoingStorageUnavailable)
        ));

        assert!(matches!(
            task.resume(),
            Ok(crate::TaskResumeStatus::Terminal(crate::RunOutcomeKind::Panicked))
        ));

        let crate::RunOutcome::Panicked(report) =
            task.take_outcome().expect("fixture `take_outcome` call must succeed")
        else {
            panic!("cleanup failures must retain a panic outcome");
        };

        assert_eq!(report.suppressed_count(), 3);

        drop(task);

        assert!(events().is_empty());

        drop(report);

        assert_eq!(
            events(),
            [
                ("panic release", 1),
                ("panic release", 2),
                ("panic release", 3),
                ("panic release", 4)
            ]
        );
    }

    #[test]
    fn a_rust_destructor_failure_does_not_discard_later_cleanup() {
        struct FailingRelease(Option<RuntimePanic>);

        impl Drop for FailingRelease {
            fn drop(&mut self) {
                record("release", 1);

                panic_any(self.0.take().expect("fixture owner must contain the value being taken"));
            }
        }

        let mut admitted = crate::outgoing::OutgoingRecords::admit(2)
            .expect("fixture outgoing records must admit the supplied values");

        let nested = RuntimePanic::new(Release(2), &mut admitted);
        let mut panic = RuntimePanic::new(FailingRelease(Some(nested)), &mut admitted);

        panic.push_suppressed(
            Box::new(Release(3)),
            &mut crate::outgoing::OutgoingRecords::admit(1)
                .expect("fixture outgoing records must admit the supplied values"),
        );

        drop(panic);

        assert_eq!(events(), [("release", 1), ("panic release", 2), ("panic release", 3)]);
    }

    #[test]
    fn runtime_primary_and_nested_children_release_in_encounter_order() {
        let mut child_admitted = crate::outgoing::OutgoingRecords::admit(2)
            .expect("fixture outgoing records must admit the supplied values");

        let mut child = RuntimePanic::new(Release(2), &mut child_admitted);

        child.push_suppressed(Box::new(Release(3)), &mut child_admitted);

        let mut primary_admitted = crate::outgoing::OutgoingRecords::admit(3)
            .expect("fixture outgoing records must admit the supplied values");

        let mut primary = RuntimePanic::new(Release(1), &mut primary_admitted);

        primary.push_suppressed(Box::new(child), &mut primary_admitted);

        primary.push_suppressed(Box::new(Release(4)), &mut primary_admitted);

        drop(primary);

        assert_eq!(
            events(),
            [
                ("panic release", 1),
                ("panic release", 2),
                ("panic release", 3),
                ("panic release", 4),
            ]
        );
    }

    #[test]
    fn deep_runtime_reports_dispose_on_a_small_stack() {
        std::thread::Builder::new()
            .stack_size(128 * 1024)
            .spawn(|| {
                let mut initial = crate::outgoing::OutgoingRecords::admit(1)
                    .expect("fixture outgoing records must admit the supplied values");

                let mut panic = RuntimePanic::new(Release(0), &mut initial);

                for index in 1..20_000 {
                    let mut admitted = crate::outgoing::OutgoingRecords::admit(2)
                        .expect("fixture outgoing records must admit the supplied values");

                    let mut parent = RuntimePanic::new(Release(index), &mut admitted);

                    parent.push_suppressed(Box::new(panic), &mut admitted);

                    panic = parent;
                }

                drop(panic);

                let released = events();

                assert_eq!(released.len(), 20_000);

                assert!(released.iter().map(|(_, index)| *index).eq((0..20_000).rev()));
            })
            .expect("fixture worker must start")
            .join()
            .expect("fixture worker must join successfully");
    }

    #[test]
    fn destructor_produced_reports_remain_iterative_without_new_admission() {
        struct Next(Option<RuntimePanic>);

        impl Drop for Next {
            fn drop(&mut self) {
                if let Some(report) = self.0.take() {
                    panic_any(report);
                }
            }
        }

        std::thread::Builder::new()
            .stack_size(128 * 1024)
            .spawn(|| {
                let mut initial = crate::outgoing::OutgoingRecords::admit(1)
                    .expect("fixture outgoing records must admit the supplied values");

                let mut report = RuntimePanic::new(Release(0), &mut initial);

                for _ in 0..2_000 {
                    let mut admitted = crate::outgoing::OutgoingRecords::admit(1)
                        .expect("fixture outgoing records must admit the supplied values");

                    report = RuntimePanic::new(Next(Some(report)), &mut admitted);
                }

                let _failure = crate::outgoing::tests::reject_admission();

                drop(report);
                assert_eq!(events(), [("panic release", 0)]);
            })
            .expect("fixture worker must start")
            .join()
            .expect("fixture worker must join successfully");
    }

    #[test]
    fn erased_payload_transfer_keeps_identity_and_release_owner() {
        struct Payload(Arc<Mutex<Vec<usize>>>);

        impl Drop for Payload {
            fn drop(&mut self) {
                self.0
                    .lock()
                    .expect("fixture mutex must not be poisoned")
                    .push(std::ptr::from_ref(self).addr());
            }
        }

        let released = Arc::new(Mutex::new(Vec::new()));
        let payload = Box::new(Payload(Arc::clone(&released)));
        let address = std::ptr::from_ref(payload.as_ref()).addr();

        let mut admitted = crate::outgoing::OutgoingRecords::admit(1)
            .expect("fixture outgoing records must admit the supplied values");

        drop(RuntimePanic::from_payload(payload, &mut admitted));

        assert_eq!(
            *released.lock().expect("fixture release counter mutex must not be poisoned"),
            [address]
        );
    }
}
