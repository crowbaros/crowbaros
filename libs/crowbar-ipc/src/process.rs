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
    fn a_running_process_has_a_start_time_and_one_that_is_gone_has_none() {
        let own = start_time(std::process::id());
        assert!(own.is_some());
        assert_eq!(start_time(std::process::id()), own);
        assert_eq!(start_time(0), None);
        assert_eq!(start_time(u32::MAX), None);
    }
}
