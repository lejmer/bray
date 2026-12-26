#[cfg(any(peer_workload = "task_switches", peer_workload = "task_starts"))]
mod tasks {
    use std::collections::VecDeque;
    use std::future::Future;
    use std::pin::Pin;
    use std::sync::{Arc, Mutex};
    use std::task::{Context, Poll, Wake, Waker};

    type Ready = Arc<Mutex<VecDeque<Arc<Task>>>>;

    /// One queue of ready tasks that the calling thread serves in order.
    #[derive(Clone, Default)]
    pub struct Executor {
        ready: Ready,
    }

    struct Task {
        future: Mutex<Option<Pin<Box<dyn Future<Output = ()> + Send>>>>,
        ready: Ready,
    }

    impl Wake for Task {
        fn wake(self: Arc<Self>) {
            let ready = Arc::clone(&self.ready);

            ready.lock().expect("no holder panics").push_back(self);
        }
    }

    struct Outcome<T> {
        value: Option<T>,
        waiter: Option<Waker>,
    }

    pub struct Join<T> {
        outcome: Arc<Mutex<Outcome<T>>>,
    }

    impl<T> Future for Join<T> {
        type Output = T;

        fn poll(self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<T> {
            let mut outcome = self.outcome.lock().expect("no holder panics");

            match outcome.value.take() {
                Some(value) => Poll::Ready(value),
                None => {
                    outcome.waiter = Some(context.waker().clone());

                    Poll::Pending
                }
            }
        }
    }

    impl Executor {
        pub fn start<T: Send + 'static>(&self, future: impl Future<Output = T> + Send + 'static) -> Join<T> {
            let outcome = Arc::new(Mutex::new(Outcome {
                value: None,
                waiter: None,
            }));

            let shared = Arc::clone(&outcome);

            let task = Arc::new(Task {
                future: Mutex::new(Some(Box::pin(async move {
                    let value = future.await;
                    let mut outcome = shared.lock().expect("no holder panics");

                    outcome.value = Some(value);

                    if let Some(waiter) = outcome.waiter.take() {
                        waiter.wake();
                    }
                }))),
                ready: Arc::clone(&self.ready),
            });

            task.wake();

            Join { outcome }
        }

        /// Runs the future and every task that it starts.
        pub fn run<T: Send + 'static>(&self, future: impl Future<Output = T> + Send + 'static) -> Option<T> {
            let root = self.start(future);

            loop {
                let next = self.ready.lock().expect("no holder panics").pop_front();

                let Some(task) = next else { break };

                let waker = Waker::from(Arc::clone(&task));
                let mut slot = task.future.lock().expect("no holder panics");

                if let Some(future) = slot.as_mut()
                    && future.as_mut().poll(&mut Context::from_waker(&waker)).is_ready()
                {
                    *slot = None;
                }
            }

            root.outcome.lock().expect("no holder panics").value.take()
        }
    }

    #[cfg(peer_workload = "task_switches")]
    pub struct Yield {
        pub yielded: bool,
    }

    #[cfg(peer_workload = "task_switches")]
    impl Future for Yield {
        type Output = ();

        fn poll(mut self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<()> {
            if self.yielded {
                return Poll::Ready(());
            }

            self.yielded = true;
            context.waker().wake_by_ref();

            Poll::Pending
        }
    }
}

#[cfg(peer_workload = "task_switches")]
async fn take_turns(count: usize) -> usize {
    let mut turns = 0;

    while turns < count {
        tasks::Yield { yielded: false }.await;
        turns += 1;
    }

    turns
}

#[cfg(peer_workload = "task_switches")]
fn workload() -> bool {
    let executor = tasks::Executor::default();
    let starter = executor.clone();

    let turns = executor.run(async move {
        let first = starter.start(take_turns(8_192));
        let second = starter.start(take_turns(8_192));

        first.await + second.await
    });

    turns == Some(16_384)
}

#[cfg(peer_workload = "task_starts")]
async fn next_value(value: u64) -> u64 {
    let first = value ^ (value << 13);
    let second = first ^ (first >> 7);

    second ^ (second << 17)
}

#[cfg(peer_workload = "task_starts")]
fn workload() -> bool {
    let executor = tasks::Executor::default();
    let starter = executor.clone();

    let value = executor.run(async move {
        let mut value = 88_172_645_463_325_252;

        for _ in 0..1_024 {
            value = starter.start(next_value(value)).await;
        }

        value
    });

    value == Some(4_723_409_133_481_682_248)
}
