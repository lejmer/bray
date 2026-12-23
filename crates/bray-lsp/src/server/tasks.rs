use std::collections::{BTreeMap, VecDeque};

use bray_compilation::CancellationToken;
use serde_json::Value;

use super::documents::Cursor;
use super::requests::PendingTask;
use crate::query::Query;
use crate::workspace::{CompilationRevision, DocumentSnapshot, Workspace};

/// The queries that wait for a worker or run on one.
#[derive(Default)]
pub(super) struct Tasks {
    pending_requests: VecDeque<PendingTask>,
    pending_diagnostics: VecDeque<PendingTask>,
    active_requests: usize,
    active_diagnostics: usize,
    requests: BTreeMap<String, InFlight>,
    diagnostics: BTreeMap<String, InFlight>,
    last_task: u64,
}

struct InFlight {
    task: u64,
    /// The request that waits for the result, unless the task is for diagnostics.
    id: Option<Value>,
    uri: String,
    compilation_revision: CompilationRevision,
    /// The cursor of a completion request.
    cursor: Option<Cursor>,
    cancellation: CancellationToken,
}

impl Tasks {
    /// Queues a client request on one document snapshot. A completion request also has the cursor that it is for.
    pub(super) fn queue_request(
        &mut self,
        id: Value,
        document: DocumentSnapshot,
        query: Query,
        cursor: Option<Cursor>,
    ) {
        let task = self.next_task();
        let key = request_key(&id);
        let request = PendingTask::new(task, Some(id), document, query);

        self.requests.insert(key, InFlight::new(&request, cursor));
        self.pending_requests.push_back(request);
    }

    /// Queues the diagnostics of one document snapshot in place of the diagnostics of an earlier one.
    pub(super) fn queue_diagnostics(&mut self, document: DocumentSnapshot) {
        self.cancel_diagnostics(&document.uri);

        let task = PendingTask::new(self.next_task(), None, document, Query::Diagnostics);
        let in_flight = InFlight::new(&task, None);

        self.diagnostics.insert(in_flight.uri.clone(), in_flight);
        self.pending_diagnostics.push_back(task);
    }

    /// Takes the next task for one of `workers` workers, if one is free for it.
    ///
    /// Someone waits for the answer to a request, so requests go before diagnostics. Diagnostics of many documents
    /// also leave one worker free, because each can take as long as the check of a whole file.
    pub(super) fn start_next(&mut self, workers: usize) -> Option<PendingTask> {
        if self.active_requests + self.active_diagnostics >= workers {
            return None;
        }

        if let Some(request) = self.pending_requests.pop_front() {
            self.active_requests += 1;

            return Some(request);
        }

        if self.active_diagnostics > 0 && self.active_diagnostics + 1 >= workers {
            return None;
        }

        let diagnostics = self.pending_diagnostics.pop_front()?;

        self.active_diagnostics += 1;

        Some(diagnostics)
    }

    /// Records that a task has ended. Returns whether its result is still wanted.
    pub(super) fn finish(&mut self, task: u64, id: Option<&Value>, uri: &str) -> bool {
        let (active, tasks, key) = match id {
            Some(id) => (&mut self.active_requests, &mut self.requests, request_key(id)),
            None => (&mut self.active_diagnostics, &mut self.diagnostics, uri.to_owned()),
        };

        *active -= 1;

        let wanted = tasks.get(&key).is_some_and(|in_flight| in_flight.task == task);

        if wanted {
            tasks.remove(&key);
        }

        wanted
    }

    /// Stops a request, and returns its identifier if it has no answer yet.
    ///
    /// The worker can take a while to notice, so the caller answers the request instead of waiting for it.
    pub(super) fn cancel_request(&mut self, id: &Value) -> Option<Value> {
        self.requests.remove(&request_key(id)).and_then(InFlight::stop)
    }

    /// Stops the work for one document, and returns the requests that have no answer yet.
    ///
    /// Completions that still answer the new text go on. The client narrows a list by what the user has typed
    /// meanwhile, so the answer to a request from the start of a word is still wanted later in that word.
    pub(super) fn cancel_document(&mut self, uri: &str, text: Option<&str>) -> Vec<Value> {
        self.cancel_diagnostics(uri);

        self.stop_requests(|request| {
            let still_answers = text
                .zip(request.cursor.as_ref())
                .is_some_and(|(text, cursor)| cursor.in_text(text).is_some());

            request.uri == uri && !still_answers
        })
    }

    /// Stops everything whose compilation `workspace` has replaced, and returns the requests that have no answer yet.
    ///
    /// Completions go on, because an earlier compilation can answer them.
    pub(super) fn cancel_stale(&mut self, workspace: &Workspace) -> Vec<Value> {
        let stale = |task: &InFlight| !workspace.is_current(&task.compilation_revision);

        for (_, diagnostics) in self.diagnostics.extract_if(.., |_, task| stale(task)) {
            diagnostics.stop();
        }

        self.stop_requests(|request| request.cursor.is_none() && stale(request))
    }

    pub(super) fn cancel_all(&mut self) {
        for (_, task) in std::mem::take(&mut self.requests)
            .into_iter()
            .chain(std::mem::take(&mut self.diagnostics))
        {
            task.stop();
        }
    }

    pub(super) fn is_idle(&self) -> bool {
        self.active_requests + self.active_diagnostics == 0
            && self.pending_requests.is_empty()
            && self.pending_diagnostics.is_empty()
    }

    fn cancel_diagnostics(&mut self, uri: &str) {
        if let Some(diagnostics) = self.diagnostics.remove(uri) {
            diagnostics.stop();
        }
    }

    fn stop_requests(&mut self, outdated: impl Fn(&InFlight) -> bool) -> Vec<Value> {
        self.requests
            .extract_if(.., |_, request| outdated(request))
            .filter_map(|(_, request)| request.stop())
            .collect()
    }

    const fn next_task(&mut self) -> u64 {
        self.last_task += 1;

        self.last_task
    }
}

impl InFlight {
    fn new(task: &PendingTask, cursor: Option<Cursor>) -> Self {
        // The worker takes the task, so the event loop owns what it needs to cancel it.
        Self {
            task: task.task,
            id: task.id.clone(),
            uri: task.document.uri.clone(),
            compilation_revision: task.document.compilation_revision.clone(),
            cursor,
            cancellation: task.cancellation.clone(),
        }
    }

    /// Stops the task and returns the request that waits for it.
    fn stop(self) -> Option<Value> {
        self.cancellation.cancel();

        self.id
    }
}

pub(super) fn request_key(id: &Value) -> String {
    id.to_string()
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::Tasks;
    use crate::query::Query;
    use crate::test_support::ProjectFixture;
    use crate::workspace::DocumentSnapshot;

    #[test]
    fn queuing_new_diagnostics_cancels_the_superseded_task() {
        let document = document();
        let mut tasks = Tasks::default();

        tasks.queue_diagnostics(document.clone());
        tasks.queue_diagnostics(document);

        let cancelled = [(); 2].map(|()| {
            tasks
                .start_next(3)
                .unwrap_or_else(|| panic!("both diagnostic tasks should be queued"))
                .cancellation
                .is_cancelled()
        });

        assert_eq!(cancelled, [true, false]);
    }

    #[test]
    fn requests_start_before_diagnostics() {
        let mut tasks = Tasks::default();
        let document = document();

        tasks.queue_diagnostics(document.clone());
        tasks.queue_request(json!(1), document, Query::DocumentSymbols, None);

        assert_eq!(started(&mut tasks, 1), [Some(json!(1))]);
    }

    #[test]
    fn diagnostics_leave_a_worker_free_for_requests() {
        let mut tasks = Tasks::default();
        let document = document();

        for index in 0..3 {
            // Each document has its own diagnostics.
            tasks.queue_diagnostics(DocumentSnapshot {
                uri: format!("file:///{index}.bray"),
                ..document.clone()
            });
        }

        assert_eq!(started(&mut tasks, 3), [None, None]);

        tasks.queue_request(json!(1), document, Query::DocumentSymbols, None);

        assert_eq!(started(&mut tasks, 3), [Some(json!(1))]);
    }

    /// Starts tasks until no worker is free for the next one. Returns the requests that they answer.
    fn started(tasks: &mut Tasks, workers: usize) -> Vec<Option<Value>> {
        std::iter::from_fn(|| tasks.start_next(workers)).map(|task| task.id).collect()
    }

    fn document() -> DocumentSnapshot {
        let fixture = ProjectFixture::new();

        let (workspace, uri) = fixture.open_workspace(fixture.source_text);

        workspace
            .document(&uri)
            .unwrap_or_else(|| panic!("the document should be open"))
    }
}
