//! Lever (`crowbar-lever`): the CrowbarOS service that drives the person's
//! harnesses behind a protocol-agnostic [`harness::Harness`] port and keeps
//! the record of every thread in the person's home.

#![deny(unsafe_code)]

pub(crate) mod acp;
pub(crate) mod actions;
pub(crate) mod agent_ops;
pub mod cgroup;
pub mod channel;
pub mod claude;
pub mod discovery;
pub mod factory;
pub(crate) mod format;
pub(crate) mod fulcrum;
pub(crate) mod handoff;
pub mod harness;
#[expect(unsafe_code, reason = "Linux inotify FFI bindings use libc")]
pub(crate) mod inotify;
pub mod keyring;
pub mod log;
pub mod mcp;
pub(crate) mod opencode;
pub mod probe;
pub(crate) mod project;
pub(crate) mod project_files;
pub(crate) mod runtime_dir;
pub mod service;
pub(crate) mod service_report;
pub mod settings;
pub mod store;
pub mod sys;
pub mod terminal_pipe;
pub mod tree;
pub mod version;
pub mod watcher;
pub(crate) mod wayland;
