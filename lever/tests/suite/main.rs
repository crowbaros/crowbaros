#![expect(clippy::unwrap_used, reason = "integration test helpers")]
#![expect(clippy::expect_used, reason = "integration test helpers")]

#[expect(
    unsafe_code,
    reason = "test helpers signal the processes they start and read the uid through libc"
)]
mod common;

mod claude_code;
mod codex;
mod discovery;
mod generate_image;
mod harness_image_gen;
mod harness_instances;
#[expect(
    unsafe_code,
    reason = "tests send SIGTERM to a process they started and make a FIFO through libc"
)]
mod in_turn_waits;
mod instructions;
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
mod steering_and_queue;
mod subagents;
mod switches;
mod thread_moves;
#[expect(
    unsafe_code,
    reason = "tests set a child's process group and cgroup in pre_exec and kill a harness with libc::kill"
)]
mod thread_processes;
mod turns_and_sessions;
mod wait_thread;
