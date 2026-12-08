#![expect(clippy::unwrap_used, reason = "integration test helpers")]
#![expect(clippy::expect_used, reason = "integration test helpers")]

#[expect(
    unsafe_code,
    reason = "test helpers signal the processes they start, read the uid, and bind and fill a Unix socket through libc"
)]
mod common;

mod adapter_boundaries;
mod claude_code;
mod discovery;
mod harness_instances;
#[expect(
    unsafe_code,
    reason = "tests send SIGTERM to a process they started and make a FIFO through libc"
)]
mod in_turn_waits;
#[expect(unsafe_code, reason = "tests send SIGTERM to a process with libc::kill")]
mod later_waits;
mod machine_waits;
#[expect(unsafe_code, reason = "tests kill harness processes with libc::kill")]
mod models_modes_efforts;
#[expect(
    unsafe_code,
    reason = "tests read the uid, probe a child with libc::kill, and join a cgroup in pre_exec"
)]
mod os_actions;
mod os_seams;
#[expect(unsafe_code, reason = "tests read the uid with libc::geteuid")]
mod projects;
mod root_asks;
mod sensitive_env;
mod service_in_process;
mod steering_and_queue;
mod subagents;
#[expect(
    unsafe_code,
    reason = "tests read the uid, open and poll a pseudo-terminal, and signal the client they start through libc"
)]
mod terminal_client;
#[expect(
    unsafe_code,
    reason = "tests set a child's process group and cgroup in pre_exec and kill a harness with libc::kill"
)]
mod thread_processes;
mod thread_titles;
mod turns_and_sessions;
mod wire_frames;
mod wire_requests;
