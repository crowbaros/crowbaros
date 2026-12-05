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

use crate::inotify::Inotify;
use std::collections::BTreeMap;
use std::io::Read;
use std::path::{Path, PathBuf};

/// The most of the report Lever reads. `crowbar-monitor-status` writes at most 64 KiB.
const MAX_REPORT: u64 = 128 * 1024;
/// The longest service name Lever takes from the report.
pub const MAX_NAME: usize = 64;

/// How one service stands in one report.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ServiceState {
    pub running: bool,
    pub pid: Option<u32>,
    /// runit wants it up: it was not taken down on purpose.
    pub want_up: bool,
}

/// What happened to a service between two reports.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Change {
    Started,
    Failed,
}

impl Change {
    pub fn event_name(self) -> &'static str {
        match self {
            Self::Started => "service_started",
            Self::Failed => "service_failed",
        }
    }
}

/// Whether `name` is a service name Lever passes on: a runit service
/// directory's name, of letters, digits, and `._@+-`.
pub fn valid_name(name: &str) -> bool {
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
    let (state, rest) = line.split_once(": ")?;
    let running = match state {
        "run" => true,
        "down" | "finish" => false,
        // `warning:`, `fail:`, `timeout:`: nothing Lever can tell from.
        _ => return None,
    };
    let (path, rest) = rest.split_once(": ")?;
    if path.split('/').any(|part| part == "..") {
        return None;
    }
    let name = path.rsplit('/').next()?;
    if !valid_name(name) {
        return None;
    }
    // What follows `;` is the service's log.
    let main = rest.split(';').next().unwrap_or("");
    let pid = main
        .strip_prefix("(pid ")
        .and_then(|r| r.split_once(')'))
        .and_then(|(n, _)| n.parse::<u32>().ok());
    // `sv` says `want down` of a service with a process, as one running or
    // running its `finish`, and `want up` of one without.
    let want_up = if pid.is_some() {
        !main.contains(", want down")
    } else {
        main.contains(", want up")
    };
    Some((name.to_string(), ServiceState { running, pid, want_up }))
}

/// Reads a whole report. A service named twice keeps its first line.
pub fn parse(text: &str) -> BTreeMap<String, ServiceState> {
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
pub fn merge(
    mut before: BTreeMap<String, ServiceState>,
    now: BTreeMap<String, ServiceState>,
) -> BTreeMap<String, ServiceState> {
    before.extend(now);
    before
}

/// What changed from `before` to `now`, in the order of the services' names.
pub fn changes(before: &BTreeMap<String, ServiceState>, now: &BTreeMap<String, ServiceState>) -> Vec<(String, Change)> {
    let mut out = Vec::new();
    for (name, new) in now {
        let Some(old) = before.get(name) else {
            // A service that came into the report running has started.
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
pub fn read(path: &Path) -> std::io::Result<String> {
    let mut text = String::new();
    std::fs::File::open(path)?.take(MAX_REPORT).read_to_string(&mut text)?;
    Ok(text)
}

/// Watches the report's directory, as `crowbar-monitor-status` puts each
/// report in place with a rename.
pub struct ReportWatcher {
    inotify: Inotify,
    path: PathBuf,
}

impl ReportWatcher {
    pub fn open(path: &Path) -> std::io::Result<Self> {
        let dir = path
            .parent()
            .filter(|d| !d.as_os_str().is_empty())
            .ok_or_else(|| std::io::Error::from(std::io::ErrorKind::InvalidInput))?;
        let inotify = Inotify::new()?;
        inotify.add_watch(
            dir,
            // `crowbar-monitor-status` puts each report in place with a rename.
            libc::IN_MOVED_TO | libc::IN_ONLYDIR,
        )?;
        Ok(Self {
            inotify,
            path: path.to_path_buf(),
        })
    }

    pub fn raw_fd(&self) -> std::os::fd::RawFd {
        self.inotify.raw_fd()
    }

    /// Whether a new report is in place since the last look.
    pub fn changed(&self) -> bool {
        let name = self.path.file_name();
        let batch = self.inotify.read(64 * 1024);
        batch.overflowed || batch.more || batch.events.iter().any(|e| e.name.as_deref() == name)
    }

    pub fn path(&self) -> &Path {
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
        // Running its `finish`, with a process: `sv` would say `want down`
        // were it taken down on purpose.
        assert!(!services["agetty-tty1"].running && services["agetty-tty1"].want_up);
        assert!(!services.contains_key("broken"));
        assert!(!services.contains_key("gone"));
        assert!(!services.contains_key("etc") && !services.contains_key(".."));
        assert_eq!(services.len(), 6);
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
            // Started.
            ("a".to_string(), state(true, Some(5), true)),
            // Ended and runit wants it up: failed.
            ("b".to_string(), state(false, None, true)),
            // Runs as a new process: it ended, and runit started it again.
            ("c".to_string(), state(true, Some(21), true)),
            // Taken down on purpose.
            ("d".to_string(), state(false, None, false)),
            // Unchanged.
            ("e".to_string(), state(true, Some(40), true)),
            // New in the report, running.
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
        // Taken down on purpose, its finish running.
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
