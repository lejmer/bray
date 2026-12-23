use std::path::Path;
use std::time::Duration;

use bray_source::SourceOrigin;
use bray_target::NativeTarget;
use serde_json::{Value, json};

use super::client::Client;
use super::report::{DocumentReport, Latency, Report};
use crate::{progress, workspace};

/// The measured documents, from small to large, beneath the standard library workspace. Each has the longest time in
/// milliseconds that the median of its diagnostics may take.
const DOCUMENTS: [(&str, f64); 3] = [
    ("std/src/order/ordering.bray", 250.0),
    ("std/src/path/path.bray", 500.0),
    ("std/src/collection/hash_map.bray", 500.0),
];

/// A function that the benchmark adds to the end of each document, up to the place where it types.
const TYPING_CONTEXT: &str = "\nfunc language_server_benchmark(count: usize)\n{\n    ";

/// The text that the benchmark types there. Each keystroke continues a name, which is where an editor asks for
/// completion.
const TYPED_NAME: &str = "count";

/// The pause between two messages that measure whether the server is busy.
const PROBE_INTERVAL: Duration = Duration::from_millis(1);

pub(super) struct Benchmark<'a> {
    pub(super) server: &'a Path,
    pub(super) workspace: &'a Path,
    pub(super) samples: usize,
}

pub(super) fn measure(benchmark: &Benchmark<'_>) -> Result<Report, String> {
    let target = NativeTarget::current().ok_or("the host is not a supported native target")?;
    let mut client = Client::start(benchmark.server, benchmark.workspace, target.as_str())?;
    let mut documents = Vec::new();

    for (index, (path, limit_ms)) in DOCUMENTS.into_iter().enumerate() {
        progress::item(index + 1, DOCUMENTS.len(), path);

        documents.push(measure_document(&mut client, benchmark, path, limit_ms)?);
    }

    client.shut_down()?;

    Ok(Report {
        profile: workspace::task_profile(),
        target: target.as_str().to_owned(),
        available_parallelism: std::thread::available_parallelism().map_or(1, usize::from),
        samples: benchmark.samples,
        documents,
    })
}

fn measure_document(
    client: &mut Client,
    benchmark: &Benchmark<'_>,
    path: &str,
    limit_ms: f64,
) -> Result<DocumentReport, String> {
    let file = benchmark.workspace.join(path);
    let source = std::fs::read_to_string(&file).map_err(|error| workspace::io_error("read", &file, error))?;

    let mut document = Document::open(client, &file, &source)?;

    let mut keystroke_to_diagnostics = Vec::new();
    let mut keystroke_to_completion = Vec::new();
    let mut event_loop_wait = Vec::new();
    let mut semantic_tokens = Vec::new();
    let mut repeated_semantic_tokens = Vec::new();

    for _ in 0..benchmark.samples {
        // Each measurement has its own keystroke, so that none of them competes with another one's request.
        document.type_character(client)?;
        keystroke_to_diagnostics.push(document.wait_for_diagnostics(client)?);

        semantic_tokens.push(document.semantic_tokens(client)?);
        repeated_semantic_tokens.push(document.semantic_tokens(client)?);

        document.type_character(client)?;
        keystroke_to_completion.push(document.completion(client)?);
        document.wait_for_diagnostics(client)?;

        document.type_character(client)?;
        event_loop_wait.push(document.event_loop_wait(client)?);
        document.wait_for_diagnostics(client)?;
    }

    document.close(client)?;

    Ok(DocumentReport {
        path: path.to_owned(),
        lines: source.lines().count(),
        limit_ms,
        keystroke_to_diagnostics: Latency::of(keystroke_to_diagnostics),
        keystroke_to_completion: Latency::of(keystroke_to_completion),
        semantic_tokens: Latency::of(semantic_tokens),
        repeated_semantic_tokens: Latency::of(repeated_semantic_tokens),
        event_loop_wait: Latency::of(event_loop_wait),
    })
}

/// An open document that the benchmark types into.
struct Document {
    uri: String,
    version: u64,
    line: usize,
    /// The column where the typed name begins.
    start: usize,
    typed: usize,
    last_keystroke: std::time::Instant,
}

impl Document {
    /// Opens the document and waits until the server has checked it.
    fn open(client: &mut Client, file: &Path, source: &str) -> Result<Self, String> {
        let uri = SourceOrigin::file_uri_from_path(file)
            .map_err(|error| format!("could not form the URI of {}: {error:?}", file.display()))?;

        let before_cursor = format!("{source}{TYPING_CONTEXT}");

        let mut document = Self {
            uri,
            version: 1,
            line: before_cursor.matches('\n').count(),
            start: before_cursor.lines().next_back().map_or(0, str::len),
            typed: 0,
            last_keystroke: std::time::Instant::now(),
        };

        client.notify(
            "textDocument/didOpen",
            json!({
                "textDocument": {
                    "uri": document.uri,
                    "languageId": "bray",
                    "version": document.version,
                    "text": format!("{before_cursor}\n}}\n"),
                }
            }),
        )?;

        document.wait_for_diagnostics(client)?;

        // The first keystroke after opening fills results that later keystrokes reuse.
        document.type_character(client)?;
        document.wait_for_diagnostics(client)?;

        Ok(document)
    }

    /// Types the next character of the name, or replaces the complete name by its first character.
    fn type_character(&mut self, client: &mut Client) -> Result<(), String> {
        let replaced = if self.typed == TYPED_NAME.len() {
            std::mem::take(&mut self.typed)
        } else {
            0
        };

        let start = self.start + self.typed;
        let text = &TYPED_NAME[self.typed..=self.typed];

        self.typed += 1;
        self.version += 1;
        self.last_keystroke = std::time::Instant::now();

        client.notify(
            "textDocument/didChange",
            json!({
                "textDocument": { "uri": self.uri, "version": self.version },
                "contentChanges": [{
                    "range": {
                        "start": { "line": self.line, "character": start },
                        "end": { "line": self.line, "character": start + replaced },
                    },
                    "text": text,
                }],
            }),
        )
    }

    /// Returns the time from the last keystroke until the server published the diagnostics of the resulting text.
    fn wait_for_diagnostics(&self, client: &mut Client) -> Result<Duration, String> {
        let message = client.receive(|message| self.has_diagnostics(message))?;

        Ok(message.received - self.last_keystroke)
    }

    fn has_diagnostics(&self, message: &Value) -> bool {
        message["method"] == "textDocument/publishDiagnostics"
            && message["params"]["uri"] == self.uri.as_str()
            && message["params"]["version"] == self.version
    }

    /// Returns the longest time that a message waited before the server handled it, from the last keystroke until
    /// after the diagnostics of the resulting text.
    ///
    /// The event loop itself rejects a method that the server does not know, so the answer needs no worker.
    fn event_loop_wait(&self, client: &mut Client) -> Result<Duration, String> {
        let mut longest = Duration::ZERO;

        loop {
            // The server can be busy right after it published the diagnostics, so one more message follows them.
            let last = client.has_received(|message| self.has_diagnostics(message));
            let request = client.request("bray/benchmark", Value::Null)?;

            longest = longest.max(client.answer_time(&request)?);

            if last {
                return Ok(longest);
            }

            std::thread::sleep(PROBE_INTERVAL);
        }
    }

    /// Returns the time from the last keystroke until the server answered a completion request at the cursor.
    fn completion(&self, client: &mut Client) -> Result<Duration, String> {
        let request = client.request(
            "textDocument/completion",
            json!({
                "textDocument": { "uri": self.uri },
                "position": { "line": self.line, "character": self.start + self.typed },
            }),
        )?;

        let (result, time) = client.answer(&request)?;

        let items = result["items"].as_array().or_else(|| result.as_array());

        if items.is_some_and(|items| items.iter().any(|item| item["label"] == TYPED_NAME)) {
            Ok(time)
        } else {
            Err(format!("completion in {} did not offer {TYPED_NAME}", self.uri))
        }
    }

    fn semantic_tokens(&self, client: &mut Client) -> Result<Duration, String> {
        let request = client.request(
            "textDocument/semanticTokens/full",
            json!({ "textDocument": { "uri": self.uri } }),
        )?;

        let (result, time) = client.answer(&request)?;

        if result["data"].as_array().is_some_and(|tokens| !tokens.is_empty()) {
            Ok(time)
        } else {
            Err(format!("{} has no semantic tokens", self.uri))
        }
    }

    fn close(self, client: &mut Client) -> Result<(), String> {
        client.notify("textDocument/didClose", json!({ "textDocument": { "uri": self.uri } }))
    }
}
