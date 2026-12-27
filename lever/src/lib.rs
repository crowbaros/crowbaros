//! Lever (`crowbar-lever`): the CrowbarOS service that drives the person's
//! harnesses behind a protocol-agnostic [`harness::Harness`] port and keeps
//! the record of every thread in the person's home.

pub(crate) mod acp;
pub(crate) mod actions;
pub(crate) mod agent_home;
pub mod agent_ops;
pub(crate) mod antigravity;
pub(crate) mod attachments;
pub(crate) mod cgroup;
pub mod channel;
pub(crate) mod claude;
pub(crate) mod codex;
pub(crate) mod departing;
pub mod discovery;
mod excerpts;
pub(crate) mod factory;
pub(crate) mod fleet;
pub(crate) mod format;
pub mod fulcrum;
pub(crate) mod guidance;
pub mod handoff;
pub mod harness;
pub(crate) mod harness_process;
pub(crate) mod image_gen;
pub mod keyring;
pub mod log;
pub mod mcp;
pub(crate) mod observation;
pub(crate) mod opencode;
pub mod probe;
pub(crate) mod project;
pub(crate) mod project_files;
pub(crate) mod recorder;
pub(crate) mod runtime_dir;
pub mod server;
pub mod service;
pub(crate) mod service_report;
pub mod settings;
pub mod skills;
pub mod store;
pub mod sys;
pub mod terminal_pipe;
pub mod thread_read;
pub mod tree;
pub(crate) mod version;
pub(crate) mod watcher;
pub mod wayland;
