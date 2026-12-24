use std::cell::Cell;

use bray_runtime_abi::{NativeReportRecords, NativeRunOutcome, NativeRunState};

use crate::outgoing::OutgoingRecords;

// The test body of an entry, which starts with a completed outcome.
type Operation = extern "C-unwind" fn(usize, &mut NativeRunOutcome);
type Callback = extern "C" fn(usize, &mut NativeRunOutcome, &mut NativeReportRecords);
type Entry = extern "C" fn(Callback, usize, &mut NativeRunOutcome) -> u32;

#[expect(unsafe_code, reason = "native tests exercise the linked production Bray entry provider")]
unsafe extern "C" {
    safe fn bray_runtime_synchronous_root_execution(
        callback: Callback,
        context: usize,
        outcome: &mut NativeRunOutcome,
    ) -> u32;
    pub(crate) safe fn bray_runtime_foreign_callback_execution(
        callback: Callback,
        context: usize,
        outcome: &mut NativeRunOutcome,
    ) -> u32;
}

thread_local! {
    static CURRENT: Cell<Option<Operation>> = const { Cell::new(None) };
}

pub(super) extern "C" fn root(callback: Operation, context: usize) -> NativeRunOutcome {
    execute(bray_runtime_synchronous_root_execution, callback, context)
}

pub(super) extern "C" fn foreign(callback: Operation, context: usize) -> NativeRunOutcome {
    execute(bray_runtime_foreign_callback_execution, callback, context)
}

fn execute(entry: Entry, callback: Operation, context: usize) -> NativeRunOutcome {
    let _isolation = super::state::test_runtime_isolation();

    let _bridge = match super::bridge::Scope::enter() {
        Ok(bridge) => bridge,
        Err(status) => return runtime_failure(status),
    };

    let _callback = CallbackScope(CURRENT.replace(Some(callback)));
    let mut outcome = NativeRunOutcome::new(NativeRunState::RUNTIME_FAILURE, 4);
    let _status = entry(invoke, context, &mut outcome);

    outcome
}

struct CallbackScope(Option<Operation>);

impl Drop for CallbackScope {
    fn drop(&mut self) {
        CURRENT.set(self.0);
    }
}

extern "C" fn invoke(context: usize, destination: &mut NativeRunOutcome, records: &mut NativeReportRecords) {
    let chain = std::mem::take(records);
    let mut admitted = OutgoingRecords::from_parts(chain.head, chain.tail, chain.count);

    if crate::frame::reserve_rust_panic_backings(&mut admitted).is_err() {
        *destination = allocation_failure();
        return;
    }

    let callback = CURRENT
        .get()
        .expect("test callback remains installed through its synchronous native call");

    let mut published = NativeRunOutcome::new(NativeRunState::COMPLETED, 0);
    let result = crate::root::contain_callback(|| callback(context, &mut published), &mut admitted);

    *destination = match result {
        crate::RunOutcome::Completed(()) => published,
        crate::RunOutcome::Cancelled if published.state() == NativeRunState::PANICKED => published,
        crate::RunOutcome::Cancelled => NativeRunOutcome::new(NativeRunState::CANCELLED, 0),
        crate::RunOutcome::Panicked(panic) => {
            append_panic(&mut published, panic, &mut admitted);

            published
        }
    };

    let (head, tail, count) = admitted.into_parts();

    *records = NativeReportRecords { head, tail, count };
}

fn runtime_failure(status: bray_runtime_abi::NativeRuntimeStatus) -> NativeRunOutcome {
    NativeRunOutcome::new(NativeRunState::RUNTIME_FAILURE, status.code() as usize)
}

fn allocation_failure() -> NativeRunOutcome {
    NativeRunOutcome::panicked(crate::frame::native_report(bray_runtime_abi::NativePanicPrimary::new(
        bray_runtime_abi::NativePanicCause::ALLOCATION_FAILURE,
        bray_runtime_abi::NativeSourceAnchor::unavailable(),
        bray_runtime_abi::NativePanicMessage::empty(),
    )))
}

/// Appends a later panic without replacing an already-published primary owner.
fn append_panic(
    outcome: &mut NativeRunOutcome,
    panic: crate::RuntimePanic,
    admitted: &mut crate::outgoing::OutgoingRecords,
) {
    let report = if outcome.state() == NativeRunState::PANICKED {
        let mut report = crate::RuntimePanic::from_native(outcome.take_report());

        report.append(panic, admitted);

        report
    } else {
        panic
    };

    *outcome = NativeRunOutcome::panicked(report.into_native());
}

mod tests {
    use bray_runtime_abi::{NativeRunOutcome, NativeRunState};

    use super::Operation;

    extern "C-unwind" fn assert_independent_native_task(_: usize, outcome: &mut NativeRunOutcome) {
        assert!(crate::current_task_execution_context().is_none());
        assert!(!crate::current_run_cancellation_requested());

        #[cfg(feature = "test-output")]
        assert!(crate::context::current_task_output().is_none());

        *outcome = NativeRunOutcome::new(NativeRunState::COMPLETED, 0);
    }

    fn assert_reentrant_entry_isolates_and_restores_outer_context(
        execute: extern "C" fn(Operation, usize) -> NativeRunOutcome,
    ) {
        let cancellation = crate::CancellationContext::root();

        assert!(cancellation.request());

        #[cfg(feature = "test-output")]
        let output = Some(bray_platform::RunOutputContext::discarded());

        #[cfg(not(feature = "test-output"))]
        let output = ();

        crate::context::with_run_cancellation_context(cancellation, || {
            crate::context::with_task_output(output, || {
                let outcome = execute(assert_independent_native_task, 0);

                assert_eq!(outcome.state(), NativeRunState::COMPLETED);
                assert!(crate::current_task_execution_context().is_none());
                assert!(crate::current_run_cancellation_requested());

                #[cfg(feature = "test-output")]
                assert!(crate::context::current_task_output().is_some());
            });
        });

        assert!(crate::current_task_execution_context().is_none());
    }

    #[test]
    fn reentrant_foreign_callback_isolates_and_restores_outer_context() {
        assert_reentrant_entry_isolates_and_restores_outer_context(super::foreign);
    }

    #[test]
    fn reentrant_synchronous_root_isolates_and_restores_outer_context() {
        assert_reentrant_entry_isolates_and_restores_outer_context(super::root);
    }

    extern "C-unwind" fn write_then_cancel(_: usize, outcome: &mut NativeRunOutcome) {
        *outcome =
            NativeRunOutcome::panicked(crate::frame::native_report(bray_runtime_abi::NativePanicPrimary::empty()));

        crate::root::propagate_current_run_cancellation();
    }

    #[test]
    fn callback_cancellation_preserves_an_already_published_panic() {
        let mut outcome = super::root(write_then_cancel, 0);

        assert_eq!(outcome.state(), NativeRunState::PANICKED);
        assert!(outcome.take_report().consume(false).is_success());
    }
}
