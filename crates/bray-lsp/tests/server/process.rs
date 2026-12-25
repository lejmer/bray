use std::ffi::OsStr;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{Receiver, channel};
use std::time::Duration;

use bray_source::SourceOrigin;
use serde_json::{Value, json};

pub(super) const SOURCE: &str = r#"module app;

func add(pos left: i32, pos right: i32) -> i32
{
    return left + right;
}

func main()
{
    let value: i32 = add(1, 2);
    _ = value;
}
"#;

/// A language server process that answers one client.
pub(super) struct ServerProcess {
    server: Child,
    input: ChildStdin,
    messages: Receiver<Value>,
}

impl ServerProcess {
    /// Starts the server in `current_directory` with the relative workspace `root`.
    pub(super) fn start(current_directory: &Path, root: &str, options: &[&OsStr]) -> Self {
        let mut server = Command::new(env!("CARGO_BIN_EXE_bray-lsp"))
            .current_dir(current_directory)
            .args([
                "--workspace",
                root,
                "--target",
                "native",
                "--cpu-count",
                "1",
            ])
            .args(options)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()
            .expect("the language server starts");

        let input = server.stdin.take().expect("the server input is piped");
        let messages = read_messages(server.stdout.take().expect("the server output is piped"));

        Self { server, input, messages }
    }

    pub(super) fn initialize(&mut self, params: &Value) {
        self.send(&json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize", "params": params }));
        self.receive(|message| message["id"] == 1);
    }

    /// Opens `source` with `text` and returns the diagnostics published for it.
    pub(super) fn published_diagnostics(&mut self, source: &Path, text: &str) -> Value {
        let uri = SourceOrigin::file_uri_from_path(source).expect("the fixture source has a file URI");

        self.send(&json!({
            "jsonrpc": "2.0",
            "method": "textDocument/didOpen",
            "params": {
                "textDocument": { "uri": uri, "languageId": "bray", "version": 1, "text": text },
            },
        }));

        let published = self.receive(|message| {
            message["method"] == "textDocument/publishDiagnostics" || message["method"] == "window/showMessage"
        });

        assert_eq!(published["method"], "textDocument/publishDiagnostics", "{published}");
        assert_eq!(published["params"]["uri"], uri);

        published["params"]["diagnostics"].clone()
    }

    /// Ends the session and requires the server to exit successfully.
    pub(super) fn exit(mut self) {
        self.send(&json!({ "jsonrpc": "2.0", "id": 2, "method": "shutdown", "params": null }));
        self.receive(|message| message["id"] == 2);
        self.send(&json!({ "jsonrpc": "2.0", "method": "exit", "params": null }));

        drop(self.input);

        assert!(self.server.wait().expect("the language server exits").success());
    }

    fn send(&mut self, message: &Value) {
        let content = serde_json::to_vec(message).expect("a protocol message serializes");

        write!(self.input, "Content-Length: {}\r\n\r\n", content.len()).expect("the server accepts a message header");
        self.input.write_all(&content).expect("the server accepts a message body");
        self.input.flush().expect("the server input flushes");
    }

    pub(super) fn receive(&self, wanted: impl Fn(&Value) -> bool) -> Value {
        loop {
            let message = self
                .messages
                .recv_timeout(Duration::from_secs(120))
                .expect("the language server sends the expected message");

            if wanted(&message) {
                return message;
            }
        }
    }
}

pub(super) fn write_workspace(workspace: &Path) -> PathBuf {
    let source = workspace.join("app").join("src").join("main.bray");

    std::fs::create_dir_all(source.parent().expect("the fixture source has a directory"))
        .expect("the fixture source directory is created");

    std::fs::write(
        workspace.join("bray-workspace.json"),
        r#"{
            "format": 1,
            "package": {"version": "0.1.0"},
            "output_root": "build",
            "targets": [{"name": "native", "identity": "x86_64-unknown-linux-gnu"}],
            "packages": [{"path": "app", "role": "root", "features": []}]
        }"#,
    )
    .expect("the fixture workspace manifest is written");

    std::fs::write(
        workspace.join("app").join("bray-package.json"),
        r#"{
            "format": 1,
            "identity": "example.application",
            "version": {"workspace": true},
            "features": [],
            "source_roots": [{"name": "main", "path": "src"}],
            "products": [
                {
                    "name": "application",
                    "kind": "executable",
                    "source_roots": ["main"],
                    "targets": ["native"],
                    "dependencies": [],
                    "outputs": ["executable"]
                }
            ]
        }"#,
    )
    .expect("the fixture package manifest is written");

    std::fs::write(&source, SOURCE).expect("the fixture source is written");

    source
}

fn read_messages(output: impl Read + Send + 'static) -> Receiver<Value> {
    let (sender, receiver) = channel();

    std::thread::spawn(move || {
        let mut output = BufReader::new(output);

        loop {
            let mut length = None;

            loop {
                let mut line = String::new();

                if output.read_line(&mut line).expect("the server output is readable") == 0 {
                    return;
                }

                let line = line.trim_end();

                if line.is_empty() {
                    break;
                }

                if let Some(value) = line.strip_prefix("Content-Length: ") {
                    length = Some(value.parse::<usize>().expect("the content length is a number"));
                }
            }

            let mut content = vec![0; length.expect("every message has a content length")];

            output.read_exact(&mut content).expect("the message body is readable");

            let message = serde_json::from_slice(&content).expect("the message body is JSON");

            if sender.send(message).is_err() {
                return;
            }
        }
    });

    receiver
}
