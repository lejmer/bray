use std::cell::Cell;
use std::sync::atomic::{AtomicBool, Ordering};

use bray_runtime_abi::{
    NativeProductHostDescriptor, NativeProductHostOperation, NativeProductIdentity, NativeReportRecords,
    NativeRunOutcome, NativeRunState, NativeRuntimeConfiguration, NativeStaticDuration, NativeStaticFinalizer,
    NativeStaticHostEntry, NativeStaticIdentity, NativeThreadStaticCleanupRegistration,
};

use crate::product::host::{control, register_thread_static};

thread_local! {
    static RECEIVER: Cell<u32> = const { Cell::new(0) };
    static OBSERVATIONS: Cell<u32> = const { Cell::new(0) };
}

struct Dependent(u32);

impl Drop for Dependent {
    fn drop(&mut self) {
        assert_eq!(RECEIVER.get(), self.0, "incident must retain the receiver state it depends on");

        OBSERVATIONS.set(OBSERVATIONS.get() * 10 + self.0);
    }
}

extern "C" fn prepare() {
    RECEIVER.set(1);
}
extern "C" fn detach() {
    assert_eq!(OBSERVATIONS.get(), 12);
    RECEIVER.set(0);
}
extern "C" fn admission(_: u32, _: &mut NativeRunOutcome) {}
extern "C" fn release_incident(payload: usize, _: usize, _: &mut NativeRunOutcome) {
    drop(Dependent(u32::try_from(payload).expect("test receiver identity fits u32")));
}

fn incident(receiver: usize) -> NativeRunOutcome {
    NativeRunOutcome::panicked(crate::frame::native_report(bray_runtime_abi::NativePanicPrimary::new(
        bray_runtime_abi::NativePanicCause::MESSAGE,
        bray_runtime_abi::NativeSourceAnchor::unavailable(),
        bray_runtime_abi::NativePanicMessage::new(receiver, 0, None, Some(release_incident)),
    )))
}

extern "C" fn finalize(output: &mut NativeRunOutcome) {
    *output = incident(1);
}
extern "C" fn destroy(abandoned: u32, output: &mut NativeRunOutcome) {
    assert_eq!(abandoned, 1);
    assert_eq!(OBSERVATIONS.get(), 1);
    RECEIVER.set(2);
    *output = incident(2);
}

#[test]
fn incidents_retire_before_receiver_destruction_and_detachment() {
    OBSERVATIONS.set(0);

    extern "C" fn access() -> usize {
        1
    }

    extern "C" fn dependency(_: usize) -> NativeStaticIdentity {
        NativeStaticIdentity::new([0; 32])
    }

    extern "C" fn entry(_: usize) -> NativeStaticHostEntry {
        NativeStaticHostEntry::new(
            NativeStaticDuration::PRODUCT,
            NativeStaticIdentity::new([91; 32]),
            0,
            1,
            access,
            prepare,
            NativeStaticFinalizer::new(admission, finalize),
            destroy,
            detach,
            dependency,
            0,
        )
    }

    let descriptor = NativeProductHostDescriptor::new(NativeProductIdentity::new([92; 32]), entry, 1);

    assert_eq!(control(&descriptor, NativeProductHostOperation::FORM).initialized_statics(), 1);

    assert_eq!(control(&descriptor, NativeProductHostOperation::CLOSE).cleanup_incidents(), 2);

    assert_eq!(RECEIVER.get(), 0);
    assert_eq!(OBSERVATIONS.get(), 12);
}

#[test]
fn foreign_callback_during_thread_cleanup_restores_the_execution() {
    static CLEANED: AtomicBool = AtomicBool::new(false);

    extern "C" fn access() -> usize {
        1
    }

    extern "C" fn ignore() {}

    extern "C" fn no_dependency(_: usize) -> NativeStaticIdentity {
        NativeStaticIdentity::new([0; 32])
    }

    extern "C" fn no_destruction(_: u32, _: &mut NativeRunOutcome) {}

    fn executing() -> bool {
        crate::native::retain_current_runtime()
            .expect("the execution lookup succeeds")
            .is_some()
    }

    extern "C" fn nested(_: usize, outcome: &mut NativeRunOutcome, _: &mut NativeReportRecords) {
        assert!(!executing(), "the nested entry must not see the execution of its thread");

        *outcome = NativeRunOutcome::new(NativeRunState::COMPLETED, 0);
    }

    extern "C" fn finalize(_: &mut NativeRunOutcome) {
        assert!(executing(), "the cleanup starts with the execution of its thread");

        let mut outcome = NativeRunOutcome::new(NativeRunState::RUNTIME_FAILURE, 4);

        crate::native::bray_runtime_foreign_callback_execution(nested, 0, &mut outcome);

        assert_eq!(outcome.state(), NativeRunState::COMPLETED);
        assert!(executing(), "the nested entry must give the execution back");

        CLEANED.store(true, Ordering::SeqCst);
    }

    extern "C" fn entry(_: usize) -> NativeStaticHostEntry {
        NativeStaticHostEntry::new(
            NativeStaticDuration::EXACT_THREAD,
            NativeStaticIdentity::new([93; 32]),
            0,
            0,
            access,
            ignore,
            NativeStaticFinalizer::new(admission, finalize),
            no_destruction,
            ignore,
            no_dependency,
            0,
        )
    }

    let _isolation = crate::native::test_runtime_isolation();

    // The thread leaves through its native exit hook, which cleans its statics.
    std::thread::spawn(|| {
        let descriptor = Box::leak(Box::new(NativeProductHostDescriptor::new(
            NativeProductIdentity::new([94; 32]),
            entry,
            1,
        )));

        assert!(crate::native::initialize(NativeRuntimeConfiguration::new(1, 1)).is_success());

        let registration = NativeThreadStaticCleanupRegistration::new(descriptor, NativeStaticIdentity::new([93; 32]));

        assert!(register_thread_static(&registration).is_success());
    })
    .join()
    .expect("the thread cleans its statics");

    assert!(CLEANED.load(Ordering::SeqCst), "the thread kept its static");
}
