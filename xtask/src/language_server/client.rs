use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

/// The longest time that one answer may take. A server that needs longer is broken.
const TIMEOUT: Duration = Duration::from_secs(300);

/// A running language server and the messages it has sent.
pub(super) struct Client {
    server: Child,
    input: ChildStdin,
    messages: Receiver<Result<Message, String>>,
    /// Messages that arrived while the client waited for another one.
    waiting: Vec<Message>,
    next_id: u64,
}

/// One server message and the time at which it was read.
pub(super) struct Message {
    pub(super) received: Instant,
    pub(super) content: Value,
}

/// A request in flight.
pub(super) struct Request {
    id: u64,
    sent: Instant,
}

impl Client {
    /// Starts `server` for the standard library workspace at `workspace` and initializes it.
    pub(super) fn start(server: &Path, workspace: &Path, target: &str) -> Result<Self, String> {
        let mut server = Command::new(server)
            .arg("--workspace")
            .arg(workspace)
            .args(["--target", target, "--standard-library-source"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .map_err(|error| format!("could not start {}: {error}", server.display()))?;

        let input = server.stdin.take().expect("the server was started with a standard input pipe");

        let output = server
            .stdout
            .take()
            .expect("the server was started with a standard output pipe");

        let (sender, messages) = channel();

        // Reading on another thread timestamps each message when it arrives, not when the client asks for it.
        std::thread::spawn(move || {
            let mut output = BufReader::new(output);

            loop {
                let message = match read_message(&mut output) {
                    Ok(Some(content)) => Ok(Message { received: Instant::now(), content }),
                    Ok(None) => break,
                    Err(error) => Err(error),
                };

                let failed = message.is_err();

                if sender.send(message).is_err() || failed {
                    break;
                }
            }
        });

        let mut client = Self {
            server,
            input,
            messages,
            waiting: Vec::new(),
            next_id: 0,
        };

        let request = client.request("initialize", json!({ "capabilities": {} }))?;

        client.answer(&request)?;
        client.notify("initialized", json!({}))?;

        Ok(client)
    }

    pub(super) fn request(&mut self, method: &str, params: Value) -> Result<Request, String> {
        self.next_id += 1;

        let request = Request { id: self.next_id, sent: Instant::now() };

        self.write(&json!({ "jsonrpc": "2.0", "id": request.id, "method": method, "params": params }))?;

        Ok(request)
    }

    pub(super) fn notify(&mut self, method: &str, params: Value) -> Result<(), String> {
        self.write(&json!({ "jsonrpc": "2.0", "method": method, "params": params }))
    }

    /// Waits for the successful answer to `request` and returns its result with the time it took.
    pub(super) fn answer(&mut self, request: &Request) -> Result<(Value, Duration), String> {
        let mut message = self.response(request)?;

        if let Some(error) = message.content.get("error") {
            return Err(format!("the language server rejected a benchmark request: {error}"));
        }

        Ok((message.content["result"].take(), message.received - request.sent))
    }

    /// Waits for any answer to `request`, including an error, and returns the time it took.
    pub(super) fn answer_time(&mut self, request: &Request) -> Result<Duration, String> {
        Ok(self.response(request)?.received - request.sent)
    }

    fn response(&mut self, request: &Request) -> Result<Message, String> {
        self.receive(|message| message.get("method").is_none() && message["id"] == request.id)
    }

    /// Waits for the first message that `accepts` accepts, including those that arrived earlier.
    pub(super) fn receive(&mut self, accepts: impl Fn(&Value) -> bool) -> Result<Message, String> {
        if let Some(index) = self.waiting.iter().position(|message| accepts(&message.content)) {
            return Ok(self.waiting.remove(index));
        }

        loop {
            let message = self
                .messages
                .recv_timeout(TIMEOUT)
                .map_err(|error| format!("the language server did not answer: {error}"))??;

            if message.content["method"] == "window/logMessage" || message.content["method"] == "window/showMessage" {
                return Err(format!(
                    "the language server reported a failure: {}",
                    message.content["params"]["message"]
                ));
            }

            if accepts(&message.content) {
                return Ok(message);
            }

            self.waiting.push(message);
        }
    }

    /// Returns whether a message that `accepts` accepts arrived while the client waited for others.
    pub(super) fn has_received(&self, accepts: impl Fn(&Value) -> bool) -> bool {
        self.waiting.iter().any(|message| accepts(&message.content))
    }

    /// Ends the server and waits for it to exit.
    pub(super) fn shut_down(mut self) -> Result<(), String> {
        let request = self.request("shutdown", Value::Null)?;

        self.answer(&request)?;
        self.notify("exit", Value::Null)?;

        let status = self
            .server
            .wait()
            .map_err(|error| format!("could not wait for the language server: {error}"))?;

        if status.success() {
            Ok(())
        } else {
            Err(format!("the language server failed with status {status}"))
        }
    }

    fn write(&mut self, message: &Value) -> Result<(), String> {
        let content = message.to_string();

        write!(self.input, "Content-Length: {}\r\n\r\n{content}", content.len())
            .and_then(|()| self.input.flush())
            .map_err(|error| format!("could not write to the language server: {error}"))
    }
}

impl Drop for Client {
    /// Ends a server that a failed measurement leaves running. A server that already exited is unaffected.
    fn drop(&mut self) {
        let _ = self.server.kill();
        let _ = self.server.wait();
    }
}

fn read_message(output: &mut impl BufRead) -> Result<Option<Value>, String> {
    let mut length = None;

    loop {
        let mut line = String::new();

        let read = output
            .read_line(&mut line)
            .map_err(|error| format!("could not read from the language server: {error}"))?;

        if read == 0 {
            return Ok(None);
        }

        let line = line.trim_end();

        if line.is_empty() {
            break;
        }

        if let Some(value) = line.strip_prefix("Content-Length: ") {
            length = Some(
                value
                    .parse::<usize>()
                    .map_err(|error| format!("the language server sent the message length {value}: {error}"))?,
            );
        }
    }

    let length = length.ok_or("the language server sent a message without its length")?;
    let mut content = vec![0; length];

    output
        .read_exact(&mut content)
        .map_err(|error| format!("could not read from the language server: {error}"))?;

    serde_json::from_slice(&content)
        .map(Some)
        .map_err(|error| format!("the language server sent invalid JSON: {error}"))
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::read_message;

    #[test]
    fn framed_messages_are_read_in_order() {
        let mut output = "Content-Length: 8\r\n\r\n{\"id\":1}Content-Length: 8\r\n\r\n{\"id\":2}".as_bytes();

        assert_eq!(read_message(&mut output), Ok(Some(json!({ "id": 1 }))));
        assert_eq!(read_message(&mut output), Ok(Some(json!({ "id": 2 }))));
        assert_eq!(read_message(&mut output), Ok(None));
    }

    #[test]
    fn a_message_without_a_length_is_rejected() {
        let mut output = "Content-Type: text\r\n\r\n{}".as_bytes();

        assert_eq!(
            read_message(&mut output),
            Err("the language server sent a message without its length".to_owned())
        );
    }
}
