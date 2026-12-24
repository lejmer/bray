use std::collections::BTreeMap;
use std::fmt;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, Weak};

use crate::CancellationObservation;

struct CancellationState {
    requested: AtomicBool,
    shields: AtomicUsize,
    children: Mutex<Vec<Weak<CancellationState>>>,
    wakes: Mutex<CancellationWakes>,
}

#[derive(Default)]
struct CancellationWakes {
    next_id: u64,
    registered: BTreeMap<u64, Arc<dyn CancellationWake>>,
}

impl fmt::Debug for CancellationState {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("CancellationState")
            .field("requested", &self.requested)
            .field("shields", &self.shields)
            .finish_non_exhaustive()
    }
}

/// Shared cancellation state for one structured run or child task.
#[derive(Clone, Debug)]
pub(crate) struct HostContext {
    state: Arc<CancellationState>,
}

impl HostContext {
    /// Creates an uncancelled root context.
    pub fn root() -> Self {
        Self {
            state: Arc::new(CancellationState {
                requested: AtomicBool::new(false),
                shields: AtomicUsize::new(0),
                children: Mutex::new(Vec::new()),
                wakes: Mutex::new(CancellationWakes::default()),
            }),
        }
    }

    /// Creates a child that observes cancellation requested by this context.
    pub fn child(&self) -> Self {
        let child = Self::root();

        let mut children = self.state.children.lock().unwrap_or_else(std::sync::PoisonError::into_inner);

        children.retain(|child| child.strong_count() != 0);
        children.push(Arc::downgrade(&child.state));

        if self.state.requested.load(Ordering::Acquire) {
            child.request();
        }

        child
    }

    /// Requests cancellation for this context and every current descendant.
    ///
    /// Returns whether this call changed this context's request state.
    pub fn request(&self) -> bool {
        let mut changed = false;
        let mut pending = vec![Arc::clone(&self.state)];

        while let Some(state) = pending.pop() {
            let state_changed = state
                .requested
                .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
                .is_ok();

            if Arc::ptr_eq(&state, &self.state) {
                changed = state_changed;
            }

            collect_children(&state, &mut pending);

            if state_changed {
                notify_if_observable(&state);
            }
        }

        changed
    }

    /// Returns whether cancellation is currently observable by this context.
    pub fn is_requested(&self) -> bool {
        self.state.requested.load(Ordering::Acquire) && self.state.shields.load(Ordering::Acquire) == 0
    }

    /// Returns whether a request of this run, or one that its native thread received, can take effect now.
    pub(crate) fn delivers(&self, thread_requested: bool) -> bool {
        let shielded = self.state.shields.load(Ordering::Acquire) != 0;

        !shielded && (thread_requested || self.state.requested.load(Ordering::Acquire))
    }

    /// Captures pending and currently observable cancellation state.
    pub fn observation(&self) -> CancellationObservation {
        let requested = self.state.requested.load(Ordering::Acquire);

        let observable = requested && self.state.shields.load(Ordering::Acquire) == 0;

        CancellationObservation::new(requested, observable)
    }

    /// Temporarily shields cleanup from observing a pending cancellation request.
    pub(crate) fn enter_shield(&self) {
        // Each shield needs a live call frame or owned guard, so the count cannot reach usize::MAX.
        self.state
            .shields
            .try_update(Ordering::AcqRel, Ordering::Acquire, |depth| depth.checked_add(1))
            .expect("cancellation shield count must not overflow");
    }

    pub(crate) fn leave_shield(&self) {
        // Only a paired generated leave or an owned CancellationShield can release a shield.
        let previous = self
            .state
            .shields
            .try_update(Ordering::AcqRel, Ordering::Acquire, |depth| depth.checked_sub(1))
            .expect("cancellation shield count must not underflow");

        if previous == 1 {
            notify_if_observable(&self.state);
        }
    }

    /// Registers a notification that makes suspended work observe cancellation.
    pub(crate) fn register_wake(
        &self,
        wake: Arc<dyn CancellationWake>,
    ) -> Result<CancellationWakeRegistration, CancellationWakeRegistrationError> {
        let id = {
            let mut wakes = self.state.wakes.lock().unwrap_or_else(std::sync::PoisonError::into_inner);

            let Some(next_id) = wakes.next_id.checked_add(1) else {
                return Err(CancellationWakeRegistrationError::IdentityExhausted);
            };

            let id = wakes.next_id;

            wakes.next_id = next_id;
            wakes.registered.insert(id, Arc::clone(&wake));

            id
        };

        if self.is_requested() {
            wake.wake();
        }

        Ok(CancellationWakeRegistration { id, state: Arc::downgrade(&self.state) })
    }
}

impl Default for HostContext {
    fn default() -> Self {
        Self::root()
    }
}

/// Infallible notification used when cancellation becomes observable.
pub(crate) trait CancellationWake: Send + Sync + 'static {
    /// Makes suspended work runnable so it can observe cancellation.
    fn wake(&self);
}

impl<F> CancellationWake for F
where
    F: Fn() + Send + Sync + 'static,
{
    fn wake(&self) {
        self();
    }
}

/// Failure to register a cancellation wake.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum CancellationWakeRegistrationError {
    /// Cancellation-wake identities were exhausted.
    IdentityExhausted,
}

/// Registration whose lifetime keeps one cancellation wake active.
#[derive(Debug)]
pub(crate) struct CancellationWakeRegistration {
    id: u64,
    state: Weak<CancellationState>,
}

impl Drop for CancellationWakeRegistration {
    fn drop(&mut self) {
        let Some(state) = self.state.upgrade() else {
            return;
        };

        let removed = {
            let mut wakes = state.wakes.lock().unwrap_or_else(std::sync::PoisonError::into_inner);

            wakes.registered.remove(&self.id)
        };

        drop(removed);
    }
}

fn collect_children(state: &CancellationState, pending: &mut Vec<Arc<CancellationState>>) {
    let mut children = state.children.lock().unwrap_or_else(std::sync::PoisonError::into_inner);

    children.retain(|child| {
        if let Some(child) = child.upgrade() {
            pending.push(child);

            true
        } else {
            false
        }
    });
}

fn notify_if_observable(state: &CancellationState) {
    if !state.requested.load(Ordering::Acquire) || state.shields.load(Ordering::Acquire) != 0 {
        return;
    }

    let wakes: Vec<_> = state
        .wakes
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .registered
        .values()
        .cloned()
        .collect();

    for wake in wakes {
        wake.wake();
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use crate::CancellationContext as HostContext;

    #[test]
    fn cancellation_propagates_to_existing_and_later_children() {
        let root = HostContext::root();
        let child = root.child();
        let grandchild = child.child();

        assert!(root.request());
        assert!(!root.request());

        assert!(child.is_requested());
        assert!(grandchild.is_requested());
        assert!(root.child().is_requested());
    }

    #[test]
    fn cleanup_shields_delay_observation_without_losing_the_request() {
        let context = HostContext::root();
        let shield = context.shield();

        context.request();

        assert!(!context.is_requested());

        drop(shield);

        assert!(context.is_requested());
    }

    #[test]
    fn cancellation_wakes_are_delayed_by_shields_and_removed_with_registration() {
        let context = HostContext::root();
        let shield = context.shield();
        let wake_count = Arc::new(AtomicUsize::new(0));
        let observed_count = Arc::clone(&wake_count);

        let registration = context
            .register_wake(|| {
                Arc::new(move || {
                    observed_count.fetch_add(1, Ordering::Relaxed);
                })
            })
            .unwrap_or_else(|error| panic!("cancellation wake must register: {error:?}"));

        context.request();

        assert_eq!(wake_count.load(Ordering::Relaxed), 0);

        drop(shield);

        assert_eq!(wake_count.load(Ordering::Relaxed), 1);

        drop(registration);
        context.request();

        assert_eq!(wake_count.load(Ordering::Relaxed), 1);
    }
}

#[cfg(test)]
mod disposal_tests {
    use std::sync::Arc;

    use crate::CancellationContext;

    use super::CancellationWake;

    struct ReentrantWake(CancellationContext);

    impl CancellationWake for ReentrantWake {
        fn wake(&self) {}
    }

    impl Drop for ReentrantWake {
        fn drop(&mut self) {
            self.0.request();
        }
    }

    #[test]
    fn registration_disposal_can_reenter_cancellation() {
        let context = CancellationContext::root();

        let registration = context
            .register_wake(|| Arc::new(ReentrantWake(context.clone())))
            .expect("host wake registration succeeds");

        drop(registration);
        assert!(context.is_requested());
    }
}
