use std::collections::BTreeSet;
use std::time::{Duration, Instant};

use crossbeam_channel::{Receiver, Sender};

use super::event_loop::Event;
use crate::workspace::{AppliedChanges, Workspace, WorkspaceChange};

/// How long the client must be quiet after an edit before the server compiles the text.
///
/// Edits that follow each other faster, such as a repeated key or a formatted document, share one compilation. A
/// longer time would delay the diagnostics that follow every edit.
const QUIET_PERIOD: Duration = Duration::from_millis(50);

/// Applies one batch of changes to a workspace. Tests replace it to hold an update back.
pub(super) type WorkspaceUpdater = Box<dyn Fn(&mut Workspace, Vec<WorkspaceChange>) -> AppliedChanges + Send>;

/// One batch of changes and the workspace that it starts from.
pub(super) struct UpdateJob {
    workspace: Workspace,
    changes: Vec<WorkspaceChange>,
}

/// The workspace after one batch of changes.
pub(super) struct CompletedUpdate {
    pub(super) workspace: Workspace,
    pub(super) applied: AppliedChanges,
}

/// The changes that the current workspace does not contain yet.
///
/// One update runs at a time. The changes that arrive meanwhile wait and become the next update together.
pub(super) struct Updates {
    jobs: Sender<UpdateJob>,
    waiting: Vec<WorkspaceChange>,
    /// When the waiting changes may start, if there are any.
    due: Option<Instant>,
    running: bool,
    /// The documents that have a new compilation since the workspace was last settled.
    documents: BTreeSet<String>,
}

impl Updates {
    pub(super) const fn new(jobs: Sender<UpdateJob>) -> Self {
        Self {
            jobs,
            waiting: Vec::new(),
            due: None,
            running: false,
            documents: BTreeSet::new(),
        }
    }

    pub(super) fn push(&mut self, change: WorkspaceChange, now: Instant) {
        self.due = Some(match change {
            WorkspaceChange::Edited { .. } => now + QUIET_PERIOD,
            WorkspaceChange::Opened { .. } | WorkspaceChange::Closed { .. } | WorkspaceChange::Files(_) => now,
        });

        self.waiting.push(change);
    }

    /// Returns when [`Updates::start_due`] has something to start, unless a running update has to finish first.
    pub(super) fn next_start(&self) -> Option<Instant> {
        self.due.filter(|_| !self.running)
    }

    /// Starts an update from `workspace` with every waiting change, when they are due and no other update runs.
    pub(super) fn start_due(&mut self, workspace: &Workspace, now: Instant) {
        if self.next_start().is_none_or(|start| now < start) {
            return;
        }

        self.due = None;
        self.running = true;

        let job = UpdateJob {
            // The clone shares the compilations. Requests keep using the original while the update runs.
            workspace: workspace.clone(),
            changes: std::mem::take(&mut self.waiting),
        };

        self.jobs.send(job).expect("the update thread runs as long as the event loop");
    }

    /// Records the end of the running update.
    pub(super) fn finish(&mut self, documents: BTreeSet<String>) {
        self.running = false;
        self.documents.extend(documents);
    }

    /// Returns whether the current workspace contains every change that the client reported.
    pub(super) const fn settled(&self) -> bool {
        self.waiting.is_empty() && !self.running
    }

    /// Takes the documents whose compilations changed since the last call.
    pub(super) fn take_documents(&mut self) -> BTreeSet<String> {
        std::mem::take(&mut self.documents)
    }

    /// Forgets every change, including those of the running update.
    pub(super) fn abandon(&mut self) {
        self.waiting.clear();
        self.due = None;
        self.running = false;
    }
}

/// Runs update jobs one after another until the event loop ends.
pub(super) fn run_updates(jobs: &Receiver<UpdateJob>, events: &Sender<Event>, update: &WorkspaceUpdater) {
    for UpdateJob { mut workspace, changes } in jobs {
        let applied = update(&mut workspace, changes);
        let completed = Event::Updated(CompletedUpdate { workspace, applied });

        if events.send(completed).is_err() {
            break;
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;
    use std::time::Instant;

    use super::{QUIET_PERIOD, UpdateJob, Updates};
    use crate::test_support::{ProjectFixture, open_change};
    use crate::workspace::WorkspaceChange;

    #[test]
    fn edits_start_one_update_after_a_quiet_period() {
        let fixture = ProjectFixture::new();
        let workspace = fixture.workspace();

        let (jobs, started) = crossbeam_channel::unbounded();

        let mut updates = Updates::new(jobs);
        let first = Instant::now();
        let second = first + QUIET_PERIOD / 2;

        updates.push(edit(), first);
        updates.push(edit(), second);

        updates.start_due(&workspace, first + QUIET_PERIOD);
        assert!(started.is_empty(), "the client was not quiet for long enough");

        updates.start_due(&workspace, second + QUIET_PERIOD);
        assert_eq!(batch_sizes(&started), [2]);
    }

    #[test]
    fn an_opened_document_does_not_wait_for_a_quiet_period() {
        let fixture = ProjectFixture::new();

        let (jobs, started) = crossbeam_channel::unbounded();

        let mut updates = Updates::new(jobs);
        let now = Instant::now();

        updates.push(open_change("file:///test.bray", ""), now);
        updates.start_due(&fixture.workspace(), now);

        assert_eq!(batch_sizes(&started), [1]);
    }

    #[test]
    fn changes_wait_for_the_running_update() {
        let fixture = ProjectFixture::new();
        let workspace = fixture.workspace();

        let (jobs, started) = crossbeam_channel::unbounded();

        let mut updates = Updates::new(jobs);
        let now = Instant::now();
        let later = now + QUIET_PERIOD;

        updates.push(open_change("file:///test.bray", ""), now);
        updates.start_due(&workspace, now);
        updates.push(edit(), now);
        updates.push(edit(), now);

        assert_eq!(updates.next_start(), None);

        updates.start_due(&workspace, later);
        assert_eq!(batch_sizes(&started), [1]);

        updates.finish(BTreeSet::new());
        assert!(!updates.settled());

        updates.start_due(&workspace, later);
        assert_eq!(batch_sizes(&started), [2]);

        updates.finish(BTreeSet::new());
        assert!(updates.settled());
    }

    fn batch_sizes(started: &crossbeam_channel::Receiver<UpdateJob>) -> Vec<usize> {
        started.try_iter().map(|job| job.changes.len()).collect()
    }

    fn edit() -> WorkspaceChange {
        WorkspaceChange::Edited {
            uri: String::from("file:///test.bray"),
            version: 2,
            edits: Vec::new(),
        }
    }
}
