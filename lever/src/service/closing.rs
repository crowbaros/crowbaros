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

    fn is_about(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Archive(a) | Self::Delete(a), Self::Archive(b) | Self::Delete(b)) => a == b,
            _ => self.project() == other.project(),
        }
    }
}

pub(super) enum Ends {
    ByItself,
    Losing(BTreeSet<String>),
}

pub(super) struct Closing {
    pub(super) end: End,
    ends: Option<Ends>,
    pub(super) peer: u64,
    threads: Vec<String>,
    known: BTreeSet<String>,
    left: BTreeSet<String>,
    windows: Vec<DesktopWindow>,
    asked: bool,
    since: Instant,
    gone: Option<Instant>,
    look_after: Instant,
    prompt_closed: Option<Instant>,
    paused: bool,
    told: BTreeMap<String, WindowsClosing>,
}

#[derive(Default)]
pub(super) struct Open {
    pub(super) waited: Vec<DesktopWindow>,
    pub(super) left: Vec<DesktopWindow>,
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
        self.windows.iter().map(|window| window.id.clone()).collect()
    }

    pub(super) fn revision(&self) -> String {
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
        self.gone = open.is_empty().then(|| self.gone.unwrap_or(now));
        self.windows = open;
    }

    fn note(&mut self, open: Option<Vec<DesktopWindow>>, now: Instant, times: Times) -> Vec<String> {
        if let Some(open) = open {
            self.see(open, now);
        }
        self.paused |= self.pauses_at(times).is_some_and(|at| at <= now);
        let closing_down = self.gone.is_some() && !self.paused;
        if closing_down || self.tells_at(times).is_some_and(|at| now < at) {
            return Vec::new();
        }
        let says = self.says();
        let mut told: BTreeMap<String, WindowsClosing> = self
            .windows
            .iter()
            .filter_map(|window| Some((window.thread.clone()?, says.clone())))
            .collect();
        if told.is_empty() {
            told = self.told.keys().map(|thread| (thread.clone(), says.clone())).collect();
        }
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

    fn pauses_at(&self, times: Times) -> Option<Instant> {
        if self.paused || self.gone.is_some() {
            return None;
        }
        let long = self.since + times.pause_after;
        Some(self.prompt_closed.map_or(long, |at| long.min(at + times.tell_after)))
    }

    fn tells_at(&self, times: Times) -> Option<Instant> {
        if self.gone.is_some() || !self.told.is_empty() {
            return None;
        }
        let wait = if self.asked { times.tell_after } else { Duration::ZERO };
        Some(self.since + wait)
    }

    fn ends_at(&self, times: Times) -> Option<Instant> {
        let gone = self.gone.filter(|_| !self.paused)?;
        Some(self.look_after.max(gone + times.gone_for))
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

    pub(super) fn begin_end(&mut self, thread: &str, how: Ends) {
        let waits = |closing: &&mut Closing| closing.threads.iter().any(|id| id == thread);
        if let Some(closing) = self.waiting.iter_mut().find(waits) {
            closing.ends = Some(how);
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

    pub(super) fn look_again_later(&mut self) {
        let later = Instant::now() + self.times.look_again;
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

    fn add(&mut self, closing: Closing) {
        self.waiting.push(closing);
    }
}

impl Service {
    pub(super) fn looks_for_windows(&mut self) -> bool {
        self.fetch_fulcrum_snapshot().is_some() || self.fulcrum_is_gone()
    }

    pub(super) fn wait_for_windows(
        &mut self,
        peer: u64,
        end: End,
        threads: Vec<String>,
        log: &mut Log,
    ) -> Option<RequestOutcome> {
        let waits = threads.first().and_then(|thread| self.closings().of(thread));
        let looked = waits.is_some_and(|closing| closing.ends.is_some());
        let sure = looked || self.looks_for_windows();
        let found = self.windows_of(&threads).filter(|open| sure || !open.waited.is_empty());
        let Some(Open { waited: windows, left }) = found else {
            return Some(match end {
                End::Project { request: Some(key), .. } => {
                    error_outcome_for_request(ErrorCode::Refused, NOT_ANSWERING, &key)
                }
                _ => error_outcome(ErrorCode::Refused, NOT_ANSWERING),
            });
        };
        let mut lost = BTreeSet::new();
        let mut told = BTreeMap::new();
        for replaced in self.closings_mut().take(&threads) {
            self.show_as_it_was(&replaced);
            match replaced.ends {
                Some(Ends::Losing(windows)) => lost.extend(windows),
                Some(Ends::ByItself) => {}
                None if replaced.peer == peer && replaced.end.is_about(&end) => {}
                None => self.tell(replaced.peer, replaced.kept()),
            }
            told.extend(replaced.told);
        }
        let ask: Vec<DesktopWindow> = windows
            .iter()
            .filter(|window| !lost.contains(&window.id))
            .cloned()
            .collect();
        if ask.is_empty() {
            return None;
        }
        let asked = sure && self.ask_windows_to_close(&ask);
        let count = windows.len();
        let _ = log.write(
            Event::Harness,
            &format!("the end of {} waits for {count} window(s), asked={asked}", threads[0]),
        );
        let now = Instant::now();
        let mut closing = Closing {
            end,
            ends: None,
            peer,
            threads,
            known: windows.iter().map(|window| window.id.clone()).collect(),
            left: left.into_iter().map(|window| window.id).collect(),
            windows,
            asked,
            since: now,
            gone: None,
            look_after: now,
            prompt_closed: None,
            paused: false,
            told,
        };
        let times = self.closings().times;
        let changed = closing.note(None, now, times);
        let outcome = RequestOutcome {
            reply: Some(closing.waits().into()),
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
            self.show_as_it_was(&closing);
            self.tell(closing.peer, closing.kept());
        }
    }

    pub(super) fn show_as_it_was(&mut self, closing: &Closing) {
        self.defer_broadcasts(
            closing
                .told
                .keys()
                .map(|thread| thread_updated(thread, ThreadChange::default()))
                .collect::<Vec<_>>(),
        );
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
            asked: true,
            since: now,
            gone: None,
            look_after: now,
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
        closings.look_again_later();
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
