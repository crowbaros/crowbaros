mod matches;

use super::super::instances::ProjectCheck;
use super::probes::{FOLDER_BUSY, FOLDER_CHANGED};
use super::{CatalogChoice, DirectoryOffers, HarnessKey, Log, Service};
use crate::project::{Folder, StartFolders};
use crowbar_protocol::lever::{HarnessKind, InstanceModelsConfig, InstanceState, is_valid_instance_id};
use serde::Deserialize;
use serde_json::Value;
use std::os::fd::{AsRawFd, RawFd};
use std::os::unix::net::UnixStream;
use std::sync::{Arc, mpsc};
use std::task::Poll;
use std::time::{Duration, Instant};

const MAX_INSTANCES: usize = 8;
pub(super) const TIMEOUT: Duration = Duration::from_secs(24);
const FAILED: &str = "Lever could not search the harnesses. Try again shortly.";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Query {
    #[serde(default)]
    search: String,
    instance: Option<String>,
    start_instance: Option<String>,
    #[serde(default)]
    refresh: bool,
    #[serde(default)]
    include_hidden: bool,
}

#[derive(PartialEq)]
struct Instance {
    id: String,
    name: String,
    kind: HarnessKind,
    state: InstanceState,
    models: InstanceModelsConfig,
    available: bool,
}

struct Source {
    instance: Instance,
    offers: Option<Arc<DirectoryOffers>>,
    saved: bool,
}

struct Snapshot {
    sources: Vec<Source>,
    omitted: usize,
    next_instance: Option<String>,
}

impl Snapshot {
    fn same(&self, other: &Self) -> bool {
        self.next_instance == other.next_instance
            && self.omitted == other.omitted
            && self.sources.len() == other.sources.len()
            && self.sources.iter().zip(&other.sources).all(|(a, b)| {
                a.instance == b.instance
                    && match (&a.offers, &b.offers) {
                        (Some(a), Some(b)) => Arc::ptr_eq(a, b),
                        (None, None) => true,
                        _ => false,
                    }
            })
    }
}

enum Found {
    Efforts(Vec<(String, String)>),
    Reply(String),
}

struct Job {
    snapshot: Arc<Snapshot>,
    wake: UnixStream,
    result: mpsc::Receiver<Result<Found, &'static str>>,
}

impl Job {
    fn start(snapshot: Snapshot, query: &Query, lazy: bool) -> Result<Self, &'static str> {
        let (wake, signal) = UnixStream::pair().map_err(|_| FAILED)?;
        let (tx, result) = mpsc::channel();
        let snapshot = Arc::new(snapshot);
        let input = Arc::clone(&snapshot);
        let search = query.search.clone();
        let hidden = query.include_hidden;
        std::thread::Builder::new()
            .name("lever-catalog".into())
            .spawn(move || {
                let _ = tx.send(matches::find(&input, &search, hidden, lazy));
                drop(signal);
            })
            .map_err(|_| FAILED)?;
        Ok(Self { snapshot, wake, result })
    }
}

enum Phase {
    Start,
    Probing { checks: Vec<CatalogChoice>, lazy: bool },
    Matching(Job),
    Matched(Arc<Snapshot>, Found),
}

enum FolderCheck {
    Needed,
    Waiting,
    Checked(Option<StartFolders>),
}

pub(in super::super) struct Search {
    query: Query,
    phase: Phase,
    folder: Option<Vec<Folder>>,
    check: FolderCheck,
    deadline: Instant,
}

impl Search {
    pub(in super::super) fn new(arguments: &Value) -> Result<Self, &'static str> {
        let invalid =
            "Use strings for search, instance and start_instance, and booleans for refresh and include_hidden.";
        if !arguments.is_object()
            || ["instance", "start_instance"]
                .iter()
                .any(|key| arguments.get(*key).is_some_and(|v| !v.is_string()))
        {
            return Err(invalid);
        }
        let query: Query = Query::deserialize(arguments).map_err(|_| invalid)?;
        if query.instance.is_some() && query.start_instance.is_some() {
            return Err("Use instance for one harness or start_instance for the next page.");
        }
        if query
            .instance
            .as_deref()
            .or(query.start_instance.as_deref())
            .is_some_and(|id| !is_valid_instance_id(id))
        {
            return Err("Specify one exact instance ID from list_harnesses.");
        }
        if query.search.chars().count() > 256
            || matches::words(&query.search).count() > 16
            || (!query.search.trim().is_empty() && matches::words(&query.search).next().is_none())
        {
            return Err("Search for up to 16 words in 256 characters.");
        }
        Ok(Self {
            query,
            phase: Phase::Start,
            folder: None,
            check: FolderCheck::Needed,
            deadline: Instant::now() + TIMEOUT,
        })
    }

    pub(in super::super) fn fd(&self) -> Option<RawFd> {
        match &self.phase {
            Phase::Matching(job) => Some(job.wake.as_raw_fd()),
            _ => None,
        }
    }

    pub(in super::super) fn remaining(&self) -> Duration {
        self.deadline.saturating_duration_since(Instant::now())
    }

    pub(in super::super) fn checked_folder(&mut self, folders: Option<StartFolders>) {
        if matches!(self.check, FolderCheck::Waiting) {
            self.check = FolderCheck::Checked(folders);
        }
    }

    fn check_folder(
        &mut self,
        service: &mut Service,
        peer: u64,
        thread: &str,
        cwd: &str,
    ) -> Poll<Result<(), &'static str>> {
        match &mut self.check {
            FolderCheck::Waiting => Poll::Pending,
            FolderCheck::Checked(result) => {
                let folders = result.take().ok_or(FOLDER_CHANGED)?;
                if self
                    .folder
                    .as_ref()
                    .is_some_and(|expected| *expected != folders.session)
                    || !service.recorded().catalog_folder_matches(thread, folders.projects())
                {
                    return Poll::Ready(Err(FOLDER_CHANGED));
                }
                self.folder = Some(folders.session);
                self.check = FolderCheck::Needed;
                Poll::Ready(Ok(()))
            }
            FolderCheck::Needed => {
                let reserved = service.recorded().reserved_project_folders().map_err(|_| FAILED)?;
                if self.folder.is_none() && !service.catalog_needs_folder(cwd, &reserved) {
                    return Poll::Ready(Ok(()));
                }
                let check = ProjectCheck::Catalog {
                    cwd: cwd.to_owned(),
                    reserved,
                };
                if service.check_project_folders(peer, check).reply.is_some() {
                    return Poll::Ready(Err(FOLDER_BUSY));
                }
                self.check = FolderCheck::Waiting;
                Poll::Pending
            }
        }
    }

    pub(in super::super) fn advance(
        &mut self,
        service: &mut Service,
        peer: u64,
        thread: &str,
        cwd: &str,
        log: &mut Log,
    ) -> Poll<Result<String, &'static str>> {
        if self.remaining().is_zero() {
            return Poll::Ready(Err("The harness lookup timed out. Try again with one instance."));
        }
        if service.instances.settings_error().is_some() {
            return Poll::Ready(Err("Check Lever Settings before searching harnesses."));
        }
        if service.checking_instances() {
            if matches!(self.check, FolderCheck::Checked(_)) {
                self.check = FolderCheck::Needed;
            }
            return Poll::Pending;
        }
        if let Phase::Matching(job) = &self.phase {
            let found = match job.result.try_recv() {
                Ok(result) => result?,
                Err(mpsc::TryRecvError::Empty) => return Poll::Pending,
                Err(mpsc::TryRecvError::Disconnected) => return Poll::Ready(Err(FAILED)),
            };
            self.phase = Phase::Matched(Arc::clone(&job.snapshot), found);
        }
        if matches!(self.phase, Phase::Start | Phase::Matched(..)) {
            std::task::ready!(self.check_folder(service, peer, thread, cwd))?;
        }
        match &mut self.phase {
            Phase::Start => {
                let snapshot = service.catalog_snapshot(cwd, self.folder.as_deref(), &self.query)?;
                let checks = snapshot
                    .sources
                    .iter()
                    .filter(|s| s.instance.available)
                    .map(|s| CatalogChoice::new(&s.instance.id, cwd, None, None, None).refresh(self.query.refresh))
                    .collect();
                self.phase = Phase::Probing { checks, lazy: true };
            }
            Phase::Matched(snapshot, found) => {
                if !snapshot.same(&service.catalog_snapshot(cwd, self.folder.as_deref(), &self.query)?) {
                    return Poll::Ready(Err("The harness choices changed. Run list_harnesses again."));
                }
                match found {
                    Found::Reply(text) => return Poll::Ready(Ok(std::mem::take(text))),
                    Found::Efforts(models) => {
                        let checks = models
                            .iter()
                            .map(|(id, model)| CatalogChoice::new(id, cwd, Some(model), None, None).probe_efforts())
                            .collect();
                        self.phase = Phase::Probing { checks, lazy: false };
                    }
                }
            }
            Phase::Probing { .. } | Phase::Matching(_) => {}
        }
        if let Phase::Probing { checks, lazy } = &mut self.phase {
            checks.retain_mut(|choice| choice.validate(service, peer, self.folder.as_deref(), log).is_pending());
            if let Some(reason) = service.catalog.folder_errors.get(&peer) {
                return Poll::Ready(Err(reason));
            }
            if checks.is_empty() {
                let mut snapshot = service.catalog_snapshot(cwd, self.folder.as_deref(), &self.query)?;
                if self.query.refresh {
                    for source in &mut snapshot.sources {
                        source.saved = source.offers.is_some()
                            && service
                                .catalog
                                .instance(&source.instance.id)
                                .is_some_and(|cat| !cat.refreshed.contains(&peer));
                    }
                }
                self.phase = Phase::Matching(Job::start(snapshot, &self.query, *lazy)?);
            }
        }
        Poll::Pending
    }
}

impl Service {
    fn catalog_snapshot(&self, cwd: &str, folders: Option<&[Folder]>, query: &Query) -> Result<Snapshot, &'static str> {
        let mut sources = Vec::new();
        let mut omitted = 0;
        let mut next_instance = None;
        let mut start = query.start_instance.as_deref();
        for inst in self.instances.settings().enabled_instances() {
            if start.is_some_and(|id| id != inst.id) {
                continue;
            }
            start = None;
            if query.instance.as_deref().is_some_and(|id| id != inst.id) {
                continue;
            }
            if sources.len() == MAX_INSTANCES {
                next_instance.get_or_insert_with(|| inst.id.clone());
                omitted += 1;
                continue;
            }
            let available = self.resolve_runnable_instance(&inst.id, false, None).is_ok()
                && !self.any_free_models_stale_for(&inst.id)
                && !self.slot_is_stale(&HarnessKey::Probe(inst.id.clone()))
                && !self.models_refresh_pending(&inst.id);
            let instance = Instance {
                id: inst.id.clone(),
                name: inst.name.clone(),
                kind: inst.kind,
                state: self.instance_status(inst).state,
                models: inst.models.clone(),
                available,
            };
            let dir = self.models_dir(&inst.id, Some(cwd));
            let offers = self
                .catalog
                .instance(&inst.id)
                .filter(|_| available)
                .and_then(|cat| cat.matching_offers(&dir, folders))
                .cloned();
            sources.push(Source {
                instance,
                offers,
                saved: false,
            });
        }
        if (query.instance.is_some() || start.is_some()) && sources.is_empty() {
            return Err("No enabled harness has that ID. Use list_harnesses without an instance to see the choices.");
        }
        Ok(Snapshot {
            sources,
            omitted,
            next_instance,
        })
    }
}
