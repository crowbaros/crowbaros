// SPDX-License-Identifier: MIT
//! Base's service report: the file Base publishes for the person's programs
//! to read, and what its readers hold in common.
//!
//! Root's `crowbar-monitor-status` service runs `sv status` on every enabled
//! runit service every five seconds and puts what it prints, cut at
//! [`MAX_BYTES`], in place at [`PATH`] with a rename. Each line is one
//! service, as `sv status` prints it:
//!
//! ```text
//! run: /var/service/sshd: (pid 812) 3600s; run: log: (pid 811) 3600s
//! down: /var/service/cups: 5s, normally up, want up
//! fail: /var/service/gone: unable to change to service directory: ...
//! ```
//!
//! A line starts with a word for what the service is doing, then `": "`.
//! [`split_state_word`] takes that word off and [`StateWord`] names the three
//! runit gives a service it can report on. The rest of the line is each
//! reader's own to read: which names it takes, where the service's path ends,
//! and what it keeps of the process, the time, and the flags differ between
//! `crowbar-actions`, which lists services, and Lever, which waits on one.

/// Where Base publishes the report.
pub const PATH: &str = "/run/crowbar-monitor/services";

/// The most Base's publisher writes: it cuts what `sv status` prints here,
/// so the last line of a report this long may be cut short.
pub const MAX_BYTES: u64 = 64 * 1024;

/// What runit says a service is doing: the word its line starts with.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum StateWord {
    /// `run`: the service is running.
    Run,
    /// `down`: the service is not running.
    Down,
    /// `finish`: the service stopped and its `finish` script is running.
    Finish,
}

impl StateWord {
    /// The state `word` names, or `None` for any other word, as `fail` or
    /// `warning`, with which `sv` says why it cannot report on a service.
    pub fn from_word(word: &str) -> Option<Self> {
        match word {
            "run" => Some(Self::Run),
            "down" => Some(Self::Down),
            "finish" => Some(Self::Finish),
            _ => None,
        }
    }
}

/// Splits one line of the report at its first `": "` into the word it starts
/// with and what follows: `run` and `/var/service/sshd: (pid 812) 3600s`.
/// `None` for a line with no `": "`. The word is returned as written, so a
/// reader can pass it to [`StateWord::from_word`] and still quote one that
/// names no state.
pub fn split_state_word(line: &str) -> Option<(&str, &str)> {
    line.split_once(": ")
}

#[cfg(test)]
mod tests {
    use super::*;

    const PUBLISHER: &str = include_str!("../../../base/desktop/monitor-status-run");

    #[test]
    fn base_publishes_the_report_where_and_as_long_as_its_readers_expect() {
        assert!(PUBLISHER.contains(&format!("{PATH}.tmp {PATH}\n")), "{PUBLISHER}");
        assert!(PUBLISHER.contains(&format!("head -c {MAX_BYTES} ")), "{PUBLISHER}");
    }

    const LINES: [&str; 46] = [
        "run: /var/service/sshd: (pid 812) 3600s",
        "down: /var/service/cups: 5s",
        "down: /var/service/cups: 5s, normally up",
        "down: /var/service/cups: 5s, normally up, want up",
        "run: /var/service/old: (pid 77) 3s, want down",
        "run: /var/service/extra: (pid 1211) 50s, normally down",
        "run: /var/service/iwd: (pid 900) 30s, paused",
        "run: /var/service/iwd: (pid 900) 30s, paused, want down, got TERM",
        "finish: /var/service/dhcpcd: (pid 77) 1s",
        "finish: /var/service/dhcpcd: (pid 78) 0s, want down",
        "run: /var/service/worker: metrics: (pid 7) 4s",
        "down: /var/service/a: b: 2s, want up",
        "down: /var/service/a: b;c: 2s, want up",
        "run: /var/service/sshd: (pid 812) 3600s; run: log: (pid 811) 3600s",
        "down: /var/service/cups: 5s, normally up; run: log: (pid 811) 3600s, want down",
        "run: /var/service/x: (pid 5) 3s;, want down",
        "",
        "   ",
        "fail: /var/service/gone: unable to change to service directory: file does not exist",
        "warning: /var/service/odd: unable to open supervise/ok: file does not exist",
        "timeout 3 got cut here",
        "error: stray: words from sv's stderr",
        "run: /var/service/x: (pid abc) 5s",
        "run: /var/service/x: (pid 4294967296) 5s",
        "run: /var/service/x: (pid 81",
        "run: /var/service/x: (pid 812)",
        "run: /var/service/x: (pid 812)3s",
        "run: /var/service/x: (pid 5)) 3s",
        "down: /var/service/x: abcs, want up",
        "run: /var/service/x: (pid 5) 3",
        "run: /var/service/x: (pid 5) 3s extra",
        "down: /var/service/x: 5s, want upstairs",
        "run: /var/service/x: (pid 5) 3s, want down, want up",
        "run: /var/service/worker+metrics: (pid 6) 3s",
        "run: /var/service/a b: (pid 6) 3s",
        "run: /var/service/.hidden: (pid 6) 3s",
        "run: sshd-bare: (pid 3) 1s",
        "run: /etc/sv/dbus: (pid 4) 1s",
        "run: /var/service/a/b: (pid 1) 1s",
        "run: /var/service/../etc: (pid 1) 1s",
        "run: /var/service/x",
        "run: /var/service/x:",
        "run: ",
        " run: /var/service/x: (pid 1) 1s",
        "down: /var/service/x: 5s ",
        "run:/var/service/x: (pid 1) 1s",
    ];

    const READERS: [(&str, &str); 2] = [
        ("Lever", include_str!("../../../lever/src/service_report.rs")),
        ("crowbar-actions", include_str!("../../crowbar-actions/src/services.rs")),
    ];

    #[test]
    fn each_reader_s_tests_say_what_it_yields_for_every_line_of_the_table() {
        for (reader, source) in READERS {
            for line in LINES {
                assert!(
                    source.contains(&format!("{line:?},")),
                    "{reader} pins nothing for {line:?}"
                );
            }
        }
    }

    #[test]
    fn a_line_gives_its_state_word_and_the_rest_as_written() {
        assert_eq!(
            split_state_word("run: /var/service/sshd: (pid 812) 3600s; run: log: (pid 811) 3600s"),
            Some(("run", "/var/service/sshd: (pid 812) 3600s; run: log: (pid 811) 3600s"))
        );
        assert_eq!(
            split_state_word("down: /var/service/cups: 5s, normally up, want up"),
            Some(("down", "/var/service/cups: 5s, normally up, want up"))
        );
        assert_eq!(
            split_state_word("fail: /var/service/gone: runsv not running"),
            Some(("fail", "/var/service/gone: runsv not running"))
        );
        assert_eq!(
            split_state_word(" run: /var/service/x: 1s"),
            Some((" run", "/var/service/x: 1s"))
        );
        assert_eq!(split_state_word("run: "), Some(("run", "")));
        assert_eq!(split_state_word("run:/var/service/x"), None);
        assert_eq!(split_state_word("timeout 3 got cut here"), None);
        assert_eq!(split_state_word(""), None);
    }

    #[test]
    fn only_run_down_and_finish_name_a_state() {
        assert_eq!(StateWord::from_word("run"), Some(StateWord::Run));
        assert_eq!(StateWord::from_word("down"), Some(StateWord::Down));
        assert_eq!(StateWord::from_word("finish"), Some(StateWord::Finish));
        for other in ["fail", "warning", "ok", "Run", "run ", " run", ""] {
            assert_eq!(StateWord::from_word(other), None, "{other:?}");
        }
    }
}
