//! Waits that outlast their turn, and schedules (ADR 0052, ADR 0058, #592).
//!
//! A thread sets one with the `set_wait` tool. When its event comes, the
//! thread's next turn starts and is told which event it was. A schedule is a
//! wait on the clock, once or again and again. Lever keeps each wait in the
//! thread's record, through a restart of Lever or the machine.
//!
//! - **Bounds.** A thread has at most [`MAX_WAITS_PER_THREAD`] waits, and the
//!   machine [`MAX_WAITS`]. A wait starts at most one turn in
//!   [`MIN_TURN_GAP_SECS`] and [`MAX_TURNS_PER_HOUR`] in an hour. One that
//!   would start more is held (`too-often`), and the record says so. A
//!   schedule is bounded where it is set: it comes no more often than every
//!   [`MIN_EVERY_SECS`], and its times stay on their grid.
//! - **A Stop holds every wait** of the threads it stops (`stop`), until the
//!   person's next message to that thread. A message from inside a thread's
//!   control group lifts no hold. A held wait starts no turn, and what came
//!   while it was held starts none later: a wait for once whose time passed,
//!   or whose process ended, while it was held stays listed as `passed`,
//!   and starts nothing, until the person or the Agent ends it. A sender that
//!   is not the process that connected any more lifts nothing either.
//! - **The person sees every wait.** The `waits` op lists them, with a `wait`
//!   event on each change, and `end-wait` ends one.

use super::Service;
use super::machine_events::{format_machine_event_json, project_path};
use super::shares::mcp_result_json;
use super::waits::{EventMatcher, format_process_event_json, format_window_event_json};
use super::wire::{Broadcast, RequestOutcome, error_outcome, store_failed, unix_now};
use crate::log::Log;
use crate::store::WaitRecord;
use crate::sys::{self, PidFd, ProcessExitStatus};
use crowbar_ipc::protocol::WaitWire;
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use std::os::fd::RawFd;
use std::time::{Duration, Instant};

/// Most waits that outlast their turn one thread may have.
pub const MAX_WAITS_PER_THREAD: usize = 8;
/// Most waits that outlast their turn on the machine.
pub const MAX_WAITS: usize = 64;
/// Least time between two turns one wait starts.
pub const MIN_TURN_GAP_SECS: i64 = 60;
/// Most turns one wait starts in an hour.
pub const MAX_TURNS_PER_HOUR: usize = 12;
/// Least time between two times of a schedule.
pub const MIN_EVERY_SECS: i64 = 5 * 60;
/// Furthest ahead a wait on the clock may be set.
const MAX_AHEAD_SECS: i64 = 366 * 24 * 60 * 60;
/// Most bytes of a filter (`app_id`, `title`).
const MAX_FILTER_BYTES: usize = 256;
/// How often Lever tries again to watch a thread's windows when it could not.
const WATCHER_RETRY: Duration = Duration::from_secs(2);
/// Longest Lever sleeps before it looks at the clock's waits again, so a
/// clock set forward does not make a schedule late.
const CLOCK_LOOK: Duration = Duration::from_secs(60);
/// How long Lever waits before trying again a turn it could not start.
const START_RETRY: Duration = Duration::from_secs(5);
/// How often Lever tries again to watch a wait's files when it could not.
/// A wait whose folder went is tried again at once, then this often.
const FILES_RETRY: Duration = Duration::from_secs(5);

/// The subscription a `waits` op with `watch` puts a peer under. No thread has it.
pub(super) const WAITS_SUBSCRIPTION: &str = "*waits";

/// What a held wait is held for.
pub(super) const HELD_FOR_STOP: &str = "stop";
pub(super) const HELD_FOR_TOO_OFTEN: &str = "too-often";
/// A wait for once whose time passed, or whose process ended, while a Stop
/// held it. No hold lifts it: it is kept, and comes never, until it is ended.
pub(super) const HELD_PASSED: &str = "passed";

/// What one wait waits on, as parsed from its record.
#[derive(Debug, Clone, PartialEq, Eq)]
enum On {
    /// A window, a service, a notification, or a file.
    Event(EventMatcher),
    Process {
        pid: u32,
        start_time: Option<u64>,
        command: Option<String>,
    },
    Time {
        every: Option<i64>,
    },
}

/// What Lever holds in memory for one wait.
struct Live {
    thread_id: String,
    on: On,
    /// Window events up to this sequence number have been looked at.
    seen_seq: u64,
    /// For a wait on a process, the process.
    pidfd: Option<PidFd>,
    /// For a wait on a process, its end has been looked at: a process ends once.
    came: bool,
    /// An event the record did not take yet: it is offered again, so a
    /// write that failed loses nothing.
    unsaved: Option<Value>,
    /// The turn this wait last started. For a wait on a file, what changes
    /// while that turn works adds nothing to it: the turn is already
    /// looking, and its own edits would start the next.
    started_turn: Option<u64>,
}

/// Lever's waits that outlast their turn, as it watches them.
#[derive(Default)]
pub(super) struct LaterWaits {
    loaded: bool,
    live: HashMap<String, Live>,
    /// When Lever last tried to watch a thread's windows for its waits.
    watcher_tried: HashMap<String, Instant>,
    /// When Lever may next try to start a wait's turn it could not start.
    start_retry: HashMap<String, Instant>,
    /// Waits with an event whose turn is to start once their thread is free.
    pending: HashSet<String>,
    /// Threads the person stopped, until their next message: no wait is set
    /// on one, even by a subagent the Stop left working.
    stopped: HashSet<String>,
    /// When Lever last tried, and failed, to watch a wait's files.
    files_tried: HashMap<String, Instant>,
}

impl LaterWaits {
    pub(super) fn poll_fds(&self) -> Vec<RawFd> {
        // A process that ended stays readable: it is not looked at again.
        self.live
            .values()
            .filter(|live| !live.came)
            .filter_map(|live| live.pidfd.as_ref().map(PidFd::raw_fd))
            .collect()
    }
}

fn parse_on(record: &WaitRecord) -> Option<On> {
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
        "time" => Some(On::Time {
            every: spec.get("every").and_then(Value::as_i64),
        }),
        _ => None,
    }
}

/// A wait as the wire carries it.
pub(super) fn wait_wire(record: &WaitRecord) -> WaitWire {
    WaitWire {
        wait: record.id.clone(),
        thread: record.thread_id.clone(),
        on: record.kind.clone(),
        what: record.what.clone(),
        repeat: record.repeat,
        held: record.held.clone(),
        next: record.next_at,
        set: record.created_at,
        turns: record.turns,
        came: record.pending.is_some(),
    }
}

fn wait_event(record: &WaitRecord, state: &str, why: Option<&str>) -> Broadcast {
    let mut message = json!({
        "event": "wait",
        "state": state,
        "wait": wait_wire(record),
    });
    if let Some(why) = why {
        message["why"] = json!(why);
    }
    Broadcast {
        thread_id: WAITS_SUBSCRIPTION.to_string(),
        message,
    }
}

fn state_of(record: &WaitRecord) -> &'static str {
    if record.held.is_some() { "held" } else { "waiting" }
}

/// Days since 1970-01-01 of a date in the proleptic Gregorian calendar.
fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// The date of a day since 1970-01-01.
fn civil_from_days(z: i64) -> (i64, i64, i64) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (if m <= 2 { y + 1 } else { y }, m, d)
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
        num(date_parts.next()?)?,
        num(date_parts.next()?)?,
    );
    if date_parts.next().is_some() || !(1..=12).contains(&mo) || !(1..=31).contains(&d) {
        return None;
    }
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
    let s = parts.next().map(num).unwrap_or(Some(0))?;
    if parts.next().is_some() || h > 23 || mi > 59 || s > 60 {
        return None;
    }
    Some(days_from_civil(y, mo, d) * 86_400 + h * 3600 + mi * 60 + s - offset)
}

/// A time in seconds since 1970, in UTC, as the person reads it.
pub(super) fn format_utc(secs: i64) -> String {
    let (y, m, d) = civil_from_days(secs.div_euclid(86_400));
    let rem = secs.rem_euclid(86_400);
    format!("{y:04}-{m:02}-{d:02} {:02}:{:02} UTC", rem / 3600, (rem % 3600) / 60)
}

fn format_every(secs: i64) -> String {
    if secs % 86_400 == 0 {
        let n = secs / 86_400;
        if n == 1 {
            "Every day".into()
        } else {
            format!("Every {n} days")
        }
    } else if secs % 3600 == 0 {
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

fn window_what(prefix: &str, id: &Option<String>, app_id: &Option<String>, title: &Option<String>) -> String {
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
fn file_what(rel: Option<&str>) -> String {
    match rel {
        Some(path) => format!("{path} changes"),
        None => "A file in the project changes".to_string(),
    }
}

/// A `set_wait` call, checked.
#[derive(Debug)]
struct NewWait {
    kind: &'static str,
    spec: Value,
    what: String,
    repeat: bool,
    next_at: Option<i64>,
    on: On,
}

fn parse_set_wait(args: &Value, now: i64) -> Result<NewWait, String> {
    let map = args
        .as_object()
        .ok_or_else(|| "set_wait arguments must be a JSON object.".to_string())?;
    const ALLOWED: &[&str] = &[
        "on",
        "id",
        "app_id",
        "title",
        "pid",
        "at",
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
        .ok_or_else(|| format!("set_wait needs 'on': {}.", SET_WAIT_KINDS))?;
    let only = |keys: &[&str]| -> Result<(), String> {
        match map
            .keys()
            .find(|k| *k != "on" && !keys.contains(&k.as_str()) && !map[k.as_str()].is_null())
        {
            Some(k) => Err(format!("'{k}' does not go with on: \"{on}\".")),
            None => Ok(()),
        }
    };
    match on {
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
                &id,
                &app_id,
                &title,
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
            only(&["at", "in_minutes", "every_minutes"])?;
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
                (Some(Value::String(s)), None) => Some(parse_rfc3339(s).ok_or_else(|| {
                    format!("'at' must be a time with its offset, as 2026-12-05T09:00:00+01:00, not \"{s}\".")
                })?),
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
                return Err(format!("{} has passed.", format_utc(next_at)));
            }
            if next_at.saturating_sub(now) > MAX_AHEAD_SECS {
                return Err("A wait on the clock may be set at most a year ahead.".to_string());
            }
            let what = match every {
                // When it next comes is the wait's `next`.
                Some(every) => format_every(every),
                None => format!("At {}", format_utc(next_at)),
            };
            Ok(NewWait {
                kind: "time",
                spec: json!({ "every": every }),
                what,
                repeat: every.is_some(),
                next_at: Some(next_at),
                on: On::Time { every },
            })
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
    }
}

/// Whether a wait whose turns started at `fired` (within the last hour)
/// would start one too many now. A wait on the clock is bounded where it is
/// set, at every five minutes, and its times stay on their grid: one turn
/// that started late does not make the next too soon.
fn comes_too_often(kind: &str, fired: &[i64], now: i64) -> bool {
    kind != "time"
        && (fired.last().is_some_and(|last| now - last < MIN_TURN_GAP_SECS) || fired.len() >= MAX_TURNS_PER_HOUR)
}

/// The next time of a schedule after `now`, from the one that came at `at`.
fn next_after(at: i64, every: i64, now: i64) -> i64 {
    if at > now {
        return at;
    }
    at + ((now - at) / every + 1) * every
}

impl Service {
    /// Reads the waits from the record once, after Lever starts.
    fn load_later_waits(&mut self, log: &mut Log) {
        if self.later.loaded {
            return;
        }
        self.later.loaded = true;
        let waits = match self.store.waits(None) {
            Ok(waits) => waits,
            Err(err) => {
                store_failed(log, &err);
                return;
            }
        };
        for record in waits {
            self.watch_later_wait(&record);
            if record.pending.is_some() {
                self.later.pending.insert(record.id.clone());
            }
        }
        // A Stop outlasts a restart: no wait is set on a stopped thread
        // until the person's next message to it.
        match self.store.waits_stopped_threads() {
            Ok(threads) => self.later.stopped.extend(threads),
            Err(err) => store_failed(log, &err),
        }
    }

    /// Starts watching what `record` waits on.
    fn watch_later_wait(&mut self, record: &WaitRecord) {
        let Some(on) = parse_on(record) else {
            return;
        };
        let pidfd = match &on {
            On::Process { pid, start_time, .. } => {
                // The process ID may have been given to another process while
                // Lever was not running.
                if start_time.is_some() && sys::start_time(*pid) != *start_time {
                    None
                } else {
                    PidFd::open(*pid).ok()
                }
            }
            _ => None,
        };
        let file = match &on {
            On::Event(EventMatcher::FileChanged { path }) => Some(path.clone()),
            _ => None,
        };
        self.later.live.insert(
            record.id.clone(),
            Live {
                thread_id: record.thread_id.clone(),
                on,
                seen_seq: self.waits.current_seq(),
                pidfd,
                came: false,
                unsaved: None,
                started_turn: None,
            },
        );
        // After a restart, its files are watched again; what changed while
        // Lever was not running is not known.
        if let Some(path) = file
            && !self.waits.machine.has_file_scope(&record.id)
            && self
                .add_file_scope(&record.id, &record.thread_id, path.as_deref())
                .is_err()
        {
            self.later.files_tried.insert(record.id.clone(), Instant::now());
        }
    }

    /// Reads what changed in the projects before a harness is heard, and
    /// marks it as taken by each file wait whose turn still works: the
    /// turn's last write and its end can come in one wake, and the write is
    /// the turn's own.
    pub(super) fn mark_own_turn_changes(&mut self) {
        if self.later.live.values().all(|l| l.started_turn.is_none()) {
            return;
        }
        // All of it, past one wake's bound: a turn's burst of writes is its own.
        self.drain_machine_sources_fully();
        let seq = self.waits.current_seq();
        let working: HashMap<String, u64> = self
            .turns
            .working_turns
            .iter()
            .map(|(thread, t)| (thread.clone(), t.turn))
            .collect();
        for live in self.later.live.values_mut() {
            if matches!(live.on, On::Event(EventMatcher::FileChanged { .. }))
                && live.started_turn.is_some()
                && working.get(&live.thread_id).copied() == live.started_turn
            {
                live.seen_seq = live.seen_seq.max(seq);
            }
        }
    }

    /// The threads with a wait on a file that outlasts its turn.
    pub(super) fn later_file_threads(&self) -> HashSet<String> {
        self.later
            .live
            .values()
            .filter(|live| matches!(live.on, On::Event(EventMatcher::FileChanged { .. })))
            .map(|live| live.thread_id.clone())
            .collect()
    }

    /// Whether a wait on a service is set.
    pub(super) fn later_has_service_wait(&self) -> bool {
        self.later
            .live
            .values()
            .any(|live| matches!(&live.on, On::Event(m) if m.is_service()))
    }

    /// The scopes of the project files the waits that outlast their turn hold.
    pub(super) fn later_file_owners(&self) -> HashSet<String> {
        self.later
            .live
            .iter()
            .filter(|(_, live)| matches!(live.on, On::Event(EventMatcher::FileChanged { .. })))
            .map(|(id, _)| id.clone())
            .collect()
    }

    /// Watches the files of each wait on one whose folders are not watched,
    /// as after a restart when its folder was not there, and reads what
    /// Base and the projects say changed.
    fn watch_later_machine(&mut self) {
        // A wait whose folder went, or whose thread moved project, is tried
        // again at once; what ended keeps no mark.
        let lost = std::mem::take(&mut self.waits.machine.lost_scopes);
        for owner in &lost {
            self.later.files_tried.remove(owner);
        }
        let live = &self.later.live;
        self.later.files_tried.retain(|id, _| live.contains_key(id));
        let due: Vec<(String, String, Option<String>)> = self
            .later
            .live
            .iter()
            .filter_map(|(id, live)| match &live.on {
                On::Event(EventMatcher::FileChanged { path }) if !self.waits.machine.has_file_scope(id) => {
                    Some((id.clone(), live.thread_id.clone(), path.clone()))
                }
                _ => None,
            })
            .filter(|(id, _, _)| {
                self.later
                    .files_tried
                    .get(id)
                    .is_none_or(|at| at.elapsed() >= FILES_RETRY)
            })
            .collect();
        for (id, thread_id, path) in due {
            if self.add_file_scope(&id, &thread_id, path.as_deref()).is_err() {
                self.later.files_tried.insert(id.clone(), Instant::now());
            } else {
                self.later.files_tried.remove(&id);
                // What changed before its folders were first watched is none
                // of its. Watched again after its folder went, what it heard
                // before, as that folder going, is still its own.
                let seq = self.waits.current_seq();
                if !lost.contains(&id)
                    && let Some(live) = self.later.live.get_mut(&id)
                {
                    live.seen_seq = live.seen_seq.max(seq);
                }
            }
        }
        self.sync_machine_sources();
        self.drain_machine_sources();
    }

    /// How long until a wait on the clock comes, a turn a wait could not
    /// start is tried again, or Lever tries again to watch a thread's windows.
    pub(super) fn later_next_timeout(&self) -> Option<Duration> {
        // Lever's first wake reads them, before it first polls.
        if !self.later.loaded {
            return None;
        }
        let now = unix_now();
        let mut earliest: Option<Duration> = None;
        let mut take = |d: Duration| earliest = Some(earliest.map_or(d, |e: Duration| e.min(d)));
        for (id, live) in &self.later.live {
            if let On::Time { .. } = live.on
                && !self.later.stopped.contains(&live.thread_id)
                && !self.later.pending.contains(id)
                && let Ok(Some(record)) = self.store.wait(id)
                && record.held.is_none()
                && let Some(next) = record.next_at
            {
                // The clock may be set forward meanwhile: Lever looks again at
                // least each minute.
                take(Duration::from_secs((next - now).max(0) as u64).min(CLOCK_LOOK));
            }
            if let On::Event(m) = &live.on
                && m.is_window()
                && !self.waits.has_thread_watcher(&live.thread_id)
            {
                let since = self
                    .later
                    .watcher_tried
                    .get(&live.thread_id)
                    .map_or(WATCHER_RETRY, Instant::elapsed);
                take(WATCHER_RETRY.saturating_sub(since));
            }
        }
        // A wait whose files Lever could not watch is tried again.
        for (id, live) in &self.later.live {
            if let On::Event(EventMatcher::FileChanged { .. }) = live.on
                && !self.waits.machine.has_file_scope(id)
            {
                let since = self.later.files_tried.get(id).map_or(FILES_RETRY, Instant::elapsed);
                take(FILES_RETRY.saturating_sub(since));
            }
        }
        // An event the record did not take is offered again.
        if self.later.live.values().any(|live| live.unsaved.is_some()) {
            take(START_RETRY);
        }
        // A wait whose event came starts its turn when its thread is free,
        // and what frees a thread wakes Lever: only a turn that could not
        // start is tried again on the clock.
        for id in &self.later.pending {
            if let Some(at) = self.later.start_retry.get(id) {
                take(at.saturating_duration_since(Instant::now()));
            }
        }
        earliest
    }

    /// Looks at what every wait waits on, and starts the turns of those that
    /// came, when their threads are free.
    pub(super) fn run_later_waits(&mut self, log: &mut Log) -> Vec<Broadcast> {
        self.load_later_waits(log);
        if self.later.live.is_empty() {
            // What no wait needs any more is let go.
            self.sync_machine_sources();
            return Vec::new();
        }
        let mut broadcasts = Vec::new();
        self.watch_later_windows();
        self.watch_later_machine();
        let now = unix_now();
        let ids: Vec<String> = self.later.live.keys().cloned().collect();
        for id in ids {
            let Some(event) = self.later_wait_came(&id, now) else {
                continue;
            };
            broadcasts.extend(self.later_wait_has_event(&id, event, log));
        }
        broadcasts.extend(self.start_later_turns(log));
        broadcasts
    }

    /// Keeps a context watcher for each thread with a wait on a window.
    fn watch_later_windows(&mut self) {
        let threads: HashSet<String> = self
            .later
            .live
            .values()
            .filter(|live| matches!(&live.on, On::Event(m) if m.is_window()))
            .map(|live| live.thread_id.clone())
            .collect();
        for tid in threads {
            if self.waits.has_thread_watcher(&tid) {
                continue;
            }
            if self
                .later
                .watcher_tried
                .get(&tid)
                .is_some_and(|at| at.elapsed() < WATCHER_RETRY)
            {
                continue;
            }
            self.later.watcher_tried.insert(tid.clone(), Instant::now());
            if self.ensure_thread_context_watcher(&tid).is_ok() {
                // Events before the watcher was made are none of the wait's.
                let seq = self.waits.current_seq();
                // Its other waits keep what they have not looked at yet.
                for live in self
                    .later
                    .live
                    .values_mut()
                    .filter(|l| l.thread_id == tid && matches!(&l.on, On::Event(m) if m.is_window()))
                {
                    live.seen_seq = live.seen_seq.max(seq);
                }
            }
        }
        self.drain_thread_watchers();
    }

    /// The event a wait's thread is to be told of, when it came.
    fn later_wait_came(&mut self, id: &str, now: i64) -> Option<Value> {
        if let Some(event) = self.later.live.get_mut(id).and_then(|live| live.unsaved.take()) {
            return Some(event);
        }
        let pending = self.later.pending.contains(id);
        let live = self.later.live.get(id)?;
        match &live.on {
            On::Event(matcher) if matcher.is_machine() => {
                let own_turn_works = matches!(matcher, EventMatcher::FileChanged { .. })
                    && live.started_turn.is_some()
                    && self.turns.working_turns.get(&live.thread_id).map(|t| t.turn) == live.started_turn;
                let events: Vec<(u64, Value)> = self
                    .waits
                    .machine
                    .events_after(&live.thread_id, live.seen_seq)
                    .into_iter()
                    .map(|ev| {
                        let payload = matcher
                            .matches_machine_event(&ev.event)
                            .then(|| format_machine_event_json(&ev.event));
                        (ev.seq, payload.unwrap_or(Value::Null))
                    })
                    .collect();
                let last = events.last().map(|(seq, _)| *seq);
                // What comes while an event waits for the thread adds nothing
                // to it, nor what changes while the wait's own turn works.
                let found = (!pending && !own_turn_works)
                    .then(|| events.into_iter().find(|(_, p)| !p.is_null()).map(|(_, p)| p))
                    .flatten();
                if let (Some(last), Some(live)) = (last, self.later.live.get_mut(id)) {
                    live.seen_seq = last;
                }
                found
            }
            On::Event(matcher) => {
                let events = self.waits.window_events_after(&live.thread_id, live.seen_seq);
                let last = events.last().map(|(seq, _)| *seq);
                // What comes while an event waits for the thread adds nothing to it.
                let found = (!pending)
                    .then(|| {
                        events
                            .iter()
                            .find(|(_, ev)| matcher.matches_window_event(ev))
                            .map(|(_, ev)| format_window_event_json(ev))
                    })
                    .flatten();
                if let (Some(last), Some(live)) = (last, self.later.live.get_mut(id)) {
                    live.seen_seq = last;
                }
                found
            }
            On::Process {
                pid,
                start_time,
                command,
            } => {
                if live.came || pending {
                    return None;
                }
                let (pid, start_time, command) = (*pid, *start_time, command.clone());
                let tid = live.thread_id.clone();
                let event = match &live.pidfd {
                    Some(pidfd) if !pidfd.has_exited() => return None,
                    Some(pidfd) => {
                        let status = pidfd.read_exit_status();
                        match self.waits.seen_exit(&tid, pid, start_time) {
                            Some(ev) => format_process_event_json(&ev),
                            None => format_process_event_json(&super::waits::SequencedProcessEvent {
                                seq: 0,
                                pid,
                                start_time,
                                command,
                                status: status.unwrap_or(ProcessExitStatus {
                                    exit_code: None,
                                    signal: None,
                                }),
                            }),
                        }
                    }
                    // Lever could not watch it after it started again: it
                    // ended while Lever was not running.
                    None => json!({
                        "matched": true,
                        "event": "process_exited",
                        "process": { "pid": pid, "command": command, "exit_code": null, "signal": null },
                        "note": "It ended while Lever was not running, so how it ended is not known.",
                    }),
                };
                if let Some(live) = self.later.live.get_mut(id) {
                    live.came = true;
                }
                Some(event)
            }
            On::Time { .. } => {
                if pending {
                    return None;
                }
                let record = self.store.wait(id).ok().flatten()?;
                let next = record.next_at?;
                (next <= now).then(|| json!({ "matched": true, "event": "time", "at": next, "time": format_utc(next) }))
            }
        }
    }

    /// A wait's event came: a held wait lets it go; one whose thread works
    /// keeps it for when the thread is free.
    fn later_wait_has_event(&mut self, id: &str, event: Value, log: &mut Log) -> Vec<Broadcast> {
        let record = match self.store.wait(id) {
            Ok(Some(record)) => record,
            Ok(None) => {
                self.later.live.remove(id);
                return Vec::new();
            }
            Err(err) => {
                store_failed(log, &err);
                return Vec::new();
            }
        };
        if record.held.is_some() || self.later.stopped.contains(&record.thread_id) {
            // Nothing runs after the person said stop. A schedule moves on
            // to its next time.
            if let (Some(On::Time { every: Some(every) }), Some(at)) =
                (self.later.live.get(id).map(|l| &l.on), record.next_at)
                && let Err(err) = self
                    .store
                    .set_wait_next_at(id, Some(next_after(at, *every, unix_now())))
            {
                store_failed(log, &err);
            }
            return Vec::new();
        }
        if record.pending.is_some() {
            // One event waits for the thread already; this one adds nothing.
            return Vec::new();
        }
        if let Err(err) = self.store.set_wait_pending(id, Some(&event.to_string())) {
            store_failed(log, &err);
            // Kept, and offered again shortly.
            if let Some(live) = self.later.live.get_mut(id) {
                live.unsaved = Some(event);
            }
            return Vec::new();
        }
        self.later.pending.insert(id.to_string());
        match self.store.wait(id) {
            Ok(Some(record)) => vec![wait_event(&record, state_of(&record), None)],
            _ => Vec::new(),
        }
    }

    /// Whether a wait's turn may start on its thread now.
    fn thread_free_for_wait(&self, thread_id: &str) -> bool {
        !self.thread_busy(thread_id)
            && !self.has_queued(thread_id)
            && !self.turns.has_pending_steer(thread_id)
            && !self.turns.has_waiting_request(thread_id)
            && !self.turns.has_working_subagent(thread_id)
            && !self.discovery.is_loading_history(thread_id)
            // A message of the person's whose capture is being taken goes first.
            && !self.captures.has_work_for_thread(thread_id)
    }

    /// Starts the turn of each wait that came whose thread is free.
    fn start_later_turns(&mut self, log: &mut Log) -> Vec<Broadcast> {
        let mut broadcasts = Vec::new();
        let mut ids: Vec<String> = self.later.pending.iter().cloned().collect();
        ids.sort();
        let mut started_threads = HashSet::new();
        for id in ids {
            if self.later.start_retry.get(&id).is_some_and(|at| Instant::now() < *at) {
                continue;
            }
            let record = match self.store.wait(&id) {
                Ok(Some(record)) => record,
                Ok(None) => {
                    self.later.pending.remove(&id);
                    continue;
                }
                Err(err) => {
                    store_failed(log, &err);
                    continue;
                }
            };
            let Some(event) = record.pending.clone() else {
                self.later.pending.remove(&id);
                continue;
            };
            if record.held.is_some() || self.later.stopped.contains(&record.thread_id) {
                self.later.pending.remove(&id);
                continue;
            }
            // An archived thread's waits are ended with it; one the record
            // kept, as when Lever stopped in between, starts nothing.
            match self.store.is_thread_archived(&record.thread_id) {
                Ok(true) => {
                    broadcasts.extend(self.end_thread_waits(&record.thread_id, log));
                    continue;
                }
                Ok(false) => {}
                // A record that cannot be read now ends nothing; this one
                // comes again when it is next looked at.
                Err(err) => {
                    store_failed(log, &err);
                    self.later.pending.remove(&id);
                    continue;
                }
            }
            // One turn at a time on a thread: a second wait's goes after it.
            // What frees the thread wakes Lever, so no retry is due till then.
            if started_threads.contains(&record.thread_id) || !self.thread_free_for_wait(&record.thread_id) {
                self.later.start_retry.remove(&id);
                continue;
            }
            let now = unix_now();
            let fired: Vec<i64> = record.fired.iter().copied().filter(|t| *t > now - 3600).collect();
            if comes_too_often(&record.kind, &fired, now) {
                self.later.pending.remove(&id);
                match self.store.hold_wait(&id, HELD_FOR_TOO_OFTEN, now) {
                    Ok(Some(held)) => broadcasts.push(wait_event(&held, "held", None)),
                    Ok(None) => {}
                    Err(err) => store_failed(log, &err),
                }
                let _ = log.write(
                    crate::log::Event::Harness,
                    &format!("held wait {id} of {}: it came too often", record.thread_id),
                );
                continue;
            }
            let ends = !record.repeat;
            let text = format!(
                "[A wait you set came: {}.]\n{}\n{}",
                record.what,
                event,
                if ends {
                    format!("The wait {id} has ended.")
                } else {
                    format!("The wait {id} waits again. End it with end_wait when it is no longer needed.")
                }
            );
            let mut fired = fired;
            fired.push(now);
            let next_at = match (self.later.live.get(&id).map(|l| &l.on), record.next_at) {
                (Some(On::Time { every: Some(every) }), Some(at)) => Some(next_after(at, *every, now)),
                _ => None,
            };
            // The record is told the event is taken before the turn begins,
            // so a Lever that stops in between never starts a second turn
            // for it. A turn that does not begin gives it back.
            let taken = if ends {
                self.store.delete_wait(&id).map(|_| None)
            } else {
                self.store.note_wait_started_turn(&id, &fired, next_at)
            };
            let updated = match taken {
                Ok(updated) => updated,
                Err(err) => {
                    store_failed(log, &err);
                    self.later.start_retry.insert(id.clone(), Instant::now() + START_RETRY);
                    continue;
                }
            };
            let value = json!({ "op": "send", "thread": record.thread_id, "text": text });
            let outcome = self.send_message(0, true, &value, true, log);
            let sent_turn = outcome
                .reply
                .as_ref()
                .filter(|r| r["reply"] == "sent")
                .and_then(|r| r["turn"].as_u64());
            let Some(turn) = sent_turn else {
                // It keeps its event, and is tried again.
                let restored = if ends {
                    self.store.insert_wait(&record)
                } else {
                    self.store.restore_wait(&record)
                };
                if let Err(err) = restored {
                    store_failed(log, &err);
                }
                self.later.start_retry.insert(id.clone(), Instant::now() + START_RETRY);
                broadcasts.extend(outcome.broadcasts);
                continue;
            };
            started_threads.insert(record.thread_id.clone());
            if let Some(live) = self.later.live.get_mut(&id) {
                live.started_turn = Some(turn);
            }
            self.later.pending.remove(&id);
            self.later.start_retry.remove(&id);
            if let Err(err) = self.store.mark_turn_from_wait(&record.thread_id, turn) {
                store_failed(log, &err);
            }
            for mut b in outcome.broadcasts {
                if b.message["event"] == "message"
                    && b.message["turn"] == turn
                    && b.message["thread"] == record.thread_id
                {
                    b.message["origin"] = json!("wait");
                    b.message["wait"] = json!(id);
                }
                broadcasts.push(b);
            }
            if ends {
                self.later.live.remove(&id);
                broadcasts.push(wait_event(
                    &WaitRecord {
                        turns: record.turns + 1,
                        pending: None,
                        ..record
                    },
                    "ended",
                    Some("came"),
                ));
            } else if let Some(updated) = updated {
                broadcasts.push(wait_event(&updated, "waiting", None));
            }
        }
        broadcasts
    }

    /// `set_wait`: keeps a wait that outlasts the turn.
    pub(super) fn handle_mcp_set_wait(&mut self, thread_id: &str, arguments: &Value, log: &mut Log) -> RequestOutcome {
        self.load_later_waits(log);
        let fail = |text: String| RequestOutcome {
            reply: Some(mcp_result_json(false, text, None)),
            subscribe: None,
            broadcasts: Vec::new(),
        };
        // A Stop holds every wait: none is set after one.
        if self.later.stopped.contains(thread_id)
            || self.turns.held_stops.contains(thread_id)
            || self
                .turns
                .working_turns
                .get(thread_id)
                .is_some_and(|active| active.stop_asked.is_some())
        {
            return fail("The person stopped this thread. No wait is set until their next message.".to_string());
        }
        let now = unix_now();
        let new = match parse_set_wait(arguments, now) {
            Ok(new) => new,
            Err(msg) => return fail(msg),
        };
        let all = match self.store.waits(None) {
            Ok(all) => all,
            Err(err) => return fail(format!("Lever could not read the waits: {err}")),
        };
        if all.iter().filter(|w| w.thread_id == thread_id).count() >= MAX_WAITS_PER_THREAD {
            return fail(format!(
                "This thread has {MAX_WAITS_PER_THREAD} waits, the most it may have. End one with end_wait first."
            ));
        }
        if all.len() >= MAX_WAITS {
            return fail(format!("The machine has {MAX_WAITS} waits, the most it may have."));
        }
        let mut spec = new.spec;
        let mut what = new.what;
        let mut on = new.on;
        if let On::Process { pid, .. } = on {
            let key = super::HarnessKey::Thread(thread_id.to_string());
            let harness_pid = self.harnesses.get(&key).and_then(|s| s.harness.pid());
            let others = self.active_harness_pids(Some(&key));
            if !self.cgroups.pid_belongs_to_thread(thread_id, pid, harness_pid, &others) {
                return fail(format!("Process {pid} is not running in this thread's control group."));
            }
            // Its start time tells it from a process given its ID later.
            let Some(start_time) = sys::start_time(pid) else {
                return fail(format!(
                    "Lever could not read when process {pid} started. It may have ended already."
                ));
            };
            let start_time = Some(start_time);
            let command = sys::process_command(pid);
            if let Some(cmd) = &command {
                what = format!("Process {pid} ({cmd}) ends");
            }
            spec = json!({ "pid": pid, "start_time": start_time, "command": command });
            on = On::Process {
                pid,
                start_time,
                command,
            };
        }
        let id = format!("w-{}", sys::random_hex(6));
        match &on {
            On::Event(m) if m.is_window() => {
                if let Err(msg) = self.ensure_thread_context_watcher(thread_id) {
                    return fail(msg);
                }
            }
            On::Event(m) if m.is_service() => {
                if let Err(msg) = self.ensure_services_report() {
                    return fail(msg);
                }
            }
            On::Event(EventMatcher::FileChanged { path }) => {
                let rel = match self
                    .thread_project_root(thread_id)
                    .and_then(|root| project_path(&root, path.as_deref()))
                {
                    Ok(rel) => rel,
                    Err(msg) => return fail(msg),
                };
                if let Err(msg) = self.add_file_scope(&id, thread_id, rel.as_deref()) {
                    return fail(msg);
                }
                what = file_what(rel.as_deref());
                spec = json!({ "path": rel });
                on = On::Event(EventMatcher::FileChanged { path: rel });
            }
            _ => {}
        }
        let record = WaitRecord {
            id,
            thread_id: thread_id.to_string(),
            kind: new.kind.to_string(),
            spec: spec.to_string(),
            what,
            repeat: new.repeat,
            held: None,
            held_at: None,
            lifted_at: None,
            next_at: new.next_at,
            pending: None,
            fired: Vec::new(),
            turns: 0,
            created_at: now,
        };
        if let Err(err) = self.store.insert_wait(&record) {
            store_failed(log, &err);
            return fail(format!("Lever could not keep the wait: {err}"));
        }
        self.watch_later_wait(&record);
        if let On::Process { .. } = on
            && self.later.live.get(&record.id).is_some_and(|l| l.pidfd.is_none())
        {
            let _ = self.store.delete_wait(&record.id);
            self.later.live.remove(&record.id);
            return fail("Lever could not watch that process. It may have ended already.".to_string());
        }
        let mut reply = serde_json::to_value(wait_wire(&record)).unwrap_or_default();
        reply["note"] = json!(if record.repeat {
            "Your thread's next turn starts each time it comes. End it with end_wait."
        } else {
            "Your thread's next turn starts when it comes, and the wait ends."
        });
        RequestOutcome {
            reply: Some(mcp_result_json(true, reply.to_string(), None)),
            subscribe: None,
            broadcasts: vec![wait_event(&record, "waiting", None)],
        }
    }

    /// `list_waits`: the calling thread's waits.
    pub(super) fn handle_mcp_list_waits(&mut self, thread_id: &str, log: &mut Log) -> RequestOutcome {
        self.load_later_waits(log);
        let reply = match self.store.waits(Some(thread_id)) {
            Ok(waits) => {
                let list: Vec<WaitWire> = waits.iter().map(wait_wire).collect();
                mcp_result_json(true, json!({ "waits": list }).to_string(), None)
            }
            Err(err) => mcp_result_json(false, format!("Lever could not read the waits: {err}"), None),
        };
        RequestOutcome {
            reply: Some(reply),
            subscribe: None,
            broadcasts: Vec::new(),
        }
    }

    /// `end_wait`: ends one of the calling thread's waits.
    pub(super) fn handle_mcp_end_wait(&mut self, thread_id: &str, arguments: &Value, log: &mut Log) -> RequestOutcome {
        self.load_later_waits(log);
        let Some(id) = arguments.get("wait").and_then(Value::as_str) else {
            return RequestOutcome {
                reply: Some(mcp_result_json(
                    false,
                    "end_wait needs 'wait', the wait's ID.".to_string(),
                    None,
                )),
                subscribe: None,
                broadcasts: Vec::new(),
            };
        };
        match self.store.wait(id) {
            Ok(Some(record)) if record.thread_id == thread_id => match self.end_later_wait(record, "ended", log) {
                Ok(broadcasts) => RequestOutcome {
                    reply: Some(mcp_result_json(true, format!("The wait {id} has ended."), None)),
                    subscribe: None,
                    broadcasts,
                },
                Err(err) => RequestOutcome {
                    reply: Some(mcp_result_json(
                        false,
                        format!("Lever could not end the wait: {err}"),
                        None,
                    )),
                    subscribe: None,
                    broadcasts: Vec::new(),
                },
            },
            Ok(_) => RequestOutcome {
                reply: Some(mcp_result_json(false, format!("This thread has no wait {id}."), None)),
                subscribe: None,
                broadcasts: Vec::new(),
            },
            Err(err) => RequestOutcome {
                reply: Some(mcp_result_json(
                    false,
                    format!("Lever could not read the wait: {err}"),
                    None,
                )),
                subscribe: None,
                broadcasts: Vec::new(),
            },
        }
    }

    /// Ends a wait: the record first, and Lever stops watching it only once
    /// the record has let it go.
    fn end_later_wait(&mut self, record: WaitRecord, why: &str, log: &mut Log) -> Result<Vec<Broadcast>, String> {
        let ended = self
            .store
            .delete_wait(&record.id)
            .inspect_err(|err| store_failed(log, err))?;
        self.later.live.remove(&record.id);
        self.later.pending.remove(&record.id);
        self.later.start_retry.remove(&record.id);
        Ok(if ended {
            vec![wait_event(&record, "ended", Some(why))]
        } else {
            Vec::new()
        })
    }

    /// `waits`: every wait, or one thread's. With `watch`, the peer is told of
    /// each change after.
    pub(super) fn handle_waits(&mut self, value: &Value, log: &mut Log) -> RequestOutcome {
        self.load_later_waits(log);
        let thread = match value.get("thread") {
            None | Some(Value::Null) => None,
            Some(Value::String(s)) if !s.is_empty() => Some(s.as_str()),
            Some(_) => return error_outcome("invalid-request", "Expected thread to be a thread ID."),
        };
        let watch = match value.get("watch") {
            None | Some(Value::Null) => false,
            Some(Value::Bool(b)) => *b,
            Some(_) => return error_outcome("invalid-request", "Expected watch to be a boolean."),
        };
        match self.store.waits(thread) {
            Ok(waits) => {
                let list: Vec<WaitWire> = waits.iter().map(wait_wire).collect();
                RequestOutcome {
                    reply: Some(json!({ "reply": "waits", "waits": list })),
                    subscribe: watch.then(|| WAITS_SUBSCRIPTION.to_string()),
                    broadcasts: Vec::new(),
                }
            }
            Err(err) => error_outcome("storage-error", &err),
        }
    }

    /// `end-wait`: the person ends a wait.
    pub(super) fn handle_end_wait(&mut self, value: &Value, log: &mut Log) -> RequestOutcome {
        self.load_later_waits(log);
        let Some(id) = value.get("wait").and_then(Value::as_str).filter(|s| !s.is_empty()) else {
            return error_outcome("invalid-request", "Expected a non-empty string wait field.");
        };
        match self.store.wait(id) {
            Ok(Some(record)) => match self.end_later_wait(record, "ended", log) {
                Ok(broadcasts) => RequestOutcome {
                    reply: Some(json!({ "reply": "ok" })),
                    subscribe: None,
                    broadcasts,
                },
                Err(err) => error_outcome("storage-error", &err),
            },
            Ok(None) => error_outcome("no-wait", &format!("There is no wait {id}.")),
            Err(err) => error_outcome("storage-error", &err),
        }
    }

    /// A Stop holds the waits of the thread it stops, or of every thread
    /// (ADR 0058).
    pub(super) fn hold_waits_for_stop(&mut self, thread_id: Option<&str>, log: &mut Log) -> Vec<Broadcast> {
        self.load_later_waits(log);
        match thread_id {
            Some(tid) => {
                self.later.stopped.insert(tid.to_string());
            }
            None => {
                let threads: Vec<String> = self.later.live.values().map(|l| l.thread_id.clone()).collect();
                self.later.stopped.extend(threads);
            }
        }
        if let Err(err) = self.store.set_waits_stopped(thread_id, true) {
            store_failed(log, &err);
        }
        match self.store.hold_waits(thread_id, HELD_FOR_STOP, unix_now()) {
            Ok(held) => held
                .iter()
                .map(|record| {
                    self.later.pending.remove(&record.id);
                    wait_event(record, "held", None)
                })
                .collect(),
            Err(err) => {
                store_failed(log, &err);
                Vec::new()
            }
        }
    }

    /// The person's next message to a thread lifts the hold on its waits.
    /// A wait for once whose time passed, or whose process ended, while it
    /// was held stays held as `passed`: what came then starts no turn.
    pub(super) fn lift_waits(&mut self, thread_id: &str, log: &mut Log) -> Vec<Broadcast> {
        self.load_later_waits(log);
        self.later.stopped.remove(thread_id);
        if let Err(err) = self.store.set_waits_stopped(Some(thread_id), false) {
            store_failed(log, &err);
        }
        let now = unix_now();
        let held = match self.store.waits(Some(thread_id)) {
            Ok(waits) => waits.into_iter().filter(|w| w.held.is_some()).collect::<Vec<_>>(),
            Err(err) => {
                store_failed(log, &err);
                return Vec::new();
            }
        };
        if held.is_empty() {
            return Vec::new();
        }
        let mut broadcasts = Vec::new();
        // What passed while they were held is settled while they are still
        // held, so a Lever that stops in between starts no turn for it.
        for record in &held {
            let on = self.later.live.get(&record.id).map(|l| &l.on);
            let gone = match on {
                Some(On::Time { every: None }) => record.next_at.is_none_or(|at| at <= now),
                Some(On::Process { .. }) => self
                    .later
                    .live
                    .get(&record.id)
                    .is_none_or(|l| l.came || l.pidfd.as_ref().is_none_or(PidFd::has_exited)),
                _ => false,
            };
            if gone {
                // It can never come now. It stays listed as passed, and
                // starts nothing, until the person or the Agent ends it.
                if record.held.as_deref() != Some(HELD_PASSED) {
                    match self.store.hold_wait(&record.id, HELD_PASSED, now) {
                        Ok(Some(passed)) => broadcasts.push(wait_event(&passed, "held", None)),
                        Ok(None) => {}
                        Err(err) => store_failed(log, &err),
                    }
                }
                continue;
            }
            if let (Some(On::Time { every: Some(every) }), Some(at)) = (on, record.next_at)
                && at <= now
                && let Err(err) = self
                    .store
                    .set_wait_next_at(&record.id, Some(next_after(at, *every, now)))
            {
                store_failed(log, &err);
            }
        }
        // Window events Fulcrum sent while they were held are none of theirs,
        // whether or not Lever has read them yet.
        self.drain_thread_watchers();
        self.drain_machine_sources_fully();
        let seq = self.waits.current_seq();
        let lifted = match self.store.lift_waits(thread_id, now) {
            Ok(lifted) => lifted,
            Err(err) => {
                store_failed(log, &err);
                return broadcasts;
            }
        };
        for record in lifted {
            if let Some(live) = self.later.live.get_mut(&record.id) {
                live.seen_seq = live.seen_seq.max(seq);
            }
            broadcasts.push(wait_event(&record, "waiting", None));
        }
        broadcasts
    }

    /// Ends the waits of a thread that is archived or deleted.
    pub(super) fn end_thread_waits(&mut self, thread_id: &str, log: &mut Log) -> Vec<Broadcast> {
        self.load_later_waits(log);
        self.later.stopped.remove(thread_id);
        self.later.watcher_tried.remove(thread_id);
        match self.store.delete_thread_waits(thread_id) {
            Ok(ended) => ended
                .into_iter()
                .map(|record| {
                    self.later.live.remove(&record.id);
                    self.later.pending.remove(&record.id);
                    self.later.start_retry.remove(&record.id);
                    wait_event(&record, "ended", Some("thread"))
                })
                .collect(),
            Err(err) => {
                store_failed(log, &err);
                Vec::new()
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rfc3339_times_are_read_with_their_offset() {
        assert_eq!(parse_rfc3339("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(parse_rfc3339("2026-12-05T09:00:00+01:00"), Some(1_796_457_600));
        assert_eq!(parse_rfc3339("2026-12-05T08:00Z"), Some(1_796_457_600));
        assert_eq!(parse_rfc3339("2026-12-05 03:00:00.250-05:00"), Some(1_796_457_600));
        assert_eq!(parse_rfc3339("2026-12-05T09:00:00"), None, "a time needs its offset");
        assert_eq!(parse_rfc3339("2026-13-05T09:00:00Z"), None);
        assert_eq!(parse_rfc3339("tomorrow"), None);
        assert_eq!(format_utc(1_796_457_600), "2026-12-05 08:00 UTC");
    }

    #[test]
    fn a_schedule_is_bounded_where_it_is_set_and_other_waits_by_how_often_they_start_turns() {
        let now = 10_000;
        // A schedule every five minutes whose last turn started late is not too often.
        assert!(!comes_too_often("time", &[now - 30], now));
        assert!(!comes_too_often(
            "time",
            &(0..12).map(|n| now - 3000 + n * 240).collect::<Vec<_>>(),
            now
        ));
        // Any other wait: one turn a minute, twelve an hour.
        assert!(comes_too_often("window_opened", &[now - 30], now));
        assert!(!comes_too_often("window_opened", &[now - 61], now));
        assert!(comes_too_often(
            "window_opened",
            &(0..12).map(|n| now - 3500 + n * 120).collect::<Vec<_>>(),
            now
        ));
        assert!(!comes_too_often(
            "window_opened",
            &(0..11).map(|n| now - 3500 + n * 120).collect::<Vec<_>>(),
            now
        ));
    }

    #[test]
    fn huge_numbers_from_the_agent_are_refused_not_overflowed() {
        let now = 1_796_457_600;
        assert!(parse_set_wait(&json!({ "on": "time", "every_minutes": i64::MAX }), now).is_err());
        assert!(parse_set_wait(&json!({ "on": "time", "in_minutes": 1e300 }), now).is_err());
        assert!(parse_set_wait(&json!({ "on": "time", "at": i64::MAX }), now).is_err());
        assert!(parse_set_wait(&json!({ "on": "time", "at": i64::MIN }), now).is_err());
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

        let t = parse_set_wait(&json!({ "on": "time", "in_minutes": 10 }), now).unwrap();
        assert_eq!(t.next_at, Some(now + 600));
        assert!(!t.repeat);
        assert_eq!(t.what, "At 2026-12-05 08:10 UTC");

        let s = parse_set_wait(&json!({ "on": "time", "every_minutes": 15 }), now).unwrap();
        assert!(s.repeat);
        assert_eq!(s.next_at, Some(now + 900));
        assert_eq!(s.what, "Every 15 minutes");
        let err = parse_set_wait(&json!({ "on": "time", "every_minutes": 4 }), now).unwrap_err();
        assert!(err.contains("every 5 minutes"), "{err}");
        assert!(
            parse_set_wait(&json!({ "on": "time", "at": "2026-12-05T07:00:00Z" }), now).is_err(),
            "passed"
        );
        assert!(
            parse_set_wait(&json!({ "on": "time", "in_minutes": 60 * 24 * 400 }), now).is_err(),
            "too far"
        );
        assert!(parse_set_wait(&json!({ "on": "time", "at": now + 60, "in_minutes": 1 }), now).is_err());
        assert!(parse_set_wait(&json!({ "on": "time", "app_id": "foot", "in_minutes": 1 }), now).is_err());
        assert!(parse_set_wait(&json!({ "on": "window_drawn", "id": "0x1" }), now).is_err());
    }
}
