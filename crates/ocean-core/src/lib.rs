//! Project Ocean core: domain model, project context storage, project index,
//! file lock manager, agent registry and role prompts.
//!
//! This crate has no UI and no ACP dependency so it can be built and tested
//! headless. The orchestrator itself lives in the `ocean-orchestrator` crate,
//! which depends on this crate and on `ocean-acp`.

pub mod brief;
pub mod briefing;
pub mod budget;
pub mod ceiling;
pub mod context;
pub mod domain;
pub mod events;
pub mod fingerprint;
pub mod lock;
pub mod projects;
pub mod prompts;
pub mod registry;
pub mod report;
pub mod verdict;
