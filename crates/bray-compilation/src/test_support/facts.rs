use std::collections::BTreeSet;
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

use crate::fact::{CompilationFactKey, FactCellTestEvent, FactCellTestObserver, FactEvaluationTestObserver};

const FACT_OBSERVATION_TIMEOUT: Duration = Duration::from_secs(5);

pub(crate) struct FactTestGate {
    held_event: FactCellTestEvent,
    shared: Arc<(Mutex<FactTestGateState>, Condvar)>,
}

#[derive(Clone, Default)]
pub(crate) struct FactEvaluationLog {
    keys: Arc<Mutex<Vec<CompilationFactKey>>>,
}

impl FactEvaluationLog {
    pub(crate) fn observer(&self) -> FactEvaluationTestObserver {
        let keys = Arc::clone(&self.keys);

        FactEvaluationTestObserver::new(move |key| {
            keys.lock()
                .unwrap_or_else(|_| panic!("fact evaluation log must remain available"))
                .push(key.clone());
        })
    }

    pub(crate) fn keys(&self) -> BTreeSet<CompilationFactKey> {
        self.keys
            .lock()
            .unwrap_or_else(|_| panic!("fact evaluation log must remain available"))
            .iter()
            .cloned()
            .collect()
    }
}

#[derive(Default)]
struct FactTestGateState {
    computing: usize,
    waiting: usize,
    computed: usize,
    abandoned: usize,
    released: bool,
}

impl FactTestGate {
    pub(crate) fn holding(held_event: FactCellTestEvent) -> Self {
        Self {
            held_event,
            shared: Arc::new((Mutex::new(FactTestGateState::default()), Condvar::new())),
        }
    }

    pub(crate) fn observer(&self) -> FactCellTestObserver {
        let held_event = self.held_event;
        let shared = Arc::clone(&self.shared);

        FactCellTestObserver::new(move |event| {
            let (state, changed) = &*shared;

            let mut state = state.lock().unwrap_or_else(|_| panic!("fact test gate must remain available"));

            state.record(event);
            changed.notify_all();

            while event == held_event && !state.released {
                state = changed
                    .wait(state)
                    .unwrap_or_else(|_| panic!("fact test gate must remain available"));
            }
        })
    }

    pub(crate) fn wait_until_observed(&self, event: FactCellTestEvent, count: usize) {
        let (state, changed) = &*self.shared;

        let state = state.lock().unwrap_or_else(|_| panic!("fact test gate must remain available"));

        let waited = changed
            .wait_timeout_while(state, FACT_OBSERVATION_TIMEOUT, |state| state.count(event) < count)
            .unwrap_or_else(|_| panic!("fact test gate must remain available"));

        if waited.0.count(event) < count {
            drop(waited.0);
            self.release();

            panic!("fact test event was not observed before the timeout");
        }
    }

    pub(crate) fn release(&self) {
        let (state, changed) = &*self.shared;

        let mut state = state.lock().unwrap_or_else(|_| panic!("fact test gate must remain available"));

        state.released = true;
        changed.notify_all();
    }
}

impl FactTestGateState {
    fn record(&mut self, event: FactCellTestEvent) {
        match event {
            FactCellTestEvent::Computing => self.computing += 1,
            FactCellTestEvent::Waiting => self.waiting += 1,
            FactCellTestEvent::Computed => self.computed += 1,
            FactCellTestEvent::Abandoned(_) => self.abandoned += 1,
        }
    }

    const fn count(&self, event: FactCellTestEvent) -> usize {
        match event {
            FactCellTestEvent::Computing => self.computing,
            FactCellTestEvent::Waiting => self.waiting,
            FactCellTestEvent::Computed => self.computed,
            FactCellTestEvent::Abandoned(_) => self.abandoned,
        }
    }
}
