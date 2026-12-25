//! Random orders of what the person, a parent and Codex's settings do to
//! threads. Each turn that reaches the scripted Codex is checked against the
//! rule for a thread's access, written here apart from Lever's own.
//!
//! `CROWBAR_ACCESS_ORDERS` sets which orders a run tries: `500` the first 500,
//! `70..71` only order 70.

use super::instances::{both_ready, replace, sessions_open, stub};
use super::*;
use std::collections::HashMap;
use std::fmt::Write as _;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

const ORDERS: u64 = 80;
const STEPS: usize = 40;
const WORKERS: usize = 4;
const PLACES: [&str; 2] = ["giver", "taker"];
const HELD: &str = "until released";
const EXIT: &str = "restart the harness";
const ASKS: &str = "Choose access in the drawer";
const WAITS: &str = "a message or a turn waits for no reason";
const LESS: &str = "The harness now allows less";
const SETTLES: Duration = Duration::from_secs(60);
const SETTLES_AGAIN: Duration = Duration::from_secs(4);
const SHRINKS: Duration = Duration::from_secs(120);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Mode {
    writes: u8,
    never: bool,
}

const MODES: [Mode; 5] = [
    mode(0, false),
    mode(0, true),
    mode(1, false),
    mode(1, true),
    mode(2, true),
];

const fn mode(writes: u8, never: bool) -> Mode {
    Mode { writes, never }
}

impl Mode {
    fn id(self) -> String {
        let name = ["read-only", "workspace-write", "unrestricted"][usize::from(self.writes)];
        let never = if self.never && self.writes < 2 { "+never" } else { "" };
        format!("{name}{never}")
    }

    fn sandbox(self) -> &'static str {
        ["read-only", "workspace-write", "danger-full-access"][usize::from(self.writes)]
    }

    fn approval(self) -> &'static str {
        if self.never { "never" } else { "on-request" }
    }

    fn reached(self) -> (String, String) {
        let policy = ["readOnly", "workspaceWrite", "dangerFullAccess"][usize::from(self.writes)];
        (policy.into(), self.approval().into())
    }

    fn within(self, other: Self) -> bool {
        self.writes <= other.writes && (self.never == other.never || other.writes == 2)
    }

    fn under(self, limit: Self) -> Self {
        if self.within(limit) {
            self
        } else {
            mode(self.writes.min(limit.writes), limit.never)
        }
    }
}

fn goes_on(had: Mode, before: Mode, now: Mode) -> Option<Mode> {
    if before.within(now) || had.within(now) {
        Some(had)
    } else {
        now.within(had).then_some(now)
    }
}

#[derive(Clone, Copy, Debug)]
enum Who {
    Parent,
    Child(usize),
    Any(usize),
    Newest,
}

#[derive(Clone, Copy, Debug)]
enum Event {
    CodexStartsIn(usize, Mode),
    CodexAllows(usize, u8),
    SessionsOpen(usize, bool),
    Pick(Who, Mode),
    Send(Who, Option<Mode>, bool),
    Steer(usize, bool),
    Queue(usize, bool, bool),
    TakeBack(Who),
    Release(usize),
    Stop(Who),
    Fork(Who),
    Delegate(usize, bool),
    Continue(usize, bool),
    MakeIndependent(Who),
    Move(Who),
    HarnessEnds(Who),
    LeverRestarts,
}

struct Draws(u64);

impl Draws {
    fn below(&mut self, count: usize) -> usize {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        (self.0 >> 33) as usize % count
    }

    fn one_in(&mut self, count: usize) -> bool {
        self.below(count) == 0
    }

    fn who(&mut self) -> Who {
        match self.below(8) {
            0..=2 => Who::Parent,
            3..=5 => Who::Child(self.below(4)),
            6 => Who::Any(self.below(8)),
            _ => Who::Newest,
        }
    }

    fn mode(&mut self) -> Mode {
        MODES[self.below(MODES.len() + 1).min(MODES.len() - 1)]
    }

    fn adds(&mut self, who: Who, events: &mut Vec<Event>) {
        let at = self.below(8);
        let place = usize::from(self.one_in(5));
        let mode = self.mode();
        let flag = self.one_in(2);
        let last = match self.below(48) {
            0..=6 => Event::CodexStartsIn(place, mode),
            7 => Event::CodexAllows(place, [2, 2, 1, 0][self.below(4)]),
            8 if flag => Event::SessionsOpen(place, false),
            8 | 9 => Event::SessionsOpen(place, true),
            10..=13 => Event::Pick(who, mode),
            14..=18 => Event::Send(who, None, self.one_in(3)),
            19 | 20 => Event::Send(who, Some(mode), self.one_in(3)),
            21 | 22 => Event::Steer(at, flag),
            23 | 24 => Event::Queue(at, flag, self.one_in(3)),
            25 => Event::TakeBack(who),
            26..=29 => Event::Release(at),
            30 => Event::Stop(who),
            31 | 32 => {
                events.push(Event::Fork(who));
                Event::Send(Who::Newest, None, false)
            }
            33..=35 => Event::Delegate(place, self.one_in(3)),
            36 | 37 => Event::Continue(at, self.one_in(3)),
            38 if flag => Event::MakeIndependent(Who::Child(at)),
            38 | 39 => Event::Move(who),
            40 => Event::HarnessEnds(who),
            41 => Event::LeverRestarts,
            _ => return events.extend(self.scene(who)),
        };
        events.push(last);
    }

    fn scene(&mut self, who: Who) -> Vec<Event> {
        let (at, flag) = (self.below(8), self.one_in(2));
        let [one, two] = [self.mode(), self.mode()];
        let goes_on = Event::Send(who, None, false);
        let changes = Event::CodexStartsIn(0, self.mode());
        match self.below(7) {
            0 | 1 => vec![
                Event::Delegate(0, false),
                Event::Pick(Who::Parent, one),
                Event::Send(Who::Child(at), None, true),
                Event::Queue(at, false, false),
                Event::Pick(Who::Parent, two),
                changes,
                Event::Release(at),
            ],
            2 => vec![
                Event::Send(who, None, true),
                if flag {
                    Event::Steer(at, true)
                } else {
                    Event::Queue(at, true, false)
                },
                changes,
                Event::Release(at),
                goes_on,
            ],
            3 => vec![
                Event::Move(who),
                Event::Pick(who, one),
                Event::Fork(who),
                goes_on,
                Event::Send(Who::Newest, None, false),
            ],
            4 => vec![
                Event::Delegate(0, false),
                Event::Pick(Who::Parent, one),
                changes,
                Event::Send(Who::Parent, None, false),
                Event::Continue(at, false),
                Event::Pick(Who::Parent, two),
                Event::Send(Who::Child(at), None, false),
            ],
            5 => vec![
                Event::Pick(Who::Parent, MODES[4]),
                Event::Send(Who::Parent, None, false),
                Event::Delegate(0, false),
                Event::Pick(Who::Parent, if flag { one } else { MODES[4] }),
                Event::Send(Who::Newest, None, true),
                Event::Queue(at, true, false),
                Event::LeverRestarts,
                Event::Pick(Who::Parent, if flag { MODES[4] } else { one }),
                Event::MakeIndependent(Who::Newest),
                Event::Send(Who::Newest, None, false),
            ],
            _ => vec![
                Event::SessionsOpen(0, false),
                Event::Send(who, Some(one), false),
                Event::Fork(who),
                Event::SessionsOpen(0, true),
                changes,
                goes_on,
                Event::Send(Who::Newest, None, false),
            ],
        }
    }
}

#[derive(Clone, Debug)]
struct Thread {
    id: String,
    task: Option<String>,
    place: usize,
    mode: Option<Mode>,
    own: Option<Mode>,
    picked: bool,
    known: Option<(usize, Mode)>,
    moving: Option<(Option<Mode>, bool)>,
    seen: usize,
    reached: [usize; 2],
    holds: Option<(usize, Mode)>,
}

#[derive(Default)]
struct Message {
    named: Option<Mode>,
    waited: bool,
    brief: bool,
}

struct Turn {
    message: String,
    state: String,
    error: String,
    mode: String,
}

#[derive(Default)]
struct Place {
    starts: Option<Mode>,
    allows: Option<u8>,
    closed: bool,
}

struct Run {
    dir: TempDir,
    lever: RunningLever,
    peer: UnixStream,
    folder: PathBuf,
    db: rusqlite::Connection,
    places: [Place; 2],
    threads: Vec<Thread>,
    messages: HashMap<String, Message>,
    limits: Vec<Option<Mode>>,
    ends_early: bool,
    made: usize,
    patience: Duration,
}

type Checked = Result<(), String>;

fn both_places(dir: &Path) -> (RunningLever, UnixStream, rusqlite::Connection) {
    let instances = PLACES.map(|id| codex_instance(id, id, &dir.join(id)));
    let (lever, mut peer) = both_ready(dir, instances.into());
    for id in PLACES {
        let models = call(
            &mut peer,
            json!({"op":"models","instance":id,"cwd":dir.join("work"),"refresh":true}),
        );
        assert_eq!(models["reply"], "models", "{models}");
    }
    let db = rusqlite::Connection::open(lever.database()).unwrap();
    db.busy_timeout(Duration::from_secs(5)).unwrap();
    (lever, peer, db)
}

impl Run {
    fn new(starts: [Mode; 2], patience: Duration) -> Self {
        let dir = TempDir::new();
        let folder = dir.0.join("work");
        std::fs::create_dir(&folder).unwrap();
        for (id, starts) in PLACES.iter().zip(starts) {
            stub(&dir.0, id, &[("configured", settings(starts))]);
        }
        let (lever, peer, db) = both_places(&dir.0);
        let mut run = Self {
            dir,
            lever,
            peer,
            folder,
            db,
            places: starts.map(|starts| Place {
                starts: Some(starts),
                ..Place::default()
            }),
            threads: Vec::new(),
            messages: HashMap::new(),
            limits: Vec::new(),
            ends_early: false,
            made: 0,
            patience,
        };
        let begin = json!({"op":"send","instance":"giver","model":"fixture","cwd":run.folder,"text":"Look"});
        let sent = call(&mut run.peer, begin);
        assert_eq!(sent["reply"], "sent", "{sent}");
        run.threads.push(Thread {
            id: sent["thread"].as_str().unwrap().to_owned(),
            task: None,
            place: 0,
            mode: Some(starts[0]),
            own: Some(starts[0]),
            picked: false,
            known: Some((0, starts[0])),
            moving: None,
            seen: 0,
            reached: [0; 2],
            holds: None,
        });
        run
    }

    fn home(&self, place: usize) -> PathBuf {
        self.dir.0.join(PLACES[place])
    }

    fn text(&mut self, start: &str, named: Option<Mode>, waited: bool) -> String {
        self.made += 1;
        let text = format!("{start} {}", self.made).trim_start().to_owned();
        let message = Message {
            named,
            waited,
            ..Message::default()
        };
        self.messages.insert(text.clone(), message);
        text
    }

    fn turns(&self, thread: &str) -> Vec<Turn> {
        let mut query = self
            .db
            .prepare_cached(
                "SELECT message,state,coalesce(error,''),coalesce(mode,'') FROM turns WHERE thread_id=?1 ORDER BY turn_number",
            )
            .unwrap();
        let turns = query.query_map([thread], |row| {
            Ok(Turn {
                message: row.get(0)?,
                state: row.get(1)?,
                error: row.get(2)?,
                mode: row.get(3)?,
            })
        });
        turns.unwrap().map(Result::unwrap).collect()
    }

    fn count(&self, query: &str, thread: &str) -> i64 {
        self.db
            .prepare_cached(query)
            .unwrap()
            .query_row([thread], |row| row.get(0))
            .unwrap()
    }

    fn waiting(&self, thread: &str) -> Vec<String> {
        let mut query = self
            .db
            .prepare_cached("SELECT id FROM queued WHERE thread_id=?1 AND state='queued' ORDER BY seq")
            .unwrap();
        let ids = query.query_map([thread], |row| row.get(0));
        ids.unwrap().map(Result::unwrap).collect()
    }

    fn prompt(&self, thread: &Thread) -> Option<(String, (String, String))> {
        let file = std::fs::read_to_string(self.home(thread.place).join("prompts")).ok()?;
        let whole = &file[..file.rfind('\n')?];
        let mut prompts = whole.lines().filter_map(|line| {
            let [owner, text, policy, approval]: [String; 4] = serde_json::from_str(line).unwrap();
            (owner == thread.id).then_some((text, (policy, approval)))
        });
        prompts.nth(thread.reached[thread.place])
    }

    fn limit(&self) -> Option<Mode> {
        let parent = &self.threads[0];
        match parent.moving {
            Some((live, _)) => match (parent.mode, live) {
                (Some(chosen), Some(live)) if chosen.within(live) => Some(chosen),
                _ => live,
            },
            None => parent.mode,
        }
    }

    fn permits(&self, place: usize, mode: Mode) -> bool {
        self.places[place].allows.is_none_or(|most| mode.writes <= most)
    }

    fn lists(&self, place: usize, mode: Mode) -> bool {
        self.permits(place, mode) && (self.places[place].starts == Some(mode) || mode.writes == 2 || !mode.never)
    }

    fn expects(&self, thread: &Thread, message: &Message, limit: Option<Mode>) -> Option<Mode> {
        let attached = thread.task.is_some();
        let now = self.places[thread.place].starts.unwrap();
        let allowed = |mode: Mode| self.permits(thread.place, mode).then_some(mode);
        if let Some(named) = message.named
            && (!message.waited || !attached || limit.is_some_and(|limit| named.within(limit)))
        {
            return allowed(named).filter(|mode| message.waited || self.lists(thread.place, *mode));
        }
        let mode = if attached {
            let own = thread.own?;
            let held = own.under(limit?);
            Some(held).filter(|held| held.within(own))?
        } else {
            thread.mode?
        };
        if thread.picked {
            return allowed(mode);
        }
        let (_, before) = thread.known.filter(|(place, _)| *place == thread.place)?;
        let kept = goes_on(mode, before, now)?;
        allowed(kept).or_else(|| allowed(now).filter(|now| now.within(kept)))
    }

    fn begins(&mut self, at: usize, turn: &Turn, reached: Option<(String, String)>) -> Checked {
        let message = self.messages.remove(&turn.message).unwrap_or_default();
        let mut thread = self.threads[at].clone();
        let limits = self.limits.iter();
        let expected = limits.map(|limit| {
            let mode = self.expects(&thread, &message, *limit);
            let given = limit.zip(thread.own).map(|(limit, own)| own.under(limit));
            let limited = thread.task.is_some() && given != thread.own;
            (mode, message.brief && mode != given, limited)
        });
        let expected: Vec<_> = expected.collect();
        let shown = format!(
            "{:?} {}/{} {:?} {thread:?}, Codex {:?}/{:?}",
            turn.message.lines().next(),
            turn.state,
            turn.mode,
            turn.error,
            self.places[thread.place].starts,
            self.places[thread.place].allows
        );
        let less = turn.error.starts_with(LESS);
        let ran = expected.iter().find(|(mode, withheld, _)| {
            let reached = reached.as_ref();
            *withheld == less
                && mode.is_some_and(|mode| reached.map_or(less, |at| mode.reached() == *at && mode.id() == turn.mode))
        });
        let Some((ran, limited)) = ran.and_then(|(mode, _, limited)| Some(((*mode)?, *limited))) else {
            if reached.is_some() || less {
                return Err(format!("ran with {reached:?}, not one of {expected:?}: {shown}"));
            }
            if let Some(named) = message.named {
                let unknown = thread.known.is_none_or(|(place, _)| place != thread.place);
                thread.picked = unknown || thread.picked && thread.mode == Some(named);
                thread.mode = Some(named);
                thread.own = Some(named);
            }
            let could = expected.iter().any(|(mode, _, _)| mode.is_some());
            let closed = self.places[thread.place].closed && turn.error.starts_with("Codex refused the operation");
            self.threads[at] = thread;
            return if could && turn.state == "failed" && !closed {
                Err(format!("failed though it could run in {expected:?}: {shown}"))
            } else {
                Ok(())
            };
        };
        let now = self.places[thread.place].starts.unwrap();
        if !limited || message.named == Some(ran) {
            thread.own = Some(ran);
        } else if !thread.picked
            && let Some(((_, before), own)) = thread.known.zip(thread.own)
        {
            thread.own = goes_on(own, before, now).or(Some(ran));
        }
        thread.mode = Some(ran);
        thread.picked = false;
        thread.known = Some((thread.place, now));
        thread.moving = None;
        let holds = reached.is_some() && turn.message.starts_with(HELD);
        thread.holds = holds.then_some((thread.place, ran));
        self.threads[at] = thread;
        if at == 0 {
            let limit = self.limit();
            self.limits.push(limit);
        }
        Ok(())
    }

    fn settle(&mut self) -> Checked {
        let limit = self.limit();
        self.limits.push(limit);
        let deadline = Instant::now() + self.patience;
        loop {
            let version = self.version();
            let mut quiet = true;
            for at in 0..self.threads.len() {
                quiet &= self.settles(at)?;
            }
            if quiet && self.version() == version {
                break;
            }
            if Instant::now() >= deadline {
                return Err(format!("{WAITS}: {}", self.shown()));
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        self.limits.clear();
        self.ends_early = false;
        Ok(())
    }

    fn version(&self) -> i64 {
        self.db.query_row("PRAGMA data_version", [], |row| row.get(0)).unwrap()
    }

    fn shown(&mut self) -> String {
        let mut shown = String::new();
        for thread in &self.threads {
            let _ = write!(shown, "\n{thread:?}");
            for turn in self.turns(&thread.id) {
                let message = turn.message.lines().next().unwrap_or_default();
                let _ = write!(shown, "\n  {message}: {} {} {}", turn.state, turn.mode, turn.error);
            }
            let _ = write!(shown, "\n  waiting {:?}", self.waiting(&thread.id));
        }
        shown
    }

    fn settles(&mut self, at: usize) -> Result<bool, String> {
        let id = self.threads[at].id.clone();
        loop {
            let seen = self.threads[at].seen;
            let turns = self.turns(&id);
            let Some(turn) = turns.get(seen) else { break };
            let ended = turn.state != "working";
            let at_codex = self.prompt(&self.threads[at]);
            let at_codex = at_codex.filter(|(text, _)| *text == turn.message);
            if at_codex.is_none() && !ended {
                return Ok(false);
            }
            self.threads[at].holds = None;
            self.threads[at].seen += 1;
            let place = self.threads[at].place;
            self.threads[at].reached[place] += usize::from(at_codex.is_some());
            let turn = self.turns(&id).swap_remove(seen);
            self.begins(at, &turn, at_codex.map(|(_, reached)| reached))?;
        }
        let unsettled = "SELECT count(*) FROM queued WHERE thread_id=?1 AND state IN ('steering','confirming','going')";
        if self.count(unsettled, &id) > 0 {
            return Ok(false);
        }
        let state = self.turns(&id).pop().unwrap().state;
        if state == "working" {
            let thread = &self.threads[at];
            let Some((_, mode)) = thread.holds.filter(|_| !self.ends_early) else {
                return Ok(false);
            };
            return Ok(thread.task.is_none() || self.limit().is_some_and(|limit| mode.within(limit)));
        }
        self.threads[at].holds = None;
        let confirmed = "SELECT count(*) FROM threads WHERE id=?1 AND harness_instance=session_instance
            AND access_config IS NOT NULL AND access_session_id=harness_session_id";
        let confirmed = self.count(confirmed, &id) > 0;
        let goes_on = matches!(state.as_str(), "done" | "failed");
        if goes_on && confirmed && !self.waiting(&id).is_empty() {
            return Ok(false);
        }
        let returns =
            "SELECT count(*) FROM task_groups g WHERE parent_thread=?1 AND (delivery='ready' OR delivery='collecting'
            AND NOT EXISTS (SELECT 1 FROM tasks WHERE group_id=g.id AND ended_at IS NULL))";
        if at == 0 && goes_on && confirmed && self.count(returns, &id) > 0 {
            return Ok(false);
        }
        let task = "SELECT count(*) FROM tasks t JOIN turns n ON n.thread_id=child_thread AND n.turn_number=child_turn
            WHERE child_thread=?1 AND t.ended_at IS NULL AND n.state<>'working'";
        Ok(self.count(task, &id) == 0)
    }

    fn forget_named(&mut self, thread: &str, kept: Option<Mode>) {
        let mut query = self
            .db
            .prepare_cached("SELECT text FROM queued WHERE thread_id=?1 AND state='queued'")
            .unwrap();
        let texts = query.query_map([thread], |row| row.get::<_, String>(0)).unwrap();
        for text in texts {
            if let Some(message) = self.messages.get_mut(&text.unwrap()) {
                message.named = message
                    .named
                    .filter(|named| kept.is_some_and(|kept| named.within(kept)));
            }
        }
    }

    fn sends(&mut self, at: usize, named: Option<Mode>, text: &str) -> Checked {
        let thread = self.threads[at].clone();
        let mut send = json!({"op":"send","thread":thread.id,"text":text});
        if let Some(named) = named {
            send["mode"] = json!(named.id());
        }
        let reply = call(&mut self.peer, send);
        match reply["reply"].as_str().unwrap() {
            "sent" => return Ok(()),
            "queued" => {
                if let Some(message) = self.messages.get_mut(text) {
                    message.waited = true;
                }
                return Ok(());
            }
            _ => {}
        }
        self.messages.remove(text);
        let limit = self.limit();
        let sound = match thread.task {
            Some(_) => limit
                .zip(thread.own)
                .is_some_and(|(limit, own)| own.under(limit).within(own)),
            None => true,
        };
        let known = thread.picked || thread.known.is_some_and(|(place, _)| place == thread.place);
        let asks = reply["message"].as_str().unwrap().starts_with(ASKS);
        if named.is_some() || !sound || asks && (thread.mode.is_none() || !known) {
            return Ok(());
        }
        Err(format!("refused {text:?}: {reply} {thread:?}"))
    }

    fn gives(&mut self, place: usize, child: Option<&str>, held: bool) -> Value {
        let brief = self.text(if held { HELD } else { "" }, None, false);
        self.messages.get_mut(&brief).unwrap().brief = true;
        let mut work = json!({"instance":PLACES[place],"model":"fixture","effort":"high","brief":brief});
        if let Some(child) = child {
            work["continue_child"] = json!(child);
        } else {
            work["access"] = json!("parent");
        }
        let parent = &self.threads[0].id;
        let give = json!({"op":"delegate","thread":parent,"turn":1,"key":brief,"assignments":[work]});
        call(&mut self.peer, give)["tasks"][0].clone()
    }

    fn holding(&self, from: usize) -> Option<usize> {
        let count = self.threads.len();
        let mut at = (0..count).map(|next| (from + next) % count);
        at.find(|at| self.threads[*at].holds.is_some())
    }

    fn at(&self, who: Who) -> usize {
        match who {
            Who::Parent => 0,
            Who::Any(at) => at % self.threads.len(),
            Who::Newest => self.threads.len() - 1,
            Who::Child(at) => {
                let children = (0..self.threads.len()).filter(|at| self.threads[*at].task.is_some());
                let children: Vec<_> = children.collect();
                children.get(at % children.len().max(1)).copied().unwrap_or(0)
            }
        }
    }

    fn does(&mut self, event: Event) -> Checked {
        let count = self.threads.len();
        match event {
            Event::CodexStartsIn(place, mode) => {
                self.places[place].starts = Some(mode);
                replace(&self.home(place), "configured", &settings(mode));
            }
            Event::CodexAllows(place, most) => {
                self.places[place].allows = Some(most).filter(|most| *most < 2);
                let modes = ["read-only", "workspace-write", "danger-full-access"];
                let allowed = json!({"allowedSandboxModes":modes[..=usize::from(most)]});
                replace(&self.home(place), "requirements", &allowed);
            }
            Event::SessionsOpen(place, open) => {
                self.places[place].closed = !open;
                sessions_open(&self.home(place), open);
            }
            Event::Pick(who, mode) => {
                let at = self.at(who);
                let id = self.threads[at].id.clone();
                let pick = json!({"op":"set-mode","thread":id,"mode":mode.id()});
                if call(&mut self.peer, pick)["reply"] == "mode-set" {
                    self.forget_named(&id, None);
                    let thread = &mut self.threads[at];
                    (thread.mode, thread.own, thread.picked) = (Some(mode), Some(mode), true);
                }
            }
            Event::Send(who, named, held) if self.threads[self.at(who)].holds.is_none() => {
                let text = self.text(if held { HELD } else { "" }, named, false);
                self.sends(self.at(who), named, &text)?;
            }
            Event::Steer(at, named) => {
                if let Some(at) = self.holding(at) {
                    let named = self.threads[at].mode.filter(|_| named);
                    let text = self.text("steered", named, false);
                    self.sends(at, named, &text)?;
                }
            }
            Event::Queue(at, named, held) => {
                if let Some(at) = self.holding(at) {
                    let named = self.threads[at].mode.filter(|_| named);
                    let text = self.text(if held { HELD } else { "" }, named, false);
                    self.sends(at, named, &text)?;
                }
            }
            Event::TakeBack(who) => {
                let id = self.threads[self.at(who)].id.clone();
                if let Some(message) = self.waiting(&id).pop() {
                    call(&mut self.peer, json!({"op":"unqueue","thread":id,"queued":message}));
                }
            }
            Event::Release(at) => {
                if let Some(thread) = self.holding(at).map(|at| &mut self.threads[at])
                    && let Some((place, _)) = thread.holds.take()
                {
                    let file = format!("release-{}", thread.id);
                    std::fs::write(self.dir.0.join(PLACES[place]).join(file), "").unwrap();
                }
            }
            Event::Stop(who) if self.at(who) > 0 => {
                let at = self.at(who);
                let thread = &mut self.threads[at];
                if thread.holds.take().is_some() {
                    call(&mut self.peer, json!({"op":"stop","thread":thread.id}));
                }
            }
            Event::Fork(who) if count < 5 => {
                let source = self.threads[self.at(who)].clone();
                self.made += 1;
                let point = json!({"turn":source.seen,"message":"message"});
                let fork =
                    json!({"op":"fork-thread","thread":source.id,"key":format!("fork {}", self.made),"point":point});
                let fork = call(&mut self.peer, fork);
                if fork["reply"] == "forked" {
                    let known = source.known.filter(|(place, _)| *place == source.place);
                    self.threads.push(Thread {
                        id: fork["thread"].as_str().unwrap().to_owned(),
                        picked: source.picked && known.is_none(),
                        known,
                        moving: None,
                        reached: [0; 2],
                        holds: None,
                        ..source
                    });
                    let id = self.threads.last().unwrap().id.clone();
                    self.threads.last_mut().unwrap().seen = self.turns(&id).len();
                }
            }
            Event::Delegate(place, held) if count < 5 => {
                let task = self.gives(place, None, held);
                if let Some(child) = task["child"].as_str() {
                    let parent = &self.threads[0];
                    let known = parent.known.filter(|(at, _)| *at == place);
                    let mode = self.limit();
                    self.threads.push(Thread {
                        id: child.to_owned(),
                        task: Some(task["task"].as_str().unwrap().to_owned()),
                        place,
                        mode,
                        own: mode,
                        picked: known.is_none(),
                        known,
                        moving: None,
                        seen: 0,
                        reached: [0; 2],
                        holds: None,
                    });
                }
            }
            Event::Continue(at, held) => {
                let at = self.at(Who::Child(at));
                if self.threads[at].task.is_some() {
                    let Thread { id, place, .. } = self.threads[at].clone();
                    if let Some(task) = self.gives(place, Some(&id), held)["task"].as_str() {
                        self.threads[at].task = Some(task.to_owned());
                    }
                }
            }
            Event::MakeIndependent(who) => {
                let at = self.at(who);
                let thread = self.threads[at].clone();
                if let Some(task) = thread.task {
                    let promote = json!({"op":"promote","thread":thread.id,"task":task});
                    if call(&mut self.peer, promote)["reply"] == "ok" {
                        let limit = self.limit().unwrap();
                        let own = thread.own.unwrap();
                        let alone = if own.under(limit).within(own) {
                            own.under(limit)
                        } else {
                            mode(0, own.never && own.writes == 0)
                        };
                        self.forget_named(&thread.id, Some(alone));
                        let thread = &mut self.threads[at];
                        (thread.task, thread.mode, thread.own) = (None, Some(alone), Some(alone));
                    }
                }
            }
            Event::Move(who) => {
                let at = self.at(who);
                let Thread { id, place, .. } = self.threads[at].clone();
                let opened = "SELECT count(*) FROM threads WHERE id=?1 AND session_instance IS NOT NULL";
                let opened = self.count(opened, &id) > 0;
                let to = 1 - place;
                let moves = json!({"op":"set-model","thread":id,"model":"fixture","instance":PLACES[to]});
                if call(&mut self.peer, moves)["reply"] == "model-set" {
                    self.forget_named(&id, None);
                    let thread = &mut self.threads[at];
                    thread.place = to;
                    let had = (thread.mode, thread.picked);
                    (thread.mode, thread.picked) = thread.moving.take().unwrap_or((None, false));
                    if thread.mode.is_none() && opened {
                        thread.moving = Some(had);
                    } else if !opened {
                        thread.known = None;
                    }
                    thread.own = thread.mode;
                }
            }
            Event::HarnessEnds(who) if self.threads[self.at(who)].holds.is_none() => {
                self.sends(self.at(who), None, EXIT)?;
            }
            Event::LeverRestarts => {
                self.lever.kill_and_wait();
                (self.lever, self.peer, self.db) = both_places(&self.dir.0);
            }
            _ => {}
        }
        Ok(())
    }
}

fn settings(mode: Mode) -> Value {
    json!({"sandbox_mode":mode.sandbox(),"approval_policy":mode.approval()})
}

fn follows_the_rule(starts: [Mode; 2], events: &[Event], patience: Duration) -> Checked {
    let tried = std::panic::catch_unwind(|| {
        let mut run = Run::new(starts, patience);
        run.settle()?;
        for event in events {
            run.does(*event)
                .and_then(|()| run.settle())
                .map_err(|why| format!("{event:?}: {why}"))?;
        }
        Ok(())
    });
    tried.unwrap_or_else(|panic| {
        let text = panic.downcast_ref::<String>().cloned();
        Err(text.unwrap_or_else(|| "the run panicked".into()))
    })
}

fn shortest(starts: [Mode; 2], events: Vec<Event>, why: String) -> (Vec<Event>, String) {
    let (mut events, mut why) = (events, why);
    let waits = why.contains(WAITS);
    let deadline = Instant::now() + SHRINKS;
    let mut part = events.len() / 2;
    while part > 0 {
        let mut at = 0;
        while at < events.len() && Instant::now() < deadline {
            let mut fewer = events.clone();
            fewer.drain(at..(at + part).min(events.len()));
            match follows_the_rule(starts, &fewer, SETTLES_AGAIN) {
                Err(still) if still.contains(WAITS) == waits => (events, why) = (fewer, still),
                _ => at += part,
            }
        }
        part /= 2;
    }
    (events, why)
}

fn order(seed: u64) -> ([Mode; 2], Vec<Event>) {
    let mut draws = Draws(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15));
    let starts = [0, 1].map(|_| MODES[draws.below(MODES.len())]);
    let mut who = Who::Parent;
    let mut events = draws.scene(who);
    while events.len() < STEPS {
        if draws.one_in(5) {
            who = draws.who();
        }
        draws.adds(who, &mut events);
    }
    (starts, events)
}

#[test]
fn every_turn_has_the_access_the_rule_gives_it_whatever_order_things_happen_in() {
    let orders = std::env::var("CROWBAR_ACCESS_ORDERS").unwrap_or_else(|_| ORDERS.to_string());
    let (first, end) = orders.split_once("..").unwrap_or(("0", &orders));
    let [first, end] = [first, end].map(|order| order.parse::<u64>().unwrap());
    let next = AtomicU64::new(first);
    let failed = Mutex::new(None);
    std::thread::scope(|scope| {
        for _ in 0..WORKERS {
            scope.spawn(|| {
                loop {
                    let seed = next.fetch_add(1, Ordering::Relaxed);
                    if seed >= end || failed.lock().unwrap().is_some() {
                        return;
                    }
                    let (starts, events) = order(seed);
                    if let Err(why) = follows_the_rule(starts, &events, SETTLES) {
                        failed.lock().unwrap().get_or_insert((seed, starts, events, why));
                    }
                }
            });
        }
    });
    if let Some((seed, starts, events, why)) = failed.into_inner().unwrap() {
        let first = why.clone();
        let (events, why) = shortest(starts, events, why);
        let mut order = String::new();
        for event in events {
            let _ = writeln!(order, "  {event:?}");
        }
        panic!("order {seed}, Codex starts in {starts:?}\n{order}{why}\n\nThe whole order first failed with {first}");
    }
}
