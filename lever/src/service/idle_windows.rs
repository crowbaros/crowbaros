//! When the windows an idle thread left in its Agent's workspace are asked
//! to close. A thread's time runs while it has a window there that the person
//! is not looking at and nothing of the thread works or waits. Fulcrum asks
//! the windows ([`super::fulcrum_link`]). This only keeps the time.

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

/// The windows a thread was asked to close, kept through its next turn.
struct Asked {
    windows: Vec<DesktopWindow>,
    turn_began: bool,
}

pub(super) struct IdleWindows {
    timeout: Duration,
    quiet: BTreeMap<String, Quiet>,
    asked: BTreeMap<String, Asked>,
}

impl Default for IdleWindows {
    fn default() -> Self {
        Self {
            timeout: IDLE_WINDOWS_TIMEOUT,
            quiet: BTreeMap::new(),
            asked: BTreeMap::new(),
        }
    }
}

impl IdleWindows {
    pub(super) fn set_timeout(&mut self, timeout: Duration) {
        self.timeout = timeout;
    }

    /// The threads whose windows were asked to close and that have not worked
    /// since.
    pub(super) fn asked_threads(&self) -> impl Iterator<Item = &String> {
        self.asked.keys()
    }

    /// Takes which threads have unseen windows and which are busy now. A
    /// thread that is busy, or has no unseen window, starts its time again.
    pub(super) fn note(&mut self, unseen: &BTreeSet<String>, busy: &BTreeSet<String>, now: Instant) {
        self.quiet
            .retain(|thread, _| unseen.contains(thread) && !busy.contains(thread));
        for thread in unseen.difference(busy) {
            self.quiet.entry(thread.clone()).or_insert(Quiet {
                since: now,
                asked: false,
            });
        }
        self.asked.retain(|thread, asked| {
            let works = busy.contains(thread);
            asked.turn_began |= works;
            works || !asked.turn_began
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

    /// Something of the thread still waits on its windows: its time starts
    /// again.
    pub(super) fn restart(&mut self, thread: &str, now: Instant) {
        if let Some(quiet) = self.quiet.get_mut(thread) {
            quiet.since = now;
        }
    }

    /// The thread's windows were asked. They are not asked again until it has
    /// worked, or the person has looked at them.
    pub(super) fn asked(&mut self, thread: &str, windows: Vec<DesktopWindow>) {
        if let Some(quiet) = self.quiet.get_mut(thread) {
            quiet.asked = true;
        }
        self.asked.insert(
            thread.to_owned(),
            Asked {
                windows,
                turn_began: false,
            },
        );
    }

    /// The thread's windows that were asked to close and are no longer among
    /// `open`.
    pub(super) fn closed(&self, thread: &str, open: &[DesktopWindow]) -> Vec<DesktopWindow> {
        self.asked.get(thread).map_or_default(|asked| {
            asked
                .windows
                .iter()
                .filter(|window| open.iter().all(|other| other.id != window.id))
                .cloned()
                .collect()
        })
    }

    pub(super) fn forget(&mut self, thread: &str) {
        self.quiet.remove(thread);
        self.asked.remove(thread);
    }
}

impl Service {
    /// Asks the windows that long-idle threads left in their Agents'
    /// workspaces to close. A thread that waits on something its windows may
    /// bring about keeps them.
    pub(super) fn close_idle_windows(&mut self, log: &mut Log) {
        let busy = self
            .threads_with_idle_windows()
            .into_iter()
            .filter(|thread| {
                self.thread_busy(thread)
                    || self.recorded().holds_work(thread)
                    || self.slot_has_active_work(&HarnessKey::Thread(thread.clone()))
            })
            .collect();
        for thread in self.idle_windows_due(&busy) {
            if self.waits_on_its_windows(&thread) {
                self.restart_idle_windows(&thread);
            } else {
                self.ask_idle_windows_to_close(&thread, log);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn threads(names: &[&str]) -> BTreeSet<String> {
        names.iter().map(|name| (*name).to_owned()).collect()
    }

    fn window(id: &str) -> DesktopWindow {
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
            thread: Some("a".into()),
        }
    }

    #[test]
    fn a_threads_windows_are_due_once_it_has_been_idle_for_the_whole_time() {
        let start = Instant::now();
        let mut idle = IdleWindows::default();
        idle.note(&threads(&["a"]), &threads(&[]), start);
        for minute in 0..=60 {
            let now = start + Duration::from_secs(60 * minute);
            idle.note(&threads(&["a"]), &threads(&[]), now);
            assert_eq!(idle.due(now).is_empty(), minute < 30, "{minute}");
            assert_eq!(idle.next_wait(now).unwrap().is_zero(), minute >= 30, "{minute}");
        }
        idle.asked("a", vec![window("0x1")]);
        let later = start + Duration::from_secs(100 * 60);
        idle.note(&threads(&["a"]), &threads(&[]), later);
        assert!(idle.due(later).is_empty());
        assert_eq!(idle.next_wait(later), None);
    }

    #[test]
    fn work_and_a_visit_start_the_time_again_and_let_the_windows_be_asked_again() {
        for interrupted_by_work in [true, false] {
            let start = Instant::now();
            let mut idle = IdleWindows::default();
            let unseen = threads(&["a"]);
            for round in 0_u32..3 {
                let from = start + round * Duration::from_secs(40 * 60);
                idle.note(&unseen, &threads(&[]), from);
                let almost = from + IDLE_WINDOWS_TIMEOUT.saturating_sub(Duration::from_secs(1));
                assert!(idle.due(almost).is_empty());
                let due = from + IDLE_WINDOWS_TIMEOUT;
                assert_eq!(idle.due(due), ["a"]);
                idle.asked("a", Vec::new());
                assert!(idle.due(due).is_empty());
                if interrupted_by_work {
                    idle.note(&unseen, &unseen, due);
                } else {
                    idle.note(&threads(&[]), &threads(&[]), due);
                }
            }
        }
    }

    #[test]
    fn a_wait_starts_only_its_own_threads_time_again() {
        let start = Instant::now();
        let mut idle = IdleWindows::default();
        idle.note(&threads(&["a", "b"]), &threads(&[]), start);
        let due = start + IDLE_WINDOWS_TIMEOUT;
        idle.restart("a", due);
        assert_eq!(idle.due(due), ["b"]);
        assert_eq!(idle.due(due + IDLE_WINDOWS_TIMEOUT), ["a", "b"]);
    }

    #[test]
    fn the_next_turn_is_told_which_windows_closed_and_the_one_after_is_not() {
        let now = Instant::now();
        let mut idle = IdleWindows::default();
        idle.note(&threads(&["a"]), &threads(&[]), now);
        idle.asked("a", vec![window("0x1"), window("0x2")]);
        let told = |idle: &IdleWindows| -> Vec<String> {
            idle.closed("a", &[window("0x2")]).into_iter().map(|w| w.id).collect()
        };
        assert_eq!(told(&idle), ["0x1"]);
        idle.note(&threads(&[]), &threads(&[]), now);
        assert_eq!(told(&idle), ["0x1"]);
        idle.note(&threads(&[]), &threads(&["a"]), now);
        assert_eq!(told(&idle), ["0x1"]);
        assert!(idle.closed("b", &[]).is_empty());
        idle.note(&threads(&[]), &threads(&[]), now);
        assert!(told(&idle).is_empty());
        assert_eq!(idle.asked_threads().count(), 0);
    }
}
