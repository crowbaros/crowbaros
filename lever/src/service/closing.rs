use super::Service;
use super::shares::short_app_label;
use super::wire::{
    PeerReply, ReplyFrame, RequestOutcome, ThreadChange, error_outcome, error_outcome_for_request, include_name,
    thread_updated,
};
use crate::fulcrum::DesktopWindow;
use crate::log::{Event, Log};
use crowbar_protocol::lever::{ErrorCode, Reply, ThreadEnding, WindowsClosing};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::time::{Duration, Instant};

const TELL_AFTER: Duration = Duration::from_secs(2);
const GONE_FOR: Duration = Duration::from_millis(500);
const PAUSE_AFTER: Duration = Duration::from_secs(60);
const LOOK_AGAIN: Duration = Duration::from_secs(5);
pub(super) const NOT_ANSWERING: &str =
    "The desktop is not answering, so Lever couldn’t check for open windows. Try again in a moment.";

#[derive(Clone, Copy)]
struct Times {
    tell_after: Duration,
    gone_for: Duration,
    pause_after: Duration,
    look_again: Duration,
}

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
}

pub(super) struct Closing {
    pub(super) end: End,
    ends: Option<BTreeSet<String>>,
    pub(super) peer: u64,
    threads: Vec<String>,
    known: BTreeSet<String>,
    left: BTreeSet<String>,
    windows: Vec<DesktopWindow>,
    rows: BTreeSet<String>,
    asked: bool,
    since: Instant,
    gone: Option<Instant>,
    look_after: Option<Instant>,
    prompt_closed: Option<Instant>,
    paused: bool,
    pub(super) told: BTreeMap<String, WindowsClosing>,
}

#[derive(Default)]
pub(super) struct Open {
    pub(super) waited: Vec<DesktopWindow>,
    pub(super) left: Vec<DesktopWindow>,
}

#[derive(Default)]
pub(super) struct Begun {
    pub(super) waits: Option<Reply>,
    pub(super) kept: Vec<(u64, Reply)>,
    pub(super) changed: BTreeSet<String>,
}

pub(super) struct Closings {
    waiting: Vec<Closing>,
    times: Times,
}

impl Default for Closings {
    fn default() -> Self {
        Self {
            waiting: Vec::new(),
            times: Times {
                tell_after: TELL_AFTER,
                gone_for: GONE_FOR,
                pause_after: PAUSE_AFTER,
                look_again: LOOK_AGAIN,
            },
        }
    }
}

const DASHES: [&str; 4] = [" — ", " – ", " - ", " | "];

fn app_and_title(app: &str, title: &str) -> String {
    let plain = |name: &str| -> String {
        let letters = name.chars().filter(|c| c.is_alphanumeric());
        letters.flat_map(char::to_lowercase).collect()
    };
    let is_app = |name: &str| plain(name) == plain(app);
    let ends_with_app = |name: &str| is_app(name) || name.match_indices(' ').any(|(at, _)| is_app(&name[at..]));
    let first = DASHES
        .iter()
        .filter_map(|dash| title.split_once(dash))
        .min_by_key(|(first, _)| first.len());
    let last = DASHES
        .iter()
        .filter_map(|dash| title.rsplit_once(dash))
        .max_by_key(|(rest, _)| rest.len());
    match (first, last) {
        _ if is_app(title) => title.into(),
        (Some((first, _)), _) if is_app(first) => title.into(),
        (_, Some((rest, last))) if ends_with_app(last) => format!("{last} — {rest}"),
        _ => format!("{app} — {title}"),
    }
}

fn window_name(window: &DesktopWindow) -> String {
    let app = short_app_label(&window.app_id);
    let app = app.strip_suffix("-agent").unwrap_or(app);
    let title = window.title.trim();
    let name = match (app.is_empty(), title.is_empty()) {
        (true, true) => "A window".into(),
        (true, false) => title.into(),
        (false, true) => app.into(),
        (false, false) => app_and_title(app, title),
    };
    if window.in_agent_workspace() {
        return format!("Agent’s workspace: {name}");
    }
    format!("Workspace {}: {name}", window.workspace)
}

pub(super) fn window_names(windows: &[DesktopWindow]) -> Vec<String> {
    let mut names = Vec::new();
    for window in windows {
        include_name(&mut names, &window_name(window));
    }
    names
}

fn ids<'a>(windows: impl IntoIterator<Item = &'a DesktopWindow>) -> BTreeSet<String> {
    windows.into_iter().map(|window| window.id.clone()).collect()
}

fn rows(windows: &[DesktopWindow]) -> BTreeSet<String> {
    windows.iter().filter_map(|window| window.thread.clone()).collect()
}

impl Closing {
    fn waits_for(&self, window: &DesktopWindow) -> bool {
        self.windows.iter().any(|known| known.id == window.id)
    }

    fn counts(&self, window: &DesktopWindow) -> bool {
        !window.in_agent_workspace() || !self.left.contains(&window.id) || self.waits_for(window)
    }

    fn is_prompt(&self, window: &DesktopWindow) -> bool {
        !self.known.contains(&window.id) && !self.left.contains(&window.id)
    }

    pub(super) fn window_ids(&self) -> BTreeSet<String> {
        ids(&self.windows)
    }

    pub(super) fn shows(&self, revision: &str) -> bool {
        self.revision() == revision || self.told.values().any(|told| told.revision == revision)
    }

    fn revision(&self) -> String {
        let (how, what) = match &self.end {
            End::Archive(thread) => ("archive", thread),
            End::Delete(thread) => ("delete", thread),
            End::Project { project, .. } => ("project", project),
        };
        let judged = json!([how, what, self.window_ids()]);
        format!("{:x}", Sha256::digest(judged.to_string()))
    }

    fn says(&self) -> WindowsClosing {
        WindowsClosing {
            revision: self.revision(),
            end: match self.end {
                End::Delete(_) => ThreadEnding::Delete,
                _ => ThreadEnding::Archive,
            },
            project: self.end.project().cloned(),
            windows: window_names(&self.windows),
            count: self.windows.len(),
            asked: self.asked,
            paused: self.paused,
        }
    }

    fn see(&mut self, mut open: Vec<DesktopWindow>, now: Instant) {
        open.retain(|window| self.counts(window));
        let prompts = |windows: &[DesktopWindow]| windows.iter().any(|window| self.is_prompt(window));
        if prompts(&open) {
            self.prompt_closed = None;
        } else if prompts(&self.windows) {
            self.prompt_closed = Some(now);
        }
        let gone = self.gone.filter(|_| open.is_empty());
        self.look_after = self.look_after.filter(|_| gone.is_some());
        self.gone = open.is_empty().then(|| gone.unwrap_or(now));
        if !open.is_empty() {
            self.rows = rows(&open);
        }
        self.windows = open;
    }

    fn closes_down(&self) -> bool {
        self.gone.is_some() && !self.paused && self.look_after.is_none()
    }

    fn note(&mut self, open: Option<Vec<DesktopWindow>>, now: Instant, times: Times) -> Vec<String> {
        if let Some(open) = open {
            self.see(open, now);
        }
        self.paused |= self.pauses_at(times).is_some_and(|at| at <= now);
        if self.closes_down() || self.tells_at(times).is_some_and(|at| now < at) {
            return Vec::new();
        }
        let says = self.says();
        let told = self.rows.iter().map(|thread| (thread.clone(), says.clone()));
        let before = std::mem::replace(&mut self.told, told.collect());
        before
            .keys()
            .chain(self.told.keys())
            .filter(|thread| before.get(*thread) != self.told.get(*thread))
            .cloned()
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect()
    }

    fn pauses_at(&self, times: Times) -> Option<Instant> {
        if self.paused || self.gone.is_some() {
            return None;
        }
        let long = self.since + times.pause_after;
        Some(self.prompt_closed.map_or(long, |at| long.min(at + times.tell_after)))
    }

    fn tells_at(&self, times: Times) -> Option<Instant> {
        if self.closes_down() || !self.told.is_empty() {
            return None;
        }
        let wait = if self.asked { times.tell_after } else { Duration::ZERO };
        Some(self.since + wait)
    }

    fn ends_at(&self, times: Times) -> Option<Instant> {
        let gone = self.gone.filter(|_| !self.paused)?;
        self.look_after.max(Some(gone + times.gone_for))
    }

    fn due(&self, now: Instant, times: Times) -> Option<Duration> {
        [self.pauses_at(times), self.tells_at(times), self.ends_at(times)]
            .into_iter()
            .flatten()
            .min()
            .map(|at| at.saturating_duration_since(now))
    }
}

impl Closings {
    #[cfg(any(test, feature = "test-support"))]
    pub(super) fn set_times(&mut self, tell_after: Duration, gone_for: Duration) {
        (self.times.tell_after, self.times.gone_for) = (tell_after, gone_for);
        self.times.look_again = gone_for;
    }

    #[cfg(any(test, feature = "test-support"))]
    pub(super) fn set_pause(&mut self, pause_after: Duration) {
        self.times.pause_after = pause_after;
    }

    pub(super) fn any(&self) -> bool {
        !self.waiting.is_empty()
    }

    pub(super) fn counts(&self, window: &DesktopWindow) -> bool {
        let closing = window.thread.as_deref().and_then(|thread| self.of(thread));
        closing.map_or(!window.in_agent_workspace(), |closing| closing.counts(window))
    }

    pub(super) fn of(&self, thread: &str) -> Option<&Closing> {
        self.waiting
            .iter()
            .find(|closing| closing.threads.iter().any(|id| id == thread))
    }

    pub(super) fn begin_end(&mut self, thread: &str, losing: BTreeSet<String>) {
        let waits = |closing: &&mut Closing| closing.threads.iter().any(|id| id == thread);
        if let Some(closing) = self.waiting.iter_mut().find(waits) {
            closing.ends = Some(losing);
        }
    }

    pub(super) fn take_ended(&mut self) -> Vec<Closing> {
        self.waiting.extract_if(.., |closing| closing.ends.is_some()).collect()
    }

    pub(super) fn ready(&self, now: Instant) -> bool {
        self.waiting
            .iter()
            .any(|closing| closing.ends_at(self.times).is_some_and(|at| at <= now))
    }

    pub(super) fn look_again_later(&mut self, now: Instant) {
        let later = Some(now + self.times.look_again);
        for closing in &mut self.waiting {
            closing.look_after = later;
        }
    }

    pub(super) fn told(&self, thread: &str) -> Option<&WindowsClosing> {
        self.waiting.iter().find_map(|closing| closing.told.get(thread))
    }

    pub(super) fn next_wait(&self, now: Instant) -> Option<Duration> {
        self.waiting
            .iter()
            .filter_map(|closing| closing.due(now, self.times))
            .min()
    }

    pub(super) fn note(
        &mut self,
        open: impl Fn(&[String]) -> Option<Vec<DesktopWindow>>,
        now: Instant,
    ) -> (Vec<String>, Vec<String>) {
        let mut changed = Vec::new();
        for closing in &mut self.waiting {
            changed.extend(closing.note(open(&closing.threads), now, self.times));
        }
        let ready = self
            .waiting
            .iter()
            .filter(|closing| closing.ends_at(self.times).is_some_and(|at| at <= now))
            .map(|closing| closing.threads[0].clone());
        (changed, ready.collect())
    }

    pub(super) fn take(&mut self, threads: &[String]) -> Vec<Closing> {
        self.waiting
            .extract_if(.., |closing| {
                closing.threads.iter().any(|thread| threads.contains(thread))
            })
            .collect()
    }

    pub(super) fn wait(
        &mut self,
        peer: u64,
        end: End,
        threads: Vec<String>,
        open: Open,
        now: Instant,
        ask: impl FnOnce(&[DesktopWindow]) -> bool,
    ) -> Begun {
        let mut begun = Begun::default();
        let (mut lost, mut prompts, mut told) = (BTreeSet::new(), BTreeSet::new(), BTreeMap::new());
        for replaced in self.take(&threads) {
            if replaced.peer != peer || replaced.end != end {
                begun.kept.push((replaced.peer, replaced.kept()));
            }
            prompts.extend(ids(replaced.windows.iter().filter(|window| replaced.is_prompt(window))));
            lost.extend(replaced.ends.into_iter().flatten());
            told.extend(replaced.told);
        }
        begun.changed.extend(told.keys().cloned());
        let windows = open.waited;
        let asks: Vec<DesktopWindow> = windows
            .iter()
            .filter(|window| !lost.contains(&window.id))
            .cloned()
            .collect();
        if asks.is_empty() {
            return begun;
        }
        let mut closing = Closing {
            end,
            ends: None,
            peer,
            threads,
            known: &ids(&windows) - &prompts,
            left: ids(&open.left),
            rows: rows(&windows),
            windows,
            asked: ask(&asks),
            since: now,
            gone: None,
            look_after: None,
            prompt_closed: None,
            paused: false,
            told,
        };
        begun.changed.extend(closing.note(None, now, self.times));
        begun.waits = Some(closing.waits());
        self.waiting.push(closing);
        begun
    }
}

impl Service {
    pub(super) fn looks_for_windows(&mut self) -> bool {
        self.fetch_fulcrum_snapshot().is_some() || self.fulcrum.is_gone()
    }

    pub(super) fn wait_for_windows(
        &mut self,
        peer: u64,
        end: End,
        threads: Vec<String>,
        log: &mut Log,
    ) -> Option<RequestOutcome> {
        let first = threads.first().cloned();
        let waits = first.as_ref().and_then(|thread| self.fulcrum.closings().of(thread));
        let looked = waits.is_some_and(|closing| closing.ends.is_some());
        let sure = looked || self.looks_for_windows();
        let found = self.fulcrum.windows_of(&threads);
        let Some(open) = found.filter(|open| sure || !open.waited.is_empty()) else {
            return Some(match end {
                End::Project { request: Some(key), .. } => {
                    error_outcome_for_request(ErrorCode::Refused, NOT_ANSWERING, &key)
                }
                _ => error_outcome(ErrorCode::Refused, NOT_ANSWERING),
            });
        };
        let begun = self.fulcrum.begin_closing(peer, end, threads, open, sure);
        for (peer, reply) in begun.kept {
            self.tell(peer, reply);
        }
        self.show_again(begun.changed);
        let waits = begun.waits?;
        if let Reply::Closing { closing, .. } = &waits {
            let (first, count, asked) = (first.unwrap_or_default(), closing.count, closing.asked);
            let said = format!("the end of {first} waits for {count} window(s), asked={asked}");
            let _ = log.write(Event::Harness, &said);
        }
        Some(RequestOutcome {
            reply: Some(waits.into()),
            ..RequestOutcome::default()
        })
    }

    pub(super) fn keep_thread(&mut self, thread: &str) {
        for closing in self.fulcrum.closings_mut().take(&[thread.to_owned()]) {
            self.tell(closing.peer, closing.kept());
            self.show_again(closing.told.into_keys());
        }
    }

    pub(super) fn show_again(&mut self, threads: impl IntoIterator<Item = String>) {
        let rows = threads.into_iter();
        self.defer_broadcasts(rows.map(|thread| thread_updated(&thread, ThreadChange::default())));
    }

    pub(super) fn tell(&mut self, peer_id: u64, message: impl Into<ReplyFrame>) {
        self.reply_later(PeerReply {
            peer_id,
            message: message.into(),
            subscribe: None,
        });
    }
}

impl Closing {
    fn request(&self) -> Option<String> {
        match &self.end {
            End::Project { request, .. } => request.clone(),
            _ => None,
        }
    }

    pub(super) fn waits(&self) -> Reply {
        let open = self.windows.first().and_then(|window| window.thread.as_ref());
        Reply::Closing {
            thread: open.unwrap_or(&self.threads[0]).clone(),
            closing: self.says(),
            request: self.request(),
        }
    }

    pub(super) fn kept(&self) -> Reply {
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

    fn waiting(now: Instant, left: &[&str], pause_after: Duration) -> Closings {
        let closing = Closing {
            end: End::Archive("a".into()),
            ends: None,
            peer: 1,
            threads: vec!["a".into()],
            known: BTreeSet::from(["asked".to_owned()]),
            left: left.iter().map(|&id| id.to_owned()).collect(),
            windows: vec![window("asked", 1)],
            rows: BTreeSet::from(["a".to_owned()]),
            asked: true,
            since: now,
            gone: None,
            look_after: None,
            prompt_closed: None,
            paused: false,
            told: BTreeMap::new(),
        };
        Closings {
            waiting: vec![closing],
            times: Times {
                tell_after: STEP,
                gone_for: STEP,
                pause_after,
                look_again: STEP,
            },
        }
    }

    type Seen = Option<[Option<i32>; 2]>;

    fn every_step() -> Vec<Seen> {
        let both = PLACES.iter().flat_map(|a| PLACES.iter().map(|b| Some([*a, *b])));
        std::iter::once(None).chain(both).collect()
    }

    fn comes_back(seen: &[Seen], window: usize, at_first: bool) -> bool {
        let places = seen.iter().flatten().map(|places| places[window].is_some());
        let mut open = places.skip_while(|open| !at_first && !open).skip_while(|open| *open);
        open.any(|open| open)
    }

    #[test]
    fn a_thread_ends_by_itself_only_once_its_windows_and_what_they_asked_are_gone_and_no_prompt_was_cancelled() {
        let steps = every_step();
        let length = steps.len();
        for (left, sequence) in [false, true]
            .into_iter()
            .flat_map(|left| (0..length.pow(4)).map(move |sequence| (left, sequence)))
        {
            let start = Instant::now();
            let mut closings = waiting(start, if left { &["other"] } else { &[] }, Duration::from_secs(60));
            let mut counts = [true, !left];
            let mut clear = 0;
            let (mut prompted, mut cancelled, mut paused) = (false, None, false);
            let seen: Vec<Seen> = (0..4u32).map(|at| steps[sequence / length.pow(at) % length]).collect();
            if comes_back(&seen, 0, true) || comes_back(&seen, 1, left) {
                continue;
            }
            for (at, step) in seen.iter().enumerate() {
                if let Some(places) = step {
                    for (counts, place) in counts.iter_mut().zip(places) {
                        *counts |= *place == Some(1);
                    }
                    let open = places
                        .iter()
                        .zip(counts)
                        .any(|(place, counts)| counts && place.is_some());
                    clear = if open { 0 } else { clear + 1 };
                    let prompt = !left && places[1].is_some();
                    cancelled = (!prompt && (prompted || cancelled.is_some())).then(|| cancelled.unwrap_or(at));
                    prompted = prompt;
                }
                paused |= clear == 0 && cancelled.is_some_and(|since| since < at);
                let now = start + STEP * (at as u32 + 1);
                let (_, ready) = closings.note(
                    |_| {
                        let places = (*step)?;
                        let windows = ["asked", "other"].into_iter().zip(places);
                        Some(windows.filter_map(|(id, place)| Some(window(id, place?))).collect())
                    },
                    now,
                );
                assert!(ready.is_empty() || (clear > 0 && !paused), "{left} {seen:?} at {at}");
                assert!(!ready.is_empty() || clear < 2 || paused, "{left} {seen:?} at {at}");
                assert_eq!(
                    closings.next_wait(now).is_some(),
                    closings.any() && !paused,
                    "{left} {seen:?} at {at}"
                );
                if !ready.is_empty() {
                    break;
                }
                assert_eq!(closings.waiting[0].says().paused, paused, "{left} {seen:?} at {at}");
            }
        }
    }

    #[test]
    fn windows_that_were_open_for_long_end_nothing_when_they_go() {
        let start = Instant::now();
        for closes_at in 1..12u32 {
            let mut closings = waiting(start, &[], STEP * 6);
            let mut ended = false;
            for at in 1..16 {
                let windows = if at < closes_at {
                    vec![window("asked", 1)]
                } else {
                    vec![]
                };
                ended |= !closings.note(|_| Some(windows.clone()), start + STEP * at).1.is_empty();
                if ended {
                    break;
                }
            }
            assert_eq!(ended, closes_at <= 6, "{closes_at}");
            if !ended {
                let told = closings.told("a").map(|told| (told.count, told.paused));
                assert_eq!(told, Some((0, true)));
            }
        }
    }

    #[test]
    fn a_look_that_fails_ends_nothing_and_is_made_again_only_later() {
        let start = Instant::now();
        let mut closings = waiting(start, &[], Duration::from_secs(60));
        closings.times.look_again = STEP * 50;
        closings.note(|_| Some(Vec::new()), start);
        let due = start + STEP;
        assert!(closings.ready(due));
        closings.look_again_later(due);
        assert!(!closings.ready(due));
        assert_eq!(closings.note(|_| None, due).1, [] as [String; 0]);
        let wait = closings.next_wait(due).unwrap();
        assert!(wait > STEP * 40, "{wait:?}");
        assert_eq!(closings.note(|_| None, due + wait).1, ["a"]);
    }

    #[test]
    fn a_revision_is_the_same_only_for_the_same_end_of_the_same_thing_with_the_same_windows() {
        let ends = [
            End::Archive("a".into()),
            End::Delete("a".into()),
            End::Archive("b".into()),
            End::Project {
                project: "a".into(),
                revision: "r".into(),
                request: None,
            },
        ];
        let sets: [&[&str]; 5] = [&[], &["1"], &["2"], &["1", "2"], &["12"]];
        let mut revisions = BTreeSet::new();
        for end in &ends {
            for set in sets {
                let mut closing = waiting(Instant::now(), &[], STEP).waiting.remove(0);
                closing.end = end.clone();
                closing.windows = set.iter().map(|id| window(id, 1)).collect();
                let revision = closing.revision();
                closing.windows.reverse();
                closing.paused = true;
                for window in &mut closing.windows {
                    window.title = "Another title".into();
                }
                assert_eq!(closing.revision(), revision);
                revisions.insert(revision);
            }
        }
        assert_eq!(revisions.len(), ends.len() * sets.len());
    }

    #[derive(Clone, Copy, Debug)]
    enum Happens {
        Opens(&'static str, i32),
        Closes { newest: bool },
        HangsOrAnswers,
        Asks(u64, usize),
        Presses,
        Keeps,
        Nothing,
    }

    const AGENTS: i32 = crowbar_protocol::lever::AGENT_WORKSPACE;
    const HAPPENS: [Happens; 15] = [
        Happens::Opens("a", 1),
        Happens::Opens("a", AGENTS),
        Happens::Opens("b", 1),
        Happens::Closes { newest: true },
        Happens::Closes { newest: false },
        Happens::HangsOrAnswers,
        Happens::Asks(1, 0),
        Happens::Asks(2, 0),
        Happens::Asks(1, 1),
        Happens::Asks(1, 2),
        Happens::Asks(1, 3),
        Happens::Presses,
        Happens::Keeps,
        Happens::Nothing,
        Happens::Nothing,
    ];

    fn wish(which: usize) -> (End, Vec<String>) {
        let project = |request: &str| End::Project {
            project: "p".into(),
            revision: "r".into(),
            request: Some(request.into()),
        };
        match which {
            0 => (End::Archive("a".into()), vec!["a".into()]),
            1 => (End::Delete("a".into()), vec!["a".into()]),
            2 => (project("first"), vec!["a".into(), "b".into()]),
            _ => (project("second"), vec!["a".into(), "b".into()]),
        }
    }

    struct Desk {
        closings: Closings,
        now: Instant,
        open: Vec<DesktopWindow>,
        told_of: Vec<DesktopWindow>,
        hangs: bool,
        opened: usize,
        left: BTreeSet<String>,
        shown: BTreeMap<String, BTreeSet<String>>,
        unanswered: Vec<(u64, End)>,
    }

    impl Desk {
        fn new() -> Self {
            let mut desk = Self {
                closings: waiting(Instant::now(), &[], STEP * 9),
                now: Instant::now(),
                open: Vec::new(),
                told_of: Vec::new(),
                hangs: false,
                opened: 0,
                left: BTreeSet::new(),
                shown: BTreeMap::new(),
                unanswered: Vec::new(),
            };
            desk.closings.waiting.clear();
            (desk.closings.times.tell_after, desk.closings.times.gone_for) = (STEP * 3, STEP * 2);
            for happens in [Happens::Opens("a", 1), Happens::Opens("a", AGENTS), Happens::Asks(1, 0)] {
                desk.goes_on(happens);
            }
            desk
        }

        fn windows_of(&self, threads: &[String]) -> Vec<DesktopWindow> {
            let of_threads = |window: &&DesktopWindow| threads.contains(window.thread.as_ref().unwrap());
            self.told_of.iter().filter(of_threads).cloned().collect()
        }

        fn asks(&mut self, peer: u64, end: End, threads: Vec<String>) -> bool {
            let windows = self.windows_of(&threads).into_iter();
            let (waited, left): (Vec<_>, _) = windows.partition(|window| self.closings.counts(window));
            if self.hangs && waited.is_empty() {
                return false;
            }
            if threads.iter().all(|thread| self.closings.of(thread).is_none()) {
                self.left = ids(&left);
            }
            let open = Open { waited, left };
            let begun = self
                .closings
                .wait(peer, end.clone(), threads, open, self.now, |_| !self.hangs);
            for (told, kept) in begun.kept {
                let Reply::Kept { project, request, .. } = kept else {
                    panic!("{kept:?}");
                };
                let of = |(to, asked): &(u64, End)| {
                    let same = match asked {
                        End::Project { request: key, .. } => project.is_some() && *key == request,
                        _ => project.is_none(),
                    };
                    *to == told && same && (*to, asked) != (peer, &end)
                };
                let at = self.unanswered.iter().position(of).expect("this request had its reply");
                self.unanswered.remove(at);
            }
            if begun.waits.is_none() {
                self.unanswered.retain(|asked| *asked != (peer, end.clone()));
            } else if !self.unanswered.contains(&(peer, end.clone())) {
                self.unanswered.push((peer, end));
            }
            begun.waits.is_none()
        }

        fn ends(&mut self, thread: &str, losing: BTreeSet<String>, shown: &BTreeSet<String>) -> bool {
            self.closings.begin_end(thread, losing);
            let closing = self.closings.of(thread).unwrap();
            let (peer, end, threads) = (closing.peer, closing.end.clone(), closing.threads.clone());
            if !self.asks(peer, end, threads.clone()) {
                return false;
            }
            let lost = ids(&self.windows_of(&threads));
            assert!(lost.is_subset(&(shown | &self.left)), "{lost:?} {shown:?}");
            self.open.retain(|window| !lost.contains(&window.id));
            true
        }

        fn presses(&mut self) {
            let listed = self.closings.waiting.iter().find_map(|closing| {
                let (thread, says) = closing.told.first_key_value()?;
                Some((thread.clone(), says.revision.clone()))
            });
            let Some((thread, revision)) = listed else { return };
            let closing = self.closings.of(&thread).unwrap();
            assert!(closing.shows(&revision), "an answer to what is listed counts");
            if !self.hangs {
                let shown = self.shown[&revision].clone();
                assert!(self.ends(&thread, closing.window_ids(), &shown), "nothing else opened");
            }
        }

        fn goes_on(&mut self, happens: Happens) {
            match happens {
                Happens::Opens(thread, workspace) => {
                    self.opened += 1;
                    self.open.push(DesktopWindow {
                        thread: Some(thread.into()),
                        ..window(&self.opened.to_string(), workspace)
                    });
                }
                Happens::Closes { newest: true } => drop(self.open.pop()),
                Happens::Closes { newest: false } if self.open.is_empty() => {}
                Happens::Closes { newest: false } => drop(self.open.remove(0)),
                Happens::HangsOrAnswers => self.hangs = !self.hangs,
                Happens::Asks(peer, which) => {
                    let (end, threads) = wish(which);
                    if self.asks(peer, end, threads.clone()) {
                        self.open
                            .retain(|window| !threads.contains(window.thread.as_ref().unwrap()));
                    }
                }
                Happens::Presses => self.presses(),
                Happens::Keeps => {
                    for closing in self.closings.take(&["a".into()]) {
                        self.unanswered
                            .retain(|asked| *asked != (closing.peer, closing.end.clone()));
                    }
                }
                Happens::Nothing => {}
            }
            if !self.hangs {
                self.told_of = self.open.clone();
            }
            self.now += STEP;
            if self.hangs && self.closings.ready(self.now) {
                self.closings.look_again_later(self.now);
            }
            let told_of = self.told_of.clone();
            let of = |threads: &[String]| {
                let of_threads = |window: &&DesktopWindow| threads.contains(window.thread.as_ref().unwrap());
                Some(told_of.iter().filter(of_threads).cloned().collect())
            };
            for thread in self.closings.note(of, self.now).1 {
                assert!(!self.hangs, "nothing ends while Fulcrum hangs");
                self.ends(&thread, BTreeSet::new(), &BTreeSet::new());
            }
            self.is_sound();
        }

        fn is_sound(&mut self) {
            let waits: Vec<_> = self
                .closings
                .waiting
                .iter()
                .map(|closing| (closing.peer, closing.end.clone()))
                .collect();
            assert_eq!(self.unanswered, waits, "every request has one reply");
            let times = self.closings.times;
            for closing in &self.closings.waiting {
                let Some(says) = closing.told.values().next() else {
                    let lasts = closing.since + times.tell_after + times.gone_for;
                    assert!(self.now < lasts, "a wait that lasts is listed");
                    continue;
                };
                if says.revision == closing.revision() {
                    self.shown.insert(says.revision.clone(), closing.window_ids());
                }
            }
        }
    }

    #[test]
    fn in_any_order_every_request_has_one_reply_and_only_windows_that_were_shown_end() {
        for run in 0..6000u64 {
            let mut random = run;
            let mut happened = Vec::new();
            let mut next = || {
                random = random.wrapping_add(0x9e37_79b9_7f4a_7c15);
                let mixed = (random ^ (random >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
                HAPPENS[((mixed ^ (mixed >> 27)) >> 32) as usize % HAPPENS.len()]
            };
            let mut orders: Vec<Happens> = (0..14).map(|_| next()).collect();
            orders.extend([Happens::Closes { newest: true }; 20]);
            let ran = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                let mut desk = Desk::new();
                for (at, happens) in orders.into_iter().enumerate() {
                    if at == 14 {
                        desk.hangs = false;
                    }
                    happened.push(happens);
                    desk.goes_on(happens);
                }
                for _ in 0..2 {
                    desk.goes_on(Happens::Presses);
                }
                assert!(!desk.closings.any() && desk.unanswered.is_empty());
            }));
            assert!(ran.is_ok(), "{run}: {happened:?}");
        }
    }

    fn named(app: &str, title: &str) -> String {
        window_name(&DesktopWindow {
            app_id: app.into(),
            title: title.into(),
            ..window("w", 2)
        })
    }

    #[test]
    fn a_window_is_named_by_its_place_and_by_its_app_and_file_once_each() {
        let apps = [
            ("com.crowbaros.Editor", "Editor", "Editor"),
            ("foot", "foot", "foot"),
            ("google-chrome-agent", "Google Chrome", "google-chrome"),
            ("libreoffice-calc", "LibreOffice Calc", "libreoffice-calc"),
            ("org.mozilla.firefox", "Mozilla Firefox", "firefox"),
        ];
        let files = [
            "route.txt",
            "Letter to the Editor",
            "Editor notes.txt",
            "foot-notes",
            "Why Firefox matters",
            "draft - two",
        ];
        for (id, called, short) in apps {
            for file in files {
                for dash in ["—", "–", "-", "|"] {
                    let title = format!("{file} {dash} {called}");
                    assert_eq!(named(id, &title), format!("Workspace 2: {called} — {file}"));
                    let title = format!("{short} {dash} {file}");
                    assert_eq!(named(id, &title), format!("Workspace 2: {title}"));
                }
                assert_eq!(named(id, file), format!("Workspace 2: {short} — {file}"));
                assert_eq!(named("", file), format!("Workspace 2: {file}"));
            }
            assert_eq!(
                named(id, &short.to_uppercase()),
                format!("Workspace 2: {}", short.to_uppercase())
            );
            assert_eq!(named(id, " "), format!("Workspace 2: {short}"));
        }
        assert_eq!(named("", ""), "Workspace 2: A window");
    }

    #[test]
    fn a_window_in_the_agents_workspace_says_so_and_three_are_named_at_most() {
        assert_eq!(
            window_name(&window("Save?", crowbar_protocol::lever::AGENT_WORKSPACE)),
            "Agent’s workspace: Editor — Save?"
        );
        let long = window(&format!("{} — Editor", "long ".repeat(30)), 1);
        assert!(window_names(&[long])[0].starts_with("Workspace 1: Editor — long"));
        let many: Vec<_> = ["1", "2", "2", "3", "4"].map(|id| window(id, 1)).into();
        let names = ["1", "2", "3"].map(|id| format!("Workspace 1: Editor — {id}"));
        assert_eq!(window_names(&many), names);
    }
}
