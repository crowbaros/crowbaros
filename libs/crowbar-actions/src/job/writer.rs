// SPDX-License-Identifier: MIT

use super::{Job, JobKind, JobRequest, Jobs, Step, StepName, StepState, UpdateNotes, this_boot};
use crate::error::ActionError;
use crate::root_helper;
use serde::Serialize;
use std::fs::File;
use std::io::Write as _;
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const LOG_LIMIT: usize = 1024 * 1024;
const LOG_FULL: &str = "\nThe rest of the output was left out.\n";
const BETWEEN_PROGRESS: Duration = Duration::from_secs(1);

/// The one place a job runs in, held.
pub struct Held {
    jobs: Jobs,
    lock: File,
}

/// What a job is before its first part begins.
pub struct NewJob {
    pub request: JobRequest,
    pub title: String,
    pub steps: Vec<StepName>,
    pub update: Option<UpdateNotes>,
}

/// The one that writes a job's file while the job runs. The place it runs in
/// is let go when this is dropped.
pub struct Writer<R> {
    held: Held,
    kind: JobKind,
    under_way: Mutex<UnderWay<R>>,
}

struct UnderWay<R> {
    job: Job<R>,
    written: Instant,
    shown: Vec<Option<u64>>,
    log: File,
    logged: usize,
}

pub(crate) fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_secs())
}

fn percents<R>(job: &Job<R>) -> Vec<Option<u64>> {
    job.steps
        .iter()
        .map(|step| step.done.zip(step.total).map(|(done, total)| done * 100 / total.max(1)))
        .collect()
}

impl Held {
    pub(super) fn new(jobs: Jobs, lock: File) -> Self {
        Self { jobs, lock }
    }

    pub(super) fn write<R: Serialize>(&self, kind: JobKind, job: &Job<R>) -> Result<(), ActionError> {
        let bytes = serde_json::to_vec(job).map_err(|e| ActionError::internal(e.to_string()))?;
        crowbar_fs::config::write_private_atomic(&self.jobs.path(kind.file()), &bytes)
            .map_err(|e| ActionError::io(format!("Cannot keep what is being installed: {e}")))
    }

    /// Begins the job, which any program can follow from here on.
    pub fn begin<R: Serialize>(self, kind: JobKind, new: NewJob) -> Result<Writer<R>, ActionError> {
        let started_at = now();
        let steps = new.steps.into_iter().map(|step| Step {
            step,
            state: StepState::Waiting,
            at: None,
            done: None,
            total: None,
            now: None,
        });
        let job = Job {
            id: format!("{started_at}-{}", std::process::id()),
            boot: this_boot().unwrap_or_default(),
            started_at,
            thread: root_helper::thread_id_from_env(),
            request: new.request,
            title: new.title,
            steps: steps.collect(),
            can_stop: true,
            result: None,
            seen: false,
            update: new.update,
        };
        let log = self.jobs.path(kind.log());
        crowbar_fs::config::write_private_atomic(&log, b"")
            .and_then(|()| File::options().append(true).open(&log))
            .map_err(|e| ActionError::io(format!("Cannot keep the output in {}: {e}", log.display())))
            .and_then(|log| {
                (&self.lock)
                    .write_all(job.id.as_bytes())
                    .map_err(|e| ActionError::io(format!("Cannot hold the place for this change: {e}")))?;
                self.write(kind, &job)?;
                Ok(Writer {
                    held: self,
                    kind,
                    under_way: Mutex::new(UnderWay {
                        shown: percents(&job),
                        job,
                        written: Instant::now(),
                        log,
                        logged: 0,
                    }),
                })
            })
    }
}

impl<R: Serialize + Clone> Writer<R> {
    fn under_way(&self) -> MutexGuard<'_, UnderWay<R>> {
        self.under_way.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn id(&self) -> String {
        self.under_way().job.id.clone()
    }

    pub fn job(&self) -> Job<R> {
        self.under_way().job.clone()
    }

    /// Changes the job and writes it at once.
    pub fn change(&self, change: impl FnOnce(&mut Job<R>)) {
        let mut under_way = self.under_way();
        change(&mut under_way.job);
        self.write_now(&mut under_way);
    }

    fn write_now(&self, under_way: &mut UnderWay<R>) {
        if let Err(e) = self.held.write(self.kind, &under_way.job) {
            eprintln!("crowbar: {e}");
        }
        under_way.shown = percents(&under_way.job);
        under_way.written = Instant::now();
    }

    pub fn begin_step(&self, name: StepName) {
        self.change(|job| {
            for step in job.steps.iter_mut().filter(|step| step.step == name) {
                step.state = StepState::Running;
                step.at = Some(now());
            }
        });
    }

    pub fn end_step(&self, name: StepName, state: StepState) {
        self.change(|job| {
            for step in job.steps.iter_mut().filter(|step| step.step == name) {
                step.state = state;
                step.now = None;
            }
        });
    }

    /// Notes how far a part is, and what it is at. It never goes back or past
    /// `total`. It is written at most once a second, and only when a whole
    /// percent more is done.
    pub fn progress(&self, name: StepName, done: u64, total: u64, at: Option<&str>) {
        let mut under_way = self.under_way();
        for step in under_way.job.steps.iter_mut().filter(|step| step.step == name) {
            step.done = Some(done.max(step.done.unwrap_or(0)).min(total));
            step.total = Some(total);
            step.now = at.map(str::to_string);
        }
        if under_way.written.elapsed() >= BETWEEN_PROGRESS && percents(&under_way.job) != under_way.shown {
            self.write_now(&mut under_way);
        }
    }

    /// Adds raw output to the job's log, up to 1 MiB of it.
    pub fn log(&self, text: &str) {
        let mut under_way = self.under_way();
        if under_way.logged > LOG_LIMIT {
            return;
        }
        under_way.logged += text.len();
        let text = if under_way.logged > LOG_LIMIT { LOG_FULL } else { text };
        let _ = under_way.log.write_all(text.as_bytes());
    }

    pub(super) fn while_it_can_stop(&self, end: impl FnOnce()) {
        let under_way = self.under_way();
        if under_way.job.can_stop {
            end();
        }
    }
}
