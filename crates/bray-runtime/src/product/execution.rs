use std::collections::BTreeMap;
use std::mem::MaybeUninit;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

use bray_runtime_abi::{
    NativeProductCleanupBody, NativeProductCleanupResult, NativeProductExecution, NativeRuntimeStatus,
};

use crate::native::RetainedRuntime;

// rust-style: allow(global-mutable-state, reason = "resource numbers cross the native boundary, so they are unique in the process")
static NEXT_RESOURCE: AtomicUsize = AtomicUsize::new(1);
// Each resource holds one Source service claim. Callouts share it through the
// Arc count, so a borrow never needs a driver or attachment to release a claim.
// rust-style: allow(global-mutable-state, reason = "native code passes only a resource number, and this table finds the resource")
static RESOURCES: OnceLock<Mutex<BTreeMap<usize, Option<Arc<RetainedRuntime>>>>> = OnceLock::new();

fn resources() -> &'static Mutex<BTreeMap<usize, Option<Arc<RetainedRuntime>>>> {
    RESOURCES.get_or_init(|| Mutex::new(BTreeMap::new()))
}

fn runtime(resource: usize) -> Option<Arc<RetainedRuntime>> {
    // Callouts can reenter product control, so retain the runtime outside the resource lock.
    resources()
        .lock()
        .expect("execution retention remains available")
        .get(&resource)
        .expect("Bray retains this execution resource until release")
        .clone()
}

pub(crate) fn acquire(output: &mut MaybeUninit<NativeProductExecution>) -> NativeRuntimeStatus {
    let resource = match NEXT_RESOURCE.try_update(Ordering::Relaxed, Ordering::Relaxed, |value| value.checked_add(1)) {
        Ok(resource) => resource,
        Err(_) => return NativeRuntimeStatus::IDENTITY_EXHAUSTED,
    };

    let retained = match crate::native::retain_current_runtime() {
        Ok(retained) => retained,
        Err(status) => return status,
    };

    resources()
        .lock()
        .expect("execution retention remains available")
        .insert(resource, retained.map(Arc::new));

    output.write(NativeProductExecution {
        resource,
        with_cleanup,
        detach_workers,
        release,
        current_worker,
    });

    NativeRuntimeStatus::SUCCESS
}

extern "C" fn with_cleanup(
    resource: usize,
    context: usize,
    body: NativeProductCleanupBody,
    attachment: u64,
) -> NativeProductCleanupResult {
    let runtime = runtime(resource);

    let cleanup = || {
        crate::native::with_static_cleanup_context(runtime.as_deref(), || {
            assert!(
                body(context).is_success(),
                "Bray terminal work completes after its cleanup context has entered"
            );
        })
    };

    let result = if attachment == 0 {
        cleanup()
    } else {
        assert_eq!(
            crate::bootstrap::current_runtime_thread().map(|thread| thread.id().raw()),
            Some(attachment),
            "Bray retains the selected exact-thread epoch through this callback"
        );

        crate::bootstrap::with_thread_cleanup(attachment, cleanup)
    };

    match result {
        Ok(((), failed)) => NativeProductCleanupResult {
            status: NativeRuntimeStatus::SUCCESS,
            incidents: usize::from(failed),
        },
        Err(status) => NativeProductCleanupResult { status, incidents: 0 },
    }
}

extern "C" fn detach_workers(resource: usize, product: usize) {
    if let Some(runtime) = runtime(resource) {
        runtime.detach_product_workers(product);
    }
}

extern "C" fn release(resource: usize) {
    let runtime = resources()
        .lock()
        .expect("execution retention remains available")
        .remove(&resource)
        .expect("Bray releases each execution resource exactly once");

    // Bray releases the resource only from its owner's destructor, after every
    // callout has returned, so this map entry holds the last share of the claim.
    let runtime = runtime.map(|runtime| {
        Arc::into_inner(runtime).expect("Bray releases an execution resource only after its callouts return")
    });

    drop(runtime);
}

extern "C" fn current_worker(resource: usize) -> u32 {
    u32::from(runtime(resource).is_some_and(|runtime| runtime.owns_current_worker()))
}
