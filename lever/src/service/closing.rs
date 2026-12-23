use super::Service;
use super::shares::short_app_label;
use super::wire::{PeerReply, RequestOutcome, ThreadChange, include_name, thread_updated};
use crate::fulcrum::DesktopWindow;
use crate::log::{Event, Log};
use crowbar_protocol::lever::{Reply, ThreadEnding, WindowsClosing};
use std::collections::{BTreeMap, BTreeSet};
use std::time::{Duration, Instant};

const TELL_AFTER: Duration = Duration::from_secs(2);
const GONE_FOR: Duration = Duration::from_millis(500);

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum End {
    Archive(String),
    Delete(String),
    Project {
        project: String,
        revision: String,
        request: Option<String>,
    },
}

impl End {
    fn project(&self) -> Option<&String> {
        match self {
            Self::Project { project, .. } => Some(project),
            _ => None,
        }
    }

    fn is_about(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Archive(a) | Self::Delete(a), Self::Archive(b) | Self::Delete(b)) => a == b,
            _ => self.project() == other.project(),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum OpenWindows {
    AskFirst,
    EndNow,
}

pub(super) struct Closing {
    end: End,
    peer: u64,
    threads: Vec<String>,
    connection: u64,
    windows: Vec<DesktopWindow>,
    asked: bool,
    since: Instant,
    gone: Option<Instant>,
    told: BTreeMap<String, WindowsClosing>,
}

pub(super) struct Open {
    pub(super) connection: u64,
    pub(super) windows: Vec<DesktopWindow>,
}

pub(super) struct Closings {
    waiting: Vec<Closing>,
    tell_after: Duration,
    gone_for: Duration,
}

impl Default for Closings {
    fn default() -> Self {
        Self {
            waiting: Vec::new(),
            tell_after: TELL_AFTER,
            gone_for: GONE_FOR,
        }
    }
}

fn window_name(window: &DesktopWindow) -> String {
    let app = short_app_label(&window.app_id);
    let title = window.title.trim();
    match (app.is_empty(), title.is_empty()) {
        (true, true) => "A window".into(),
        (true, false) => title.into(),
        (false, true) => app.into(),
        (false, false) if title.eq_ignore_ascii_case(app) => title.into(),
        (false, false) => format!("{app} — {title}"),
    }
}

pub(super) fn window_names(windows: &[DesktopWindow]) -> Vec<String> {
    let mut names = Vec::new();
    for window in windows {
        include_name(&mut names, &window_name(window));
    }
    names
}

impl Closing {
    fn waits_for(&self, window: &DesktopWindow) -> bool {
        self.windows.iter().any(|known| known.id == window.id)
    }

    fn says(&self) -> WindowsClosing {
        WindowsClosing {
            end: match self.end {
                End::Delete(_) => ThreadEnding::Delete,
                _ => ThreadEnding::Archive,
            },
            project: self.end.project().cloned(),
            windows: window_names(&self.windows),
            count: self.windows.len(),
            asked: self.asked,
        }
    }

    fn note(&mut self, open: Option<Open>, now: Instant, tell_after: Duration) -> Vec<String> {
        if let Some(mut open) = open {
            if open.connection != self.connection {
                self.connection = open.connection;
                self.windows.clear();
            }
            open.windows
                .retain(|window| !window.in_agent_workspace() || self.waits_for(window));
            if open.windows.is_empty() {
                self.gone.get_or_insert(now);
                return Vec::new();
            }
            self.gone = None;
            self.windows = open.windows;
        }
        if self.asked && now.saturating_duration_since(self.since) < tell_after {
            return Vec::new();
        }
        let says = self.says();
        let told: BTreeMap<String, WindowsClosing> = self
            .windows
            .iter()
            .filter_map(|window| Some((window.thread.clone()?, says.clone())))
            .collect();
        let before = std::mem::replace(&mut self.told, told);
        before
            .keys()
            .chain(self.told.keys())
            .filter(|thread| before.get(*thread) != self.told.get(*thread))
            .cloned()
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect()
    }

    fn due(&self, now: Instant, timing: (Duration, Duration)) -> Option<Duration> {
        let (tell_after, gone_for) = timing;
        let (since, wait) = match self.gone {
            Some(gone) => (gone, gone_for),
            None if self.told.is_empty() => (self.since, tell_after),
            None => return None,
        };
        Some(wait.saturating_sub(now.saturating_duration_since(since)))
    }
}

impl Closings {
    #[cfg(any(test, feature = "test-support"))]
    pub(super) fn set_times(&mut self, tell_after: Duration, gone_for: Duration) {
        (self.tell_after, self.gone_for) = (tell_after, gone_for);
    }

    pub(super) fn any(&self) -> bool {
        !self.waiting.is_empty()
    }

    pub(super) fn waits_for(&self, window: &DesktopWindow, connection: u64) -> bool {
        self.waiting
            .iter()
            .any(|closing| closing.connection == connection && closing.waits_for(window))
    }

    pub(super) fn told(&self, thread: &str) -> Option<&WindowsClosing> {
        self.waiting.iter().find_map(|closing| closing.told.get(thread))
    }

    pub(super) fn next_wait(&self, now: Instant) -> Option<Duration> {
        self.waiting
            .iter()
            .filter_map(|closing| closing.due(now, (self.tell_after, self.gone_for)))
            .min()
    }

    pub(super) fn note(
        &mut self,
        open: impl Fn(&[String]) -> Option<Open>,
        now: Instant,
    ) -> (Vec<String>, Vec<Closing>) {
        let mut changed = Vec::new();
        for closing in &mut self.waiting {
            changed.extend(closing.note(open(&closing.threads), now, self.tell_after));
        }
        let ready = self.waiting.extract_if(.., |closing| {
            closing
                .gone
                .is_some_and(|gone| now.saturating_duration_since(gone) >= self.gone_for)
        });
        (changed, ready.collect())
    }

    pub(super) fn take(&mut self, threads: &[String]) -> Vec<Closing> {
        self.waiting
            .extract_if(.., |closing| {
                closing.threads.iter().any(|thread| threads.contains(thread))
            })
            .collect()
    }

    fn add(&mut self, closing: Closing) {
        self.waiting.push(closing);
    }
}

impl Service {
    pub(super) fn wait_for_windows(
        &mut self,
        peer: u64,
        end: End,
        threads: Vec<String>,
        open: OpenWindows,
        log: &mut Log,
    ) -> Option<RequestOutcome> {
        let last_seen = self.windows_to_wait_for(&threads);
        let reached = self.fetch_fulcrum_snapshot().is_some();
        let Open { connection, windows } = if reached {
            self.windows_to_wait_for(&threads)
        } else {
            last_seen
        }
        .unwrap_or_else(|| Open {
            connection: 0,
            windows: Vec::new(),
        });
        for replaced in self.closings_mut().take(&threads) {
            let answering = replaced.end.is_about(&end).then_some(peer);
            self.keep_closing(replaced, answering);
        }
        if windows.is_empty() || open == OpenWindows::EndNow {
            return None;
        }
        let asked = reached && self.ask_windows_to_close(&windows);
        let count = windows.len();
        let _ = log.write(
            Event::Harness,
            &format!("the end of {} waits for {count} window(s), asked={asked}", threads[0]),
        );
        let now = Instant::now();
        let mut closing = Closing {
            end,
            peer,
            threads,
            connection,
            windows,
            asked,
            since: now,
            gone: None,
            told: BTreeMap::new(),
        };
        let tell_after = self.closings_mut().tell_after;
        let changed = closing.note(None, now, tell_after);
        let outcome = RequestOutcome {
            reply: Some(
                Reply::Closing {
                    thread: closing.windows[0].thread.clone().unwrap_or_default(),
                    closing: closing.says(),
                    request: closing.request(),
                }
                .into(),
            ),
            broadcasts: changed
                .iter()
                .map(|thread| thread_updated(thread, ThreadChange::default()))
                .collect(),
            subscribe: None,
        };
        self.closings_mut().add(closing);
        Some(outcome)
    }

    pub(super) fn keep_thread(&mut self, thread: &str) {
        for closing in self.closings_mut().take(&[thread.to_owned()]) {
            self.keep_closing(closing, None);
        }
    }

    pub(super) fn keep_closing(&mut self, closing: Closing, answering: Option<u64>) -> Reply {
        let kept = closing.kept();
        let (peer, _) = self.finish_closing(closing);
        if answering != Some(peer) {
            self.reply_later(PeerReply {
                peer_id: peer,
                message: kept.clone().into(),
                subscribe: None,
            });
        }
        kept
    }

    pub(super) fn finish_closing(&mut self, closing: Closing) -> (u64, End) {
        self.defer_broadcasts(
            closing
                .told
                .keys()
                .map(|thread| thread_updated(thread, ThreadChange::default()))
                .collect::<Vec<_>>(),
        );
        (closing.peer, closing.end)
    }
}

impl Closing {
    fn request(&self) -> Option<String> {
        match &self.end {
            End::Project { request, .. } => request.clone(),
            _ => None,
        }
    }

    fn kept(&self) -> Reply {
        Reply::Kept {
            thread: self.threads[0].clone(),
            project: self.end.project().cloned(),
            request: self.request(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const STEP: Duration = Duration::from_millis(100);
    const PLACES: [Option<i32>; 3] = [None, Some(1), Some(crowbar_protocol::lever::AGENT_WORKSPACE)];

    fn window(id: &str, workspace: i32) -> DesktopWindow {
        DesktopWindow {
            id: id.into(),
            app_id: "org.example.Editor".into(),
            title: id.into(),
            workspace,
            display: None,
            mode: None,
            rect: None,
            attention: false,
            minimized: false,
            thread: Some("a".into()),
        }
    }

    fn waiting(now: Instant) -> Closings {
        let closing = Closing {
            end: End::Archive("a".into()),
            peer: 1,
            threads: vec!["a".into()],
            connection: 1,
            windows: vec![window("asked", 1)],
            asked: true,
            since: now,
            gone: None,
            told: BTreeMap::new(),
        };
        Closings {
            waiting: vec![closing],
            tell_after: STEP,
            gone_for: STEP,
        }
    }

    type Seen = Option<[Option<i32>; 2]>;

    fn every_step() -> Vec<Seen> {
        let both = PLACES.iter().flat_map(|a| PLACES.iter().map(|b| Some([*a, *b])));
        std::iter::once(None).chain(both).collect()
    }

    fn comes_back(seen: &[Seen], window: usize) -> bool {
        let places = seen.iter().flatten().map(|places| places[window].is_some());
        let mut open = places.skip_while(|open| window == 1 && !open).skip_while(|open| *open);
        open.any(|open| open)
    }

    #[test]
    fn nothing_ends_while_a_window_the_person_had_is_open_and_all_ends_once_none_is() {
        let steps = every_step();
        let length = steps.len();
        for sequence in 0..length.pow(4) {
            let start = Instant::now();
            let mut closings = waiting(start);
            let mut persons = [true, false];
            let mut clear = 0;
            let seen: Vec<Seen> = (0..4u32).map(|at| steps[sequence / length.pow(at) % length]).collect();
            if (0..2).any(|window| comes_back(&seen, window)) {
                continue;
            }
            for (at, step) in seen.iter().enumerate() {
                if let Some(places) = step {
                    for (mine, place) in persons.iter_mut().zip(places) {
                        *mine |= *place == Some(1);
                    }
                    let open = places.iter().zip(persons).any(|(place, mine)| mine && place.is_some());
                    clear = if open { 0 } else { clear + 1 };
                }
                let now = start + STEP * (at as u32 + 1);
                let (_, ready) = closings.note(
                    |_| {
                        let places = (*step)?;
                        let windows = ["asked", "other"].into_iter().zip(places);
                        Some(Open {
                            connection: 1,
                            windows: windows.filter_map(|(id, place)| Some(window(id, place?))).collect(),
                        })
                    },
                    now,
                );
                assert!(ready.is_empty() || clear > 0, "{seen:?} at {at}");
                assert!(!ready.is_empty() || clear < 2, "{seen:?} at {at}");
                assert_eq!(
                    closings.next_wait(now).is_some(),
                    closings.any() && clear > 0,
                    "{seen:?} at {at}"
                );
                if !ready.is_empty() {
                    break;
                }
            }
        }
    }

    #[test]
    fn a_window_is_named_by_its_app_and_title_and_three_at_most() {
        let named = |app: &str, title: &str| {
            window_name(&DesktopWindow {
                app_id: app.into(),
                title: title.into(),
                ..window("w", 1)
            })
        };
        assert_eq!(named("org.example.Editor", "notes.txt"), "Editor — notes.txt");
        assert_eq!(named("foot", "Foot"), "Foot");
        assert_eq!(named("foot", " "), "foot");
        assert_eq!(named("", "notes.txt"), "notes.txt");
        assert_eq!(named("", ""), "A window");
        let many: Vec<_> = ["1", "2", "2", "3", "4"].map(|id| window(id, 1)).into();
        assert_eq!(window_names(&many), ["Editor — 1", "Editor — 2", "Editor — 3"]);
    }
}
