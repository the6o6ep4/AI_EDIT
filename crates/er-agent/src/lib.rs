//! Агент Claude: клієнт API, інструменти редагування і цикл роботи.

pub mod client;
pub mod runner;
pub mod tools;

pub use client::{ClaudeClient, Usage, DEFAULT_MODEL, FAST_MODEL};
pub use runner::{spawn, AgentConfig, AgentControl, AgentEvent, AgentHandle, RunMode, UserReply};
