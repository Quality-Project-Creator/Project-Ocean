//! Scriptable ACP test double for Project Ocean.
//!
//! Speaks ACP protocol v1 as an agent over stdin/stdout. Behaviour is
//! scripted per prompt with `MOCK:` directives; see `directives.rs`.

mod directives;
mod server;

#[cfg(test)]
mod tests;

use agent_client_protocol::ConnectTo;

#[tokio::main(flavor = "current_thread")]
async fn main() {
    if let Err(error) = server::agent()
        .connect_to(agent_client_protocol::Stdio::new())
        .await
    {
        eprintln!("ocean-mock-agent: {error}");
        std::process::exit(1);
    }
}
