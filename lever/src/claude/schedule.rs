use super::caller;
use crowbar_protocol::lever::{WaitJob, WaitWire};
use jiff::Timestamp;
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashSet};
use std::sync::Arc;
use std::time::Duration;

const SELF_PACED_LOOP: &str = "<<autonomous-loop-dynamic>>";

#[derive(Clone, PartialEq, Eq, PartialOrd, Ord)]
enum JobId {
    Wakeup,
    Cron(String),
}

struct Prompt {
    fingerprint: [u8; 32],
    display: Label,
}

impl Prompt {
    fn matches(&self, text: &str) -> bool {
        self.fingerprint == <[u8; 32]>::from(Sha256::digest(text))
    }
}

struct Repeat {
    description: Label,
    expires: i64,
}

struct Job {
    created_by: String,
    prompt: Prompt,
    repeat: Option<Repeat>,
    set: i64,
    next: Option<i64>,
    turns: u64,
}

impl Job {
    fn last_run_due(&self, now: i64) -> bool {
        self.repeat.as_ref().is_some_and(|repeat| now >= repeat.expires) && self.next.is_none_or(|next| now >= next)
    }

    fn expires_before_delivery(&self) -> Option<i64> {
        let end = self.repeat.as_ref()?.expires;
        self.next.is_none_or(|next| next < end).then_some(end)
    }
}

enum Call {
    Create(Prompt),
    Delete { id: String, created_by: String },
    List(Option<String>),
    Wakeup(Prompt),
    StopWakeup,
}

enum Source {
    Cron,
    Wakeup(i64),
    Submitted,
}

#[derive(Default)]
pub(super) struct Schedule {
    calls: Vec<(String, Call)>,
    pub(super) hooks: Vec<String>,
    pub(super) after_turn_change: Vec<Value>,
    pub(super) retiring: bool,
    jobs: BTreeMap<JobId, Job>,
    pub(super) wait: Option<Arc<WaitWire>>,
    delivery: Option<(String, Source)>,
    commands: HashSet<String>,
    prompt_id: Option<String>,
}

pub(super) fn creates_job(name: &str, input: &Value) -> bool {
    name == "CronCreate" || name == "ScheduleWakeup" && input["stop"] != true
}

pub(super) fn requests_job(message: &Value) -> bool {
    message["type"] == "assistant"
        && message["message"]["content"].as_array().is_some_and(|blocks| {
            blocks.iter().any(|block| {
                block["type"] == "tool_use"
                    && block["name"]
                        .as_str()
                        .is_some_and(|name| creates_job(name, &block["input"]))
            })
        })
}

fn milliseconds(value: &Value) -> Option<i64> {
    let time = value.as_f64()?.ceil() as i64;
    (time > 0 && Timestamp::from_millisecond(time).is_ok()).then_some(time)
}

enum Label {
    Unchecked(String),
    Public(String),
    Private,
}

impl Label {
    fn text(&self) -> &str {
        match self {
            Self::Public(text) => text,
            Self::Unchecked(_) | Self::Private => "[private]",
        }
    }

    fn check(&mut self, visible: &dyn Fn(&str) -> bool) -> bool {
        let Self::Unchecked(text) = self else { return false };
        if text.trim().is_empty() || !visible(text) {
            *self = Self::Private;
            return false;
        }
        let short: String = text
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
            .chars()
            .take(240)
            .collect();
        if *text != short && !visible(&short) {
            *self = Self::Private;
            return false;
        }
        *self = Self::Public(short);
        true
    }
}

fn cadence(description: &str) -> &str {
    match description.split_ascii_whitespace().collect::<Vec<_>>().as_slice() {
        ["Every", "minute" | "hour" | "day" | "week" | "month"] => description,
        ["Every", count, "minutes" | "hours" | "days" | "weeks" | "months"] if count.parse::<u32>().is_ok() => {
            description
        }
        _ => "Repeats",
    }
}

impl Schedule {
    pub(super) fn resumes_jobs(&self) -> bool {
        self.jobs.keys().any(|id| matches!(id, JobId::Cron(_)))
            || self.calls.iter().any(|(_, call)| matches!(call, Call::Create(_)))
    }

    pub(super) fn protect(&mut self, visible: &dyn Fn(&str) -> bool) {
        for (_, call) in &mut self.calls {
            if let Call::Create(prompt) | Call::Wakeup(prompt) = call {
                prompt.display.check(visible);
            }
        }
        let mut changed = false;
        for job in self.jobs.values_mut() {
            changed |= job.prompt.display.check(visible);
            if let Some(repeat) = &mut job.repeat {
                changed |= repeat.description.check(visible);
            }
        }
        if changed && let Some(wait) = self.wait.clone() {
            self.show(&wait.thread, false);
        }
    }

    pub(super) fn scheduling(&self) -> bool {
        self.wait.is_some()
            || self
                .calls
                .iter()
                .any(|(_, call)| matches!(call, Call::Create(_) | Call::Wakeup(_)))
    }

    fn id(&self) -> Option<String> {
        self.wait.as_ref().map(|wait| wait.wait.clone())
    }

    fn show(&mut self, thread: &str, changed: bool) {
        let Some(set) = self.jobs.values().map(|job| job.set).min() else {
            self.wait = None;
            return;
        };
        let mut jobs = self.jobs.values().collect::<Vec<_>>();
        jobs.sort_by_key(|job| job.next.unwrap_or(i64::MAX));
        let details = jobs
            .iter()
            .map(|job| {
                let mut label = job.prompt.display.text().to_owned();
                if let Some(repeat) = &job.repeat {
                    label.push_str(" · ");
                    label.push_str(cadence(repeat.description.text()));
                }
                WaitJob {
                    label,
                    next: job.next.map(|time| time / 1000),
                    ends: job
                        .repeat
                        .as_ref()
                        .map(|r| r.expires.max(job.next.unwrap_or_default()) / 1000),
                }
            })
            .collect();
        let wait = self
            .id()
            .filter(|_| !changed)
            .unwrap_or_else(|| format!("w-{}", crate::sys::random_hex(12)));
        self.wait = Some(Arc::new(WaitWire {
            retry_turn: None,
            wait,
            thread: thread.into(),
            on: "session".into(),
            calendar: None,
            what: if jobs.len() == 1 {
                "Claude Code job".into()
            } else {
                format!("{} Claude Code jobs", jobs.len())
            },
            note: None,
            jobs: details,
            repeat: jobs.iter().any(|job| job.repeat.is_some()),
            held: None,
            next: jobs[0].next.map(|ms| ms / 1000),
            set: set / 1000,
            turns: jobs.iter().map(|job| job.turns).sum(),
            came: false,
        }));
    }

    pub(super) fn call(&mut self, id: &str, name: &str, input: &Value, display: String) {
        if self.retiring {
            return;
        }
        let prompt = || {
            input["prompt"]
                .as_str()
                .filter(|s| !s.trim().is_empty())
                .map(|s| Prompt {
                    fingerprint: Sha256::digest(s).into(),
                    display: if name == "ScheduleWakeup" && s == SELF_PACED_LOOP {
                        Label::Public("Self-paced loop".into())
                    } else {
                        Label::Unchecked(display)
                    },
                })
        };
        let call = match name {
            "CronCreate" if input["durable"] != true && input["cron"].is_string() => {
                let Some(prompt) = prompt() else { return };
                Call::Create(prompt)
            }
            "CronDelete" => {
                let Some(id) = input["id"].as_str() else { return };
                let Some(job) = self
                    .jobs
                    .get(&JobId::Cron(id.into()))
                    .or_else(|| self.jobs.get(&JobId::Wakeup))
                else {
                    return;
                };
                Call::Delete {
                    id: id.into(),
                    created_by: job.created_by.clone(),
                }
            }
            "CronList" => Call::List(self.id()),
            "ScheduleWakeup" if input["stop"] == true => Call::StopWakeup,
            "ScheduleWakeup" => {
                let Some(prompt) = prompt() else { return };
                Call::Wakeup(prompt)
            }
            _ => return,
        };
        self.calls.push((id.into(), call));
    }

    pub(super) fn pending(&self, request: &Value) -> bool {
        let input = &request["input"];
        let Some(id) = request["tool_use_id"].as_str() else {
            return false;
        };
        if input["tool_use_id"] != id || input["hook_event_name"] != "PreToolUse" {
            return false;
        }
        let arguments = &input["tool_input"];
        self.calls.iter().any(|(known, call)| {
            known == id
                && match (input["tool_name"].as_str(), call) {
                    (Some("CronCreate"), Call::Create(prompt)) | (Some("ScheduleWakeup"), Call::Wakeup(prompt))
                        if arguments["stop"] != true =>
                    {
                        arguments["prompt"].as_str().is_some_and(|text| prompt.matches(text))
                    }
                    (Some("ScheduleWakeup"), Call::StopWakeup) => arguments["stop"] == true,
                    _ => false,
                }
        })
    }

    pub(super) fn refuse(&mut self, request: &Value) {
        if self.pending(request) {
            self.calls.retain(|(id, _)| request["tool_use_id"] != *id);
        }
    }

    fn forget_older_wakeups(&mut self, before: usize) {
        self.calls
            .extract_if(..before, |(_, call)| matches!(call, Call::Wakeup(_) | Call::StopWakeup))
            .for_each(drop);
    }

    pub(super) fn result(&mut self, thread: &str, id: &str, result: Option<&Value>, now: i64) {
        let Some(at) = self.calls.iter().position(|(pending, _)| pending == id) else {
            return;
        };
        let (created_by, call) = self.calls.remove(at);
        let Some(data) = result else { return };
        match call {
            Call::Create(prompt) if data["durable"] == false => {
                let (Some(id), Some(next), Some(recurring)) = (
                    data["id"].as_str().filter(|s| !s.is_empty()),
                    milliseconds(&data["nextFireAt"]),
                    data["recurring"].as_bool(),
                ) else {
                    return;
                };
                let repeat = if recurring {
                    let Some(age) = data["maxAgeMs"].as_i64().filter(|age| *age > 0) else {
                        return;
                    };
                    let Some(expires) = now
                        .checked_add(age)
                        .filter(|end| Timestamp::from_millisecond(*end).is_ok())
                    else {
                        return;
                    };
                    Some(Repeat {
                        description: Label::Unchecked(data["humanSchedule"].as_str().unwrap_or("Repeating").into()),
                        expires,
                    })
                } else {
                    None
                };
                let id = JobId::Cron(id.into());
                if self.jobs.contains_key(&id) {
                    return;
                }
                self.jobs.insert(
                    id,
                    Job {
                        created_by,
                        prompt,
                        repeat,
                        set: now,
                        next: Some(next),
                        turns: 0,
                    },
                );
            }
            Call::Delete { id, created_by } if data["id"] == id => {
                let target = if data["endedLoopWakeup"] == true {
                    JobId::Wakeup
                } else {
                    JobId::Cron(id)
                };
                if self.jobs.get(&target).is_none_or(|job| job.created_by != created_by) {
                    return;
                }
                self.jobs.remove(&target);
            }
            Call::List(snapshot) if snapshot == self.id() => {
                self.refresh(thread, &data["jobs"], "nextFireAt", now);
                return;
            }
            Call::Wakeup(prompt) if data["stopped"] != true => {
                let Some(next) = milliseconds(&data["scheduledFor"]) else {
                    return;
                };
                self.forget_older_wakeups(at);
                self.jobs.insert(
                    JobId::Wakeup,
                    Job {
                        created_by,
                        prompt,
                        repeat: None,
                        set: now,
                        next: Some(next),
                        turns: 0,
                    },
                );
            }
            Call::StopWakeup if data["stopped"] == true => {
                self.forget_older_wakeups(at);
                if self.jobs.remove(&JobId::Wakeup).is_none() {
                    return;
                }
            }
            _ => return,
        }
        self.show(thread, true);
    }

    fn refresh(&mut self, thread: &str, jobs: &Value, field: &str, now: i64) {
        let Some(list) = jobs.as_array() else { return };
        let mut ids = HashSet::new();
        if list.iter().any(|item| {
            item["id"]
                .as_str()
                .is_none_or(|id| id.trim().is_empty() || !ids.insert(id))
        }) {
            return;
        }
        let before = self.jobs.len();
        let complete_stop = field == "next_fire_at"
            && list.iter().all(|job| {
                job["prompt"].as_str().is_some_and(|prompt| !prompt.trim().is_empty())
                    && job["schedule"]
                        .as_str()
                        .is_some_and(|schedule| !schedule.trim().is_empty())
                    && job["recurring"].is_boolean()
                    && milliseconds(&job["next_fire_at"]).is_some()
            });
        if complete_stop {
            self.jobs.retain(|id, job| match id {
                JobId::Cron(name) => ids.contains(name.as_str()) || !job.last_run_due(now),
                JobId::Wakeup => true,
            });
        }
        let ended = before != self.jobs.len();
        let mut changed = false;
        for item in list {
            if field == "nextFireAt" && item["durable"] != false {
                continue;
            }
            let Some(id) = item["id"].as_str() else { return };
            let Some(job) = self.jobs.get_mut(&JobId::Cron(id.into())) else {
                continue;
            };
            if item["prompt"].as_str().is_some_and(|prompt| job.prompt.matches(prompt))
                && let Some(next) = milliseconds(&item[field])
                && job.next.is_none_or(|at| next > at)
                && (next > now
                    || (complete_stop
                        && item["recurring"] == true
                        && job.repeat.as_ref().is_some_and(|repeat| next >= repeat.expires)))
            {
                job.next = Some(next);
                changed = true;
            }
        }
        if changed || ended {
            self.show(thread, ended);
        }
    }

    pub(super) fn timeout(&self) -> Option<Duration> {
        if self.prompt_id.is_some() {
            return None;
        }
        let end = self.jobs.values().filter_map(Job::expires_before_delivery).min()?;
        let left = end.saturating_sub(Timestamp::now().as_millisecond()).clamp(0, 60_000);
        Some(Duration::from_millis(left as u64))
    }

    pub(super) fn expire(&mut self, now: i64) {
        if self.prompt_id.is_some() {
            return;
        }
        let before = self.jobs.len();
        self.jobs
            .retain(|_, job| job.expires_before_delivery().is_none_or(|end| end > now));
        if self.jobs.len() != before
            && let Some(wait) = self.wait.clone()
        {
            self.show(&wait.thread, true);
        }
    }

    pub(super) fn finished(&mut self) {
        self.calls.clear();
        self.delivery = None;
        self.prompt_id = None;
    }

    pub(super) fn lifecycle(&mut self, value: &Value) {
        let Some(id) = value["command_uuid"].as_str().filter(|s| !s.is_empty()) else {
            return;
        };
        if value["state"] != "started" {
            if self.delivery.as_ref().is_some_and(|(current, _)| current == id) {
                self.delivery = None;
            }
            return;
        }
        let source = match value["wakeup_source"].as_str() {
            Some("loop_wakeup") => {
                let Some(next) = milliseconds(&value["scheduled_for"]) else {
                    return;
                };
                Source::Wakeup(next)
            }
            Some("schedule_wakeup") => Source::Cron,
            _ => {
                self.delivery = None;
                return;
            }
        };
        if self.commands.insert(id.into()) {
            self.delivery = Some((id.into(), source));
        }
    }

    pub(super) fn hook(&mut self, thread: &str, request: &Value, now: i64) {
        let input = &request["input"];
        let Some(id) = input["prompt_id"].as_str().filter(|s| !s.trim().is_empty()) else {
            return;
        };
        if request["callback_id"] == caller::PROMPT && input["hook_event_name"] == "UserPromptSubmit" {
            self.prompt_id = Some(id.into());
            if let Some(prompt) = input["prompt"].as_str() {
                self.submitted(thread, prompt, now);
            }
        } else if request["callback_id"] == caller::SCHEDULE_STOP
            && input["hook_event_name"] == "Stop"
            && self.prompt_id.as_deref() == Some(id)
        {
            self.prompt_id = None;
            self.refresh(thread, &input["session_crons"], "next_fire_at", now);
        }
    }

    fn submitted(&mut self, thread: &str, prompt: &str, now: i64) {
        let Some((_, source)) = self.delivery.as_mut() else {
            return;
        };
        let Some((id, job)) = self
            .jobs
            .iter_mut()
            .filter(|(id, job)| match (&*source, id) {
                (Source::Wakeup(next), JobId::Wakeup) => job.next == Some(*next),
                (Source::Cron, JobId::Cron(_)) => job.next.is_none_or(|at| at <= now + 1000),
                _ => false,
            })
            .filter(|(_, job)| {
                job.prompt.matches(prompt)
                    || (matches!(source, Source::Wakeup(_)) && job.prompt.matches(SELF_PACED_LOOP))
            })
            .min_by_key(|(_, job)| job.next.unwrap_or(i64::MAX))
        else {
            if matches!(source, Source::Cron) {
                *source = Source::Submitted;
            }
            return;
        };
        *source = Source::Submitted;
        let last = job.repeat.as_ref().is_none_or(|repeat| now >= repeat.expires);
        if last {
            let key = id.clone();
            self.jobs.remove(&key);
        } else {
            job.next = None;
            job.turns += 1;
        }
        self.show(thread, last);
    }

    pub(super) fn delivering(&self) -> bool {
        self.delivery.is_some()
    }

    pub(super) fn submitted_job(&self) -> bool {
        matches!(self.delivery, Some((_, Source::Submitted)))
    }

    pub(super) fn heading(&mut self) -> Option<String> {
        self.delivery
            .take()
            .is_some_and(|(_, source)| matches!(source, Source::Submitted))
            .then(|| "Claude Code started a scheduled turn".into())
    }
}
