use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{ChildStdin, Command, Stdio};
use std::sync::mpsc::{Receiver, channel};
use std::time::Duration;

use bray_source::SourceOrigin;
use serde_json::{Value, json};

const SOURCE: &str = r#"module app;

func add(pos left: i32, pos right: i32) -> i32
{
    return left + right;
}

func main()
{
    let value: i32 = add(1, 2);
}
"#;

#[test]
fn relative_workspace_roots_open_documents_and_publish_diagnostics() {
    let directory = bray_testing::temporary_directory();
    let workspace = directory.path().join("workspace");
    let source = write_workspace(&workspace);

    for (current_directory, root) in [
        (workspace.clone(), "."),
        (directory.path().to_path_buf(), "workspace"),
        (workspace.join("app"), ".."),
    ] {
        assert_eq!(
            published_diagnostics(&current_directory, root, &source),
            json!([]),
            "workspace root {root:?} from {current_directory:?}"
        );
    }
}

/// Starts the server in `current_directory` with the relative `root`, opens `source` and returns the diagnostics
/// published for it.
fn published_diagnostics(current_directory: &Path, root: &str, source: &Path) -> Value {
    let uri = SourceOrigin::file_uri_from_path(source).expect("the fixture source has a file URI");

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
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .spawn()
        .expect("the language server starts");

    let mut input = server.stdin.take().expect("the server input is piped");
    let messages = read_messages(server.stdout.take().expect("the server output is piped"));

    send(
        &mut input,
        &json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize", "params": { "capabilities": {} } }),
    );

    receive(&messages, |message| message["id"] == 1);

    send(
        &mut input,
        &json!({
            "jsonrpc": "2.0",
            "method": "textDocument/didOpen",
            "params": {
                "textDocument": { "uri": uri, "languageId": "bray", "version": 1, "text": SOURCE },
            },
        }),
    );

    let published = receive(&messages, |message| {
        message["method"] == "textDocument/publishDiagnostics" || message["method"] == "window/showMessage"
    });

    assert_eq!(published["method"], "textDocument/publishDiagnostics", "{published}");
    assert_eq!(published["params"]["uri"], uri);

    send(
        &mut input,
        &json!({ "jsonrpc": "2.0", "id": 2, "method": "shutdown", "params": null }),
    );

    receive(&messages, |message| message["id"] == 2);
    send(&mut input, &json!({ "jsonrpc": "2.0", "method": "exit", "params": null }));
    drop(input);

    assert!(server.wait().expect("the language server exits").success());

    published["params"]["diagnostics"].clone()
}

fn write_workspace(workspace: &Path) -> PathBuf {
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

fn send(input: &mut ChildStdin, message: &Value) {
    let content = serde_json::to_vec(message).expect("a protocol message serializes");

    write!(input, "Content-Length: {}\r\n\r\n", content.len()).expect("the server accepts a message header");
    input.write_all(&content).expect("the server accepts a message body");
    input.flush().expect("the server input flushes");
}

fn receive(messages: &Receiver<Value>, wanted: impl Fn(&Value) -> bool) -> Value {
    loop {
        let message = messages
            .recv_timeout(Duration::from_secs(120))
            .expect("the language server sends the expected message");

        if wanted(&message) {
            return message;
        }
    }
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
