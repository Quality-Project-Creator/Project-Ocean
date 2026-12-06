//! A scripted ACP agent that asks for a write permission on every prompt turn,
//! so an integration test can watch the role tool ceiling refuse it.
//!
//! It speaks newline-delimited JSON-RPC on stdio with nothing but `std`: it
//! answers `initialize`, `session/new` and `session/prompt`, streams one
//! `session/update` chunk, and sends one `session/request_permission` for a
//! write tool call before it answers the prompt. Only `cargo test` uses it.

use std::io::{self, BufRead, Write};

/// Session id handed out for every `session/new`.
const SESSION_ID: &str = "permission-session-1";

fn main() {
    let stdin = io::stdin();
    let mut stdout = io::stdout();
    let mut pending_prompt: Option<String> = None;
    let mut permission_id = 9000;
    for line in stdin.lock().lines() {
        let Ok(line) = line else { break };
        if line.trim().is_empty() {
            continue;
        }
        match field(&line, "method")
            .map(|value| value.trim_matches('"').to_string())
            .as_deref()
        {
            Some("initialize") => respond(
                &mut stdout,
                &raw_id(&line),
                r#"{"protocolVersion":1,"agentCapabilities":{}}"#,
            ),
            Some("session/new") => respond(
                &mut stdout,
                &raw_id(&line),
                &format!(r#"{{"sessionId":"{SESSION_ID}"}}"#),
            ),
            Some("session/prompt") => {
                send(
                    &mut stdout,
                    &format!(
                        r#"{{"jsonrpc":"2.0","method":"session/update","params":{{"sessionId":"{SESSION_ID}","update":{{"sessionUpdate":"agent_message_chunk","content":{{"type":"text","text":"VERDICT: PASS"}}}}}}}}"#
                    ),
                );
                permission_id += 1;
                send(
                    &mut stdout,
                    &format!(
                        r#"{{"jsonrpc":"2.0","id":{permission_id},"method":"session/request_permission","params":{{"sessionId":"{SESSION_ID}","toolCall":{{"toolCallId":"call-1","title":"write src/a.rs"}},"options":[{{"optionId":"allow","name":"allow","kind":"allow_once"}},{{"optionId":"reject","name":"reject","kind":"reject_once"}}]}}}}"#
                    ),
                );
                pending_prompt = Some(raw_id(&line));
            }
            Some(_) => {}
            // A message without a method is the client's answer to the
            // permission request, so the prompt turn can end.
            None => {
                if let Some(id) = pending_prompt.take() {
                    respond(&mut stdout, &id, r#"{"stopReason":"end_turn"}"#);
                }
            }
        }
    }
}

fn respond(out: &mut impl Write, id: &str, result: &str) {
    send(
        out,
        &format!(r#"{{"jsonrpc":"2.0","id":{id},"result":{result}}}"#),
    );
}

fn send(out: &mut impl Write, message: &str) {
    writeln!(out, "{message}").expect("stdout is open");
    out.flush().expect("stdout is writable");
}

/// The raw JSON token of `key` in a one-line message, quotes included.
fn field(line: &str, key: &str) -> Option<String> {
    let needle = format!("\"{key}\":");
    let rest = line[line.find(&needle)? + needle.len()..].trim_start();
    let end = rest.find([',', '}'])?;
    Some(rest[..end].trim().to_string())
}

fn raw_id(line: &str) -> String {
    field(line, "id").unwrap_or_else(|| "0".to_string())
}
