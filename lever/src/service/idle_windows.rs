//! When the windows an idle thread left in its Agent's workspace are asked
//! to close, and which of them closed. A thread's time runs while it has a
//! window there that the person is not looking at and nothing of the thread
//! works or waits. Fulcrum asks the windows ([`super::fulcrum_link`]). This
//! only keeps the time and the account of it.

use super::{HarnessKey, Service};
use crate::fulcrum::DesktopWindow;
use crate::log::Log;
use std::collections::{BTreeMap, BTreeSet};
use std::time::{Duration, Instant};

/// How long a thread sits idle before its unseen windows are asked to close.
const IDLE_WINDOWS_TIMEOUT: Duration = Duration::from_secs(30 * 60);

struct Quiet {
    since: Instant,
    asked: bool,
}

/// What became of the windows a thread was asked to close.
#[derive(Default)]
struct Report {
    /// Asked, and still open where the person does not see them.
    asked: Vec<DesktopWindow>,
    closed: Vec<DesktopWindow>,
    /// The turn that can read `closed`, which is settled from its start.
    read_by: Option<u64>,
}

/// The windows Fulcrum has now.
#[derive(Clone, Copy)]
pub(super) struct Windows<'a> {
    /// Which connection they came over. Another connection's windows are
    /// others, whatever their IDs.
    pub(super) connection: u64,
    pub(super) unseen: &'a [DesktopWindow],
    pub(super) open: &'a BTreeSet<String>,
    /// Those the person came to see, or no longer sees, since the last time,
    /// each with its thread.
    pub(super) looked_at: &'a BTreeMap<String, String>,
}

pub(super) struct IdleWindows {
    timeout: Duration,
    connection: u64,
    quiet: BTreeMap<String, Quiet>,
    reports: BTreeMap<String, Report>,
}

impl Default for IdleWindows {
    fn default() -> Self {
        Self {
            timeout: IDLE_WINDOWS_TIMEOUT,
            connection: 0,
            quiet: BTreeMap::new(),
            reports: BTreeMap::new(),
        }
    }
}

impl IdleWindows {
    #[cfg(any(test, feature = "test-support"))]
    pub(super) fn set_timeout(&mut self, timeout: Duration) {
        self.timeout = timeout;
    }

    /// Takes the windows there are, or none without Fulcrum, the threads that
    /// keep their windows for now, and the turn each working thread is in. A
    /// thread that keeps its windows, has no unseen one, or had one the person
    /// looked at or moved, starts its time again.
    pub(super) fn note(
        &mut self,
        windows: Option<Windows>,
        busy: &BTreeSet<String>,
        in_turn: &BTreeMap<String, u64>,
        now: Instant,
    ) {
        if windows.is_none_or(|windows| windows.connection != self.connection) {
            self.quiet.clear();
            for report in self.reports.values_mut() {
                report.asked.clear();
            }
        }
        let unseen = windows.map_or(&[][..], |windows| windows.unseen);
        self.connection = windows.map_or(self.connection, |windows| windows.connection);
        for (window, thread) in windows.iter().flat_map(|windows| windows.looked_at) {
            self.quiet.remove(thread);
            if let Some(report) = self.reports.get_mut(thread) {
                report.asked.retain(|asked| asked.id != *window);
            }
        }
        let idle: BTreeSet<&String> = unseen
            .iter()
            .filter_map(|window| window.thread.as_ref())
            .filter(|thread| !busy.contains(*thread))
            .collect();
        self.quiet.retain(|thread, _| idle.contains(thread));
        for thread in idle {
            self.quiet.entry(thread.clone()).or_insert(Quiet {
                since: now,
                asked: false,
            });
        }
        self.reports.retain(|thread, report| {
            let turn = in_turn.get(thread).copied();
            if report.read_by.is_some() {
                return report.read_by == turn;
            }
            report.settle(windows);
            if turn.is_some() {
                report.asked.clear();
                report.read_by = turn;
            }
            !(report.asked.is_empty() && report.closed.is_empty())
        });
    }

    /// The threads whose windows are due to be asked.
    pub(super) fn due(&self, now: Instant) -> Vec<String> {
        self.quiet
            .iter()
            .filter(|(_, quiet)| !quiet.asked && self.left(quiet, now).is_zero())
            .map(|(thread, _)| thread.clone())
            .collect()
    }

    /// How long until the next thread is due.
    pub(super) fn next_wait(&self, now: Instant) -> Option<Duration> {
        self.quiet
            .values()
            .filter(|quiet| !quiet.asked)
            .map(|quiet| self.left(quiet, now))
            .min()
    }

    fn left(&self, quiet: &Quiet, now: Instant) -> Duration {
        self.timeout.saturating_sub(now.saturating_duration_since(quiet.since))
    }

    /// The thread's windows were asked. They are not asked again until it has
    /// worked, or the person has looked at them.
    pub(super) fn asked(&mut self, thread: &str, windows: Vec<DesktopWindow>) {
        if let Some(quiet) = self.quiet.get_mut(thread) {
            quiet.asked = true;
        }
        self.reports.entry(thread.to_owned()).or_default().asked = windows;
    }

    /// The thread's windows that closed after they were asked, before its
    /// next turn.
    pub(super) fn closed(&self, thread: &str) -> &[DesktopWindow] {
        self.reports.get(thread).map_or(&[], |report| &report.closed)
    }

    pub(super) fn forget(&mut self, thread: &str) {
        self.quiet.remove(thread);
        self.reports.remove(thread);
    }
}

impl Report {
    /// Moves what closed since it was asked to `closed`.
    fn settle(&mut self, windows: Option<Windows>) {
        let Some(windows) = windows else { return };
        for window in std::mem::take(&mut self.asked) {
            if windows.unseen.iter().any(|unseen| unseen.id == window.id) {
                self.asked.push(window);
            } else if !windows.open.contains(&window.id) {
                self.closed.push(window);
            }
        }
    }
}

impl Service {
    /// Asks the windows that long-idle threads left in their Agents'
    /// workspaces to close.
    pub(super) fn close_idle_windows(&mut self, log: &mut Log) {
        let busy = self
            .threads_with_unseen_windows()
            .into_iter()
            .filter(|thread| self.keeps_its_windows(thread))
            .collect();
        for thread in self.idle_windows_due(&busy) {
            self.ask_idle_windows_to_close(&thread, log);
        }
    }

    /// Whether something of the thread works, waits or is on its way that its
    /// windows may be needed for. What cannot be read counts as such.
    fn keeps_its_windows(&self, thread: &str) -> bool {
        self.thread_busy(thread)
            || self.has_work_besides_session_jobs(thread)
            || self.waiting_on_person(thread)
            || self.slot_has_other_work(&HarnessKey::Thread(thread.to_owned()))
            || self.recorded().holds_work(thread)
            || self.checking_automatic_start(thread)
            || self.may_have_root_ask(thread)
            || self.recorded().needs_task_handoff(thread).unwrap_or(true)
            || self.recorded().queued(thread).map_or(true, |queued| !queued.is_empty())
            || self.waits_on_its_windows(thread)
            || self.closings().of(thread).is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn threads(names: &[&str]) -> BTreeSet<String> {
        names.iter().map(|name| (*name).to_owned()).collect()
    }

    fn window(thread: &str, id: &str) -> DesktopWindow {
        DesktopWindow {
            id: id.into(),
            app_id: "foot".into(),
            title: String::new(),
            workspace: crowbar_protocol::lever::AGENT_WORKSPACE,
            display: None,
            mode: None,
            rect: None,
            attention: false,
            minimized: false,
            thread: Some(thread.into()),
        }
    }

    /// The IDs of the windows nobody sees, each thread `a`'s but one named
    /// for another, and of those the person sees.
    struct Desk<'a> {
        connection: u64,
        unseen: &'a [&'a str],
        seen: &'a [&'a str],
        looked_at: &'a [&'a str],
    }

    fn unseen<'a>(unseen: &'a [&'a str]) -> Desk<'a> {
        Desk {
            connection: 1,
            unseen,
            seen: &[],
            looked_at: &[],
        }
    }

    fn note(idle: &mut IdleWindows, desk: &Desk, busy: &[&str], turn: Option<u64>, now: Instant) {
        let of = |id: &str| if id == "b" { "b" } else { "a" };
        let windows: Vec<_> = desk.unseen.iter().map(|id| window(of(id), id)).collect();
        let looked_at = desk.looked_at.iter().map(|id| ((*id).into(), of(id).into())).collect();
        let open = threads(&[desk.unseen, desk.seen].concat());
        let windows = Windows {
            connection: desk.connection,
            unseen: &windows,
            open: &open,
            looked_at: &looked_at,
        };
        let in_turn = turn.map(|turn| ("a".to_owned(), turn)).into_iter().collect();
        idle.note(Some(windows), &threads(busy), &in_turn, now);
    }

    fn told(idle: &IdleWindows) -> Vec<&str> {
        idle.closed("a").iter().map(|window| window.id.as_str()).collect()
    }

    #[test]
    fn a_threads_windows_are_due_once_it_has_been_idle_for_the_whole_time() {
        let start = Instant::now();
        let mut idle = IdleWindows::default();
        for minute in 0..=60 {
            let now = start + Duration::from_secs(60 * minute);
            note(&mut idle, &unseen(&["1"]), &[], None, now);
            assert_eq!(idle.due(now).is_empty(), minute < 30, "{minute}");
            assert_eq!(idle.next_wait(now).unwrap().is_zero(), minute >= 30, "{minute}");
        }
        idle.asked("a", vec![window("a", "1")]);
        let later = start + Duration::from_secs(100 * 60);
        note(&mut idle, &unseen(&["1"]), &[], None, later);
        assert!(idle.due(later).is_empty());
        assert_eq!(idle.next_wait(later), None);
    }

    #[test]
    fn work_a_visit_and_a_new_connection_start_only_that_threads_time_again() {
        let away = unseen(&["b"]);
        let elsewhere = Desk {
            connection: 2,
            ..unseen(&["1", "b"])
        };
        let brief = Desk {
            looked_at: &["1"],
            ..unseen(&["1", "b"])
        };
        for (interruption, busy, both) in [
            (unseen(&["1", "b"]), &["a"][..], false),
            (away, &[], false),
            (brief, &[], false),
            (elsewhere, &[], true),
        ] {
            let start = Instant::now();
            let mut idle = IdleWindows::default();
            let desk = |interrupted: bool| Desk {
                connection: if interrupted { interruption.connection } else { 1 },
                ..unseen(&["1", "b"])
            };
            note(&mut idle, &desk(false), &[], None, start);
            let almost = start + IDLE_WINDOWS_TIMEOUT.saturating_sub(Duration::from_secs(1));
            assert!(idle.due(almost).is_empty());
            note(&mut idle, &interruption, busy, None, almost);
            note(&mut idle, &desk(true), &[], None, almost);
            let due = start + IDLE_WINDOWS_TIMEOUT;
            assert_eq!(idle.due(due), if both { vec![] } else { vec!["b"] });
            assert_eq!(idle.due(almost + IDLE_WINDOWS_TIMEOUT), ["a", "b"]);
        }
    }

    #[test]
    fn the_next_turn_is_told_what_closed_while_idle_and_the_one_after_is_not() {
        let now = Instant::now();
        let mut idle = IdleWindows::default();
        note(&mut idle, &unseen(&["1", "2", "3", "4"]), &[], None, now);
        idle.asked("a", ["1", "2", "3", "4"].map(|id| window("a", id)).into());
        note(&mut idle, &unseen(&["2", "3", "4"]), &[], None, now);
        assert_eq!(told(&idle), ["1"]);

        note(&mut idle, &unseen(&["2", "3", "4"]), &["a"], None, now);
        note(&mut idle, &unseen(&["2", "3", "4"]), &[], None, now);
        assert_eq!(told(&idle), ["1"], "work that is no turn reads nothing");

        let closed_on_a_brief_visit = Desk {
            looked_at: &["2"],
            ..unseen(&["3", "4"])
        };
        note(&mut idle, &closed_on_a_brief_visit, &[], None, now);
        assert_eq!(told(&idle), ["1"], "the person closed the one they saw");

        idle.asked("a", vec![window("a", "3"), window("a", "4")]);
        note(&mut idle, &unseen(&["4"]), &[], None, now);
        assert_eq!(told(&idle), ["1", "3"], "a second ask keeps the first's");

        note(&mut idle, &unseen(&["4"]), &["a"], Some(2), now);
        note(&mut idle, &unseen(&[]), &["a"], Some(2), now);
        assert_eq!(told(&idle), ["1", "3"], "its own turn closed the last");
        for next in [Some(3), None] {
            let mut idle = IdleWindows::default();
            note(&mut idle, &unseen(&["1"]), &[], None, now);
            idle.asked("a", vec![window("a", "1")]);
            note(&mut idle, &unseen(&[]), &["a"], Some(2), now);
            assert_eq!(told(&idle), ["1"]);
            note(&mut idle, &unseen(&[]), &["a"], next, now);
            assert!(told(&idle).is_empty(), "{next:?}");
        }
    }

    #[test]
    fn windows_that_go_with_fulcrum_are_not_said_to_have_closed() {
        let now = Instant::now();
        for lost in [true, false] {
            let mut idle = IdleWindows::default();
            note(&mut idle, &unseen(&["1", "2"]), &[], None, now);
            idle.asked("a", vec![window("a", "1"), window("a", "2")]);
            note(&mut idle, &unseen(&["2"]), &[], None, now);
            if lost {
                idle.note(None, &threads(&[]), &BTreeMap::new(), now);
            }
            let restarted = Desk {
                connection: 2,
                ..unseen(&[])
            };
            note(&mut idle, &restarted, &[], None, now);
            assert_eq!(told(&idle), ["1"], "{lost}");
        }
    }
}
