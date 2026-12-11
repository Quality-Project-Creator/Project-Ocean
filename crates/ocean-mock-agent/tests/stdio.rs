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
            assert!(
                message["method"].is_string(),
                "unexpected message {message}"
            );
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
        assert_eq!(
            response["result"]["protocolVersion"],
            json!(1),
            "{response}"
        );
    }

    fn new_session(&mut self, id: u64) -> String {
        self.new_session_in(id, "/tmp")
    }

    fn new_session_in(&mut self, id: u64, cwd: &str) -> String {
        let response = self.call(id, "session/new", json!({"cwd": cwd, "mcpServers": []}));
        response["result"]["sessionId"]
            .as_str()
            .unwrap_or_else(|| panic!("session/new must return a sessionId: {response}"))
            .to_string()
    }

    /// Prompts the session and returns everything the agent streamed.
    fn prompt(&mut self, id: u64, session_id: &str, text: &str) -> String {
        self.request(
            id,
            "session/prompt",
            json!({"sessionId": session_id, "prompt": [{"type": "text", "text": text}]}),
        );
        let (notifications, response) = self.response(id);
        assert_eq!(
            response["result"]["stopReason"],
            json!("end_turn"),
            "{response}"
        );
        text_of(&notifications)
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

    assert!(
        notifications.len() >= 2,
        "expected streamed updates: {notifications:?}"
    );
    assert!(notifications
        .iter()
        .all(|notification| notification["method"] == json!("session/update")));
    assert_eq!(
        response["result"]["stopReason"],
        json!("end_turn"),
        "{response}"
    );
    let text = text_of(&notifications);
    assert!(
        text.lines()
            .last()
            .unwrap()
            .starts_with("OCEAN_TASK_COMPLETE"),
        "{text}"
    );
}

#[test]
fn the_environment_supplies_directives_when_the_prompt_has_none() {
    let mut agent = Agent::spawn(Some("MOCK:echo=from the environment"));
    agent.initialize();
    let session_id = agent.new_session(2);

    assert_eq!(agent.prompt(3, &session_id, "go"), "from the environment");
}

#[test]
fn a_verification_prompt_answers_with_one_verdict_line_and_its_gaps() {
    let mut agent = Agent::spawn(None);
    agent.initialize();
    let session_id = agent.new_session(2);

    let text = agent.prompt(
        3,
        &session_id,
        "audit the brief\nVERDICT: <PASS|FAIL|PARTIAL>\nMOCK:verdict=FAIL",
    );
    assert_eq!(text.matches("VERDICT:").count(), 1, "{text}");
    assert_eq!(text.lines().last().unwrap(), "VERDICT: FAIL", "{text}");
    assert_eq!(
        text.lines().filter(|line| line.starts_with("- ")).count(),
        2,
        "{text}"
    );
}

#[test]
fn blocked_and_role_mismatch_answers_are_single_lines() {
    let mut agent = Agent::spawn(None);
    agent.initialize();
    let session_id = agent.new_session(2);

    assert_eq!(
        agent.prompt(3, &session_id, "MOCK:blocked=needs credentials"),
        "OCEAN_TASK_BLOCKED: needs credentials"
    );
    assert_eq!(
        agent.prompt(
            4,
            &session_id,
            "MOCK:role_mismatch=the task asks for writes"
        ),
        "ROLE_MISMATCH: the task asks for writes"
    );
}

#[test]
fn a_final_reply_turn_writes_nothing_and_reports_no_completion() {
    let dir = std::env::temp_dir().join(format!("ocean-mock-agent-stdio-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("scratch directory");
    let mut agent = Agent::spawn(None);
    agent.initialize();
    let session_id = agent.new_session_in(2, dir.to_str().expect("utf-8 path"));

    let text = agent.prompt(
        3,
        &session_id,
        "OCEAN_FINAL_REPLY: write your final reply\nMOCK:write=final.txt::nope",
    );
    assert!(!text.contains("OCEAN_TASK_COMPLETE"), "{text}");
    assert!(!text.is_empty(), "{text}");
    assert!(
        !dir.join("final.txt").exists(),
        "a final-reply turn wrote a file"
    );

    assert_eq!(
        agent.prompt(
            4,
            &session_id,
            "OCEAN_FINAL_REPLY: write your final reply\nMOCK:empty_final_reply",
        ),
        ""
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_report_prompt_answers_with_a_report_block() {
    let mut agent = Agent::spawn(None);
    agent.initialize();
    let session_id = agent.new_session(2);

    assert_eq!(
        agent.prompt(
            3,
            &session_id,
            "MOCK:report=waiting MOCK:question=which database? MOCK:question_for=src/db.rs:42",
        ),
        "OCEAN_REPORT: waiting\nSUMMARY: mock agent: answered prompt 1 of this session\nQUESTION: which database?\nQUESTION_FOR: src/db.rs:42"
    );

    let failed = agent.prompt(4, &session_id, "MOCK:report=failed");
    assert!(
        failed.starts_with("OCEAN_REPORT: failed\nSUMMARY: "),
        "{failed}"
    );
    assert!(!failed.contains("OCEAN_TASK_COMPLETE"), "{failed}");
}

#[test]
fn a_verification_answer_ends_with_the_progress_line() {
    let mut agent = Agent::spawn(None);
    agent.initialize();
    let session_id = agent.new_session(2);

    let text = agent.prompt(
        3,
        &session_id,
        "audit the brief\nVERDICT: <PASS|FAIL|PARTIAL>\nMOCK:verdict=FAIL MOCK:progress=no MOCK:progress_reason=drifted",
    );
    assert_eq!(text.matches("VERDICT:").count(), 1, "{text}");
    assert_eq!(
        text.lines().filter(|line| line.starts_with("- ")).count(),
        2,
        "{text}"
    );
    assert!(
        text.ends_with("VERDICT: FAIL\nPROGRESS: no (drifted)"),
        "{text}"
    );

    // A worker reply never carries one.
    let worker = agent.prompt(4, &session_id, "do the work MOCK:progress=no");
    assert!(!worker.contains("PROGRESS:"), "{worker}");
    assert!(
        worker
            .lines()
            .last()
            .unwrap()
            .starts_with("OCEAN_TASK_COMPLETE"),
        "{worker}"
    );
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
