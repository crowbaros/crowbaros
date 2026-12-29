//! Later-wait specs, schedule grid math, RFC 3339 timestamps, and event state.

use super::super::waits::EventMatcher;
use super::super::wire::{Broadcast, WAITS_SUBSCRIPTION, unix_now};
use super::clock::{Calendar, Clock};
use crate::mcp::MAX_WAIT_NOTE_BYTES;
use crate::store::{Store, WaitRecord};
use crate::sys::{self, PidFd};
use crowbar_protocol::lever::{Event as WireEvent, WaitWire};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use std::os::fd::RawFd;
use std::time::{Duration, Instant};

/// Most waits that outlast their turn one thread may have.
pub(super) const MAX_WAITS_PER_THREAD: usize = 8;
/// Most waits that outlast their turn on the machine.
pub(super) const MAX_WAITS: usize = 64;
/// Least time between two turns one wait starts.
pub(super) const MIN_TURN_GAP: Duration = Duration::from_secs(60);
/// Most turns one wait starts in an hour.
pub(super) const MAX_TURNS_PER_HOUR: usize = 12;
/// Least time between two times of a schedule.
pub(super) const MIN_EVERY_SECS: i64 = 5 * 60;
/// Furthest ahead a wait on the clock may be set.
pub(in crate::service) const MAX_AHEAD_SECS: i64 = 366 * 24 * 60 * 60;
/// Most bytes of a filter (`app_id`, `title`).
const MAX_FILTER_BYTES: usize = 256;
/// How often Lever tries again to watch a thread's windows when it could not.
pub(super) const WATCHER_RETRY: Duration = Duration::from_secs(2);
/// Longest Lever sleeps before it looks at the clock's waits again, so a
/// clock set forward does not make a schedule late.
pub(super) const CLOCK_LOOK: Duration = Duration::from_secs(60);
/// How long Lever waits before trying again a turn it could not start.
pub(super) const START_RETRY: Duration = Duration::from_secs(5);
/// How often Lever tries again to watch a wait's files when it could not.
/// A wait whose folder went is tried again at once, then this often.
pub(super) const FILES_RETRY: Duration = Duration::from_secs(5);

/// What a held wait is held for.
pub(super) const HELD_FOR_STOP: &str = "stop";
pub(super) const HELD_FOR_TOO_OFTEN: &str = "too-often";
/// A wait for once whose time passed, or whose process ended, while a Stop
/// held it. No hold lifts it: it is kept, and comes never, until it is ended.
pub(super) const HELD_PASSED: &str = "passed";

/// What one wait waits on, as parsed from its record.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum On {
    /// A window, a service, a notification, or a file.
    Event(EventMatcher),
    Process {
        pid: u32,
        start_time: Option<u64>,
        command: Option<String>,
    },
    Time,
}

pub(super) enum Unsaved {
    Event(Value),
    Hold { reason: &'static str, retry: Instant },
}

/// What Lever holds in memory for one wait.
pub(super) struct Live {
    pub(super) retry: bool,
    pub(super) thread_id: String,
    pub(super) on: On,
    pub(super) repeat: bool,
    /// Events up to this sequence number have been looked at.
    pub(super) seen_seq: u64,
    /// For a wait on a process, the process.
    pub(super) pidfd: Option<PidFd>,
    /// For a wait on a process, its end has been looked at: a process ends once.
    pub(super) came: bool,
    pub(super) unsaved: Option<Unsaved>,
    /// The turn this wait last started. For a wait on a file, what changes
    /// while that turn works adds nothing to it: the turn is already
    /// looking, and its own edits would start the next.
    pub(super) started_turn: Option<u64>,
    pub(super) event_ready_at: Instant,
}

#[derive(Default, PartialEq, Eq)]
pub(super) enum WaitLoad {
    #[default]
    Unread,
    Retry,
    Loaded,
}

/// Lever's waits that outlast their turn, as it watches them.
#[derive(Default)]
pub(in super::super) struct LaterWaits {
    pub(super) load: WaitLoad,
    pub(super) clock: Clock,
    pub(super) schedules_current: bool,
    pub(super) live: HashMap<String, Live>,
    /// When Lever last tried to watch a thread's windows for its waits.
    pub(super) watcher_tried: HashMap<String, Instant>,
    /// When Lever may next try to start a wait's turn it could not start.
    pub(super) start_retry: HashMap<String, Instant>,
    /// Waits with a match pending until their thread and the wait are ready.
    pub(super) pending: HashSet<String>,
    /// Threads the person stopped, until their next message: no wait is set
    /// on one, even by a subagent the Stop left working.
    pub(super) stopped: HashSet<String>,
    /// When Lever last tried, and failed, to watch a wait's files.
    pub(super) files_tried: HashMap<String, Instant>,
}

impl LaterWaits {
    pub(super) fn held(&self, record: &WaitRecord) -> bool {
        record.held.is_some()
            || self.stopped.contains(&record.thread_id) && !self.live.get(&record.id).is_some_and(|live| live.retry)
    }

    pub(super) fn refresh_zone(&mut self, log: &mut crate::log::Log) {
        if self.clock.refresh() {
            self.schedules_current = false;
            if let Err(error) = self.clock.zone() {
                let _ = log.write(crate::log::Event::Waits, error);
            }
        }
    }

    pub(super) fn schedule_pending(&self, record: &WaitRecord) -> bool {
        if pending_release(record).is_some() {
            return true;
        }
        match self.clock.zone_name() {
            Err(_) => calendar(record).is_some(),
            Ok(zone) => {
                !self.schedules_current && record.pending.is_none() && calendar(record).is_some_and(|c| c.zone != zone)
            }
        }
    }

    pub(in super::super) fn label(&self, record: &WaitRecord) -> String {
        self.clock.label(record, calendar(record).as_ref())
    }

    pub(in super::super) fn poll_fds(&self) -> Vec<RawFd> {
        // A process that ended stays readable: it is not looked at again.
        self.live
            .values()
            .filter(|live| !live.came)
            .filter_map(|live| live.pidfd.as_ref().map(PidFd::raw_fd))
            .collect()
    }

    /// A Stop holds the waits of the thread it stops, or of every thread.
    pub(in super::super) fn hold_for_stop(
        &mut self,
        store: &Store,
        thread_id: Option<&str>,
    ) -> Result<Vec<Broadcast>, String> {
        match thread_id {
            Some(tid) => {
                self.stopped.insert(tid.to_string());
            }
            None => {
                let threads: Vec<String> = self.live.values().map(|l| l.thread_id.clone()).collect();
                self.stopped.extend(threads);
                self.stopped.extend(store.waits_stopped_threads()?);
            }
        }
        let held = store.hold_waits(thread_id, HELD_FOR_STOP, unix_now())?;
        Ok(held
            .iter()
            .map(|record| {
                self.pending.remove(&record.id);
                self.start_retry.remove(&record.id);
                if let Some(live) = self.live.get_mut(&record.id) {
                    live.unsaved = None;
                }
                wait_event(record, "held", None, &self.clock)
            })
            .collect())
    }

    /// The threads with a wait on a file that outlasts its turn.
    pub(in super::super) fn file_threads(&self) -> HashSet<String> {
        self.live
            .values()
            .filter(|live| matches!(live.on, On::Event(EventMatcher::FileChanged { .. })))
            .map(|live| live.thread_id.clone())
            .collect()
    }

    /// Whether a wait on a service is set.
    pub(in super::super) fn has_service_wait(&self) -> bool {
        self.live
            .values()
            .any(|live| matches!(&live.on, On::Event(m) if m.is_service()))
    }

    /// The scopes of the project files the waits that outlast their turn hold.
    pub(in super::super) fn file_owners(&self) -> HashSet<String> {
        self.live
            .iter()
            .filter(|(_, live)| matches!(live.on, On::Event(EventMatcher::FileChanged { .. })))
            .map(|(id, _)| id.clone())
            .collect()
    }
}

pub(super) fn parse_on(record: &WaitRecord) -> Option<On> {
    let spec: Value = serde_json::from_str(&record.spec).ok()?;
    let text = |key: &str| spec.get(key).and_then(Value::as_str).map(str::to_string);
    match record.kind.as_str() {
        "window_opened" => Some(On::Event(EventMatcher::WindowOpened {
            id: text("id"),
            app_id: text("app_id"),
            title: text("title"),
        })),
        "window_closed" => Some(On::Event(EventMatcher::WindowClosed {
            id: text("id"),
            app_id: text("app_id"),
            title: text("title"),
        })),
        "service_started" => Some(On::Event(EventMatcher::ServiceStarted {
            service: text("service"),
        })),
        "service_failed" => Some(On::Event(EventMatcher::ServiceFailed {
            service: text("service"),
        })),
        "notification_arrived" => Some(On::Event(EventMatcher::NotificationArrived { app: text("app") })),
        "file_changed" => Some(On::Event(EventMatcher::FileChanged { path: text("path") })),
        "process_exited" => Some(On::Process {
            pid: u32::try_from(spec.get("pid")?.as_u64()?).ok()?,
            start_time: spec.get("start_time").and_then(Value::as_u64),
            command: text("command"),
        }),
        "time" => {
            if spec.get("retry").is_some() && super::retry::plan(record).is_none() {
                return None;
            }
            checked_note(spec.get("note")?).ok()?;
            record.next_at?;
            match timing(&spec)? {
                Timing::Once if !record.repeat => Some(On::Time),
                Timing::Interval(_) | Timing::Calendar(_) if record.repeat => Some(On::Time),
                _ => None,
            }
        }
        _ => None,
    }
}

pub(in super::super) fn wait_note(record: &WaitRecord) -> Option<String> {
    let spec: Value = serde_json::from_str(&record.spec).ok()?;
    checked_note(spec.get("note")?).ok().map(str::to_owned)
}

enum Timing {
    Once,
    Interval(i64),
    Calendar(Calendar),
}

fn timing(spec: &Value) -> Option<Timing> {
    match (spec.get("every").filter(|v| !v.is_null()), spec.get("calendar")) {
        (None, Some(_)) => Calendar::read(spec).map(Timing::Calendar),
        (Some(seconds), None) => {
            let every = seconds.as_i64()?;
            (MIN_EVERY_SECS..=MAX_AHEAD_SECS)
                .contains(&every)
                .then_some(Timing::Interval(every))
        }
        (None, None) => Some(Timing::Once),
        _ => None,
    }
}

pub(super) fn calendar(record: &WaitRecord) -> Option<Calendar> {
    if record.kind != "time" || !record.repeat {
        return None;
    }
    match timing(&serde_json::from_str(&record.spec).ok()?)? {
        Timing::Calendar(calendar) => Some(calendar),
        _ => None,
    }
}

pub(super) fn pending_release(record: &WaitRecord) -> Option<i64> {
    let lifted = record.lifted_at?;
    (record.kind == "time" && record.repeat && record.pending.is_none() && record.next_at? <= lifted).then_some(lifted)
}

pub(super) fn advance_time(record: &mut WaitRecord, now: i64, clock: &Clock) -> Result<(), String> {
    let spec = serde_json::from_str(&record.spec).map_err(|e| e.to_string())?;
    match timing(&spec) {
        Some(Timing::Calendar(mut calendar)) => calendar.advance(record, now, clock),
        Some(Timing::Interval(every)) => {
            let at = record.next_at.ok_or("The wait has no next time.")?;
            record.next_at = Some(next_after(at, every, now.max(at)));
            Ok(())
        }
        _ => Err("The wait has no schedule.".into()),
    }
}

/// A wait as the wire carries it.
pub(super) fn wait_wire(record: &WaitRecord, clock: &Clock) -> WaitWire {
    let calendar = calendar(record);
    WaitWire {
        retry_turn: super::retry::plan(record).map(|plan| plan.retry.turn),
        wait: record.id.clone(),
        thread: record.thread_id.clone(),
        on: record.kind.clone(),
        what: clock.label(record, calendar.as_ref()),
        calendar: calendar.map(|c| c.rule),
        jobs: Vec::new(),
        note: wait_note(record),
        repeat: record.repeat,
        held: record.held.clone(),
        next: record.next_at,
        set: record.created_at,
        turns: record.turns,
        came: record.pending.is_some(),
    }
}

pub(super) fn wait_event(record: &WaitRecord, state: &str, why: Option<&str>, clock: &Clock) -> Broadcast {
    wire_event(wait_wire(record, clock), state, why)
}

pub(super) fn wire_event(wait: WaitWire, state: &str, why: Option<&str>) -> Broadcast {
    Broadcast {
        thread_id: WAITS_SUBSCRIPTION.to_string(),
        message: WireEvent::Wait {
            state: state.to_string(),
            wait,
            why: why.map(str::to_string),
        }
        .into(),
    }
}

pub(super) fn state_of(record: &WaitRecord) -> &'static str {
    if record.held.is_some() { "held" } else { "waiting" }
}

/// Reads an RFC 3339 time with its offset, as `2026-12-05T09:00:00+01:00`
/// or `2026-12-05T08:00Z`, in seconds since 1970.
pub(super) fn parse_rfc3339(text: &str) -> Option<i64> {
    let t = text.trim();
    let num = |s: &str| -> Option<i64> {
        (!s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()))
            .then(|| s.parse().ok())
            .flatten()
    };
    let (date, rest) = t.split_at_checked(10)?;
    let mut date_parts = date.split('-');
    let (y, mo, d) = (
        num(date_parts.next()?)?,
        u32::try_from(num(date_parts.next()?)?).ok()?,
        u32::try_from(num(date_parts.next()?)?).ok()?,
    );
    if date_parts.next().is_some() {
        return None;
    }
    let days = sys::days_from_civil(y, mo, d)?;
    let rest = rest.strip_prefix(['T', 't', ' '])?;
    let (clock, offset) = if let Some(clock) = rest.strip_suffix(['Z', 'z']) {
        (clock, 0)
    } else {
        let at = rest.rfind(['+', '-'])?;
        let (clock, off) = rest.split_at(at);
        let sign = if off.starts_with('-') { -1 } else { 1 };
        let (oh, om) = off[1..].split_once(':')?;
        let (oh, om) = (num(oh)?, num(om)?);
        if oh > 23 || om > 59 {
            return None;
        }
        (clock, sign * (oh * 3600 + om * 60))
    };
    let clock = clock.split('.').next()?;
    let mut parts = clock.split(':');
    let h = num(parts.next()?)?;
    let mi = num(parts.next()?)?;
    let s = parts.next().map_or(Some(0), num)?;
    if parts.next().is_some() || h > 23 || mi > 59 || s > 60 {
        return None;
    }
    Some(days * 86_400 + h * 3600 + mi * 60 + s - offset)
}

pub(super) fn format_every(secs: i64) -> String {
    if secs % 3600 == 0 {
        let n = secs / 3600;
        if n == 1 {
            "Every hour".into()
        } else {
            format!("Every {n} hours")
        }
    } else {
        format!("Every {} minutes", secs / 60)
    }
}

fn window_what(prefix: &str, id: Option<&str>, app_id: Option<&str>, title: Option<&str>) -> String {
    let mut parts = Vec::new();
    if let Some(app) = app_id {
        parts.push(format!("app {app}"));
    }
    if let Some(title) = title {
        parts.push(format!("title with \"{title}\""));
    }
    if let Some(id) = id {
        parts.push(format!("window {id}"));
    }
    if parts.is_empty() {
        prefix.to_string()
    } else {
        format!("{prefix} ({})", parts.join(", "))
    }
}

/// What `set_wait` waits on, in words.
const SET_WAIT_KINDS: &str = "window_opened, window_closed, process_exited, service_started, service_failed, notification_arrived, file_changed, or time";

/// What a wait on a file waits on, in words.
pub(super) fn file_what(rel: Option<&str>) -> String {
    match rel {
        Some(path) => format!("{path} changes"),
        None => "A file in the project changes".to_string(),
    }
}

/// A `set_wait` call, checked.
#[derive(Debug)]
pub(super) struct NewWait {
    pub(super) kind: &'static str,
    pub(super) spec: Value,
    pub(super) what: String,
    pub(super) repeat: bool,
    pub(super) next_at: Option<i64>,
    pub(super) on: On,
}

fn checked_note(value: &Value) -> Result<&str, String> {
    let Some(note) = value.as_str() else {
        return Err("Write 'note' as text saying what to do when the wait comes.".into());
    };
    if note.len() > MAX_WAIT_NOTE_BYTES {
        return Err(format!("Shorten 'note' to at most {MAX_WAIT_NOTE_BYTES} UTF-8 bytes."));
    }
    if note.trim().is_empty() || !crate::mcp::visible_wait_note(note) {
        return Err("Write 'note' in visible text saying what to do when the wait comes.".into());
    }
    if crate::excerpts::is_harness_slash_command(note) {
        return Err("Start 'note' with what to do in words. A slash command could run when the wait comes.".into());
    }
    Ok(note)
}

pub(in super::super) fn parse_wait_note(args: &Value) -> Result<Option<&str>, String> {
    match args.get("note").filter(|note| !note.is_null()) {
        Some(value) => checked_note(value).map(Some),
        None if args.get("on").and_then(Value::as_str) == Some("time") => Err(
            "Add 'note' saying what to do when the time comes. It should make sense without the conversation.".into(),
        ),
        None => Ok(None),
    }
}

pub(super) fn parse_set_wait(args: &Value, now: i64, clock: &Clock) -> Result<NewWait, String> {
    let map = args
        .as_object()
        .ok_or_else(|| "set_wait arguments must be a JSON object.".to_string())?;
    const ALLOWED: &[&str] = &[
        "on",
        "note",
        "id",
        "app_id",
        "title",
        "pid",
        "at",
        "weekdays",
        "in_minutes",
        "every_minutes",
        "repeat",
        "service",
        "app",
        "path",
    ];
    if let Some(extra) = map.keys().find(|k| !ALLOWED.contains(&k.as_str())) {
        return Err(format!("set_wait does not accept the '{extra}' argument."));
    }
    let text = |key: &str| -> Result<Option<String>, String> {
        match map.get(key) {
            None | Some(Value::Null) => Ok(None),
            Some(Value::String(s)) if s.is_empty() => Err(format!("'{key}' must not be empty.")),
            Some(Value::String(s)) if s.len() > MAX_FILTER_BYTES => {
                Err(format!("'{key}' must be at most {MAX_FILTER_BYTES} bytes."))
            }
            Some(Value::String(s)) => Ok(Some(s.clone())),
            Some(_) => Err(format!("'{key}' must be a string.")),
        }
    };
    let repeat = match map.get("repeat") {
        None | Some(Value::Null) => None,
        Some(Value::Bool(b)) => Some(*b),
        Some(_) => return Err("'repeat' must be true or false.".to_string()),
    };
    let on = map
        .get("on")
        .and_then(Value::as_str)
        .ok_or_else(|| format!("set_wait needs 'on': {SET_WAIT_KINDS}."))?;
    let note = parse_wait_note(args)?;
    let only = |keys: &[&str]| -> Result<(), String> {
        match map
            .keys()
            .find(|k| !matches!(k.as_str(), "on" | "note") && !keys.contains(&k.as_str()) && !map[k.as_str()].is_null())
        {
            Some(k) => Err(format!("'{k}' does not go with on: \"{on}\".")),
            None => Ok(()),
        }
    };
    let mut wait = match on {
        "window_opened" | "window_closed" => {
            only(&["id", "app_id", "title", "repeat"])?;
            let (id, app_id, title) = (text("id")?, text("app_id")?, text("title")?);
            if id.is_none() && app_id.is_none() && title.is_none() {
                return Err(
                    "A wait on a window needs 'id', 'app_id', or 'title', so it does not come for every window."
                        .to_string(),
                );
            }
            let opened = on == "window_opened";
            let what = window_what(
                if opened { "A window opens" } else { "A window closes" },
                id.as_deref(),
                app_id.as_deref(),
                title.as_deref(),
            );
            let spec = json!({ "id": id, "app_id": app_id, "title": title });
            let matcher = if opened {
                EventMatcher::WindowOpened { id, app_id, title }
            } else {
                EventMatcher::WindowClosed { id, app_id, title }
            };
            Ok(NewWait {
                kind: if opened { "window_opened" } else { "window_closed" },
                spec,
                what,
                repeat: repeat.unwrap_or(false),
                next_at: None,
                on: On::Event(matcher),
            })
        }
        "process_exited" => {
            only(&["pid"])?;
            let pid = map
                .get("pid")
                .and_then(Value::as_u64)
                .filter(|p| *p > 0)
                .and_then(|p| u32::try_from(p).ok())
                .ok_or_else(|| {
                    "A wait on a process that outlasts the turn needs its 'pid', a process of this thread's."
                        .to_string()
                })?;
            Ok(NewWait {
                kind: "process_exited",
                spec: json!({ "pid": pid }),
                what: format!("Process {pid} ends"),
                repeat: false,
                next_at: None,
                on: On::Process {
                    pid,
                    start_time: None,
                    command: None,
                },
            })
        }
        "time" => {
            only(&["at", "weekdays", "in_minutes", "every_minutes"])?;
            parse_time(args, now, clock)
        }
        "service_started" | "service_failed" => {
            only(&["service", "repeat"])?;
            let service = text("service")?;
            if let Some(name) = &service
                && !crate::service_report::valid_name(name)
            {
                return Err(format!("{name:?} is not the name of a service."));
            }
            let started = on == "service_started";
            let what = match (&service, started) {
                (Some(name), true) => format!("Service {name} starts"),
                (Some(name), false) => format!("Service {name} fails"),
                (None, true) => "A service starts".to_string(),
                (None, false) => "A service fails".to_string(),
            };
            let spec = json!({ "service": service });
            let matcher = if started {
                EventMatcher::ServiceStarted { service }
            } else {
                EventMatcher::ServiceFailed { service }
            };
            Ok(NewWait {
                kind: if started { "service_started" } else { "service_failed" },
                spec,
                what,
                repeat: repeat.unwrap_or(false),
                next_at: None,
                on: On::Event(matcher),
            })
        }
        "notification_arrived" => {
            only(&["app", "repeat"])?;
            let app = text("app")?;
            let what = match &app {
                Some(app) => format!("A notification comes from {app}"),
                None => "A notification comes".to_string(),
            };
            Ok(NewWait {
                kind: "notification_arrived",
                spec: json!({ "app": app }),
                what,
                repeat: repeat.unwrap_or(false),
                next_at: None,
                on: On::Event(EventMatcher::NotificationArrived { app }),
            })
        }
        "file_changed" => {
            only(&["path", "repeat"])?;
            // Resolved against the thread's project folder by the caller.
            let path = text("path")?;
            Ok(NewWait {
                kind: "file_changed",
                spec: json!({ "path": path }),
                what: String::new(),
                repeat: repeat.unwrap_or(false),
                next_at: None,
                on: On::Event(EventMatcher::FileChanged { path }),
            })
        }
        other => Err(format!(
            "set_wait cannot wait on \"{other}\". It waits on {SET_WAIT_KINDS}."
        )),
    }?;
    if let Some(note) = note {
        wait.spec["note"] = json!(note);
    }
    Ok(wait)
}

fn parse_time(map: &Value, now: i64, clock: &Clock) -> Result<NewWait, String> {
    let weekdays = map.get("weekdays").filter(|value| !value.is_null());
    if let Some(at) = map["at"].as_str().filter(|at| at.len() <= 5) {
        if !map["in_minutes"].is_null() || !map["every_minutes"].is_null() {
            return Err("Give a local HH:MM time on its own or with 'weekdays'.".into());
        }
        let calendar = Calendar::parse(at, weekdays, clock)?;
        let next = calendar
            .next(now, clock.zone()?)
            .ok_or("The calendar has no next time.")?;
        return Ok(NewWait {
            kind: "time",
            spec: json!({ "calendar": calendar }),
            what: calendar.rule.label(clock.format()),
            repeat: true,
            next_at: Some(next),
            on: On::Time,
        });
    }
    if weekdays.is_some() {
        return Err("Give 'weekdays' only with a local HH:MM time.".into());
    }
    let every = match map.get("every_minutes") {
        None | Some(Value::Null) => None,
        Some(v) => {
            let mins = v
                .as_i64()
                .ok_or_else(|| "'every_minutes' must be a whole number.".to_string())?;
            if mins < MIN_EVERY_SECS / 60 {
                return Err(format!(
                    "A schedule comes no more often than every {} minutes.",
                    MIN_EVERY_SECS / 60
                ));
            }
            if mins > MAX_AHEAD_SECS / 60 {
                return Err("'every_minutes' is too long.".to_string());
            }
            Some(mins * 60)
        }
    };
    let at = match (
        map.get("at").filter(|v| !v.is_null()),
        map.get("in_minutes").filter(|v| !v.is_null()),
    ) {
        (Some(_), Some(_)) => return Err("Give 'at' or 'in_minutes', not both.".to_string()),
        (Some(Value::String(s)), None) => Some(
            parse_rfc3339(s)
                .ok_or_else(|| "Give 'at' as a local HH:MM time or a date and time with its offset.".to_string())?,
        ),
        (Some(Value::Number(n)), None) => Some(
            n.as_i64()
                .ok_or_else(|| "'at' must be whole seconds since 1970.".to_string())?,
        ),
        (Some(_), None) => return Err("'at' must be an RFC 3339 time or seconds since 1970.".to_string()),
        (None, Some(v)) => {
            let mins = v
                .as_f64()
                .filter(|m| m.is_finite() && *m > 0.0)
                .ok_or_else(|| "'in_minutes' must be a number above 0.".to_string())?;
            if mins * 60.0 > MAX_AHEAD_SECS as f64 {
                return Err("A wait on the clock may be set at most a year ahead.".to_string());
            }
            Some(now + (mins * 60.0).ceil() as i64)
        }
        (None, None) => None,
    };
    let next_at = match (at, every) {
        (Some(at), _) => at,
        (None, Some(every)) => now + every,
        (None, None) => {
            return Err("A wait on the clock needs 'at', 'in_minutes', or 'every_minutes'.".to_string());
        }
    };
    if next_at <= now {
        return Err(if clock.zone().is_ok() {
            format!("{} has passed.", clock.stamp(next_at, false))
        } else {
            "That time has passed.".into()
        });
    }
    if next_at.saturating_sub(now) > MAX_AHEAD_SECS {
        return Err("A wait on the clock may be set at most a year ahead.".to_string());
    }
    let what = match every {
        Some(every) => format_every(every),
        None => clock.once(next_at),
    };
    Ok(NewWait {
        kind: "time",
        spec: json!({ "every": every }),
        what,
        repeat: every.is_some(),
        next_at: Some(next_at),
        on: On::Time,
    })
}

pub(super) fn gap_after_restart(kind: &str, fired: &[i64], now: i64) -> Duration {
    let Some(&last) = fired.last().filter(|_| kind != "time") else {
        return Duration::ZERO;
    };
    let whole_seconds = now.saturating_sub(last).saturating_sub(1).max(0);
    MIN_TURN_GAP.saturating_sub(Duration::from_secs(whole_seconds as u64))
}

pub(super) fn hour_full(kind: &str, fired: &[i64], now: i64) -> bool {
    const {
        assert!(
            MIN_EVERY_SECS >= MIN_TURN_GAP.as_secs() as i64 && (3600 / MIN_EVERY_SECS) as usize <= MAX_TURNS_PER_HOUR
        );
    }
    kind != "time" && fired.iter().filter(|&&at| at > now.saturating_sub(3600)).count() >= MAX_TURNS_PER_HOUR
}

/// The next time of a schedule after `now`, from the one that came at `at`.
pub(super) fn next_after(at: i64, every: i64, now: i64) -> i64 {
    if at > now {
        return at;
    }
    at + ((now - at) / every + 1) * every
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse_set_wait(args: &Value, now: i64) -> Result<NewWait, String> {
        super::parse_set_wait(args, now, &Clock::default())
    }

    #[test]
    fn rfc3339_times_are_read_with_their_offset() {
        assert_eq!(parse_rfc3339("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(parse_rfc3339("2026-12-05T09:00:00+01:00"), Some(1_796_457_600));
        assert_eq!(parse_rfc3339("2026-12-05T08:00Z"), Some(1_796_457_600));
        assert_eq!(parse_rfc3339("2026-12-05 03:00:00.250-05:00"), Some(1_796_457_600));
        assert_eq!(parse_rfc3339("2026-12-05T09:00:00"), None, "a time needs its offset");
        assert_eq!(parse_rfc3339("2026-13-05T09:00:00Z"), None);
        assert_eq!(parse_rfc3339("tomorrow"), None);
    }

    proptest::proptest! {
        #[test]
        fn a_restart_keeps_the_minute_between_turns_and_counts_the_hour_when_a_turn_can_start(
            now in 10_000_i64..4_000_000_000,
            age in proptest::prop_oneof![-7200_i64..=0, 1_i64..=120],
            gap in 60_i64..=600,
            count in 1_i64..=12,
            fraction in 0_u32..1_000_000_000,
        ) {
            let starts = (0..count).rev().map(|n| now - age - n * gap).collect::<Vec<_>>();
            let kind = "window_opened";
            let delay = gap_after_restart(kind, &starts, now);
            proptest::prop_assert!(delay <= Duration::from_secs(60));
            if age <= 0 {
                proptest::prop_assert_eq!(delay, Duration::from_secs(60));
            } else {
                let elapsed = Duration::from_secs(age as u64)
                    .checked_sub(Duration::from_nanos(fraction.into()))
                    .unwrap();
                proptest::prop_assert!(elapsed + delay >= Duration::from_secs(60));
                proptest::prop_assert!(delay.is_zero() || elapsed + delay <= Duration::from_secs(61));
            }
            let due = now + delay.as_secs() as i64;
            let allowed = count < 12 || starts[0] <= due - 3600;
            proptest::prop_assert_eq!(hour_full(kind, &starts, due), !allowed);
            proptest::prop_assert_eq!(gap_after_restart("time", &starts, now), Duration::ZERO);
            proptest::prop_assert!(!hour_full("time", &starts, now));
        }
    }

    #[test]
    fn the_hour_is_counted_when_a_delayed_turn_can_start() {
        let starts = (0..12).map(|n| n * 320).collect::<Vec<_>>();
        assert_eq!(gap_after_restart("file_changed", &[], 0), Duration::ZERO);
        assert_eq!(
            gap_after_restart("file_changed", &starts, 3550),
            Duration::from_secs(31)
        );
        assert!(hour_full("file_changed", &starts, 3581));
        assert!(!hour_full("file_changed", &starts, 3600));
    }

    #[test]
    fn every_new_clock_wait_needs_a_note_that_explains_what_to_do() {
        for mut args in [
            json!({"on":"time","at":"09:00"}),
            json!({"on":"time","at":"09:00","weekdays":["monday"]}),
            json!({"on":"time","at":100}),
            json!({"on":"time","at":"1970-01-01T00:02:00Z"}),
            json!({"on":"time","in_minutes":1}),
            json!({"on":"time","every_minutes":5}),
            json!({"on":"time","at":100,"every_minutes":5}),
            json!({"on":"time","in_minutes":1,"every_minutes":5}),
        ] {
            let error = parse_set_wait(&args, 0).unwrap_err();
            assert!(error.contains("note") && error.contains("what to do"), "{error}");
            args["note"] = Value::Null;
            assert_eq!(parse_set_wait(&args, 0).unwrap_err(), error);
            args["note"] = json!("Check the build.");
            let wait = parse_set_wait(&args, 0).unwrap();
            assert_eq!(wait.spec["note"], args["note"]);
        }
    }

    #[test]
    fn an_event_note_is_optional_and_leaves_the_trigger_unchanged() {
        for mut args in [
            json!({"on":"window_opened","title":"Report"}),
            json!({"on":"window_closed","id":"0x4","repeat":true}),
            json!({"on":"service_started","service":"dbus"}),
            json!({"on":"service_failed","repeat":true}),
            json!({"on":"notification_arrived","app":"Post"}),
            json!({"on":"file_changed","path":"plan.md"}),
            json!({"on":"process_exited","pid":42}),
        ] {
            let plain = parse_set_wait(&args, 0).unwrap();
            assert!(plain.spec.get("note").is_none());
            args["note"] = Value::Null;
            assert_eq!(parse_set_wait(&args, 0).unwrap().spec, plain.spec);
            args["note"] = json!("Read the report.\nSummarize its findings.");
            let mut noted = parse_set_wait(&args, 0).unwrap();
            assert_eq!(
                noted.spec.as_object_mut().unwrap().remove("note"),
                Some(args["note"].clone())
            );
            assert_eq!(noted.spec, plain.spec);
            assert_eq!(noted.on, plain.on);
            assert_eq!(noted.what, plain.what);
            assert_eq!(noted.repeat, plain.repeat);
        }
    }

    #[test]
    fn malformed_wait_notes_are_refused_without_echoing_the_text() {
        for mut args in [json!({"on":"time","in_minutes":1}), json!({"on":"file_changed"})] {
            for note in [
                json!(12),
                json!(true),
                json!([]),
                json!({"text":"private"}),
                json!(""),
                json!(" \n\t\u{3000}"),
                json!("\u{200b}"),
                json!("private\u{202e}"),
                json!("private\u{1b}[2J"),
                json!(" /compact private"),
                json!("private".repeat(147)),
                json!(format!("{}x", "🦀".repeat(256))),
            ] {
                args["note"] = note;
                let error = parse_set_wait(&args, 0).unwrap_err();
                assert!(error.contains("note") && !error.contains("private"), "{error}");
            }
        }
    }

    proptest::proptest! {
        #[test]
        fn a_wait_note_is_preserved_exactly_up_to_its_utf8_byte_limit(
            prefix in "([a-zA-Z0-9 éあ日🙂]|👩‍💻|\\n|\\t){0,180}",
            padding in 0..1100usize,
            time in proptest::bool::ANY,
        ) {
            let note = format!("{prefix}Check build {}", "x".repeat(padding));
            let args = if time {
                json!({"on":"time","every_minutes":15,"note":note})
            } else {
                json!({"on":"notification_arrived","note":note})
            };
            let result = parse_set_wait(&args, 0);
            if note.len() <= 1024 {
                let wait = result.unwrap();
                proptest::prop_assert_eq!(&wait.spec["note"], &args["note"]);
            } else {
                proptest::prop_assert!(result.unwrap_err().contains("1024"));
            }
        }
    }

    fn clock_wait(mut timing: Value, now: i64) -> Result<NewWait, String> {
        timing["on"] = json!("time");
        timing["note"] = json!("Check the build.");
        parse_set_wait(&timing, now)
    }

    #[test]
    fn a_day_on_the_clock_and_a_fixed_interval_have_distinct_schedules() {
        let calendar = clock_wait(json!({"at":"09:00","weekdays":["monday","friday"]}), 0).unwrap();
        assert!(calendar.repeat);
        assert_eq!(calendar.spec["note"], "Check the build.");
        assert_eq!(calendar.next_at, Some(86_400 + 9 * 3600));
        assert_eq!(calendar.what, "9:00 AM on Mon, Fri");
        let daily = clock_wait(json!({"at":"00:00"}), 0).unwrap();
        assert_eq!(daily.what, "12:00 AM every day");
        assert_eq!(daily.next_at, Some(86_400));
        assert!(daily.spec.get("every").is_none());
        let evening = clock_wait(json!({"at":"23:59","weekdays":["friday","monday"]}), 0).unwrap();
        assert_eq!(evening.what, "11:59 PM on Mon, Fri");
    }

    #[test]
    fn calendar_times_cannot_mix_days_with_an_instant_interval_or_event() {
        for invalid in [
            json!({"at":"24:00"}),
            json!({"at":"09:60"}),
            json!({"at":"9:00"}),
            json!({"at":"09:00:00"}),
            json!({"at":"09:00","every_minutes":1440}),
            json!({"at":"09:00","in_minutes":10}),
            json!({"at":"09:00","repeat":true}),
            json!({"at":"09:00","weekdays":[]}),
            json!({"at":"09:00","weekdays":"monday"}),
            json!({"at":"09:00","weekdays":["monday","monday"]}),
            json!({"at":"09:00","weekdays":["Monday"]}),
            json!({"at":"09:00","weekdays":[0]}),
            json!({"at":"2026-12-05T08:00Z","weekdays":["sunday"]}),
            json!({"at":500,"weekdays":["monday"]}),
            json!({"in_minutes":10,"weekdays":["monday"]}),
            json!({"every_minutes":1440,"weekdays":["monday"]}),
        ] {
            assert!(clock_wait(invalid.clone(), 0).is_err(), "{invalid}");
        }
        assert!(parse_set_wait(&json!({"on":"notification_arrived","weekdays":["sunday"]}), 0).is_err());
    }

    #[test]
    fn an_interval_of_24_hours_says_how_many_hours_it_waits() {
        let interval = clock_wait(json!({"every_minutes":1440}), 0).unwrap();
        assert_eq!(interval.what, "Every 24 hours");
        assert_eq!(interval.next_at, Some(86_400));
        assert_eq!(interval.spec["every"], 86_400);
    }

    #[test]
    fn huge_numbers_from_the_agent_are_refused_not_overflowed() {
        for timing in [
            json!({"every_minutes":i64::MAX}),
            json!({"in_minutes":1e300}),
            json!({"at":i64::MAX}),
            json!({"at":i64::MIN}),
        ] {
            assert!(clock_wait(timing, 1_796_457_600).is_err());
        }
    }

    #[test]
    fn a_schedule_moves_past_the_times_it_missed() {
        assert_eq!(next_after(1000, 300, 900), 1000);
        assert_eq!(next_after(1000, 300, 1000), 1300);
        assert_eq!(next_after(1000, 300, 1950), 2200);
    }

    #[test]
    fn set_wait_checks_its_arguments_and_the_bounds() {
        let now = 1_796_457_600;
        let w = parse_set_wait(&json!({ "on": "window_opened", "app_id": "foot", "repeat": true }), now).unwrap();
        assert_eq!(w.kind, "window_opened");
        assert!(w.repeat);
        assert_eq!(w.what, "A window opens (app foot)");
        assert!(
            parse_set_wait(&json!({ "on": "window_closed" }), now).is_err(),
            "a filter is needed"
        );
        assert!(
            parse_set_wait(&json!({ "on": "process_exited" }), now).is_err(),
            "a pid is needed"
        );
        assert!(parse_set_wait(&json!({ "on": "process_exited", "pid": 7, "repeat": true }), now).is_err());

        let t = clock_wait(json!({"in_minutes":10}), now).unwrap();
        assert_eq!(t.next_at, Some(now + 600));
        assert!(!t.repeat);
        assert_eq!(t.what, "At 8:10 AM on 2026-12-05");

        let s = clock_wait(json!({"every_minutes":15}), now).unwrap();
        assert!(s.repeat);
        assert_eq!(s.next_at, Some(now + 900));
        assert_eq!(s.what, "Every 15 minutes");
        let err = clock_wait(json!({"every_minutes":4}), now).unwrap_err();
        assert!(err.contains("every 5 minutes"), "{err}");
        assert!(clock_wait(json!({"at":"2026-12-05T07:00:00Z"}), now).is_err(), "passed");
        assert!(clock_wait(json!({"in_minutes":60 * 24 * 400}), now).is_err(), "too far");
        assert!(clock_wait(json!({"at":now + 60,"in_minutes":1}), now).is_err());
        assert!(clock_wait(json!({"app_id":"foot","in_minutes":1}), now).is_err());
        assert!(parse_set_wait(&json!({ "on": "window_drawn", "id": "0x1" }), now).is_err());
    }
}
