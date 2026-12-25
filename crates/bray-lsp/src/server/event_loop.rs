use std::io::{self, Read, Write};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;

use bray_compilation::{CancellationToken, WorkerBudget};
use bray_messages::DiagnosticRenderer;
use bray_project::ProjectGraph;
use bray_standard_library::StandardLibraryRoot;
use bray_target::TargetIdentity;
use bray_tooling::MessageCatalogSelection;
use crossbeam_channel::{Receiver, RecvTimeoutError, Sender};
use serde_json::Value;

use super::client::ClientConfiguration;
use super::requests::PendingTask;
use super::session::Session;
use super::updates::{CompletedUpdate, Updates, WorkspaceUpdater, run_updates};
use crate::panic::contain;
use crate::protocol::{IncomingMessage, read_messages};
use crate::query::{Query, QueryError, execute};
use crate::workspace::{DocumentSnapshot, Workspace};

/// Answers one query against one document snapshot. Tests replace it to inject failures.
pub(super) type QueryExecutor = Arc<
    dyn Fn(&DocumentSnapshot, Query, DiagnosticRenderer, &CancellationToken) -> Result<Value, QueryError> + Send + Sync,
>;

/// The work that the event loop hands to other threads.
pub(super) struct Work {
    pub(super) execute: QueryExecutor,
    pub(super) update: WorkspaceUpdater,
}

/// Bray language server for one validated project graph.
pub struct LanguageServer {
    workspace_root: PathBuf,
    graph: Arc<ProjectGraph>,
    target: TargetIdentity,
    standard_library: Option<StandardLibraryRoot>,
    worker_budget: WorkerBudget,
    messages: MessageCatalogSelection,
}

impl LanguageServer {
    /// Creates a server for one validated project graph.
    ///
    /// `workspace_root` must be absolute, because every source path and document URI is formed beneath it. Products
    /// that consume the standard library compile against the `standard_library` bundle, as `bray check` does.
    ///
    /// `messages` selects the language of diagnostics. The locale of the client follows its requested locales.
    pub fn new(
        workspace_root: impl Into<PathBuf>,
        graph: Arc<ProjectGraph>,
        target: TargetIdentity,
        standard_library: Option<StandardLibraryRoot>,
        worker_budget: WorkerBudget,
        messages: MessageCatalogSelection,
    ) -> Self {
        let workspace_root = workspace_root.into();

        assert!(
            workspace_root.is_absolute(),
            "the language server needs an absolute workspace root, got {workspace_root:?}"
        );

        Self {
            workspace_root,
            graph,
            target,
            standard_library,
            worker_budget,
            messages,
        }
    }

    /// Serves Language Server Protocol messages until the peer exits or closes input.
    pub fn run(self, input: Box<dyn Read + Send>, output: &mut dyn Write) -> io::Result<()> {
        let workspace = Workspace::new(
            self.workspace_root,
            Arc::clone(&self.graph),
            self.target,
            self.standard_library,
            self.worker_budget,
        );

        run_event_loop(
            input,
            output,
            workspace,
            self.worker_budget.get(),
            self.messages,
            Work {
                execute: Arc::new(execute),
                update: Box::new(Workspace::apply),
            },
        )
    }
}

pub(super) enum Event {
    Incoming(IncomingMessage),
    Updated(CompletedUpdate),
    Completed(CompletedTask),
    ReaderClosed,
    ReaderFailed(io::Error),
}

/// The result of one query and the snapshot that it was computed from.
pub(super) struct CompletedTask {
    pub(super) task: u64,
    pub(super) id: Option<Value>,
    pub(super) document: DocumentSnapshot,
    /// Whether the query was for completion.
    pub(super) completion: bool,
    pub(super) result: Result<Value, QueryError>,
}

/// Handles the messages of the client in their order.
///
/// Only bookkeeping happens on this thread. Queries and workspace updates run on others, so a message such as a
/// cancellation is handled while a compilation is being built.
pub(super) fn run_event_loop(
    input: Box<dyn Read + Send>,
    output: &mut dyn Write,
    workspace: Workspace,
    worker_count: usize,
    messages: MessageCatalogSelection,
    work: Work,
) -> io::Result<()> {
    let (sender, receiver) = crossbeam_channel::unbounded();

    let (jobs, queued_jobs) = crossbeam_channel::unbounded();

    let updated = sender.clone();

    std::thread::spawn(move || run_updates(&queued_jobs, &updated, &work.update));
    spawn_reader(input, sender.clone());

    let (retired, freed) = crossbeam_channel::unbounded::<Box<dyn Send>>();

    std::thread::spawn(move || freed.into_iter().for_each(drop));

    let (tasks, queued_tasks) = crossbeam_channel::unbounded();

    for _ in 0..worker_count {
        spawn_worker(queued_tasks.clone(), sender.clone(), Arc::clone(&work.execute));
    }

    let mut session = Session::new(
        output,
        workspace,
        Updates::new(jobs),
        ClientConfiguration::new(messages),
        retired,
    );

    loop {
        session.start_update(Instant::now());

        while let Some(task) = session.next_task(worker_count) {
            tasks
                .send((task, session.renderer()))
                .expect("the workers run as long as the event loop");
        }

        if session.is_finished() {
            return Ok(());
        }

        let event = match session.next_update() {
            Some(start) => receiver.recv_deadline(start),
            None => receiver.recv().map_err(RecvTimeoutError::from),
        };

        let event = match event {
            Ok(event) => event,
            Err(RecvTimeoutError::Timeout) => continue,
            Err(RecvTimeoutError::Disconnected) => unreachable!("the event loop itself holds a sender"),
        };

        match event {
            Event::Incoming(message) => session.handle_message(message)?,
            Event::Updated(update) => session.finish_update(update)?,
            Event::Completed(task) => session.finish_task(task)?,
            Event::ReaderClosed => session.close(),
            Event::ReaderFailed(error) => return Err(error),
        }
    }
}

fn spawn_reader(mut input: Box<dyn Read + Send>, sender: Sender<Event>) {
    std::thread::spawn(move || {
        let result = read_messages(input.as_mut(), |message| {
            let exits = matches!(
                &message,
                IncomingMessage::Notification { method, .. } if method == "exit"
            );

            sender.send(Event::Incoming(message)).is_ok() && !exits
        });

        let event = match result {
            Ok(()) => Event::ReaderClosed,
            Err(error) => Event::ReaderFailed(error),
        };

        let _ = sender.send(event);
    });
}

/// Starts a thread that runs queries one after another until the event loop ends.
fn spawn_worker(tasks: Receiver<(PendingTask, DiagnosticRenderer)>, sender: Sender<Event>, execute: QueryExecutor) {
    std::thread::spawn(move || {
        for (task, renderer) in tasks {
            let completion = matches!(task.query, Query::Completion(_));

            let result = contain(|| execute(&task.document, task.query, renderer, &task.cancellation))
                .unwrap_or_else(|panic| Err(QueryError::Panicked(panic)));

            let completed = CompletedTask {
                task: task.task,
                id: task.id,
                document: task.document,
                completion,
                result,
            };

            if sender.send(Event::Completed(completed)).is_err() {
                break;
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::io::{self, BufReader, Cursor, PipeReader, PipeWriter, Read, Write};
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, Condvar, Mutex};
    use std::time::Duration;

    use bray_compilation::{CancellationToken, WorkerBudget};
    use bray_messages::DiagnosticRenderer;
    use bray_tooling::MessageCatalogSelection;
    use crossbeam_channel::{Receiver, Sender};
    use serde_json::{Value, json};

    use super::{LanguageServer, Work, run_event_loop};
    use crate::protocol::{CONTENT_MODIFIED, INTERNAL_ERROR, REQUEST_CANCELLED, read_message};
    use crate::query::{Query, QueryError, execute};
    use crate::test_support::ProjectFixture;
    use crate::workspace::{DocumentSnapshot, Workspace, WorkspaceChange};

    const HOLD_LIMIT: Duration = Duration::from_secs(10);

    #[test]
    fn protocol_advertises_and_answers_every_editor_feature() {
        let fixture = ProjectFixture::new();

        let (graph, target) = fixture.graph();

        let uri = fixture.uri();

        let requests = [
            notification("initialized", json!({})),
            open(&uri, fixture.source_text),
            request(2, "textDocument/hover", position_params(&uri, 9, 23)),
            request(3, "textDocument/definition", position_params(&uri, 9, 23)),
            request(
                4,
                "textDocument/references",
                json!({
                    "textDocument": { "uri": uri },
                    "position": { "line": 9, "character": 23 },
                    "context": { "includeDeclaration": true },
                }),
            ),
            request(5, "textDocument/completion", position_params(&uri, 9, 4)),
            request(6, "textDocument/signatureHelp", position_params(&uri, 9, 29)),
            request(7, "textDocument/documentSymbol", json!({ "textDocument": { "uri": uri } })),
            request(8, "textDocument/semanticTokens/full", json!({ "textDocument": { "uri": uri } })),
            request(9, "textDocument/diagnostic", json!({ "textDocument": { "uri": uri } })),
        ];

        let server = LanguageServer::new(
            fixture.path(),
            graph,
            target,
            None,
            WorkerBudget::new(2).unwrap_or_else(|error| panic!("test worker budget should form: {error:?}")),
            MessageCatalogSelection::default(),
        );

        let responses = std::thread::scope(|scope| {
            let (input, mut client) = std::io::pipe().expect("fixture opens its request pipe");

            let (output, mut server_output) = std::io::pipe().expect("fixture opens its response pipe");

            let running = scope.spawn(move || server.run(Box::new(input), &mut server_output));

            let mut output = BufReader::new(output);
            let mut responses = BTreeMap::new();

            let mut receive = |count| {
                while responses.len() < count {
                    let message = read_message(&mut output)
                        .expect("server response must parse")
                        .expect("server must reply before the transport closes");

                    if let Some(id) = message["id"].as_u64() {
                        assert!(message.get("error").is_none(), "request {id}: {message}");

                        let result = message.get("result").unwrap_or_else(|| panic!("request {id}: {message}"));

                        assert!(responses.insert(id, result.clone()).is_none(), "duplicate response {id}");
                    }
                }
            };

            client
                .write_all(&framed([request(1, "initialize", json!({"capabilities": {}}))]))
                .expect("client sends initialization");

            receive(1);

            client.write_all(&framed(requests)).expect("client sends editor requests");
            receive(9);

            client
                .write_all(&framed([request(10, "shutdown", Value::Null)]))
                .expect("client requests shutdown");

            receive(10);

            client
                .write_all(&framed([notification("exit", Value::Null)]))
                .expect("client exits");

            drop(client);

            running
                .join()
                .expect("server thread returns")
                .expect("server completes the protocol");

            responses
        });

        assert_eq!(responses.keys().copied().collect::<Vec<_>>(), (1..=10).collect::<Vec<_>>());

        let capabilities = &responses[&1]["capabilities"];

        for provider in [
            "hoverProvider",
            "definitionProvider",
            "referencesProvider",
            "documentSymbolProvider",
        ] {
            assert_eq!(capabilities[provider], true, "{provider}");
        }

        for provider in [
            "completionProvider",
            "signatureHelpProvider",
            "semanticTokensProvider",
            "diagnosticProvider",
        ] {
            assert!(capabilities[provider].is_object(), "{provider}");
        }

        assert!(responses[&2]["contents"].is_object());
        assert!(responses[&3]["uri"].is_string());
        assert!(responses[&4].as_array().is_some_and(|locations| locations.len() == 2));
        assert!(responses[&5].is_array() || responses[&5]["items"].is_array());

        assert!(
            responses[&6]["signatures"]
                .as_array()
                .is_some_and(|signatures| !signatures.is_empty())
        );

        assert!(responses[&7].as_array().is_some_and(|symbols| !symbols.is_empty()));
        assert!(responses[&8]["data"].as_array().is_some_and(|tokens| !tokens.is_empty()));
        assert_eq!(responses[&9]["items"], json!([]));
        assert!(responses[&10].is_null());
    }

    #[test]
    fn exit_stops_before_reading_from_a_blocked_transport_again() {
        let fixture = ProjectFixture::new();

        let (graph, target) = fixture.graph();

        let input = framed([
            request(1, "initialize", json!({"capabilities": {}})),
            request(2, "shutdown", Value::Null),
            notification("exit", Value::Null),
        ]);

        let gate = Arc::new((Mutex::new(false), Condvar::new()));
        let read_after_exit = Arc::new(AtomicBool::new(false));

        let reader = BlockingAfterInput {
            input: Cursor::new(input),
            gate: Arc::clone(&gate),
            read_after_exit: Arc::clone(&read_after_exit),
        };

        let (sender, receiver) = std::sync::mpsc::channel();

        let root = fixture.path().to_owned();

        std::thread::spawn(move || {
            let mut output = Vec::new();

            let result = LanguageServer::new(
                root,
                graph,
                target,
                None,
                WorkerBudget::serial(),
                MessageCatalogSelection::default(),
            )
            .run(Box::new(reader), &mut output);

            let _ = sender.send(result);
        });

        let result = receiver.recv_timeout(Duration::from_secs(2));

        if result.is_err() {
            let (released, changed) = &*gate;

            let mut released = released.lock().unwrap_or_else(|error| error.into_inner());

            *released = true;
            changed.notify_all();
        }

        assert!(result.is_ok(), "exit should not wait for another transport read");

        assert!(!read_after_exit.load(Ordering::Acquire));
    }

    #[test]
    fn a_panicking_request_gets_an_error_and_later_requests_are_answered() {
        fn panic_on_hover(
            document: &DocumentSnapshot,
            query: Query,
            renderer: DiagnosticRenderer,
            cancellation: &CancellationToken,
        ) -> Result<Value, QueryError> {
            assert!(!matches!(query, Query::Hover(_)), "injected hover panic");

            execute(document, query, renderer, cancellation)
        }

        let fixture = ProjectFixture::new();
        let uri = fixture.uri();

        let input = framed([
            request(1, "initialize", json!({"capabilities": {}})),
            open(&uri, fixture.source_text),
            request(2, "textDocument/hover", position_params(&uri, 9, 23)),
            request(3, "textDocument/documentSymbol", json!({ "textDocument": { "uri": uri } })),
        ]);

        let workspace = fixture.workspace();
        let mut output = Vec::new();

        run_event_loop(
            Box::new(Cursor::new(input)),
            &mut output,
            workspace,
            1,
            MessageCatalogSelection::default(),
            work(panic_on_hover),
        )
        .expect("the server serves until its input closes");

        let mut output = output.as_slice();
        let mut responses = BTreeMap::new();
        let mut logs = Vec::new();

        while let Some(message) = read_message(&mut output).expect("server messages are framed") {
            if let Some(id) = message["id"].as_u64() {
                responses.insert(id, message);
            } else if message["method"] == "window/logMessage" {
                logs.push(message["params"]["message"].clone());
            }
        }

        assert!(
            logs.iter().any(|log| log.as_str().is_some_and(|log| {
                log.starts_with("The compiler stopped on an internal error. This is a compiler bug. Cause: ")
                    && log.contains("injected hover panic")
            })),
            "{logs:?}"
        );

        let failed = &responses[&2]["error"];

        assert_eq!(failed["code"], INTERNAL_ERROR);

        assert_eq!(
            failed["message"],
            "The compiler stopped on an internal error. This is a compiler bug."
        );

        assert_eq!(failed["data"]["reason"], "panic");
        assert_eq!(failed["data"]["message"], "injected hover panic");

        assert!(
            failed["data"]["location"]
                .as_str()
                .is_some_and(|location| location.starts_with(file!())),
            "{failed}"
        );

        assert!(
            responses[&3]["result"].as_array().is_some_and(|symbols| !symbols.is_empty()),
            "{}",
            responses[&3]
        );
    }

    #[test]
    fn watched_project_changes_are_registered_and_republish_diagnostics() {
        let fixture = ProjectFixture::new();
        let uri = fixture.uri();

        let workspace = fixture.workspace();
        let helper = fixture.path().join("app").join("src").join("helper.bray");

        std::fs::write(&helper, "module app;\n\nfunc helper() -> i32\n{\n    return 1;\n}\n")
            .unwrap_or_else(|error| panic!("new source should write: {error}"));

        let helper_uri = bray_source::SourceOrigin::file_uri_from_path(&helper)
            .unwrap_or_else(|error| panic!("new source URI should form: {error:?}"));

        let input = framed([
            request(
                1,
                "initialize",
                json!({"capabilities": {"workspace": {"didChangeWatchedFiles": {"dynamicRegistration": true}}}}),
            ),
            notification("initialized", json!({})),
            open(
                &uri,
                "module app;\n\nfunc main()\n{\n    let value: i32 = helper();\n    _ = value;\n}\n",
            ),
            notification(
                "workspace/didChangeWatchedFiles",
                json!({ "changes": [{ "uri": helper_uri, "type": 1 }] }),
            ),
        ]);

        let mut output = Vec::new();

        run_event_loop(
            Box::new(Cursor::new(input)),
            &mut output,
            workspace,
            1,
            MessageCatalogSelection::default(),
            work(execute),
        )
        .expect("the server serves until its input closes");

        let mut output = output.as_slice();
        let mut registrations = Vec::new();
        let mut published = Vec::new();

        while let Some(message) = read_message(&mut output).expect("server messages are framed") {
            if message["method"] == "client/registerCapability" {
                registrations.push(message["params"]["registrations"][0]["method"].clone());
            } else if message["method"] == "textDocument/publishDiagnostics" && message["params"]["uri"] == uri {
                published.push(message["params"]["diagnostics"].clone());
            }
        }

        assert_eq!(registrations, [json!("workspace/didChangeWatchedFiles")]);
        assert_eq!(published.last(), Some(&json!([])), "{published:?}");
    }

    #[test]
    fn fast_edits_publish_diagnostics_once() {
        let fixture = ProjectFixture::new();
        let uri = fixture.uri();

        let edits = (2..12).map(|version| edit(&uri, version, &format!("module app;\n// {version}\n")));
        let input = framed([open(&uri, fixture.source_text)].into_iter().chain(edits));
        let mut output = Vec::new();

        run_event_loop(
            Box::new(Cursor::new(input)),
            &mut output,
            fixture.workspace(),
            1,
            MessageCatalogSelection::default(),
            work(execute),
        )
        .expect("the server serves until its input closes");

        let mut output = output.as_slice();
        let mut versions = Vec::new();

        while let Some(message) = read_message(&mut output).expect("server messages are framed") {
            assert_eq!(message["method"], "textDocument/publishDiagnostics", "{message}");

            versions.push(message["params"]["version"].clone());
        }

        assert_eq!(versions, [json!(11)]);
    }

    #[test]
    fn a_request_is_cancelled_while_an_update_runs() {
        let response = answer_during_an_update(|_| notification("$/cancelRequest", json!({ "id": 1 })));

        assert_eq!(response["error"]["code"], REQUEST_CANCELLED, "{response}");
    }

    #[test]
    fn a_cancelled_request_is_answered_before_its_query_stops() {
        let response = answer_during_a_query(|_| notification("$/cancelRequest", json!({ "id": 1 })));

        assert_eq!(response["error"]["code"], REQUEST_CANCELLED, "{response}");
    }

    #[test]
    fn an_edit_rejects_a_request_before_its_query_stops() {
        let response = answer_during_a_query(|uri| edit(uri, 2, "module app;\n"));

        assert_eq!(response["error"]["code"], CONTENT_MODIFIED, "{response}");
    }

    #[test]
    fn an_edit_rejects_the_earlier_requests_for_the_document_while_an_update_runs() {
        let response = answer_during_an_update(|uri| edit(uri, 2, "module app;\n"));

        assert_eq!(response["error"]["code"], CONTENT_MODIFIED, "{response}");
    }

    #[test]
    fn completion_while_typing_comes_from_the_last_checked_text() {
        let labels = |response: &Value| {
            response["result"]["items"]
                .as_array()
                .unwrap_or_else(|| panic!("completion should list its items: {response}"))
                .iter()
                .map(|item| item["label"].clone())
                .collect::<Vec<_>>()
        };

        with_held_updates(is_edit, |uri, client| {
            client.send(&[open(
                uri,
                "module app;\n\nfunc main(count: i32)\n{\n    \n}\n",
            )]);

            assert_eq!(client.receive()["method"], "textDocument/publishDiagnostics");

            client.send(&[
                edit(uri, 2, "module app;\n\nfunc main(count: i32)\n{\n    c\n}\n"),
                request(1, "textDocument/completion", position_params(uri, 4, 5)),
            ]);

            let response = client.receive();

            assert_eq!(response["result"]["isIncomplete"], true, "{response}");
            assert!(labels(&response).contains(&json!("count")), "{response}");
        });
    }

    #[test]
    fn completion_waits_for_the_update_after_an_edit_outside_the_word() {
        with_held_updates(is_edit, |uri, client| {
            client.send(&[open(
                uri,
                "module app;\n\nfunc main(count: i32)\n{\n    \n}\n",
            )]);

            assert_eq!(client.receive()["method"], "textDocument/publishDiagnostics");

            client.send(&[
                edit(uri, 2, "module app;\n\nfunc main(total: i32)\n{\n    t\n}\n"),
                request(1, "textDocument/completion", position_params(uri, 4, 5)),
                request(2, "bray/unknown", Value::Null),
            ]);

            assert_eq!(client.receive()["id"], 2, "completion should wait");

            client.release_updates();

            let response = client.receive_answer(1);

            assert!(
                response["result"]
                    .as_array()
                    .is_some_and(|items| items.iter().any(|item| item["label"] == "total")),
                "{response}"
            );
        });
    }

    struct BlockingAfterInput {
        input: Cursor<Vec<u8>>,
        gate: Arc<(Mutex<bool>, Condvar)>,
        read_after_exit: Arc<AtomicBool>,
    }

    impl Read for BlockingAfterInput {
        fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
            let read = self.input.read(buffer)?;

            if read != 0 {
                return Ok(read);
            }

            self.read_after_exit.store(true, Ordering::Release);

            let (released, changed) = &*self.gate;

            let mut released = released.lock().unwrap_or_else(|error| error.into_inner());

            while !*released {
                released = changed.wait(released).unwrap_or_else(|error| error.into_inner());
            }

            Ok(0)
        }
    }

    /// Sends a request for a document that is being opened and then `message`. Returns the answer to the request, which
    /// must arrive before the document is open.
    fn answer_during_an_update(message: impl FnOnce(&str) -> Value) -> Value {
        let mut answer = Value::Null;

        with_held_updates(
            |_| true,
            |uri, client| {
                client.send(&[
                    open(uri, "module app;\n"),
                    request(1, "textDocument/hover", position_params(uri, 0, 8)),
                    message(uri),
                ]);

                answer = client.receive_answer(1);
            },
        );

        answer
    }

    /// Returns the answer to a hover request after `message`, while its query runs and does not stop.
    fn answer_during_a_query(message: impl FnOnce(&str) -> Value) -> Value {
        let (release, released) = crossbeam_channel::bounded::<()>(0);

        let (start, started) = crossbeam_channel::unbounded();

        let work = work(move |document, query, renderer, cancellation| {
            if matches!(query, Query::Hover(_)) {
                start.send(()).expect("the test waits for the query");

                wait_for_release(&released);
            }

            execute(document, query, renderer, cancellation)
        });

        let mut answer = Value::Null;

        with_server(work, release, |uri, client| {
            client.send(&[
                open(uri, "module app;\n"),
                request(1, "textDocument/hover", position_params(uri, 0, 8)),
            ]);

            started.recv_timeout(HOLD_LIMIT).expect("the server starts the query");

            client.send(&[message(uri)]);

            answer = client.receive_answer(1);
        });

        answer
    }

    fn is_edit(changes: &[WorkspaceChange]) -> bool {
        changes.iter().any(|change| matches!(change, WorkspaceChange::Edited { .. }))
    }

    /// Runs a server for `talk` that holds back each update for which `holds` returns `true`, until the client releases
    /// the updates.
    fn with_held_updates(
        holds: impl Fn(&[WorkspaceChange]) -> bool + Send + 'static,
        talk: impl FnOnce(&str, &mut TestClient),
    ) {
        let (release, released) = crossbeam_channel::bounded::<()>(0);

        let work = Work {
            execute: Arc::new(execute),
            update: Box::new(move |workspace, changes| {
                if holds(&changes) {
                    wait_for_release(&released);
                }

                workspace.apply(changes)
            }),
        };

        with_server(work, release, talk);
    }

    /// Runs a server for `talk`. The client drops `release` at the latest when `talk` ends.
    fn with_server(work: Work, release: Sender<()>, talk: impl FnOnce(&str, &mut TestClient)) {
        let fixture = ProjectFixture::new();
        let workspace = fixture.workspace();

        std::thread::scope(|scope| {
            let (input, requests) = std::io::pipe().expect("fixture opens its request pipe");

            let (responses, mut output) = std::io::pipe().expect("fixture opens its response pipe");

            let running = scope.spawn(move || {
                run_event_loop(
                    Box::new(input),
                    &mut output,
                    workspace,
                    1,
                    MessageCatalogSelection::default(),
                    work,
                )
            });

            let mut client = TestClient {
                requests,
                responses: BufReader::new(responses),
                release: Some(release),
            };

            talk(&fixture.uri(), &mut client);

            client.release_updates();
            client.send(&[notification("exit", Value::Null)]);

            running
                .join()
                .expect("server thread returns")
                .expect("server completes the protocol");
        });
    }

    /// Holds a worker until the client drops its sender.
    ///
    /// A server that answers only after the held work still ends, and the test sees its late answer.
    fn wait_for_release(released: &Receiver<()>) {
        let _ = released.recv_timeout(HOLD_LIMIT);
    }

    struct TestClient {
        requests: PipeWriter,
        responses: BufReader<PipeReader>,
        release: Option<Sender<()>>,
    }

    impl TestClient {
        fn send(&mut self, messages: &[Value]) {
            self.requests
                .write_all(&framed(messages.iter().cloned()))
                .expect("client sends its messages");
        }

        fn receive(&mut self) -> Value {
            read_message(&mut self.responses)
                .expect("server message must parse")
                .expect("server must reply before the transport closes")
        }

        fn receive_answer(&mut self, id: u32) -> Value {
            loop {
                let message = self.receive();

                if message["id"] == id {
                    return message;
                }
            }
        }

        fn release_updates(&mut self) {
            self.release = None;
        }
    }

    fn work(
        execute: impl Fn(&DocumentSnapshot, Query, DiagnosticRenderer, &CancellationToken) -> Result<Value, QueryError>
        + Send
        + Sync
        + 'static,
    ) -> Work {
        Work {
            execute: Arc::new(execute),
            update: Box::new(Workspace::apply),
        }
    }

    fn open(uri: &str, text: &str) -> Value {
        notification(
            "textDocument/didOpen",
            json!({ "textDocument": { "uri": uri, "languageId": "bray", "version": 1, "text": text } }),
        )
    }

    fn edit(uri: &str, version: u64, text: &str) -> Value {
        notification(
            "textDocument/didChange",
            json!({ "textDocument": { "uri": uri, "version": version }, "contentChanges": [{ "text": text }] }),
        )
    }

    fn request(id: u32, method: &str, params: Value) -> Value {
        json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": method,
            "params": params,
        })
    }

    fn notification(method: &str, params: Value) -> Value {
        json!({
            "jsonrpc": "2.0",
            "method": method,
            "params": params,
        })
    }

    fn position_params(uri: &str, line: u32, character: u32) -> Value {
        json!({
            "textDocument": { "uri": uri },
            "position": {
                "line": line,
                "character": character,
            },
        })
    }

    fn framed(messages: impl IntoIterator<Item = Value>) -> Vec<u8> {
        let mut output = Vec::new();

        for message in messages {
            let content =
                serde_json::to_vec(&message).unwrap_or_else(|error| panic!("test message should serialize: {error}"));

            output.extend_from_slice(format!("Content-Length: {}\r\n\r\n", content.len()).as_bytes());

            output.extend_from_slice(&content);
        }

        output
    }
}
