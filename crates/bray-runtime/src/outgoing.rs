use crate::TaskStartError;

use bray_runtime_abi::{NativePanicPrimary, NativeReportRecords};

use crate::report_provider as provider;

/// Exclusive ownership of records supplied by the linked Bray provider.
#[repr(transparent)]
#[derive(Debug, Default)]
pub(crate) struct OutgoingRecords(NativeReportRecords);

impl OutgoingRecords {
    pub(crate) fn admit(count: usize) -> Result<Self, TaskStartError> {
        #[cfg(test)]
        if tests::admission_failure() {
            return Err(TaskStartError::OutgoingStorageUnavailable);
        }

        let mut admitted = Self::default();

        if provider::bray_runtime_report_records_admit(count, &mut admitted.0) != 0 {
            return Err(TaskStartError::OutgoingStorageUnavailable);
        }

        crate::frame::reserve_rust_panic_backings(&mut admitted)
            .map_err(|_: std::collections::TryReserveError| TaskStartError::OutgoingStorageUnavailable)?;

        Ok(admitted)
    }

    pub(crate) fn take(&mut self, count: usize) -> Self {
        let mut taken = Self::default();

        provider::bray_runtime_report_records_take(&mut self.0, count, &mut taken.0);

        taken
    }

    pub(crate) fn into_parts(mut self) -> (usize, usize, usize) {
        let NativeReportRecords { head, tail, count } = std::mem::take(&mut self.0);

        (head, tail, count)
    }

    pub(crate) fn from_parts(head: usize, tail: usize, count: usize) -> Self {
        Self(NativeReportRecords { head, tail, count })
    }

    pub(crate) const fn len(&self) -> usize {
        self.0.count
    }

    pub(crate) fn exchange(&mut self, primary: &mut NativePanicPrimary) {
        assert_eq!(self.len(), 1, "one owned record is required for primary exchange");

        provider::bray_runtime_report_record_exchange(self.0.head, primary);
    }

    pub(crate) fn take_rust_primary(&mut self, payload: Box<dyn std::any::Any + Send>) -> (NativePanicPrimary, Self) {
        let mut reserved = self.take(1);
        let mut primary = NativePanicPrimary::empty();

        reserved.exchange(&mut primary);
        crate::frame::attach_rust_panic_payload(&mut primary, payload);

        (primary, reserved)
    }

    pub(crate) fn append(&mut self, other: &mut Self) {
        provider::bray_runtime_report_records_append(&mut self.0, &mut other.0);
    }
}

impl Drop for OutgoingRecords {
    fn drop(&mut self) {
        let records = std::mem::take(&mut self.0);

        if records.count != 0 {
            drop(bray_runtime_abi::NativePanicReport::from_records(
                records,
                provider::bray_runtime_report_consumer,
            ));
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use crate::report_provider::{
        bray_runtime_outgoing_activation, bray_runtime_outgoing_admission, bray_runtime_outgoing_discharge,
        bray_runtime_outgoing_retirement, bray_runtime_panic_report_suppression,
    };
    use bray_runtime_abi::NativeRunOutcome;
    use bray_runtime_abi::{NativePanicCause, NativePanicMessage, NativePanicPrimary, NativeSourceAnchor};
    use std::cell::{Cell, RefCell};

    thread_local! {
        static REJECT_ADMISSION: Cell<bool> = const { Cell::new(false) };
    }

    pub(crate) struct AdmissionFailure(bool);

    pub(crate) fn reject_admission() -> AdmissionFailure {
        AdmissionFailure(REJECT_ADMISSION.replace(true))
    }

    pub(super) fn admission_failure() -> bool {
        REJECT_ADMISSION.get()
    }

    impl Drop for AdmissionFailure {
        fn drop(&mut self) {
            REJECT_ADMISSION.set(self.0);
        }
    }

    thread_local! { static RELEASES: RefCell<Vec<usize>> = const { RefCell::new(Vec::new()) }; }

    extern "C" fn release(id: usize, _: usize, _: &mut NativeRunOutcome) {
        RELEASES.with_borrow_mut(|releases| releases.push(id));
    }

    fn admit(count: usize) -> bool {
        let mut outcome = NativeRunOutcome::new(bray_runtime_abi::NativeRunState::COMPLETED, 0);

        bray_runtime_outgoing_admission(&bray_runtime_abi::NativeCleanupStorageBundle::new(count, &[]), &mut outcome);

        outcome.state() == bray_runtime_abi::NativeRunState::COMPLETED
    }

    fn outcome(id: usize) -> NativeRunOutcome {
        NativeRunOutcome::panicked(crate::frame::native_report(NativePanicPrimary::new(
            NativePanicCause::ASSERTION,
            NativeSourceAnchor::new([0; 32], 1, 2, 3, 4),
            NativePanicMessage::new(id, 0, None, Some(release)),
        )))
    }

    #[test]
    fn empty_report_consumes_repeatedly_without_admission() {
        let mut report = crate::frame::native_report(NativePanicPrimary::empty());

        assert!(report.consume(false).is_success());
        assert!(report.consume(false).is_success());
        assert_eq!(report.outgoing_count(), 0);
        assert!(!report.has_reservation());
    }

    #[test]
    fn admitted_records_follow_reports_after_owner_discharge_with_further_admission_denied() {
        RELEASES.with_borrow_mut(Vec::clear);

        assert!(admit(2));

        let first = bray_runtime_outgoing_activation(std::ptr::null(), std::ptr::null_mut());
        let second = bray_runtime_outgoing_activation(std::ptr::null(), std::ptr::null_mut());

        assert!(!admit(usize::MAX));

        let mut primary = outcome(1);
        let mut incident = outcome(2);

        bray_runtime_outgoing_retirement(first, std::ptr::null(), &mut primary);
        bray_runtime_outgoing_retirement(second, std::ptr::null(), &mut incident);
        bray_runtime_outgoing_discharge(&bray_runtime_abi::NativeCleanupStorageBundle::new(2, &[]));

        assert!(!admit(usize::MAX));

        let mut report = primary.take_report();

        bray_runtime_panic_report_suppression(&mut report, &mut incident.take_report());

        assert!(RELEASES.with_borrow(Vec::is_empty));
        assert!(report.consume(false).is_success());
        assert!(report.consume(false).is_success());
        assert_eq!(RELEASES.with_borrow(Clone::clone), [1, 2]);
    }

    #[test]
    fn detached_report_chain_round_trips_without_new_admission_and_releases_once() {
        RELEASES.with_borrow_mut(Vec::clear);

        let mut admitted = crate::outgoing::OutgoingRecords::admit(2).expect("report admission");

        let mut records = crate::RuntimePanic::from_native(outcome(1).take_report()).into_records(&mut admitted);

        let mut later = crate::RuntimePanic::from_native(outcome(2).take_report()).into_records(&mut admitted);

        records.append(&mut later);
        assert_eq!(admitted.len(), 0);

        let report = crate::RuntimePanic::from_records(records);

        assert_eq!(report.suppressed_count(), 1);

        let records = report.into_records(&mut admitted);

        assert_eq!(records.len(), 2);
        assert!(RELEASES.with_borrow(Vec::is_empty));
        drop(records);
        assert_eq!(RELEASES.with_borrow(Clone::clone), [1, 2]);
    }
}
