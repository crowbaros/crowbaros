#![expect(clippy::unwrap_used, reason = "integration test helpers")]
#![expect(clippy::expect_used, reason = "integration test helpers")]

mod common;

mod adapter_boundaries;
mod claude_code;
mod discovery;
mod harness_instances;
mod in_turn_waits;
mod later_waits;
mod machine_waits;
mod models_modes_efforts;
mod os_actions;
mod os_seams;
mod projects;
mod root_asks;
mod sensitive_env;
mod service_in_process;
mod steering_and_queue;
mod subagents;
mod thread_processes;
mod thread_titles;
mod turns_and_sessions;
mod wire_frames;
mod wire_requests;
