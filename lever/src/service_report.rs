//! Base's service report, read for the waits on a service (ADR 0052).
//!
//! `crowbar-monitor-status` runs `sv status` as root every five seconds and
//! puts what it prints, at most 64 KiB, in a file the person may read
//! (`/run/crowbar-monitor/services`). runit's own supervision files are
//! root's alone, so this report is what Lever, as the person, can see.
//!
//! Lever compares one report with the one before:
//! - a service **started** when it runs now and did not, or runs as a new
//!   process;
//! - a service **failed** when it ran and now does not while runit wants it
//!   up, or when it runs as a new process: runit starts a service that
//!   ended again at once, so a report five seconds later shows only the new
//!   process. A restart the person asked for looks the same.
//!
//! A service taken down on purpose (`sv down`) neither starts nor fails.

use crowbar_fs::inotify::Inotify;
use crowbar_protocol::service_report::{self as base_report, StateWord};
use std::collections::BTreeMap;
use std::io::Read;
use std::path::{Path, PathBuf};

/// The most of the report Lever reads. `crowbar-monitor-status` writes at most 64 KiB.
const MAX_REPORT: u64 = 128 * 1024;
/// The longest service name Lever takes from the report.
pub(crate) const MAX_NAME: usize = 64;

/// How one service stands in one report.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ServiceState {
    pub running: bool,
    pub pid: Option<u32>,
    /// runit wants it up: it was not taken down on purpose.
    pub want_up: bool,
}

/// What happened to a service between two reports.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Change {
    Started,
    Failed,
}

impl Change {
    pub(crate) fn event_name(self) -> &'static str {
        match self {
            Self::Started => "service_started",
            Self::Failed => "service_failed",
        }
    }
}

/// Whether `name` is a service name Lever passes on: a runit service
/// directory's name, of letters, digits, and `._@+-`.
pub(crate) fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= MAX_NAME
        && !name.starts_with('.')
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'@' | b'+' | b'-'))
}

/// Reads one line `sv status` prints, as
/// `run: /var/service/sshd: (pid 812) 4021s; run: log: (pid 811) 4021s`.
fn parse_line(line: &str) -> Option<(String, ServiceState)> {
    let line = base_report::parse_line(line)?;
    let running = match line.state? {
        StateWord::Run => true,
        StateWord::Down | StateWord::Finish => false,
    };
    let status = line.status?;
    if line.path.split('/').any(|part| part == "..") {
        return None;
    }
    let name = line.path.rsplit('/').next()?;
    if !valid_name(name) {
        return None;
    }
    // Strip trailing `; run: log: ...` status segment.
    let main = status.text.split(';').next().unwrap_or("");
    let pid = status.own.and_then(|own| own.pid).or_else(|| {
        main.strip_prefix("(pid ")
            .and_then(|r| r.split_once(')'))
            .and_then(|(n, _)| n.parse::<u32>().ok())
    });
    // In runit `sv status`, a live PID implies want-up unless ", want down" appears; without a PID it implies want-down unless ", want up" appears.
    let want_up = if pid.is_some() {
        !main.contains(", want down")
    } else {
        main.contains(", want up")
    };
    Some((name.to_string(), ServiceState { running, pid, want_up }))
}

/// Reads a whole report. A service named twice keeps its first line.
pub(crate) fn parse(text: &str) -> BTreeMap<String, ServiceState> {
    let mut services = BTreeMap::new();
    for line in text.lines() {
        if let Some((name, state)) = parse_line(line.trim()) {
            services.entry(name).or_insert(state);
        }
    }
    services
}

/// What Lever keeps to compare the next report with: `now`, and what
/// `before` said of a service `now` leaves out. `crowbar-monitor-status`
/// cuts `sv status` off after 3 s, so a report may be short; a service it
/// leaves out has not started again when the next one names it.
pub(crate) fn merge(
    mut before: BTreeMap<String, ServiceState>,
    now: BTreeMap<String, ServiceState>,
) -> BTreeMap<String, ServiceState> {
    before.extend(now);
    before
}

/// What changed from `before` to `now`, in the order of the services' names.
pub(crate) fn changes(
    before: &BTreeMap<String, ServiceState>,
    now: &BTreeMap<String, ServiceState>,
) -> Vec<(String, Change)> {
    let mut out = Vec::new();
    for (name, new) in now {
        let Some(old) = before.get(name) else {
            if new.running {
                out.push((name.clone(), Change::Started));
            }
            continue;
        };
        match (old.running, new.running) {
            (true, true) => {
                if old.pid.is_some() && new.pid.is_some() && old.pid != new.pid {
                    out.push((name.clone(), Change::Failed));
                    out.push((name.clone(), Change::Started));
                }
            }
            (true, false) => {
                if new.want_up {
                    out.push((name.clone(), Change::Failed));
                }
            }
            (false, true) => out.push((name.clone(), Change::Started)),
            (false, false) => {}
        }
    }
    out
}

/// Reads the report at `path`, at most [`MAX_REPORT`] of it.
pub(crate) fn read(path: &Path) -> std::io::Result<String> {
    let mut text = String::new();
    std::fs::File::open(path)?.take(MAX_REPORT).read_to_string(&mut text)?;
    Ok(text)
}

/// Watches the report's directory, as `crowbar-monitor-status` puts each
/// report in place with a rename.
pub(crate) struct ReportWatcher {
    inotify: Inotify,
    path: PathBuf,
}

impl ReportWatcher {
    pub(crate) fn open(path: &Path) -> std::io::Result<Self> {
        let dir = path
            .parent()
            .filter(|d| !d.as_os_str().is_empty())
            .ok_or_else(|| std::io::Error::from(std::io::ErrorKind::InvalidInput))?;
        let inotify = Inotify::new()?;
        inotify.add_watch(
            dir,
            // Watch IN_MOVED_TO because crowbar-monitor-status replaces reports atomically by rename.
            libc::IN_MOVED_TO | libc::IN_ONLYDIR,
        )?;
        Ok(Self {
            inotify,
            path: path.to_path_buf(),
        })
    }

    pub(crate) fn raw_fd(&self) -> std::os::fd::RawFd {
        self.inotify.raw_fd()
    }

    /// Whether a new report is in place since the last look.
    pub(crate) fn changed(&self) -> bool {
        let name = self.path.file_name();
        let batch = self.inotify.read(64 * 1024);
        batch.overflowed || batch.more || batch.events.iter().any(|e| e.name.as_deref() == name)
    }

    pub(crate) fn path(&self) -> &Path {
        &self.path
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const REPORT: &str = "\
run: /var/service/sshd: (pid 812) 4021s; run: log: (pid 811) 4021s
run: /var/service/crowbar-lever: (pid 900) 30s
down: /var/service/bluetoothd: 12s, normally up, want up
down: /var/service/cups: 400s, normally up
run: /var/service/old: (pid 77) 3s, want down
finish: /var/service/agetty-tty1: (pid 55) 0s
warning: /var/service/broken: unable to open supervise/ok: file does not exist
fail: /var/service/gone: runsv not running
run: /var/service/../../etc: (pid 1) 1s
";

    #[test]
    fn a_report_is_read_line_by_line_and_what_it_cannot_tell_is_left_out() {
        let services = parse(REPORT);
        assert_eq!(
            services.get("sshd"),
            Some(&ServiceState {
                running: true,
                pid: Some(812),
                want_up: true
            })
        );
        assert_eq!(services["crowbar-lever"].pid, Some(900));
        assert!(!services["bluetoothd"].running && services["bluetoothd"].want_up);
        assert!(!services["cups"].running && !services["cups"].want_up);
        assert!(services["old"].running && !services["old"].want_up);
        assert!(!services["agetty-tty1"].running && services["agetty-tty1"].want_up);
        assert!(!services.contains_key("broken"));
        assert!(!services.contains_key("gone"));
        assert!(!services.contains_key("etc") && !services.contains_key(".."));
        assert_eq!(services.len(), 6);
    }

    type Yield = Option<(&'static str, bool, Option<u32>, bool)>;

    const LINES: [(&str, Yield); base_report::TABLE_LINES.len()] = [
        (
            "run: /var/service/sshd: (pid 812) 3600s",
            Some(("sshd", true, Some(812), true)),
        ),
        ("down: /var/service/cups: 5s", Some(("cups", false, None, false))),
        (
            "down: /var/service/cups: 5s, normally up",
            Some(("cups", false, None, false)),
        ),
        (
            "down: /var/service/cups: 5s, normally up, want up",
            Some(("cups", false, None, true)),
        ),
        (
            "run: /var/service/old: (pid 77) 3s, want down",
            Some(("old", true, Some(77), false)),
        ),
        (
            "run: /var/service/extra: (pid 1211) 50s, normally down",
            Some(("extra", true, Some(1211), true)),
        ),
        (
            "run: /var/service/iwd: (pid 900) 30s, paused",
            Some(("iwd", true, Some(900), true)),
        ),
        (
            "run: /var/service/iwd: (pid 900) 30s, paused, want down, got TERM",
            Some(("iwd", true, Some(900), false)),
        ),
        (
            "finish: /var/service/dhcpcd: (pid 77) 1s",
            Some(("dhcpcd", false, Some(77), true)),
        ),
        (
            "finish: /var/service/dhcpcd: (pid 78) 0s, want down",
            Some(("dhcpcd", false, Some(78), false)),
        ),
        (
            "run: /var/service/worker: metrics: (pid 7) 4s",
            Some(("worker", true, None, false)),
        ),
        ("down: /var/service/a: b: 2s, want up", Some(("a", false, None, true))),
        (
            "down: /var/service/a: b;c: 2s, want up",
            Some(("a", false, None, false)),
        ),
        (
            "run: /var/service/sshd: (pid 812) 3600s; run: log: (pid 811) 3600s",
            Some(("sshd", true, Some(812), true)),
        ),
        (
            "down: /var/service/cups: 5s, normally up; run: log: (pid 811) 3600s, want down",
            Some(("cups", false, None, false)),
        ),
        (
            "run: /var/service/x: (pid 5) 3s;, want down",
            Some(("x", true, Some(5), true)),
        ),
        ("", None),
        ("   ", None),
        (
            "fail: /var/service/gone: unable to change to service directory: file does not exist",
            None,
        ),
        (
            "warning: /var/service/odd: unable to open supervise/ok: file does not exist",
            None,
        ),
        ("timeout 3 got cut here", None),
        ("error: stray: words from sv's stderr", None),
        ("run: /var/service/x: (pid abc) 5s", Some(("x", true, None, false))),
        (
            "run: /var/service/x: (pid 4294967296) 5s",
            Some(("x", true, None, false)),
        ),
        ("run: /var/service/x: (pid 81", Some(("x", true, None, false))),
        ("run: /var/service/x: (pid 812)", Some(("x", true, Some(812), true))),
        ("run: /var/service/x: (pid 812)3s", Some(("x", true, Some(812), true))),
        ("run: /var/service/x: (pid 5)) 3s", Some(("x", true, Some(5), true))),
        ("down: /var/service/x: abcs, want up", Some(("x", false, None, true))),
        ("run: /var/service/x: (pid 5) 3", Some(("x", true, Some(5), true))),
        (
            "run: /var/service/x: (pid 5) 3s extra",
            Some(("x", true, Some(5), true)),
        ),
        (
            "down: /var/service/x: 5s, want upstairs",
            Some(("x", false, None, true)),
        ),
        (
            "run: /var/service/x: (pid 5) 3s, want down, want up",
            Some(("x", true, Some(5), false)),
        ),
        (
            "run: /var/service/worker+metrics: (pid 6) 3s",
            Some(("worker+metrics", true, Some(6), true)),
        ),
        ("run: /var/service/a b: (pid 6) 3s", None),
        ("run: /var/service/.hidden: (pid 6) 3s", None),
        ("run: sshd-bare: (pid 3) 1s", Some(("sshd-bare", true, Some(3), true))),
        ("run: /etc/sv/dbus: (pid 4) 1s", Some(("dbus", true, Some(4), true))),
        ("run: /var/service/a/b: (pid 1) 1s", Some(("b", true, Some(1), true))),
        ("run: /var/service/../etc: (pid 1) 1s", None),
        ("run: /var/service/x", None),
        ("run: /var/service/x:", None),
        ("run: ", None),
        (" run: /var/service/x: (pid 1) 1s", Some(("x", true, Some(1), true))),
        ("down: /var/service/x: 5s ", Some(("x", false, None, false))),
        ("run:/var/service/x: (pid 1) 1s", None),
    ];

    fn yielded(report: &str) -> Vec<(String, bool, Option<u32>, bool)> {
        parse(report)
            .into_iter()
            .map(|(name, state)| (name, state.running, state.pid, state.want_up))
            .collect()
    }

    #[test]
    fn each_line_of_the_table_yields_what_it_did() {
        for line in base_report::TABLE_LINES {
            let (_, expected) = LINES
                .into_iter()
                .find(|(recorded, _)| *recorded == line)
                .unwrap_or_else(|| panic!("nothing is recorded for {line:?}"));
            let expected: Vec<_> = expected
                .into_iter()
                .map(|(name, running, pid, want_up)| (name.to_string(), running, pid, want_up))
                .collect();
            assert_eq!(yielded(&format!("{line}\n")), expected, "{line:?}");
            assert_eq!(yielded(line), expected, "{line:?} with no newline");
        }
    }

    #[test]
    fn a_name_is_taken_up_to_its_longest_and_no_longer() {
        for (len, taken) in [(MAX_NAME, true), (MAX_NAME + 1, false), (255, false), (256, false)] {
            let name = "n".repeat(len);
            let services = parse(&format!("run: /var/service/{name}: (pid 9) 1s\n"));
            assert_eq!(services.contains_key(&name), taken, "{len}");
            assert_eq!(services.len(), usize::from(taken), "{len}");
        }
    }

    #[test]
    fn a_report_is_read_past_what_base_publishes_and_cut_at_lever_s_own_limit() {
        let path = std::env::temp_dir().join(format!("crowbar-lever-service-report-{}", std::process::id()));
        let line = |i: usize| format!("run: /var/service/s{i:05}: (pid {}) 1s\n", 10_000 + i);
        let mut text = String::new();
        let mut starts = Vec::new();
        while text.len() <= MAX_REPORT as usize + 1024 {
            starts.push(text.len());
            text.push_str(&line(starts.len() - 1));
        }
        std::fs::write(&path, &text).unwrap();
        let got = read(&path);
        let _ = std::fs::remove_file(&path);
        let got = got.unwrap();
        assert_eq!(got, text[..MAX_REPORT as usize]);

        let services = parse(&got);
        let past_what_base_publishes = starts.iter().position(|&at| at > 64 * 1024).unwrap();
        assert!(services.contains_key(&format!("s{past_what_base_publishes:05}")));
        let whole = starts
            .iter()
            .filter(|&&at| at + line(0).len() <= MAX_REPORT as usize)
            .count();
        assert_eq!(
            services[&format!("s{:05}", whole - 1)].pid,
            Some(10_000 + whole as u32 - 1)
        );
        assert!(
            got.ends_with(&format!("s{whole:05}: (pid {}", 10_000 + whole)),
            "{}",
            &got[got.len() - 41..]
        );
        assert_eq!(
            services[&format!("s{whole:05}")],
            ServiceState {
                running: true,
                pid: None,
                want_up: false
            }
        );
        assert!(!services.contains_key(&format!("s{:05}", whole + 1)));
        assert_eq!(services.len(), whole + 1);
    }

    #[test]
    fn names_that_are_not_a_services_are_refused() {
        assert!(valid_name("crowbar-lever"));
        assert!(valid_name("getty@tty1"));
        assert!(!valid_name(""));
        assert!(!valid_name(".."));
        assert!(!valid_name("a b"));
        assert!(!valid_name("x\u{1b}[31m"));
        assert!(!valid_name(&"a".repeat(MAX_NAME + 1)));
    }

    fn state(running: bool, pid: Option<u32>, want_up: bool) -> ServiceState {
        ServiceState { running, pid, want_up }
    }

    #[test]
    fn a_service_starts_fails_or_is_taken_down_on_purpose() {
        let before: BTreeMap<String, ServiceState> = [
            ("a".to_string(), state(false, None, true)),
            ("b".to_string(), state(true, Some(10), true)),
            ("c".to_string(), state(true, Some(20), true)),
            ("d".to_string(), state(true, Some(30), true)),
            ("e".to_string(), state(true, Some(40), true)),
        ]
        .into();
        let now: BTreeMap<String, ServiceState> = [
            ("a".to_string(), state(true, Some(5), true)),
            ("b".to_string(), state(false, None, true)),
            ("c".to_string(), state(true, Some(21), true)),
            ("d".to_string(), state(false, None, false)),
            ("e".to_string(), state(true, Some(40), true)),
            ("f".to_string(), state(true, Some(60), true)),
        ]
        .into();
        assert_eq!(
            changes(&before, &now),
            vec![
                ("a".to_string(), Change::Started),
                ("b".to_string(), Change::Failed),
                ("c".to_string(), Change::Failed),
                ("c".to_string(), Change::Started),
                ("f".to_string(), Change::Started),
            ]
        );
        assert!(changes(&now, &now).is_empty());
    }

    #[test]
    fn a_service_that_ended_and_runs_its_finish_failed() {
        let before = parse("run: /var/service/x: (pid 10) 50s\n");
        let finishing = parse("finish: /var/service/x: (pid 11) 2s\n");
        assert_eq!(changes(&before, &finishing), vec![("x".to_string(), Change::Failed)]);
        assert_eq!(
            changes(&finishing, &parse("run: /var/service/x: (pid 12) 1s\n")),
            vec![("x".to_string(), Change::Started)]
        );
        let stopping = parse("finish: /var/service/x: (pid 11) 0s, want down\n");
        assert!(changes(&before, &stopping).is_empty());
    }

    #[test]
    fn a_short_report_makes_no_service_start_again() {
        let full = parse("run: /var/service/a: (pid 10) 50s\nrun: /var/service/b: (pid 20) 50s\n");
        let short = parse("run: /var/service/a: (pid 10) 55s\n");
        assert!(changes(&full, &short).is_empty());
        let kept = merge(full, short);
        let again = parse("run: /var/service/a: (pid 10) 60s\nrun: /var/service/b: (pid 20) 60s\n");
        assert!(changes(&kept, &again).is_empty());
    }
}
