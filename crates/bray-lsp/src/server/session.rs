use std::collections::BTreeMap;
use std::io::{self, Write};
use std::sync::Arc;
use std::time::Instant;

use bray_messages::{DiagnosticRenderer, LanguageServerMessage, LanguageServerNotification};
use crossbeam_channel::Sender;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

use super::client::{
    ClientConfiguration, initialize_result, log_failure, log_invalid_notification, publish_workspace_error,
    register_watched_files, show_error, warn_translations_unavailable,
};
use super::documents::{Cursor, OpenDocument};
use super::event_loop::CompletedTask;
use super::requests::{PendingTask, RequestError, parse_request};
use super::tasks::Tasks;
use super::updates::{CompletedUpdate, Updates};
use crate::model::{
    CancellationParams, DidChangeParams, DidChangeWatchedFilesParams, DidCloseParams, DidOpenParams, InitializeParams,
    TextDocumentItem,
};
use crate::protocol::{
    CONTENT_MODIFIED, INTERNAL_ERROR, INVALID_PARAMS, IncomingMessage, METHOD_NOT_FOUND, REQUEST_CANCELLED,
    write_error, write_error_with_data, write_notification, write_result,
};
use crate::query::{Query, QueryError};
use crate::workspace::{DocumentSnapshot, Workspace, WorkspaceChange, WorkspaceError};

const PUBLISH_DIAGNOSTICS: &str = "textDocument/publishDiagnostics";

/// The state of one client connection.
pub(super) struct Session<'output> {
    output: &'output mut dyn Write,
    /// The workspace after the last completed update.
    workspace: Workspace,
    updates: Updates,
    tasks: Tasks,
    /// Takes what the session no longer needs to another thread. See [`Session::retire`].
    retired: Sender<Box<dyn Send>>,
    /// The open documents by URI.
    documents: BTreeMap<String, OpenDocument>,
    /// Requests that wait until the workspace contains the changes that the client sent before them.
    parked: Vec<ParkedRequest>,
    client: ClientConfiguration,
    /// Whether the client sends no more messages.
    closed: bool,
}

struct ParkedRequest {
    id: Value,
    uri: String,
    query: Query,
    /// The cursor of a completion request, which an earlier compilation may answer.
    cursor: Option<Cursor>,
}

impl<'output> Session<'output> {
    pub(super) fn new(
        output: &'output mut dyn Write,
        workspace: Workspace,
        updates: Updates,
        client: ClientConfiguration,
        retired: Sender<Box<dyn Send>>,
    ) -> Self {
        Self {
            output,
            workspace,
            updates,
            tasks: Tasks::default(),
            retired,
            documents: BTreeMap::new(),
            parked: Vec::new(),
            client,
            closed: false,
        }
    }

    pub(super) fn handle_message(&mut self, message: IncomingMessage) -> io::Result<()> {
        match message {
            IncomingMessage::Request { id, method, params } => self.handle_request(id, &method, params),
            IncomingMessage::Notification { method, params } => self.handle_notification(&method, params),
            IncomingMessage::Response => Ok(()),
        }
    }

    /// Returns when [`Session::start_update`] has something to start, if it is known.
    pub(super) fn next_update(&self) -> Option<Instant> {
        self.updates.next_start()
    }

    pub(super) fn start_update(&mut self, now: Instant) {
        self.updates.start_due(&self.workspace, now);
    }

    /// Takes the next query for one of `workers` workers, if one is free for it.
    pub(super) fn next_task(&mut self, workers: usize) -> Option<PendingTask> {
        self.tasks.start_next(workers)
    }

    /// Records that the client sends no more messages.
    pub(super) const fn close(&mut self) {
        self.closed = true;
    }

    /// Returns the renderer for the diagnostics of queries.
    pub(super) const fn renderer(&self) -> DiagnosticRenderer {
        self.client.renderer
    }

    /// Returns whether everything that the client asked for is done.
    pub(super) fn is_finished(&self) -> bool {
        self.closed && self.tasks.is_idle() && self.parked.is_empty() && self.updates.settled()
    }

    fn handle_request(&mut self, id: Value, method: &str, params: Value) -> io::Result<()> {
        match method {
            "initialize" => match serde_json::from_value::<InitializeParams>(params) {
                Ok(params) => {
                    let initialized = self.client.initialize(&params);

                    write_result(self.output, id, initialize_result())?;

                    match initialized {
                        Ok(()) => Ok(()),
                        Err(failure) => warn_translations_unavailable(self.output, &failure),
                    }
                }
                Err(cause) => self.reject_params(id, &cause),
            },
            "shutdown" => write_result(self.output, id, Value::Null),
            _ => match parse_request(method, params, self.client.multiline_semantic_tokens) {
                Ok((uri, query)) => {
                    let cursor = match (&query, self.documents.get(&uri)) {
                        (Query::Completion(position), Some(document)) => Some(document.cursor(*position)),
                        _ => None,
                    };

                    self.parked.push(ParkedRequest { id, uri, query, cursor });

                    self.queue_parked()
                }
                Err(RequestError::InvalidParams(cause)) => self.reject_params(id, &cause),
                Err(RequestError::MethodNotFound) => {
                    write_error(self.output, id, METHOD_NOT_FOUND, LanguageServerMessage::MethodNotFound)
                }
            },
        }
    }

    fn reject_params(&mut self, id: Value, cause: &serde_json::Error) -> io::Result<()> {
        write_error_with_data(
            self.output,
            id,
            INVALID_PARAMS,
            LanguageServerMessage::InvalidParams,
            json!({
                "reason": "invalid_params",
                "cause": cause.to_string(),
            }),
        )
    }

    /// Queues the parked requests that can be answered now.
    ///
    /// Completion does not wait for the workspace when an earlier compilation can answer it. The other requests need
    /// a workspace with every reported change.
    fn queue_parked(&mut self) -> io::Result<()> {
        let settled = self.updates.settled();

        for request in std::mem::take(&mut self.parked) {
            let checked = request
                .cursor
                .as_ref()
                .and_then(|cursor| self.documents.get(&request.uri)?.checked_at(cursor));

            if let Some((document, position)) = checked {
                let query = Query::Completion(position);

                self.tasks.queue_request(request.id, document, query, request.cursor);
            } else if !settled {
                self.parked.push(request);
            } else if let Some(document) = self.workspace.document(&request.uri) {
                let query = match request.cursor.as_ref().and_then(|cursor| cursor.in_snapshot(&document)) {
                    Some(position) => Query::Completion(position),
                    None => request.query,
                };

                self.tasks.queue_request(request.id, document, query, request.cursor);
            } else {
                let error = WorkspaceError::DocumentNotFound;

                write_error_with_data(self.output, request.id, INTERNAL_ERROR, error.message(), error.data())?;
            }
        }

        Ok(())
    }

    fn handle_notification(&mut self, method: &str, params: Value) -> io::Result<()> {
        match method {
            "initialized" => {
                if self.client.registers_watched_files {
                    register_watched_files(self.output)?;
                }
            }
            "exit" => {
                self.closed = true;

                // Nobody reads the remaining answers. The process ends with the event loop, even during an update.
                self.parked.clear();
                self.updates.abandon();
                self.tasks.cancel_all();
            }
            "$/cancelRequest" => {
                if let Some(params) =
                    self.notification_params::<CancellationParams>(LanguageServerNotification::CancelRequest, params)?
                {
                    self.cancel_request(&params.id)?;
                }
            }
            "textDocument/didOpen" => {
                if let Some(params) =
                    self.notification_params::<DidOpenParams>(LanguageServerNotification::DidOpen, params)?
                {
                    self.open_document(params.text_document)?;
                }
            }
            "textDocument/didChange" => {
                if let Some(params) =
                    self.notification_params::<DidChangeParams>(LanguageServerNotification::DidChange, params)?
                {
                    self.edit_document(params)?;
                }
            }
            "textDocument/didClose" => {
                if let Some(params) =
                    self.notification_params::<DidCloseParams>(LanguageServerNotification::DidClose, params)?
                {
                    self.close_document(params.text_document.uri)?;
                }
            }
            "workspace/didChangeWatchedFiles" => {
                if let Some(params) = self.notification_params::<DidChangeWatchedFilesParams>(
                    LanguageServerNotification::DidChangeWatchedFiles,
                    params,
                )? {
                    self.push_change(WorkspaceChange::Files(params.changes));
                }
            }
            _ => {}
        }

        Ok(())
    }

    /// Reads the parameters of a notification. The client gets no answer to one, so invalid ones are logged.
    fn notification_params<T: DeserializeOwned>(
        &mut self,
        notification: LanguageServerNotification,
        params: Value,
    ) -> io::Result<Option<T>> {
        match serde_json::from_value(params) {
            Ok(params) => Ok(Some(params)),
            Err(error) => {
                log_invalid_notification(self.output, notification, &error)?;

                Ok(None)
            }
        }
    }

    fn cancel_request(&mut self, id: &Value) -> io::Result<()> {
        let mut cancelled = self.take_parked(|request| request.id == *id);

        cancelled.extend(self.tasks.cancel_request(id));

        self.reject_requests(cancelled, REQUEST_CANCELLED, LanguageServerMessage::RequestCancelled)
    }

    fn open_document(&mut self, document: TextDocumentItem) -> io::Result<()> {
        let TextDocumentItem { uri, version, text } = document;

        match OpenDocument::open(version, text) {
            Ok(document) => {
                self.push_change(WorkspaceChange::Opened {
                    uri: uri.clone(),
                    version: document.version,
                    // The workspace shares the text with the open document.
                    text: Arc::clone(&document.text),
                });

                // The versions of a reopened document start again, so nothing from before may apply to it.
                let replaced = self.documents.remove(&uri);

                self.retire(replaced);
                self.stop_outdated_work(&uri)?;
                self.documents.insert(uri, document);

                Ok(())
            }
            Err(error) => publish_workspace_error(self.output, &error),
        }
    }

    fn edit_document(&mut self, params: DidChangeParams) -> io::Result<()> {
        let uri = params.text_document.uri;

        let edited = self
            .documents
            .get_mut(&uri)
            .ok_or(WorkspaceError::DocumentNotFound)
            .and_then(|document| {
                document.edit(params.text_document.version, &params.content_changes)?;

                Ok(WorkspaceChange::Edited {
                    uri: uri.clone(),
                    version: document.version,
                    // The workspace shares the text with the open document.
                    text: Arc::clone(&document.text),
                })
            });

        match edited {
            Ok(change) => {
                self.push_change(change);

                self.stop_outdated_work(&uri)
            }
            Err(error) => publish_workspace_error(self.output, &error),
        }
    }

    fn close_document(&mut self, uri: String) -> io::Result<()> {
        let closed = self.documents.remove(&uri);

        self.retire(closed);
        self.stop_outdated_work(&uri)?;
        self.publish_diagnostics(json!({ "uri": uri, "diagnostics": [] }))?;
        self.push_change(WorkspaceChange::Closed { uri });

        Ok(())
    }

    /// Stops the work for a document whose text is no longer the one that the work is for.
    fn stop_outdated_work(&mut self, uri: &str) -> io::Result<()> {
        // The parked requests change below, so the check keeps its own handle on the shared text.
        let text = self.documents.get(uri).map(|document| Arc::clone(&document.text));
        let text = text.as_deref();

        let mut outdated = self.take_parked(|request| {
            let still_answers = text
                .zip(request.cursor.as_ref())
                .is_some_and(|(text, cursor)| cursor.in_text(text).is_some());

            request.uri == uri && !still_answers
        });

        outdated.extend(self.tasks.cancel_document(uri, text));

        self.reject_requests(outdated, CONTENT_MODIFIED, LanguageServerMessage::ContentModified)
    }

    /// Removes the parked requests that `matches` selects and returns their identifiers.
    fn take_parked(&mut self, matches: impl Fn(&ParkedRequest) -> bool) -> Vec<Value> {
        self.parked
            .extract_if(.., |request| matches(request))
            .map(|request| request.id)
            .collect()
    }

    /// Answers requests that end without a result.
    fn reject_requests(&mut self, ids: Vec<Value>, code: i32, message: LanguageServerMessage) -> io::Result<()> {
        for id in ids {
            write_error(self.output, id, code, message)?;
        }

        Ok(())
    }

    fn push_change(&mut self, change: WorkspaceChange) {
        self.updates.push(change, Instant::now());
    }

    /// Takes over the workspace that an update produced.
    pub(super) fn finish_update(&mut self, update: CompletedUpdate) -> io::Result<()> {
        let replaced = std::mem::replace(&mut self.workspace, update.workspace);

        self.retire(replaced);
        self.updates.finish(update.applied.documents);

        let stale = self.tasks.cancel_stale(&self.workspace);

        self.reject_requests(stale, CONTENT_MODIFIED, LanguageServerMessage::ContentModified)?;

        for error in &update.applied.errors {
            publish_workspace_error(self.output, error)?;
        }

        // Diagnostics of a text that is already replaced would only delay those of the new one.
        if self.updates.settled() {
            self.queue_parked()?;

            for uri in self.updates.take_documents() {
                if let Some(document) = self.workspace.document(&uri) {
                    self.tasks.queue_diagnostics(document);
                }
            }
        }

        Ok(())
    }

    /// Answers the request of a completed query, or publishes its diagnostics.
    pub(super) fn finish_task(&mut self, task: CompletedTask) -> io::Result<()> {
        let CompletedTask { task, id, document, completion, result } = task;

        let wanted = self.tasks.finish(task, id.as_ref(), &document.uri);

        // The results behind the diagnostics or a completion stay with the snapshot, even when it is out of date.
        if wanted
            && (id.is_none() || completion)
            && result.is_ok()
            && let Some(open) = self.documents.get_mut(&document.uri)
        {
            // The snapshot shares its compilation.
            let replaced = open.checked(document.clone());

            self.retire(replaced);
            self.queue_parked()?;
        }

        let reported = self.report_result(&document, id, completion, wanted, result);

        self.retire(document);

        reported
    }

    fn report_result(
        &mut self,
        document: &DocumentSnapshot,
        id: Option<Value>,
        completion: bool,
        wanted: bool,
        result: Result<Value, QueryError>,
    ) -> io::Result<()> {
        // A panic is a compiler bug, so it is reported even when its result is cancelled or stale.
        if let Err(QueryError::Panicked(panic)) = &result {
            log_failure(self.output, LanguageServerMessage::CompilerPanicked, &panic.data())?;

            return match id {
                Some(_) if !wanted => Ok(()),
                Some(id) => write_error_with_data(
                    self.output,
                    id,
                    INTERNAL_ERROR,
                    LanguageServerMessage::CompilerPanicked,
                    panic.data(),
                ),
                None => show_error(self.output, LanguageServerMessage::CompilerPanicked),
            };
        }

        // The request already has an answer, or a newer text replaced the one that the diagnostics are for.
        if !wanted {
            return Ok(());
        }

        let current = self.workspace.is_current(&document.compilation_revision);

        match (id, result) {
            // The list can be out of date, so the next keystroke asks for it again.
            (Some(id), Ok(items)) if completion && !(current && self.updates.settled()) => {
                write_result(self.output, id, json!({ "isIncomplete": true, "items": items }))
            }
            (Some(id), Ok(result)) => write_result(self.output, id, result),
            (Some(id), Err(error)) => write_error_with_data(
                self.output,
                id,
                INTERNAL_ERROR,
                LanguageServerMessage::QueryFailed,
                error.data(),
            ),
            (None, Ok(report)) => {
                let diagnostics = report.get("items").cloned().unwrap_or_else(|| json!([]));

                self.publish_diagnostics(json!({
                    "uri": document.uri,
                    "version": document.revision,
                    "diagnostics": diagnostics,
                }))
            }
            (None, Err(error)) => log_failure(self.output, LanguageServerMessage::QueryFailed, &error.data()),
        }
    }

    /// Drops something that can be the last owner of a compilation.
    ///
    /// Freeing a compilation takes long enough to delay the messages of the client, so another thread does it.
    fn retire(&self, value: impl Send + 'static) {
        self.retired
            .send(Box::new(value))
            .expect("the thread that frees compilations runs as long as the event loop");
    }

    fn publish_diagnostics(&mut self, params: Value) -> io::Result<()> {
        write_notification(self.output, PUBLISH_DIAGNOSTICS, params)
    }
}
