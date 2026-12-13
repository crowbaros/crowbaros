// SPDX-License-Identifier: MIT
//! Process helpers shared across CrowbarOS crates: reading a process's start
//! time from `/proc/<pid>/stat`, and serializing process-wide POSIX signal
//! handler swaps.
//!
//! The kernel gives a process ID again once its process is gone. A process
//! ID kept with its start time names one process, so a later process with
//! the same ID is not taken for it.

/// Process-wide lock serializing temporary POSIX signal-handler swaps across
/// callers such as the CLI password prompt and the vendor-app installer's
/// step runner, so concurrent installs or tests never overwrite each other's
/// handlers.
pub static SIGNAL_HANDLER_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// When the process `pid` started, in clock ticks since boot.
///
/// `None` where `/proc/<pid>/stat` cannot be read as text, as when the
/// process is gone, and where [`start_time_from`] finds none in it.
pub fn start_time(pid: u32) -> Option<u64> {
    start_time_from(&std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?)
}

/// The start time in what `/proc/<pid>/stat` holds: its 22nd field,
/// `starttime`.
///
/// The second field is the command's name in parentheses, and the name may
/// hold spaces and parentheses of its own, so the fields are counted from the
/// last `)`. `None` where the text holds no `)`, where fewer than 20 fields
/// follow it, or where the 20th of them is not a number.
pub fn start_time_from(stat: &str) -> Option<u64> {
    stat.rsplit_once(')')?.1.split_whitespace().nth(19)?.parse().ok()
}

/// The calling terminal or the parent of a command without a controlling terminal.
/// A start time separates successive owners of a reused process ID.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Invocation {
    Terminal { leader: u32, started: u64 },
    Parent { parent: u32, started: u64 },
}

fn invocation_leader(stat: &[u8]) -> Option<(u32, bool)> {
    let end = stat.iter().rposition(|byte| *byte == b')')?;
    let mut fields = std::str::from_utf8(&stat[end + 1..]).ok()?.split_ascii_whitespace();
    let parent = fields.nth(1)?.parse::<u32>().ok()?;
    let session = fields.nth(1)?.parse::<u32>().ok()?;
    let terminal = fields.next()?.parse::<i32>().ok()? != 0;
    let leader = if terminal { session } else { parent };
    (leader != 0).then_some((leader, terminal))
}

/// Identify the invocation shared by successive commands from the same terminal.
pub fn peer_invocation(socket: &impl std::os::fd::AsRawFd) -> std::io::Result<Invocation> {
    let peer = crate::peer_cred(socket)?;
    let stat = crate::cgroup::read_peer_proc_file(socket, peer.pid, "stat")?;
    let (pid, terminal) =
        invocation_leader(&stat).ok_or_else(|| std::io::Error::other("Cannot identify the invoking session."))?;
    let started = start_time(pid).ok_or_else(|| std::io::Error::other("Invoking session has ended."))?;
    Ok(if terminal {
        Invocation::Terminal { leader: pid, started }
    } else {
        Invocation::Parent { parent: pid, started }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const AFTER_NAME: &str = "S 1 4321 4321 0 -1 4194560 2291 0 3 0 41 12 0 0 20 0 1 0";

    fn stat(name: &str, start: &str) -> String {
        format!("4321 ({name}) {AFTER_NAME} {start} 12345678 901 18446744073709551615 1 1 0\n")
    }

    #[test]
    fn the_start_time_is_the_22nd_field_counted_from_the_last_parenthesis() {
        let lines = [
            (stat("cat", "987654"), Some(987_654)),
            (stat("a b c", "987654"), Some(987_654)),
            (stat("tmux: server", "5"), Some(5)),
            (stat("a) b) c", "987654"), Some(987_654)),
            (stat("(sd-pam)", "987654"), Some(987_654)),
            (
                stat(") R 1 2 3 4 5 6 7 8 9 10 11 12 13 14 15 16 17 18 19 77 (", "987654"),
                Some(987_654),
            ),
            (stat("", "987654"), Some(987_654)),
            (stat("cat", "0"), Some(0)),
            (stat("cat", "18446744073709551615"), Some(u64::MAX)),
            (stat("cat", "18446744073709551616"), None),
            (stat("cat", "+7"), Some(7)),
            (stat("cat", "-7"), None),
            (stat("cat", "12a"), None),
            (stat("cat", "0x1f"), None),
            (stat("cat", "1.5"), None),
            (stat("cat", "soon"), None),
            (format!("4321 (cat) {AFTER_NAME} 987654"), Some(987_654)),
            (format!("4321 (cat) {AFTER_NAME} 987654\n"), Some(987_654)),
            (
                format!("4321 (cat)\t{}\t987654\n", AFTER_NAME.replace(' ', "\t")),
                Some(987_654),
            ),
            (format!("4321 (cat){AFTER_NAME} 987654"), Some(987_654)),
            (format!("4321 (cat) {AFTER_NAME}"), None),
            (format!("4321 (cat) {AFTER_NAME}\n"), None),
            ("4321 (cat) S 1 4321".to_owned(), None),
            ("4321 (cat)".to_owned(), None),
            ("4321 (cat".to_owned(), None),
            (format!("4321 cat {AFTER_NAME} 987654 12345678"), None),
            (")".to_owned(), None),
            ("\n".to_owned(), None),
            (String::new(), None),
        ];
        for (line, start) in lines {
            assert_eq!(start_time_from(&line), start, "{line:?}");
        }
    }

    #[test]
    fn invocations_share_a_terminal_or_the_process_that_ran_the_commands() {
        let terminal = b"31 (sh) command) S 41 2 72 34819 -1 0";
        assert_eq!(invocation_leader(terminal), Some((72, true)));
        let detached = b"31 (command) S 41 2 72 0 -1 0";
        assert_eq!(invocation_leader(detached), Some((41, false)));
        assert_eq!(invocation_leader(b"31 (\xff) S 47 2 3 0"), Some((47, false)));
        for damaged in [
            "",
            "31 (bad) S 41",
            "31 (x) S 0 2 3 0",
            "31 (x) S 1 2 0 9",
            "31 (x) S 1 2 3 invalid",
        ] {
            assert_eq!(invocation_leader(damaged.as_bytes()), None);
        }
        let (client, server) = std::os::unix::net::UnixStream::pair().unwrap();
        let left = peer_invocation(&client).unwrap();
        assert_eq!(left, peer_invocation(&server).unwrap());
    }

    #[test]
    fn a_running_process_has_a_start_time_and_one_that_is_gone_has_none() {
        let own = start_time(std::process::id());
        assert!(own.is_some());
        assert_eq!(start_time(std::process::id()), own);
        assert_eq!(start_time(0), None);
        assert_eq!(start_time(u32::MAX), None);
    }
}
