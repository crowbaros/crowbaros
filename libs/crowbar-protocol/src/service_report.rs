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
//! A line starts with a word for what the service is doing, then `": "`,
//! then the service's path, then `": "` and what `sv` says of it: its
//! process, how long it has stood so, and its flags, and after `"; "` the
//! same of its log service. [`parse_line`] reads one line into a [`Line`],
//! and both readers start from it: `crowbar-actions`, which lists services,
//! and Lever, which waits on one.
//!
//! What a reader makes of a [`Line`] is its own: which names it takes, which
//! lines it passes over, and what it keeps. Three readings differ between
//! the two and stay with the reader that has them. `crowbar-actions` takes a
//! name with `": "` in it, and so moves the end of the path to where the
//! status begins and reads the rest again with [`Status::parse`]. Lever
//! takes a pid that `)` closes with no space after it, which [`Own`] does
//! not. And Lever looks for `want up` and `want down` anywhere before the
//! first `;`, where [`Own::want`] is the flag alone.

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

/// Which way runit has been told to take a service that is not there yet.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Want {
    /// `want up`.
    Up,
    /// `want down`.
    Down,
}

impl Want {
    /// The word `sv` writes after `want`.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Up => "up",
            Self::Down => "down",
        }
    }
}

/// One line of the report, in its parts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Line<'a> {
    /// The word the line starts with, as written.
    pub word: &'a str,
    /// The state that word names, or `None` for any other word.
    pub state: Option<StateWord>,
    /// Where the service is, as written: `/var/service/sshd`. It ends at the
    /// first `": "` after the word, or with the line when there is none.
    pub path: &'a str,
    /// What follows the path's `": "`, or `None` for a line that ends with
    /// its path.
    pub status: Option<Status<'a>>,
}

/// What a line says after a service's path.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Status<'a> {
    /// All of it, as written: the service's own part and, after `"; "`, its
    /// log service's. After a word that names no state it is why `sv` could
    /// not report.
    pub text: &'a str,
    /// The service's own part, read. `None` when it opens with `(pid ` and
    /// no `") "` follows, as in a line cut short.
    pub own: Option<Own>,
}

/// What a line says of the service itself, as in
/// `(pid 812) 3600s, normally down, want down`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Own {
    /// Its process: the number between `(pid ` and `") "`, or `None` when
    /// the part names no process or that is no number.
    pub pid: Option<u32>,
    /// How long it has stood so: the number before `s`, which ends at the
    /// first `", "` or with the part.
    pub seconds: Option<u64>,
    /// `normally up` or `normally down`, which `sv` writes only when the
    /// service is not as runit starts it at boot.
    pub normally_up: Option<bool>,
    /// `paused`.
    pub paused: bool,
    /// `want up` or `want down`.
    pub want: Option<Want>,
}

/// Reads one line of the report, with no newline. `None` for a line with no
/// `": "`. The path ends at the first `": "` after the word, and what
/// follows is read with [`Status::parse`].
pub fn parse_line(line: &str) -> Option<Line<'_>> {
    let (word, rest) = split_state_word(line)?;
    let (path, status) = match rest.split_once(": ") {
        Some((path, text)) => (path, Some(Status::parse(text))),
        None => (rest, None),
    };
    Some(Line {
        word,
        state: StateWord::from_word(word),
        path,
        status,
    })
}

impl<'a> Status<'a> {
    /// Reads what a line says after a service's path. The service's own part
    /// ends at the first `"; "`, and every flag after its time is one of
    /// those [`Own`] names or is passed over; of two that disagree the last
    /// stands.
    pub fn parse(text: &'a str) -> Self {
        Self {
            text,
            own: Own::parse(text.split("; ").next().unwrap_or("")),
        }
    }
}

impl Own {
    fn parse(own: &str) -> Option<Self> {
        let (pid, after_pid) = match own.strip_prefix("(pid ") {
            Some(tail) => {
                let (pid, tail) = tail.split_once(") ")?;
                (pid.parse::<u32>().ok(), tail)
            }
            None => (None, own),
        };
        let mut parts = after_pid.split(", ");
        let seconds = parts
            .next()
            .and_then(|s| s.strip_suffix('s'))
            .and_then(|s| s.parse::<u64>().ok());
        let mut read = Self {
            pid,
            seconds,
            normally_up: None,
            paused: false,
            want: None,
        };
        for flag in parts {
            match flag.trim() {
                "normally up" => read.normally_up = Some(true),
                "normally down" => read.normally_up = Some(false),
                "paused" => read.paused = true,
                "want up" => read.want = Some(Want::Up),
                "want down" => read.want = Some(Want::Down),
                _ => {}
            }
        }
        Some(read)
    }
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
