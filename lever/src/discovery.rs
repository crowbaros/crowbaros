//! Harness-agnostic external session discovery and imported history types.
//!
//! When a person runs a harness by hand in a terminal, Lever discovers those
//! sessions without keeping the harness running:
//!
//! 1. Each harness implements [`SessionDiscoverer`], declaring which on-disk
//!    store paths to watch ([`Target`]) and how to list sessions on demand.
//! 2. [`StoreWatcher`](crate::watcher::StoreWatcher) watches those paths with
//!    Linux `inotify` inside Lever's `poll(2)` loop (zero idle wakeups).
//! 3. After a short debounce, [`DiscoveryRunner`] runs
//!    [`SessionDiscoverer::list_sessions`] on a background thread and wakes
//!    Lever's `poll(2)` loop over a non-blocking pipe.
//! 4. When the person opens a discovered thread, Lever reads its history into
//!    Lever's own SQLite record as a harness-agnostic
//!    [`SessionHistory`](crate::harness::SessionHistory).

use crate::harness::ExternalSession;
use crate::sys::{self, WakePipe};
use crate::watcher::StoreWatcher;
use crowbar_fs::dir_watcher::Target;
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::io;
use std::os::fd::RawFd;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

/// Pluggable per-harness contract for discovering sessions started outside Lever.
pub trait SessionDiscoverer: Send + Sync {
    /// On-disk store paths whose changes mean sessions may have been created or
    /// updated by hand. Lever asks again after each change, and watches
    /// what this gives then.
    fn watch_specs(&self) -> Vec<Target>;

    /// Whether the harness's store already holds data on disk. When `false`,
    /// Lever skips any startup scan so a fresh boot with no prior sessions
    /// spawns nothing.
    fn has_store_data(&self) -> bool;

    /// Lists sessions from the harness's store without keeping a long-lived
    /// harness process running. What it lists is then classified by
    /// [`Self::classify_sessions`].
    fn list_sessions(&self) -> Result<Listing, String>;

    /// Takes the waits this start of Lever uses in place of its own.
    fn set_waits(&mut self, _waits: DiscoveryWaits) {}

    /// Whether raw ACP `session/list` results need harness-specific
    /// classification (e.g. distinguishing subagent or empty sessions).
    fn needs_classification(&self) -> bool {
        false
    }

    /// Classifies raw `session/list` results, from [`Self::list_sessions`] or
    /// an already-running ACP harness, given what Lever already knows.
    fn classify_sessions(&self, sessions: Vec<ExternalSession>, _known: &KnownSessions) -> Classified {
        Classified {
            sessions,
            ..Classified::default()
        }
    }
}

/// What a one-shot listing found.
#[derive(Default)]
pub struct Listing {
    pub sessions: Vec<ExternalSession>,
    pub unreadable: usize,
    /// When the first request for sessions was made, after initialization.
    pub started: Option<Instant>,
    /// The write bound before the first request, absent when the store stayed quiet.
    pub startup_writes: Option<usize>,
    /// Whether the first of two requests for the same list saw a store write.
    pub first_list_write: bool,
    /// The store, watched since the listing was taken, when it is.
    pub watcher: Option<StoreWatcher>,
    /// Whether the harness offers no list of its sessions, so no store write
    /// can change what this found.
    pub cannot_list: bool,
}

impl Listing {
    /// Whether the store changed since the watcher was armed or last drained.
    /// Listing requests and exports can also cause these writes.
    pub fn changed_since(&mut self) -> bool {
        self.watcher.as_mut().is_some_and(StoreWatcher::drain_changed)
    }
}

/// The store writes a discovery pass can act on.
#[derive(Debug, Clone, Copy, Default)]
pub struct StoreWrites {
    /// The most recent write, including one a command may have made itself.
    pub latest: Option<Instant>,
    /// The last write observed outside a discovery pass or background export.
    pub idle: Option<Instant>,
    /// The two preceding writes, most recent first.
    pub previous: [Option<Instant>; 2],
    /// The most recent write that can invalidate a foreground recheck.
    pub foreground: Option<Instant>,
    /// The most recent write that can invalidate a background recheck.
    pub background: Option<Instant>,
    /// A write eligible for one last check within the foreground budget.
    pub foreground_only: Option<Instant>,
}

impl StoreWrites {
    fn revisit(&mut self, write: Instant, include_background: bool) {
        self.foreground = self.foreground.max(Some(write));
        if include_background {
            self.background = self.background.max(Some(write));
        }
    }
}

/// What Lever already knows of a harness's sessions.
#[derive(Debug, Clone, Default)]
pub struct KnownSessions {
    /// When Lever asked the harness for this listing, before any of its pages arrived.
    pub listing_started: Option<Instant>,
    /// The fingerprint of the listing being classified.
    pub listing_fingerprint: u64,
    /// How many requests for the list saw a store write.
    pub listing_writes: u8,
    /// The write bound while the listing process started, absent if the store stayed quiet.
    pub startup_writes: Option<usize>,
    pub writes: StoreWrites,
    /// Classifications awaiting a listing taken after a concurrent store write.
    pub unverified: HashMap<String, ExternalSession>,
    /// Sessions of Lever's threads, and those its harness holds now.
    pub owned: HashSet<String>,
    /// Sessions that are never threads: subagents, deleted, probes, replaced.
    pub ignored: HashSet<String>,
    /// Sessions found empty or archived, by the `updated` stamp they had.
    pub quiet: HashMap<String, String>,
}

impl KnownSessions {
    /// Whether a listed session is one found empty or archived, unchanged
    /// since: it is not a thread.
    pub fn is_quiet(&self, session: &ExternalSession) -> bool {
        session.stamp.is_some() && self.quiet.get(&session.harness_session_id) == session.stamp.as_ref()
    }

    /// Whether a listed session needs classifying.
    pub fn unseen(&self, session: &ExternalSession) -> bool {
        let sid = &session.harness_session_id;
        !session.is_subagent && !self.owned.contains(sid) && !self.ignored.contains(sid) && !self.is_quiet(session)
    }
}

/// New classifications that need a fresh listing if the store changed.
#[derive(Debug)]
pub struct Verification {
    /// The first result a concurrent write can invalidate, after known and confirmed sessions.
    pub first: usize,
    /// The earliest time a further write could invalidate these results.
    pub since: Instant,
    /// When an unchanged listing finished and how many of its requests wrote.
    pub listing_writes: Option<(Instant, u8)>,
    /// Whether this pass was itself checking earlier results.
    pub relisted: bool,
}

impl Verification {
    pub(crate) fn needs_listing(&self, writes: StoreWrites) -> bool {
        let Some(latest) = writes.latest.filter(|at| *at >= self.since) else {
            return false;
        };
        let Some((end, count)) = self.listing_writes else {
            return true;
        };
        latest >= end
            || match count {
                1 => writes.previous[0] >= Some(self.since),
                2 => writes.previous[1] >= Some(self.since),
                _ => true,
            }
    }
}

/// The last time a listing checked its store and whether it watched every target.
#[derive(Debug)]
pub struct StoreCheck {
    at: Instant,
    covered: bool,
}

/// What classifying a listing found.
#[derive(Debug, Default)]
pub struct Classified {
    /// The sessions to apply: threads, subagents, and those already known.
    pub sessions: Vec<ExternalSession>,
    pub verification: Option<Verification>,
    /// Whether an unchanged listing that wrote again only confirmed earlier results.
    pub repeated_confirmation: bool,
    pub unreadable: usize,
    /// Whether the store may have changed after the listing was taken: it
    /// ran commands of the harness's own then, which write to its store, or
    /// the listing saw a write then.
    pub changed_after: bool,
    /// Earliest write the service must check against a live or changed listing.
    pub listing_write_since: Option<Instant>,
    /// Earliest write that can require a fresh listing for this pass's regular exports.
    pub export_write_since: Option<Instant>,
    pub final_check: Option<StoreCheck>,
    /// Whether sessions were left for the next pass.
    pub more: bool,
    /// Sessions newly found empty or archived, with their stamps.
    pub quiet: Vec<(String, String)>,
    /// The soonest a session whose export failed may be tried again, when
    /// one was left for then.
    pub retry_at: Option<Instant>,
    /// Ask for a fresh listing when this classification finishes in the background.
    pub rescan_when_done: Option<std::thread::JoinHandle<()>>,
    /// Whether a future listing still has to reconcile a delayed classification.
    pub pending: bool,
    /// Whether the delayed command is itself revisiting a quiet session.
    pub rechecking: bool,
    /// A write that may have invalidated a completed background recheck.
    pub reconcile: Option<Instant>,
    /// The earliest point when another write could invalidate a quiet session.
    pub quiet_since: Option<Instant>,
    /// Whether this listing repeated a single startup write seen on the previous listing.
    pub repeated_startup: bool,
}

/// What a job found, and a fingerprint of the listing it classified.
type JobResult = Result<(Classified, u64), String>;
type PendingScan = Arc<Mutex<Option<JobResult>>>;
/// A finished job: what it found and the fingerprint of its listing, or
/// why it failed, and whether another pass was asked for while it ran.
pub type FinishedJob = (Result<(Classified, u64), String>, bool);

/// Non-blocking runner for a [`SessionDiscoverer`] that integrates with
/// Lever's `poll(2)` loop over a self-pipe.
pub struct DiscoveryRunner {
    discoverer: Arc<dyn SessionDiscoverer>,
    wake: WakePipe,
    result: PendingScan,
    resume_classification: Arc<Mutex<Option<mpsc::Sender<()>>>>,
    deferred_ready: Arc<AtomicBool>,
    in_flight: bool,
    rescan_wanted: bool,
}

impl DiscoveryRunner {
    pub fn new(discoverer: Box<dyn SessionDiscoverer>) -> io::Result<Self> {
        let wake = WakePipe::new()?;
        Ok(Self {
            discoverer: Arc::from(discoverer),
            wake,
            result: Arc::new(Mutex::new(None)),
            resume_classification: Arc::default(),
            deferred_ready: Arc::default(),
            in_flight: false,
            rescan_wanted: false,
        })
    }

    pub fn fd(&self) -> RawFd {
        self.wake.fd()
    }

    pub fn watch_specs(&self) -> Vec<Target> {
        self.discoverer.watch_specs()
    }

    pub fn has_store_data(&self) -> bool {
        self.discoverer.has_store_data()
    }

    pub fn needs_classification(&self) -> bool {
        self.discoverer.needs_classification()
    }

    /// Starts a background scan if none is running; otherwise marks that one
    /// more scan should run after the current one completes.
    pub fn request_scan(&mut self, mut known: KnownSessions) {
        let discoverer = Arc::clone(&self.discoverer);
        let resume_classification = Arc::clone(&self.resume_classification);
        let wake = self.wake.sender();
        self.start_job("lever-discover", move || {
            known.listing_started = Some(Instant::now());
            let mut listing = discoverer.list_sessions()?;
            known.listing_started = listing.started.or(known.listing_started);
            known.listing_fingerprint = listing_fingerprint(&listing.sessions);
            known.startup_writes = listing.startup_writes;
            known.listing_writes = u8::from(listing.first_list_write) + u8::from(listing.changed_since());
            let mut quiet_until = None;
            let mut changed_before_exports = false;
            if listing.startup_writes.is_some() || (known.listing_writes > 0 && discoverer.needs_classification()) {
                let (resume, ready) = mpsc::channel();
                *resume_classification
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(resume);
                drop(resume_classification);
                wake.wake();
                ready.recv().map_err(|_| "discovery stopped".to_string())?;
                let now = Instant::now();
                changed_before_exports = listing.changed_since();
                if !changed_before_exports
                    && known.listing_writes == 0
                    && listing
                        .watcher
                        .as_ref()
                        .is_some_and(|w| w.covers(&discoverer.watch_specs()))
                {
                    quiet_until = Some(now);
                }
            }
            let mut found = discoverer.classify_sessions(std::mem::take(&mut listing.sessions), &known);
            if let Some(at) = quiet_until.or(known
                .listing_started
                .filter(|_| known.startup_writes.is_none() && known.listing_writes == 0))
            {
                for since in [&mut found.quiet_since, &mut found.export_write_since]
                    .into_iter()
                    .flatten()
                {
                    *since = (*since).min(at);
                }
            }
            if let Some(check) = &mut found.verification {
                if let Some(at) = quiet_until
                    && Some(check.since) == known.listing_started
                {
                    check.since = at;
                } else if changed_before_exports {
                    check.listing_writes = None;
                }
            }
            found.unreadable += listing.unreadable;
            // Fold changes observed during the job so only post-handoff changes re-trigger.
            let checked_at = Instant::now();
            let listing_changed =
                changed_before_exports || known.listing_writes > 0 || !found.changed_after && listing.changed_since();
            if listing_changed && discoverer.needs_classification() {
                found.listing_write_since = known.listing_started;
            }
            found.changed_after |= listing_changed;
            if !found.changed_after && !listing.cannot_list {
                found.final_check = Some(StoreCheck {
                    at: checked_at,
                    covered: listing
                        .watcher
                        .as_ref()
                        .is_some_and(|w| w.covers(&discoverer.watch_specs())),
                });
            }
            Ok((found, known.listing_fingerprint))
        });
    }

    /// Classifies raw `session/list` results from an already-running harness on
    /// the background thread so `poll(2)` never blocks.
    pub fn request_classify(&mut self, sessions: Vec<ExternalSession>, mut known: KnownSessions) {
        let discoverer = Arc::clone(&self.discoverer);
        self.start_job("lever-classify", move || {
            known.listing_fingerprint = listing_fingerprint(&sessions);
            let mut found = discoverer.classify_sessions(sessions, &known);
            // Mark changed_after since a live harness cannot be store-watched apart from its own turn.
            found.changed_after = true;
            found.listing_write_since = known.listing_started;
            Ok((found, known.listing_fingerprint))
        });
    }

    /// Whether a scan or classification is running on the background thread.
    pub fn in_flight(&self) -> bool {
        self.in_flight
    }

    /// Asks for one more scan once the running job ends.
    pub fn want_rescan(&mut self) {
        self.rescan_wanted = true;
    }

    fn start_job(&mut self, name: &str, job: impl FnOnce() -> JobResult + Send + 'static) {
        if self.in_flight {
            self.rescan_wanted = true;
            return;
        }
        self.in_flight = true;
        let result_slot = Arc::clone(&self.result);
        let deferred_ready = Arc::clone(&self.deferred_ready);
        let wake = self.wake.sender();
        let spawned = std::thread::Builder::new().name(name.to_string()).spawn(move || {
            // A job that panics still reports, so discovery is never left in flight.
            let mut outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(job))
                .unwrap_or_else(|_| Err("session discovery failed".to_string()));
            let deferred = outcome
                .as_mut()
                .ok()
                .and_then(|(found, _)| found.rescan_when_done.take());
            if let Ok(mut guard) = result_slot.lock() {
                *guard = Some(outcome);
            }
            wake.wake();
            if let Some(worker) = deferred {
                let _ = worker.join();
                deferred_ready.store(true, Ordering::Release);
                wake.wake();
            }
        });
        if spawned.is_err() {
            self.in_flight = false;
        }
    }

    pub(crate) fn take_deferred_rescan(&self) -> bool {
        !self.in_flight && self.deferred_ready.swap(false, Ordering::AcqRel)
    }

    /// Drains the wake pipe and returns any completed scan result, the
    /// fingerprint of what it listed, and whether another scan was requested
    /// while it ran. Drain the store watcher first. A listing that saw
    /// writes during startup or either request can wake the service here
    /// so both watchers have seen those writes before the first export.
    pub fn take_result(&mut self) -> Option<FinishedJob> {
        self.wake.drain();
        if let Some(resume) = self.resume_classification.lock().ok()?.take() {
            let _ = resume.send(());
            return None;
        }
        let outcome = self.result.lock().ok().and_then(|mut g| g.take())?;
        self.in_flight = false;
        let rescan = std::mem::take(&mut self.rescan_wanted);
        Some((outcome, rescan))
    }
}

/// How long discovery waits before it does each thing.
#[derive(Debug, Clone, Copy)]
pub struct DiscoveryWaits {
    /// How long a harness's store goes unwritten before Lever lists its
    /// sessions.
    pub debounce: Duration,
    /// How long after a full run of unchanged follow-ups the one later pass
    /// looks again.
    pub recheck: Duration,
    /// How long the first export of a pass holds the pass before it goes on
    /// in the background.
    pub export_foreground: Duration,
    /// How long one export may run before it is ended.
    pub export_timeout: Duration,
    /// How long a session whose export failed or proved nothing waits before
    /// it is first tried again.
    pub export_retry: Duration,
}

impl DiscoveryWaits {
    pub const DEFAULT: Self = Self {
        debounce: Duration::from_millis(400),
        recheck: RECONCILE_AFTER,
        export_foreground: Duration::from_millis(500),
        export_timeout: Duration::from_secs(15),
        export_retry: Duration::from_secs(5),
    };
}

impl From<Duration> for DiscoveryWaits {
    fn from(debounce: Duration) -> Self {
        Self {
            debounce,
            ..Self::DEFAULT
        }
    }
}

/// The longest a store that keeps changing holds back a discovery pass.
pub const DISCOVERY_MAX_WAIT: Duration = Duration::from_secs(2);

/// When Lever runs a discovery pass. A change to a harness's store schedules
/// one after a quiet `debounce`, but never later than `max_wait` after the
/// first change, so a store that keeps changing is still read.
///
/// A write during a pass can come from the harness itself. The schedule
/// limits follow-ups when a listing repeats without progress. A background
/// export can keep writing after a pass ends. The service drains the store
/// watcher before calling [`Self::pass_finished`].
#[derive(Debug)]
pub struct DiscoverySchedule {
    debounce: Duration,
    max_wait: Duration,
    /// When the store's changes bring a pass.
    debounce_due: Option<Instant>,
    /// When a pass was asked for, whatever the store does.
    requested_due: Option<Instant>,
    dirty_since: Option<Instant>,
    missed: Option<Instant>,
    busy_writes: [Option<Instant>; 2],
    continuing: bool,
    pub(crate) writes: StoreWrites,
    pub(crate) rechecking: bool,
    pub(crate) classification_pending: bool,
    followup_next: bool,
    followup_now: bool,
    last_listing: Option<u64>,
    /// Follow-ups in a row that listed the same and saw a change after.
    unchanged_followups: u32,
    reconciliation: Reconciliation,
    pub(crate) recheck_after: Duration,
}

#[derive(Debug, Clone, Copy)]
enum Reconciliation {
    Available,
    Scheduled { due: Instant, write: Instant },
    Done { checked_extra_write: bool },
}

/// How long after a full run of unchanged follow-ups the one later pass
/// looks again.
pub const RECONCILE_AFTER: Duration = Duration::from_secs(5);

/// How many follow-ups in a row that list the same, classify nothing, and
/// see a change after listing may each bring another: a harness that writes
/// as it ends would bring them for ever.
const MAX_UNCHANGED_FOLLOWUPS: u32 = 3;

/// How a pass ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PassEnd {
    /// It listed: the listing's fingerprint ([`listing_fingerprint`]),
    /// whether the store may have changed after it was taken, and whether it
    /// recorded a session Lever did not know of. A follow-up of a pass
    /// that recorded a session is not counted against the cap.
    Listed {
        fingerprint: u64,
        changed_after: bool,
        progressed: bool,
    },
    /// It failed, or was lost.
    Failed,
}

impl DiscoverySchedule {
    pub fn new(debounce: Duration, max_wait: Duration) -> Self {
        Self {
            debounce,
            max_wait,
            debounce_due: None,
            requested_due: None,
            dirty_since: None,
            missed: None,
            busy_writes: [None; 2],
            continuing: false,
            writes: StoreWrites::default(),
            rechecking: false,
            classification_pending: false,
            followup_next: false,
            followup_now: false,
            last_listing: None,
            unchanged_followups: 0,
            reconciliation: Reconciliation::Available,
            recheck_after: RECONCILE_AFTER,
        }
    }

    /// The harness's store changed. `busy` is whether a pass is running.
    pub fn store_changed(&mut self, now: Instant, busy: bool) {
        self.store_events(now, busy, 1);
    }

    pub(crate) fn store_events(&mut self, now: Instant, busy: bool, writes: usize) {
        for _ in 0..writes.clamp(1, self.writes.previous.len() + 1) {
            self.writes.previous = [self.writes.latest.replace(now), self.writes.previous[0]];
        }
        if busy {
            self.busy_writes = match writes {
                0 => self.busy_writes,
                1 => [Some(now), self.busy_writes[0]],
                _ => [Some(now); 2],
            };
            self.missed = Some(now);
            return;
        }
        if !self.classification_pending && writes > 0 {
            self.writes.idle = Some(now);
        }
        self.unchanged_followups = 0;
        self.revisit_after_write(now, true);
        self.followup_next = self.classification_pending;
        let since = *self.dirty_since.get_or_insert(now);
        self.debounce_due = Some((now + self.debounce).min(since + self.max_wait));
    }

    pub(crate) fn observe_handoff(&mut self, found: &mut Classified) {
        let quiet = found
            .final_check
            .as_ref()
            .is_some_and(|check| check.covered && self.missed < Some(check.at));
        let expected = usize::from(!quiet || found.repeated_startup);
        let during_listing = found
            .listing_write_since
            .is_some_and(|since| self.busy_writes[0] >= Some(since));
        let during_recheck = found
            .reconcile
            .or(found.quiet_since)
            .is_some_and(|since| self.busy_writes[expected] > Some(since));
        if during_listing || during_recheck {
            if matches!(self.reconciliation, Reconciliation::Done { .. }) {
                self.request_extra_check();
            } else {
                found.changed_after = true;
            }
        }
        if let Some(check) = &found.final_check
            && self.missed >= Some(check.at)
        {
            if check.covered {
                self.unchanged_followups = 0;
                if !found.pending && self.busy_writes[0] >= Some(check.at) {
                    self.writes.idle = self.busy_writes[0];
                }
                if matches!(self.reconciliation, Reconciliation::Done { .. }) {
                    self.writes.foreground_only = self.writes.foreground_only.max(self.missed);
                }
            }
            found.changed_after = true;
        }
    }

    pub(crate) fn follow_export(&mut self, export: Option<Instant>, listing: Option<Instant>) {
        if let Some(start) = export
            && matches!(self.reconciliation, Reconciliation::Done { .. })
            && self.unchanged_followups >= MAX_UNCHANGED_FOLLOWUPS
            && self.busy_writes[0] >= Some(listing.unwrap_or(start).min(start))
        {
            self.request_followup(start);
        }
    }

    fn revisit_after_write(&mut self, write: Instant, allow_background: bool) {
        self.writes.revisit(write, allow_background && !self.rechecking);
        if self.rechecking && matches!(self.reconciliation, Reconciliation::Done { .. }) {
            self.writes.foreground_only = self.writes.foreground_only.max(Some(write));
        }
    }

    /// Asks for a pass at `at` at the latest, whatever the store does.
    pub fn request(&mut self, at: Instant) {
        self.requested_due = Some(self.requested_due.map_or(at, |due| due.min(at)));
    }

    /// Asks for a pass at `at` at the latest that is a follow-up: one that
    /// tries again what a pass could not do, and brings no run of follow-ups
    /// of its own while it lists the same.
    pub fn request_followup(&mut self, at: Instant) {
        self.request(at);
        if self.debounce_due.is_none() {
            self.followup_next = true;
        }
    }

    fn due(&self) -> Option<Instant> {
        let later = match self.reconciliation {
            Reconciliation::Scheduled { due, .. } => Some(due),
            _ => None,
        };
        self.debounce_due
            .into_iter()
            .chain(self.requested_due)
            .chain(later)
            .min()
    }

    /// Whether a pass is due now, and if so, takes it.
    pub fn take_due(&mut self, now: Instant) -> bool {
        if !self.due().is_some_and(|due| now >= due) {
            return false;
        }
        if let Reconciliation::Scheduled { due, write } = self.reconciliation
            && due <= now
        {
            self.reconciliation = Reconciliation::Done {
                checked_extra_write: false,
            };
            self.writes.revisit(write, true);
            self.followup_next |= self.debounce_due.is_none();
        }
        self.debounce_due = None;
        self.requested_due = None;
        self.dirty_since = None;
        self.followup_now = std::mem::take(&mut self.followup_next);
        true
    }

    fn observe_listing(&mut self, fingerprint: u64, progressed: bool) -> bool {
        let changed = self.last_listing.replace(fingerprint) != Some(fingerprint);
        if !self.followup_now || changed || progressed {
            self.rechecking = false;
            self.unchanged_followups = 0;
            if !matches!(self.reconciliation, Reconciliation::Scheduled { .. }) {
                self.reconciliation = Reconciliation::Available;
            }
            return true;
        }
        false
    }

    pub(crate) fn continue_classification(&mut self, at: Instant, fingerprint: u64, progressed: bool) {
        self.observe_listing(fingerprint, progressed);
        self.continuing = true;
        self.request_followup(at);
    }

    pub(crate) fn reconcile_write(&mut self, now: Instant, write: Instant) {
        match &mut self.reconciliation {
            Reconciliation::Available => {
                self.reconciliation = Reconciliation::Scheduled {
                    due: now + self.recheck_after,
                    write,
                }
            }
            Reconciliation::Scheduled { write: pending, .. } => *pending = write.max(*pending),
            Reconciliation::Done { .. } => {
                if self.busy_writes[1] > Some(write) {
                    self.request_extra_check();
                }
            }
        }
    }

    fn request_extra_check(&mut self) {
        if let Reconciliation::Done { checked_extra_write } = &mut self.reconciliation
            && !*checked_extra_write
            && let Some(write) = self.busy_writes[0]
        {
            *checked_extra_write = true;
            self.writes.foreground_only = self.writes.foreground_only.max(Some(write));
            self.request_followup(write);
        }
    }

    /// The pass that was taken has ended.
    ///
    /// A change seen while it ran brings a follow-up. A follow-up brings
    /// another only when its listing changed, or when the store may have
    /// changed after its listing was taken: a write the listing saw then, or
    /// the harness's commands run then, which run only for sessions not yet
    /// classified, so this ends. A failed pass brings no follow-up of a
    /// follow-up.
    pub fn pass_finished(&mut self, now: Instant, end: PassEnd) {
        let continuing = std::mem::take(&mut self.continuing);
        let again = match end {
            PassEnd::Listed {
                fingerprint,
                changed_after,
                progressed,
            } => {
                let changed_after = changed_after || continuing;
                if self.missed.is_none() {
                    self.unchanged_followups = 0;
                }
                if self.observe_listing(fingerprint, progressed) {
                    true
                } else if changed_after && self.missed.is_some() && self.unchanged_followups < MAX_UNCHANGED_FOLLOWUPS {
                    self.unchanged_followups += 1;
                    true
                } else {
                    if changed_after && let Some(write) = self.missed.take() {
                        self.reconcile_write(now, write);
                    }
                    false
                }
            }
            PassEnd::Failed => !self.followup_now,
        };
        if let Some(write) = self.missed.take()
            && again
        {
            let allow_background = !continuing && !matches!(self.reconciliation, Reconciliation::Done { .. });
            self.revisit_after_write(write, allow_background);
            self.followup_next = true;
            self.request(now + self.debounce);
        }
    }

    /// How long until the next pass is due.
    pub fn wait(&self, now: Instant) -> Option<Duration> {
        self.due().map(|due| due.saturating_duration_since(now))
    }
}

/// A fingerprint of each session's ID, account, folder history, title and
/// update stamp, independent of the order of the listing.
pub fn listing_fingerprint(sessions: &[ExternalSession]) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut entries: Vec<_> = sessions
        .iter()
        .map(|s| {
            (
                &s.harness_session_id,
                &s.continuation_key,
                &s.cwd,
                &s.relocated_from,
                &s.title,
                &s.stamp,
            )
        })
        .collect();
    entries.sort();
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    entries.hash(&mut hasher);
    hasher.finish()
}

/// Converts the paths given with `--harness-watch` into [`Target`]s. A path
/// pointing to a specific file watches its parent directory filtered to that
/// filename; a directory (or not-yet-existing path without a clear file parent)
/// watches the directory itself.
pub fn watch_specs_from_paths(paths: &[PathBuf]) -> Vec<Target> {
    paths
        .iter()
        .map(|path| {
            if path.is_file()
                && let (Some(parent), Some(name)) = (path.parent(), path.file_name().and_then(|n| n.to_str()))
            {
                Target {
                    dir: parent.to_path_buf(),
                    filenames: vec![name.to_string()],
                }
            } else {
                Target {
                    dir: path.clone(),
                    filenames: Vec::new(),
                }
            }
        })
        .collect()
}

pub fn spec_has_data(spec: &Target) -> bool {
    if !spec.dir.is_dir() {
        return false;
    }
    if spec.filenames.is_empty() {
        return std::fs::read_dir(&spec.dir).ok().and_then(|mut it| it.next()).is_some();
    }
    spec.filenames.iter().any(|name| spec.dir.join(name).exists())
}

pub(crate) fn meta_indicates_subagent(meta: Option<&serde_json::Map<String, Value>>) -> bool {
    let Some(meta) = meta else {
        return false;
    };
    if meta.get("isSubagent").and_then(Value::as_bool) == Some(true)
        || meta.get("subagent").and_then(Value::as_bool) == Some(true)
    {
        return true;
    }
    for key in ["parentSessionId", "parentId", "parent_session_id", "parent_id"] {
        if meta
            .get(key)
            .and_then(Value::as_str)
            .is_some_and(|s| !s.trim().is_empty())
        {
            return true;
        }
    }
    false
}

/// Parses an RFC 3339 UTC/offset timestamp (e.g. `2026-11-27T05:16:54.415Z` or
/// `2026-11-27T00:16:54-05:00`) into Unix seconds.
pub fn parse_rfc3339_unix(input: &str) -> Option<i64> {
    let s = input.trim();
    if s.len() < 20 || !s.is_ascii() {
        return None;
    }
    let bytes = s.as_bytes();
    let digits = |range: std::ops::Range<usize>| bytes[range].iter().all(u8::is_ascii_digit);
    if !(digits(0..4) && digits(5..7) && digits(8..10) && digits(11..13) && digits(14..16) && digits(17..19)) {
        return None;
    }
    if bytes[4] != b'-'
        || bytes[7] != b'-'
        || !matches!(bytes[10], b'T' | b't' | b' ')
        || bytes[13] != b':'
        || bytes[16] != b':'
    {
        return None;
    }
    let year: i64 = s[0..4].parse().ok()?;
    let month: u32 = s[5..7].parse().ok()?;
    let day: u32 = s[8..10].parse().ok()?;
    let hour: i64 = s[11..13].parse().ok()?;
    let minute: i64 = s[14..16].parse().ok()?;
    let second: i64 = s[17..19].parse().ok()?;
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) || hour > 23 || minute > 59 || second > 60 {
        return None;
    }
    let mut rest = &s[19..];
    if let Some(after_dot) = rest.strip_prefix('.') {
        let digits = after_dot.bytes().take_while(u8::is_ascii_digit).count();
        if digits == 0 {
            return None;
        }
        rest = &after_dot[digits..];
    }
    let offset_secs: i64 = if rest == "Z" || rest == "z" {
        0
    } else if rest.len() == 6 && (rest.starts_with('+') || rest.starts_with('-')) && rest.as_bytes()[3] == b':' {
        let sign = if rest.starts_with('-') { -1 } else { 1 };
        if !rest[1..3].bytes().chain(rest[4..6].bytes()).all(|b| b.is_ascii_digit()) {
            return None;
        }
        let oh: i64 = rest[1..3].parse().ok()?;
        let om: i64 = rest[4..6].parse().ok()?;
        if oh > 23 || om > 59 {
            return None;
        }
        sign * (oh * 3600 + om * 60)
    } else {
        return None;
    };
    let days = sys::days_from_civil(year, month, day)?;
    Some(days * 86_400 + hour * 3600 + minute * 60 + second - offset_secs)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn parses_rfc3339_timestamps_with_utc_and_offsets() {
        assert_eq!(parse_rfc3339_unix("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(parse_rfc3339_unix("2026-11-27T05:16:54.415Z"), Some(1_795_756_614));
        assert_eq!(parse_rfc3339_unix("2026-11-27T00:16:54-05:00"), Some(1_795_756_614));
        assert_eq!(parse_rfc3339_unix("2024-02-29T12:00:00Z"), Some(1_709_208_000));
        assert_eq!(parse_rfc3339_unix("2025-02-29T12:00:00Z"), None);
        assert_eq!(parse_rfc3339_unix("not-a-timestamp"), None);
        assert_eq!(parse_rfc3339_unix("2026-01-01T00:00:0\u{e9}Z"), None);
        assert_eq!(parse_rfc3339_unix("2026-01-01T-1:00:00Z"), None);
        assert_eq!(parse_rfc3339_unix("2026-01-01T00:00:00+-1:00"), None);
    }

    fn listed(fingerprint: u64) -> PassEnd {
        PassEnd::Listed {
            fingerprint,
            changed_after: false,
            progressed: false,
        }
    }

    fn schedule() -> (DiscoverySchedule, Instant) {
        let ms = Duration::from_millis;
        (DiscoverySchedule::new(ms(400), ms(2000)), Instant::now())
    }

    #[test]
    fn idle_write_excludes_discovery_commands_and_structural_changes() {
        for busy in [false, true] {
            for pending in [false, true] {
                for writes in [0, 1, 2, usize::MAX] {
                    let (mut schedule, before) = schedule();
                    schedule.store_changed(before, false);
                    schedule.classification_pending = pending;
                    let now = before + Duration::from_secs(1);
                    schedule.store_events(now, busy, writes);
                    let independent = !busy && !pending && writes > 0;
                    assert_eq!(schedule.writes.idle, Some(if independent { now } else { before }));
                    assert_eq!(schedule.writes.latest, Some(now));
                }
            }
        }
    }

    #[test]
    fn only_the_expected_listing_writes_can_overlap_a_new_classification() {
        let batches = [0, 1, 2, 3, usize::MAX];
        for pattern in 0..batches.len().pow(6) {
            let (mut schedule, start) = schedule();
            let at = |tick| start + Duration::from_millis(tick);
            let since = at(1);
            let classified = at(4);
            let mut during = 0usize;
            let mut after = false;
            let mut remaining = pattern;
            for tick in 0..6 {
                let count = batches[remaining % batches.len()];
                remaining /= batches.len();
                if count > 0 {
                    let write = at(tick);
                    schedule.store_events(write, true, count);
                    if (since..classified).contains(&write) {
                        during = during.saturating_add(count);
                    }
                    after |= write >= classified;
                }
            }
            for expected in 0..=2 {
                let check = Verification {
                    first: 0,
                    since,
                    listing_writes: (expected > 0).then_some((classified, expected)),
                    relisted: true,
                };
                assert_eq!(
                    check.needs_listing(schedule.writes),
                    after || during > usize::from(expected),
                    "write pattern {pattern}, expected {expected}"
                );
            }
        }
    }

    #[test]
    fn a_passs_own_store_writes_bring_one_follow_up_and_then_quiet() {
        let ms = Duration::from_millis;
        let (mut s, t0) = schedule();
        s.store_changed(t0, false);
        assert!(!s.take_due(t0 + ms(399)));
        assert!(s.take_due(t0 + ms(400)));
        s.store_changed(t0 + ms(450), true);
        s.pass_finished(t0 + ms(600), listed(1));
        assert!(
            s.take_due(t0 + ms(1000)),
            "one follow-up, in case a change was the person's"
        );
        s.store_changed(t0 + ms(1050), true);
        s.pass_finished(t0 + ms(1200), listed(1));
        assert_eq!(s.wait(t0 + ms(1200)), None);
        for step in 0..100 {
            assert!(!s.take_due(t0 + ms(1200 + step * 100)));
        }
    }

    #[test]
    fn a_change_once_a_pass_has_ended_is_always_read() {
        let ms = Duration::from_millis;
        let (mut s, t0) = schedule();
        s.store_changed(t0, false);
        assert!(s.take_due(t0 + ms(400)));
        s.store_changed(t0 + ms(450), true);
        s.pass_finished(t0 + ms(500), listed(1));
        assert!(s.take_due(t0 + ms(900)));
        s.store_changed(t0 + ms(950), true);
        s.pass_finished(t0 + ms(1000), listed(1));
        s.store_changed(t0 + ms(1001), false);
        assert!(s.take_due(t0 + ms(1401)));
    }

    #[test]
    fn a_follow_up_whose_listing_changed_brings_another() {
        let ms = Duration::from_millis;
        let (mut s, t0) = schedule();
        s.store_changed(t0, false);
        assert!(s.take_due(t0 + ms(400)));
        s.store_changed(t0 + ms(450), true);
        s.pass_finished(t0 + ms(500), listed(1));
        assert!(s.take_due(t0 + ms(900)));
        s.store_changed(t0 + ms(950), true);
        s.pass_finished(t0 + ms(1000), listed(2));
        assert!(s.take_due(t0 + ms(1400)));
        s.store_changed(t0 + ms(1450), true);
        s.pass_finished(t0 + ms(1500), listed(2));
        assert_eq!(s.wait(t0 + ms(1500)), None);
    }

    #[test]
    fn a_follow_up_that_classified_after_listing_brings_a_fresh_listing() {
        let ms = Duration::from_millis;
        let (mut s, t0) = schedule();
        s.store_changed(t0, false);
        assert!(s.take_due(t0 + ms(400)));
        s.store_changed(t0 + ms(450), true);
        s.pass_finished(t0 + ms(500), listed(1));
        assert!(s.take_due(t0 + ms(900)));
        s.store_changed(t0 + ms(2000), true);
        s.pass_finished(
            t0 + ms(3000),
            PassEnd::Listed {
                fingerprint: 1,
                changed_after: true,
                progressed: true,
            },
        );
        assert!(s.take_due(t0 + ms(3400)), "a fresh listing, after the person's change");
        s.store_changed(t0 + ms(3450), true);
        s.pass_finished(t0 + ms(3500), listed(1));
        assert_eq!(s.wait(t0 + ms(3500)), None);
    }

    #[test]
    fn a_harness_that_writes_as_it_ends_brings_only_a_few_follow_ups() {
        let ms = Duration::from_millis;
        let (mut s, t0) = schedule();
        s.store_changed(t0, false);
        assert!(s.take_due(t0 + ms(400)));
        let after = PassEnd::Listed {
            fingerprint: 1,
            changed_after: true,
            progressed: false,
        };
        let mut passes = 1;
        let mut now = t0 + ms(400);
        for _ in 0..20 {
            s.store_changed(now + ms(10), true);
            s.pass_finished(now + ms(20), after);
            now += ms(500);
            if !s.take_due(now) {
                break;
            }
            passes += 1;
        }
        assert_eq!(passes, 2 + MAX_UNCHANGED_FOLLOWUPS);
        assert!(!s.take_due((now + RECONCILE_AFTER).checked_sub(ms(600)).unwrap()));
        let later = now + RECONCILE_AFTER;
        assert!(s.take_due(later));
        s.store_changed(later + ms(10), true);
        s.pass_finished(later + ms(20), after);
        assert_eq!(s.wait(later + ms(20)), None);
        let mut s2 = DiscoverySchedule::new(ms(400), ms(2000));
        s2.store_changed(t0, false);
        assert!(s2.take_due(t0 + ms(400)));
        let mut now = t0 + ms(400);
        loop {
            s2.store_changed(now + ms(10), true);
            s2.pass_finished(now + ms(20), after);
            now += ms(500);
            if !s2.take_due(now) {
                break;
            }
        }
        assert!(s2.take_due(now + RECONCILE_AFTER));
        s2.store_changed(now + RECONCILE_AFTER + ms(10), true);
        s2.pass_finished(
            now + RECONCILE_AFTER + ms(20),
            PassEnd::Listed {
                fingerprint: 2,
                changed_after: true,
                progressed: false,
            },
        );
        assert!(s2.wait(now + RECONCILE_AFTER + ms(20)).is_some());
    }

    #[test]
    fn idle_writes_between_live_listings_leave_the_first_overlapping_write_a_follow_up() {
        let live = PassEnd::Listed {
            fingerprint: 1,
            changed_after: true,
            progressed: false,
        };
        for quiet_passes in 0..=MAX_UNCHANGED_FOLLOWUPS + 2 {
            let (mut s, mut now) = schedule();
            s.request(now);
            assert!(s.take_due(now));
            s.classification_pending = true;
            s.pass_finished(now, live);
            for _ in 0..quiet_passes {
                s.store_changed(now, false);
                now += Duration::from_millis(400);
                assert!(s.take_due(now));
                s.pass_finished(now, live);
                assert_eq!(s.wait(now), None);
            }
            s.store_changed(now, false);
            now += Duration::from_millis(400);
            assert!(s.take_due(now));
            s.store_changed(now, true);
            s.pass_finished(now, live);
            assert!(
                s.take_due(now + Duration::from_millis(400)),
                "after {quiet_passes} quiet passes"
            );
        }
    }

    #[test]
    fn a_clean_listing_lets_another_run_of_writes_request_bounded_follow_ups() {
        bounded_follow_ups_after_reconciliation(false);
    }

    #[test]
    fn a_fresh_burst_after_a_busy_reconciliation_can_only_restart_immediate_follow_ups() {
        bounded_follow_ups_after_reconciliation(true);
    }

    fn bounded_follow_ups_after_reconciliation(dirty: bool) {
        let unchanged = PassEnd::Listed {
            fingerprint: 1,
            changed_after: true,
            progressed: false,
        };
        let (mut s, mut now) = schedule();
        let debounce = s.debounce;
        s.request(now);
        assert!(s.take_due(now));
        s.pass_finished(now, unchanged);
        s.classification_pending = true;
        s.rechecking = true;
        let allowed = now + debounce * (MAX_UNCHANGED_FOLLOWUPS + 1);
        for run in 0..4 {
            if run > 1 && !dirty {
                s.request_followup(now);
                assert!(s.take_due(now));
                s.pass_finished(now, unchanged);
            }
            s.store_changed(now, false);
            for _ in 0..=MAX_UNCHANGED_FOLLOWUPS {
                assert_eq!(s.wait(now), Some(debounce), "write run {run}");
                now += debounce;
                assert!(s.take_due(now));
                s.store_changed(now, true);
                s.pass_finished(now, unchanged);
            }
            if run == 0 {
                assert_eq!(s.wait(now), Some(RECONCILE_AFTER));
                now += RECONCILE_AFTER;
                assert!(s.take_due(now));
                if dirty {
                    s.store_changed(now, true);
                }
                s.pass_finished(now, unchanged);
            }
            assert_eq!(s.wait(now), None);
            assert_eq!(s.writes.background, Some(allowed));
            assert!(s.rechecking);
            assert!(matches!(
                s.reconciliation,
                Reconciliation::Done {
                    checked_extra_write: false
                }
            ));
        }
    }

    #[test]
    fn an_export_finishing_during_debounce_cannot_hide_a_trailing_store_write() {
        let (mut schedule, mut now) = schedule();
        let unchanged = PassEnd::Listed {
            fingerprint: 1,
            changed_after: true,
            progressed: false,
        };
        schedule.request(now);
        for _ in 0..MAX_UNCHANGED_FOLLOWUPS + 3 {
            assert!(schedule.take_due(now));
            schedule.store_changed(now, true);
            schedule.pass_finished(now, unchanged);
            now += RECONCILE_AFTER;
        }
        assert_eq!(schedule.wait(now), None);
        schedule.store_changed(now, false);
        schedule.request_followup(now);
        assert!(schedule.take_due(now));
        schedule.store_changed(now, true);
        schedule.pass_finished(now, unchanged);
        assert!(schedule.take_due(now + Duration::from_millis(400)));
    }

    #[test]
    fn a_write_during_a_backlog_survives_every_pass_needed_to_drain_it() {
        for passes in 1..=MAX_UNCHANGED_FOLLOWUPS + 3 {
            let (mut s, mut now) = schedule();
            s.request(now);
            assert!(s.take_due(now));
            let write = now + Duration::from_millis(50);
            s.store_changed(write, true);
            for _ in 0..passes {
                now += Duration::from_secs(2);
                s.continue_classification(now, 1, false);
                assert!(s.take_due(now));
                assert_eq!(s.writes.foreground, None);
            }
            s.pass_finished(now, listed(1));
            assert!(s.take_due(now + Duration::from_millis(400)));
            assert_eq!(s.writes.foreground, Some(write));
            s.pass_finished(now + Duration::from_secs(1), listed(1));
            assert_eq!(s.wait(now + Duration::from_secs(1)), None);
        }
    }

    #[test]
    fn a_background_recheck_cannot_spend_or_renew_the_later_pass_by_writing() {
        let (mut s, start) = schedule();
        s.request(start);
        assert!(s.take_due(start));
        s.pass_finished(start, listed(1));
        s.classification_pending = true;
        s.rechecking = true;
        s.reconcile_write(start, start);
        let mut last = start;
        for n in 1..=4 {
            last = start + Duration::from_secs(n);
            s.store_changed(last, false);
            s.request_followup(last);
            assert!(s.take_due(last));
            assert_eq!(s.writes.foreground, Some(last));
            assert_eq!(s.writes.background, None);
            s.pass_finished(last, listed(1));
            s.reconcile_write(last, last);
        }
        let due = start + RECONCILE_AFTER;
        assert!(s.take_due(due));
        assert_eq!(s.writes.background, Some(last));
        s.pass_finished(due, listed(1));
        s.reconcile_write(due, due);
        assert_eq!(s.wait(due), None);
        assert_eq!(s.writes.foreground_only, None);
        s.store_changed(due, false);
        assert_eq!(s.writes.foreground_only, Some(due));
        assert_eq!(s.writes.background, Some(last));
        let busy = due + Duration::from_millis(500);
        assert!(s.take_due(busy));
        s.store_changed(busy, true);
        assert_eq!(s.writes.foreground_only, Some(due));
        s.pass_finished(busy, listed(1));
        s.rechecking = false;
        s.store_changed(busy, false);
        assert_eq!(s.writes.background, Some(busy));
    }

    #[test]
    fn two_writes_during_a_listing_allow_only_one_more_foreground_recheck() {
        for count in 0..=4 {
            let (mut s, start) = schedule();
            s.store_changed(start, false);
            s.request(start);
            assert!(s.take_due(start));
            s.pass_finished(start, listed(1));
            s.reconcile_write(start, start);
            let mut now = start + RECONCILE_AFTER;
            assert!(s.take_due(now));
            for _ in 0..count {
                now += Duration::from_millis(1);
                s.store_changed(now, true);
            }
            s.pass_finished(now, listed(1));
            s.reconcile_write(now, start);
            assert_eq!(s.writes.background, Some(start));
            assert_eq!(s.writes.foreground_only, (count >= 2).then_some(now));
            assert_eq!(s.take_due(now), count >= 2);
            if count >= 2 {
                let before = now;
                for _ in 0..count {
                    now += Duration::from_millis(1);
                    s.store_changed(now, true);
                }
                s.pass_finished(now, listed(1));
                s.reconcile_write(now, before);
                assert_eq!(s.writes.foreground_only, Some(before));
                assert_eq!(s.writes.background, Some(start));
            }
            assert_eq!(s.wait(now), None);
        }
    }

    #[test]
    fn a_write_during_a_regular_export_or_its_listing_can_repeat_the_list_without_renewing_rechecks() {
        for (exporting, listing) in [(false, false), (false, true), (true, false), (true, true)] {
            for before in [0, 1, 2] {
                for during in [0, 1, 2, usize::MAX] {
                    let (mut s, mut at) = schedule();
                    let end = PassEnd::Listed {
                        fingerprint: 1,
                        changed_after: true,
                        progressed: false,
                    };
                    s.request(at);
                    for _ in 0..MAX_UNCHANGED_FOLLOWUPS + 2 {
                        assert!(s.take_due(at));
                        s.store_changed(at, true);
                        s.follow_export(exporting.then_some(at), None);
                        s.pass_finished(at, end);
                        at += s.debounce;
                    }
                    assert!(!s.take_due(at));
                    at += RECONCILE_AFTER;
                    assert!(s.take_due(at));
                    let background = s.writes.background;
                    let foreground = s.writes.foreground;
                    s.store_events(at, true, before);
                    let started = at + Duration::from_millis(1);
                    s.store_events(started, true, during);
                    s.follow_export(exporting.then_some(started), listing.then_some(at));
                    s.pass_finished(started, end);
                    let retry = exporting && (during > 0 || listing && before > 0);
                    assert_eq!(s.take_due(started), retry);
                    if retry {
                        s.store_changed(started, true);
                        s.follow_export(None, Some(started));
                        s.pass_finished(started, end);
                    }
                    assert_eq!(s.wait(started), None);
                    assert_eq!(s.writes.background, background);
                    assert_eq!(s.writes.foreground, foreground);
                    assert_eq!(s.writes.foreground_only, None);
                }
            }
        }
    }

    #[test]
    fn writes_seen_during_the_delayed_listing_bring_at_most_one_fresh_listing() {
        for first in [0usize, 1, 2, usize::MAX] {
            for second in [0, 1, 2] {
                for repeated_startup in [false, true] {
                    let (mut s, mut now) = schedule();
                    let end = PassEnd::Listed {
                        fingerprint: 1,
                        changed_after: true,
                        progressed: false,
                    };
                    s.request(now);
                    for _ in 0..MAX_UNCHANGED_FOLLOWUPS + 2 {
                        assert!(s.take_due(now));
                        s.store_events(now, true, 2);
                        s.pass_finished(now, end);
                        now += s.debounce;
                    }
                    let previous = now.checked_sub(s.debounce).unwrap();
                    let since = previous + RECONCILE_AFTER;
                    assert!(s.take_due(since));
                    s.store_events(since, true, first);
                    let later = since + Duration::from_millis(1);
                    s.store_events(later, true, second);
                    let mut listing = Classified {
                        listing_write_since: Some(since),
                        repeated_startup,
                        pending: true,
                        ..Classified::default()
                    };
                    s.observe_handoff(&mut listing);
                    s.pass_finished(later, end);
                    let extra = first > 0 || second > 0;
                    let last = if second > 0 { later } else { since };
                    assert_eq!(s.writes.foreground_only, extra.then_some(last));
                    assert_eq!(s.take_due(later), extra);
                    if extra {
                        let next = later + Duration::from_millis(1);
                        s.store_events(next, true, 2);
                        listing.listing_write_since = Some(next);
                        s.observe_handoff(&mut listing);
                        s.pass_finished(next, end);
                        assert_eq!(s.writes.foreground_only, Some(last));
                    }
                    assert_eq!(s.writes.background, Some(previous));
                    assert_eq!(s.wait(later), None);
                }
            }
        }
    }

    #[test]
    fn a_quiet_session_gets_a_check_for_a_write_beyond_the_listings_own() {
        for delayed in [false, true] {
            for covered in [false, true] {
                for repeated_startup in [false, true] {
                    for count in [0, 1, 2] {
                        let (mut s, start) = schedule();
                        s.request(start);
                        assert!(s.take_due(start));
                        s.pass_finished(start, listed(1));
                        if delayed {
                            s.reconcile_write(start, start);
                        } else {
                            s.request_followup(start);
                        }
                        let since = start + RECONCILE_AFTER;
                        assert!(s.take_due(since));
                        let write = since + Duration::from_millis(1);
                        s.store_events(write, true, count);
                        let at = write + Duration::from_millis(1);
                        let mut found = Classified {
                            quiet_since: Some(since),
                            repeated_startup,
                            final_check: Some(StoreCheck { at, covered }),
                            ..Classified::default()
                        };
                        s.observe_handoff(&mut found);
                        s.pass_finished(
                            at,
                            PassEnd::Listed {
                                fingerprint: 1,
                                changed_after: found.changed_after,
                                progressed: false,
                            },
                        );
                        let retry = count == 2 || count == 1 && covered && !repeated_startup;
                        assert_eq!(s.take_due(at + s.debounce), retry);
                        assert_eq!(s.writes.foreground_only, (delayed && retry).then_some(write));
                        if delayed {
                            assert_eq!(s.writes.background, Some(start));
                        } else {
                            assert_eq!(s.writes.foreground, retry.then_some(write));
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn an_extra_write_during_a_partial_listing_reaches_the_next_pass_once() {
        check_partial_listing(|at| Classified {
            more: true,
            reconcile: Some(at),
            ..Classified::default()
        });
        check_partial_listing(|at| Classified {
            more: true,
            changed_after: true,
            quiet_since: Some(at),
            ..Classified::default()
        });
    }

    fn check_partial_listing(listing: impl Fn(Instant) -> Classified) {
        for first in [0usize, 1, 2, usize::MAX] {
            for second in [0usize, 1, 2] {
                let (mut s, start) = schedule();
                s.request(start);
                assert!(s.take_due(start));
                s.store_events(start, true, 2);
                s.pass_finished(start, listed(1));
                s.reconcile_write(start, start);
                let delayed = start + RECONCILE_AFTER;
                assert!(s.take_due(delayed));
                let previous = delayed + Duration::from_millis(1);
                s.store_changed(previous, true);
                s.pass_finished(previous, listed(1));
                let due = previous + Duration::from_millis(1);
                s.request_followup(due);
                assert!(s.take_due(due));
                s.store_events(due, true, first);
                let now = due + Duration::from_millis(1);
                s.store_events(now, true, second);
                s.observe_handoff(&mut listing(previous));
                s.continue_classification(now, 1, false);
                assert!(s.take_due(now));
                let extra = first.saturating_add(second) >= 2;
                let last = if second > 0 { now } else { due };
                assert_eq!(s.writes.foreground_only, extra.then_some(last));
                assert_eq!(s.writes.background, Some(start));

                let later = now + Duration::from_millis(1);
                s.store_events(later, true, 2);
                s.observe_handoff(&mut listing(now));
                s.continue_classification(later, 1, false);
                assert!(s.take_due(later));
                assert_eq!(s.writes.foreground_only, Some(if extra { last } else { later }));
                assert_eq!(s.writes.background, Some(start));
                assert_eq!(s.wait(later), None);
            }
        }
    }

    #[test]
    fn a_batch_of_writes_can_only_extend_the_last_foreground_check_once() {
        for first in [0usize, 1, 2, usize::MAX] {
            for second in [None, Some(0), Some(1), Some(2)] {
                let (mut s, start) = schedule();
                s.request(start);
                assert!(s.take_due(start));
                s.store_events(start, true, 2);
                s.pass_finished(start, listed(1));
                s.reconcile_write(start, start);
                let due = start + RECONCILE_AFTER;
                assert!(s.take_due(due));
                s.store_events(due, true, first);
                let now = due + Duration::from_millis(1);
                if let Some(count) = second {
                    s.store_events(now, true, count);
                }
                s.pass_finished(now, listed(1));
                s.reconcile_write(now, start);
                let previous = match second {
                    None if first < 2 => start,
                    Some(count) if count >= 2 => now,
                    _ => due,
                };
                assert_eq!(s.writes.previous[0], Some(previous));
                assert_eq!(s.writes.foreground, Some(start));
                let extra = first.saturating_add(second.unwrap_or_default()) >= 2;
                let last = if second.unwrap_or_default() > 0 { now } else { due };
                assert_eq!(s.writes.foreground_only, extra.then_some(last), "{first}, {second:?}");
                assert_eq!(s.take_due(now), extra);
                if extra {
                    let later = now + Duration::from_millis(1);
                    s.store_events(later, true, 2);
                    s.pass_finished(later, listed(1));
                    s.reconcile_write(later, now);
                    assert_eq!(s.writes.foreground_only, Some(last));
                }
                assert_eq!(s.writes.background, Some(start));
                assert_eq!(s.wait(now), None);
            }
        }
    }

    #[test]
    fn only_a_late_write_after_a_fully_watched_idle_listing_wakes_parked_sessions() {
        for covered in [false, true] {
            for pending in [false, true] {
                for count in [0, 1, 2] {
                    for late in [false, true] {
                        let (mut s, at) = schedule();
                        let later = at + Duration::from_millis(1);
                        let write = if late { later } else { at };
                        s.store_events(write, true, count);
                        let mut found = Classified {
                            pending,
                            final_check: Some(StoreCheck { at: later, covered }),
                            ..Classified::default()
                        };
                        s.observe_handoff(&mut found);
                        let idle = covered && !pending && count > 0 && late;
                        assert_eq!(s.writes.idle, idle.then_some(write));
                        assert_eq!(found.changed_after, late);
                    }
                }
            }
        }
    }

    #[test]
    fn a_busy_write_cannot_restore_the_full_deadline_after_reconciliation() {
        for (rechecking, reconciled) in [(true, true), (true, false), (false, true), (false, false)] {
            let (mut s, start) = schedule();
            s.request(start);
            assert!(s.take_due(start));
            s.pass_finished(start, listed(1));
            let due = start + RECONCILE_AFTER;
            if reconciled {
                s.reconcile_write(start, start);
            } else {
                s.request_followup(due);
            }
            assert!(s.take_due(due));
            let write = due + Duration::from_millis(100);
            s.store_changed(write, true);
            s.classification_pending = rechecking;
            s.rechecking = rechecking;
            s.pass_finished(
                due + Duration::from_secs(2),
                PassEnd::Listed {
                    fingerprint: 1,
                    changed_after: true,
                    progressed: false,
                },
            );
            let expected = match (rechecking, reconciled) {
                (_, true) => Some(start),
                (true, false) => None,
                (false, false) => Some(write),
            };
            assert_eq!(s.writes.background, expected);
            assert_eq!(s.writes.foreground_only, (rechecking && reconciled).then_some(write));
            assert_eq!(s.writes.foreground, Some(write));
        }
    }

    #[test]
    fn a_recheck_on_a_fresh_pass_sees_writes_before_and_after_handoff() {
        for (fingerprint, progressed) in [(1, true), (2, false)] {
            let (mut s, start) = schedule();
            s.request(start);
            assert!(s.take_due(start));
            s.pass_finished(start, listed(1));
            s.request_followup(start);
            assert!(s.take_due(start));
            let early = start + Duration::from_millis(100);
            s.store_changed(early, true);
            s.classification_pending = true;
            s.rechecking = true;
            s.pass_finished(
                start + Duration::from_millis(500),
                PassEnd::Listed {
                    fingerprint,
                    changed_after: true,
                    progressed,
                },
            );
            assert_eq!(s.writes.background, Some(early));
            let late = start + Duration::from_millis(700);
            s.store_changed(late, false);
            assert_eq!(s.writes.background, Some(late));
        }
    }

    #[test]
    fn follow_ups_that_record_what_they_classify_are_not_capped() {
        let ms = Duration::from_millis;
        let (mut s, t0) = schedule();
        s.store_changed(t0, false);
        assert!(s.take_due(t0 + ms(400)));
        let progress = PassEnd::Listed {
            fingerprint: 1,
            changed_after: true,
            progressed: true,
        };
        let mut now = t0 + ms(400);
        for pass in 0..(MAX_UNCHANGED_FOLLOWUPS + 3) {
            s.store_changed(now + ms(10), true);
            s.pass_finished(now + ms(20), progress);
            now += ms(500);
            assert!(s.take_due(now), "follow-up {pass} of a backlog was capped");
        }
    }

    #[test]
    fn a_failing_listing_is_tried_once_more_and_no_further() {
        let ms = Duration::from_millis;
        let (mut s, t0) = schedule();
        s.store_changed(t0, false);
        assert!(s.take_due(t0 + ms(400)));
        s.store_changed(t0 + ms(450), true);
        s.pass_finished(t0 + ms(500), PassEnd::Failed);
        assert!(s.take_due(t0 + ms(900)));
        s.store_changed(t0 + ms(950), true);
        s.pass_finished(t0 + ms(1000), PassEnd::Failed);
        assert_eq!(s.wait(t0 + ms(1000)), None);
    }

    #[test]
    fn the_persons_change_before_a_follow_up_makes_it_a_pass_of_its_own() {
        let ms = Duration::from_millis;
        let (mut s, t0) = schedule();
        s.store_changed(t0, false);
        assert!(s.take_due(t0 + ms(400)));
        s.store_changed(t0 + ms(450), true);
        s.pass_finished(t0 + ms(500), listed(1));
        s.store_changed(t0 + ms(600), false);
        assert!(s.take_due(t0 + ms(1000)));
        s.store_changed(t0 + ms(1050), true);
        s.pass_finished(t0 + ms(1100), listed(1));
        assert!(s.take_due(t0 + ms(1500)));
    }

    #[test]
    fn a_pass_asked_for_is_not_put_off_by_the_store() {
        let ms = Duration::from_millis;
        let (mut s, t0) = schedule();
        s.request(t0 + ms(100));
        s.store_changed(t0 + ms(50), false);
        assert!(s.take_due(t0 + ms(100)));
    }

    #[test]
    fn a_store_that_keeps_changing_is_read_within_the_longest_wait() {
        let ms = Duration::from_millis;
        for pending in [false, true] {
            let (mut s, t0) = schedule();
            s.classification_pending = pending;
            let mut taken = None;
            for step in 0..100 {
                let now = t0 + ms(step * 100);
                if s.take_due(now) {
                    taken = Some(now);
                    break;
                }
                s.store_changed(now, false);
            }
            assert_eq!(taken, Some(t0 + ms(2000)));
        }
    }

    #[test]
    fn a_listings_fingerprint_follows_its_sessions_not_their_order() {
        let session = |id: &str, stamp: &str| ExternalSession {
            relocated_from: Vec::new(),
            continuation_key: None,
            harness_session_id: id.into(),
            cwd: "/tmp".into(),
            title: None,
            created: None,
            updated: Some(1),
            stamp: Some(stamp.into()),
            is_subagent: false,
        };
        let a = [
            session("a", "2026-01-01T00:00:00.100Z"),
            session("b", "2026-01-01T00:00:00.100Z"),
        ];
        let b = [a[1].clone(), a[0].clone()];
        assert_eq!(listing_fingerprint(&a), listing_fingerprint(&b));
        let c = [session("a", "2026-01-01T00:00:00.500Z"), a[1].clone()];
        assert_ne!(listing_fingerprint(&a), listing_fingerprint(&c));
        let mut moved = a.clone();
        moved[0].relocated_from.push("/original".into());
        assert_ne!(listing_fingerprint(&a), listing_fingerprint(&moved));
    }

    #[test]
    fn detects_generic_subagent_metadata_hints() {
        assert!(!meta_indicates_subagent(None));
        let empty = serde_json::Map::new();
        assert!(!meta_indicates_subagent(Some(&empty)));
        let by_flag = json!({ "isSubagent": true }).as_object().cloned().unwrap();
        assert!(meta_indicates_subagent(Some(&by_flag)));
        let by_parent = json!({ "parentSessionId": "ses_root" }).as_object().cloned().unwrap();
        assert!(meta_indicates_subagent(Some(&by_parent)));
        let blank_parent = json!({ "parentSessionId": "" }).as_object().cloned().unwrap();
        assert!(!meta_indicates_subagent(Some(&blank_parent)));
    }
}
