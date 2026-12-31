//! Linux system calls std does not expose: peer credentials, signal pipe,
//! polling, file mode helpers, non-blocking pipes, random bytes, and child
//! process death-with-parent.

#[expect(unsafe_code, reason = "polling, fcntl, fchmod, and getrandom use libc")]
mod fds;
#[expect(
    unsafe_code,
    reason = "subreaper prctl, waitpid, pidfd, proc netlink, kill and allocator tuning use libc"
)]
mod process;
#[expect(unsafe_code, reason = "async-signal-safe signal handlers write to wake pipes")]
mod signals;
#[expect(unsafe_code, reason = "pre_exec prctl/setsid/cgroup placement uses libc")]
mod spawn;
#[cfg(test)]
mod tests;

pub(crate) const MCP_SERVER_ARG: &str = "mcp-server";
pub(crate) const ENV_WAYLAND_DISPLAY: &str = "WAYLAND_DISPLAY";

pub use fds::{
    LockError, chmod, current_uid, fchmod, lock_exclusive, peer_uid, poll, random_hex, remove_stale_socket,
    set_nonblocking,
};
pub(crate) use fds::{
    WakePipe, WakeSender, civil_from_days, days_from_civil, normalize_lexical, ready_now, real_edits,
};
#[cfg(test)]
pub(crate) use process::{
    AFTER_HARNESS_SCAN, AFTER_PIDFD_OPEN, REFUSE_SIGNALS_TO, REFUSED_STOPS, disable_child_lists_for_test,
    in_reaper_test, process_state, take_process_scans_for_test,
};
#[cfg(test)]
use process::{
    CN_MSG_HEADER_LEN, NLMSG_HEADER_LEN, PROC_EVENT_DATA_OFFSET, PROC_EVENT_EXEC, PROC_EVENT_EXIT, PROC_EVENT_FORK,
    parse_proc_events,
};
pub(crate) use process::{
    CleanupPass, GroupMember, HeldTree, LiveProcess, boot_ticks, cleanup_pass, cleanup_started, command_arguments,
    group_gone, group_needs_recheck, identity_ended, is_harness_helper, is_mcp_bridge_process, kill_captured_harness,
    kill_command, kill_fallback_group, limit_allocator_arenas, live_session, note_unreadable_process,
    original_group_remains, parent_group_session, pid_is_dead, process_resources, reap_with_snapshot, retired_worker,
    retry_process_group, working_folders_except,
};
pub use process::{
    GroupHandle, PidFd, ProcEvent, ProcEventBatch, ProcEvents, ProcessExitStatus, ReapedOrphan, become_subreaper,
    decode_wait_status, descendants, has_live_in_process_group, has_other_threads, kill_all_of_harness,
    kill_process_group, live_of_harness, pid_in_process_group_including_zombie, process_command, process_group,
    reap_orphans, reap_orphans_with_info, signal_label, signal_pid, start_time,
};
pub use signals::{SignalPipe, signal_name};
#[cfg(test)]
pub(crate) use spawn::spawn_harness;

#[cfg(test)]
pub(crate) fn hold_worker_registry() -> impl Drop {
    spawn::worker_children()
}

pub use spawn::{
    BoundedOutput, SpawnHarnessError, TIMED_OUT, WorkerChild, bounded_output, harness_command, spawn_harness_in_cgroup,
    spawn_harness_in_cgroup_cwd,
};
pub(crate) use spawn::{
    bounded_exchange_until, bounded_output_until, confine_image_command, image_confinement_available,
    spawn_harness_command,
};
