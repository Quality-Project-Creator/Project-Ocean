//! Spawns the built binary and speaks raw JSON-RPC lines to it, the way an
//! orchestrator will.

use std::io::{BufRead, BufReader, Write};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};

use serde_json::{json, Value};

struct Agent {
    child: Child,
    stdin: Option<ChildStdin>,
    stdout: BufReader<ChildStdout>,
}

impl Agent {
    fn spawn(directives: Option<&str>) -> Self {
        let mut command = Command::new(env!("CARGO_BIN_EXE_ocean-mock-agent"));
        command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit());
        if let Some(directives) = directives {
            command.env("OCEAN_MOCK_DIRECTIVES", directives);
        }
        let mut child = command.spawn().expect("spawn ocean-mock-agent");
        let stdin = child.stdin.take().expect("piped stdin");
        let stdout = BufReader::new(child.stdout.take().expect("piped stdout"));
        Self {
            child,
            stdin: Some(stdin),
            stdout,
        }
    }

    fn send(&mut self, message: &Value) {
        let stdin = self.stdin.as_mut().expect("stdin is open");
        writeln!(stdin, "{message}").expect("write to stdin");
        stdin.flush().expect("flush stdin");
    }

    fn request(&mut self, id: u64, method: &str, params: Value) {
        self.send(&json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}));
    }

    /// The next line of stdout, which must be JSON-RPC and nothing else.
    fn next_message(&mut self) -> Value {
        let mut line = String::new();
        let read = self.stdout.read_line(&mut line).expect("read stdout");
        assert!(read > 0, "the agent closed stdout");
        serde_json::from_str(&line)
            .unwrap_or_else(|error| panic!("stdout must carry JSON-RPC only ({error}): {line}"))
    }

    /// Everything the agent sent up to the response for `id`: the notifications
    /// in order, then the response itself.
    fn response(&mut self, id: u64) -> (Vec<Value>, Value) {
        let mut notifications = Vec::new();
        loop {
            let message = self.next_message();
            if message["id"] == json!(id) {
                return (notifications, message);
            }
            assert!(message["method"].is_string(), "unexpected message {message}");
            notifications.push(message);
        }
    }

    fn call(&mut self, id: u64, method: &str, params: Value) -> Value {
        self.request(id, method, params);
        self.response(id).1
    }

    fn initialize(&mut self) {
        let response = self.call(
            1,
            "initialize",
            json!({"protocolVersion": 1, "clientCapabilities": {}}),
        );
        assert_eq!(response["result"]["protocolVersion"], json!(1), "{response}");
    }

    fn new_session(&mut self, id: u64) -> String {
        let response = self.call(id, "session/new", json!({"cwd": "/tmp", "mcpServers": []}));
        response["result"]["sessionId"]
            .as_str()
            .unwrap_or_else(|| panic!("session/new must return a sessionId: {response}"))
            .to_string()
    }
}

fn text_of(notifications: &[Value]) -> String {
    notifications
        .iter()
        .filter_map(|notification| notification["params"]["update"]["content"]["text"].as_str())
        .collect()
}

#[test]
fn the_handshake_and_a_prompt_work_over_stdio() {
    let mut agent = Agent::spawn(None);
    agent.initialize();
    let session_id = agent.new_session(2);

    agent.request(
        3,
        "session/prompt",
        json!({"sessionId": session_id, "prompt": [{"type": "text", "text": "go"}]}),
    );
    let (notifications, response) = agent.response(3);

    assert!(notifications.len() >= 2, "expected streamed updates: {notifications:?}");
    assert!(notifications
        .iter()
        .all(|notification| notification["method"] == json!("session/update")));
    assert_eq!(response["result"]["stopReason"], json!("end_turn"), "{response}");
    let text = text_of(&notifications);
    assert!(
        text.lines().last().unwrap().starts_with("OCEAN_TASK_COMPLETE"),
        "{text}"
    );
}

#[test]
fn the_environment_supplies_directives_when_the_prompt_has_none() {
    let mut agent = Agent::spawn(Some("MOCK:echo=from the environment"));
    agent.initialize();
    let session_id = agent.new_session(2);

    agent.request(
        3,
        "session/prompt",
        json!({"sessionId": session_id, "prompt": [{"type": "text", "text": "go"}]}),
    );
    let (notifications, _) = agent.response(3);

    assert_eq!(text_of(&notifications), "from the environment");
}

#[test]
fn malformed_input_is_answered_and_the_agent_survives() {
    let mut agent = Agent::spawn(None);
    let stdin = agent.stdin.as_mut().expect("stdin is open");
    writeln!(stdin, "this is not json").expect("write to stdin");
    stdin.flush().expect("flush stdin");

    let error = agent.next_message();
    assert_eq!(error["id"], Value::Null, "{error}");
    assert_eq!(error["error"]["code"], json!(-32700), "{error}");

    // Still serving.
    agent.initialize();
    assert!(!agent.new_session(2).is_empty());
}

#[test]
fn an_unimplemented_method_is_answered_with_method_not_found() {
    let mut agent = Agent::spawn(None);
    agent.initialize();
    let response = agent.call(
        2,
        "session/load",
        json!({"sessionId": "mock-session-1", "cwd": "/tmp", "mcpServers": []}),
    );
    assert_eq!(response["error"]["code"], json!(-32601), "{response}");
}

#[test]
fn closing_stdin_ends_the_agent_cleanly() {
    let mut agent = Agent::spawn(None);
    agent.initialize();
    drop(agent.stdin.take());
    let status = agent.child.wait().expect("wait for the agent");
    assert!(status.success(), "the agent must exit cleanly: {status}");
}
