use super::super::instance_resolve::LaunchSecrets;
use super::super::instances::ProjectCheck;
use super::super::turns::Missing;
use super::{
    EffortOption, EffortTarget, ErrorCode, Folder, HarnessKey, InstanceCatalog, Log, ModelCatalog, ModelChange,
    PeerReply, RequestOutcome, Service, default_cwd, error_outcome, error_reply,
};
use crate::keyring::Keyring;
use crate::project::StartFolders;
use std::os::fd::{AsRawFd, RawFd};
use std::os::unix::net::UnixStream;
use std::sync::{Arc, mpsc};
use std::time::Instant;

pub(super) enum ReadingKeys {
    AfterCheck,
    Reading {
        wake: UnixStream,
        result: mpsc::Receiver<Option<LaunchSecrets>>,
    },
}

impl ReadingKeys {
    fn start(keyring: Arc<dyn Keyring>, instance: String, names: Vec<String>) -> Result<Self, &'static str> {
        let failed = "The harness keyring is unavailable.";
        let (wake, signal) = UnixStream::pair().map_err(|_| failed)?;
        let (tx, result) = mpsc::channel();
        std::thread::Builder::new()
            .name("lever-catalog-keys".into())
            .spawn(move || {
                let _ = tx.send(keyring.read_env(&instance, &names).ok());
                drop(signal);
            })
            .map_err(|_| failed)?;
        Ok(Self::Reading { wake, result })
    }
}

#[derive(Clone, Eq, PartialEq)]
pub(super) struct Probe {
    pub(super) dir: String,
    pub(super) model: Option<String>,
}

pub(in crate::service) struct UnreadOffer {
    pub(super) instance: String,
    pub(super) target: Probe,
    pub(super) folders: Option<Vec<Folder>>,
}

impl UnreadOffer {
    pub(in crate::service) fn missing(&self) -> Missing {
        if self.target.model.is_some() {
            Missing::Efforts
        } else {
            Missing::Models
        }
    }
}

pub(super) const FOLDER_CHANGED: &str = "The working folder is missing or changed. Check its location and try again.";
pub(super) const FOLDER_BUSY: &str = "Lever could not check the working folder. Try again shortly.";

pub(in crate::service) enum ProbeAnswer {
    Models(String, Result<ModelCatalog, String>),
    Efforts(EffortTarget, Result<Vec<EffortOption>, String>),
}

enum Stage {
    Starting,
    Checking(u64, Option<Box<ProbeAnswer>>),
    Reading,
    Discard,
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Reader {
    Models { query: super::ModelQuery, refresh: bool },
    Efforts(u64),
    Lookup { peer: u64, refresh: bool },
    SetModel(ModelChange),
    Background(Option<String>),
}

impl Reader {
    pub(super) fn peer(&self) -> Option<u64> {
        match self {
            Self::Models { query, .. } => Some(query.peer_id),
            Self::Lookup { peer, .. } | Self::Efforts(peer) => Some(*peer),
            Self::SetModel(change) => Some(change.peer_id),
            Self::Background(_) => None,
        }
    }

    pub(super) fn lookup(&self) -> Option<u64> {
        match self {
            Self::Lookup { peer, .. } => Some(*peer),
            _ => None,
        }
    }

    pub(super) fn waits_for_keys(&self) -> bool {
        matches!(self, Self::Lookup { .. } | Self::Background(_))
    }

    fn thread(&self) -> Option<&str> {
        match self {
            Self::SetModel(change) => Some(&change.thread_id),
            Self::Background(thread) => thread.as_deref(),
            _ => None,
        }
    }

    pub(super) fn refusal(&self, code: &ErrorCode, reason: &str) -> Option<PeerReply> {
        if self.lookup().is_some() {
            return None;
        }
        Some(PeerReply {
            peer_id: self.peer()?,
            message: error_reply(code.clone(), reason),
            subscribe: None,
        })
    }
}

pub(super) struct PendingProbe {
    pub(super) target: Probe,
    pub(super) readers: Vec<Reader>,
    pub(super) timed_out: bool,
    expected: Option<Vec<Folder>>,
    stage: Stage,
}

impl PendingProbe {
    pub(super) fn waiting_on_harness(&self) -> bool {
        matches!(self.stage, Stage::Starting | Stage::Reading | Stage::Discard)
    }

    pub(super) fn folder(&self) -> Option<super::FolderFingerprint> {
        self.expected.as_deref().map(super::FolderFingerprint::checked)
    }

    pub(super) fn forget(&mut self, mut remove: impl FnMut(&Reader) -> bool) -> bool {
        self.readers.retain(|r| !remove(r));
        if !self.readers.is_empty() {
            return true;
        }
        let in_flight = matches!(self.stage, Stage::Reading | Stage::Discard);
        if in_flight && (self.timed_out || self.target.dir != default_cwd()) {
            self.stage = Stage::Discard;
            self.expected = None;
            return true;
        }
        self.timed_out
    }

    pub(super) fn waiting(&self, peer: u64) -> bool {
        self.readers.iter().any(|r| r.lookup() == Some(peer))
    }

    pub(super) fn refreshing(&self) -> bool {
        self.readers.iter().any(|r| {
            matches!(
                r,
                Reader::Models { refresh: true, .. } | Reader::Lookup { refresh: true, .. }
            )
        })
    }
}

impl InstanceCatalog {
    pub(super) fn probe(&self, target: &Probe) -> Option<&PendingProbe> {
        self.probes.iter().find(|p| p.target == *target)
    }

    fn probe_mut(&mut self, target: &Probe) -> Option<&mut PendingProbe> {
        self.probes.iter_mut().find(|p| p.target == *target)
    }

    pub(super) fn take_readers(&mut self, target: &Probe) -> Vec<Reader> {
        let Some(pos) = self.probes.iter().position(|p| p.target == *target) else {
            return Vec::new();
        };
        self.probes.remove(pos).readers
    }

    pub(super) fn forget_lookups(&mut self) {
        self.reading_keys = None;
        self.probes.retain_mut(|p| {
            p.readers.retain(|r| !r.waits_for_keys());
            !p.readers.is_empty()
        });
    }
}

impl Probe {
    pub(super) fn models(dir: String) -> Self {
        Self { dir, model: None }
    }

    pub(super) fn efforts(target: &EffortTarget) -> Self {
        Self {
            dir: target.cwd.clone(),
            model: Some(target.model.clone()),
        }
    }
}

impl Service {
    fn refuse_folder_reader(&mut self, reader: &Reader, reason: &'static str) {
        if let Some(peer) = reader.lookup() {
            self.catalog.folder_errors.insert(peer, reason);
        } else if let Some(reply) = reader.refusal(&ErrorCode::ProjectError, reason) {
            self.reply_later(reply);
        }
    }

    fn refuse_folder_probe(&mut self, instance: &str, probe: &Probe, reason: &'static str) {
        for reader in self.catalog.instance_mut(instance).take_readers(probe) {
            self.refuse_folder_reader(&reader, reason);
        }
    }

    pub(super) fn request_probe(&mut self, instance: &str, target: Probe, folders: Option<&[Folder]>, reader: Reader) {
        let expected = folders.filter(|_| target.dir != default_cwd());
        let cat = self.catalog.instance_mut(instance);
        if let Some(pending) = cat.probe_mut(&target) {
            if let (Some(first), Some(next)) = (&pending.expected, expected)
                && first != next
            {
                self.refuse_folder_reader(&reader, FOLDER_CHANGED);
                return;
            }
            if pending.expected.is_none() && !matches!(pending.stage, Stage::Reading) {
                pending.expected = expected.map(<[_]>::to_vec);
            }
            if !matches!(reader, Reader::Background(_) | Reader::Lookup { .. }) || !pending.readers.contains(&reader) {
                pending.readers.push(reader);
            }
            return;
        }
        cat.probes.push(PendingProbe {
            target: target.clone(),
            readers: vec![reader],
            timed_out: false,
            expected: expected.map(<[_]>::to_vec),
            stage: Stage::Starting,
        });
        if self
            .probe_harness(instance)
            .is_some_and(crate::harness::Harness::is_initialized)
        {
            if expected.is_some() {
                self.send_probe(instance, &target);
            } else {
                self.begin_probe(instance, target);
            }
        }
    }

    fn expire_model_lookups_for(&mut self, instance: &str) {
        if let Some(catalog) = self.catalog.by_instance.get_mut(instance) {
            let mut replies = Vec::new();
            catalog.expire_model_lookups(Instant::now(), &mut replies);
            self.reply_later_all(replies);
        }
    }

    pub(in crate::service) fn start_probes(&mut self, instance: &str) {
        self.expire_model_lookups_for(instance);
        let cat = self.catalog.instance_mut(instance);
        cat.reading_keys = None;
        let mut probes = Vec::new();
        cat.probes.retain_mut(|pending| {
            if matches!(pending.stage, Stage::Starting) {
                if pending.readers.is_empty() {
                    return false;
                }
                pending.timed_out = false;
                probes.push(pending.target.clone());
            }
            true
        });
        for probe in probes {
            self.begin_probe(instance, probe);
        }
    }

    fn begin_probe(&mut self, instance: &str, probe: Probe) {
        if probe.dir == default_cwd() {
            self.send_probe(instance, &probe);
            return;
        }
        let Ok(reserved) = self.recorded().reserved_project_folders() else {
            self.refuse_folder_probe(instance, &probe, FOLDER_BUSY);
            return;
        };
        if !self.catalog_needs_folder(&reserved)
            && self
                .catalog
                .instance(instance)
                .and_then(|c| c.probe(&probe))
                .is_none_or(|p| p.expected.is_none())
        {
            self.send_probe(instance, &probe);
        } else {
            self.check_probe_folder(instance, probe, reserved, None);
        }
    }

    fn send_probe(&mut self, instance: &str, probe: &Probe) {
        if self.slot_is_stale(&HarnessKey::Probe(instance.to_owned())) || self.any_free_models_stale_for(instance) {
            let readers = self.catalog.instance_mut(instance).take_readers(probe);
            self.reply_later_all(readers.iter().filter_map(|r| {
                r.refusal(
                    &ErrorCode::Working,
                    "The harness settings are changing. Try again shortly.",
                )
            }));
            return;
        }
        let Ok(copy) = self.recorded().delegates_copy(&probe.dir) else {
            self.refuse_folder_probe(instance, probe, FOLDER_BUSY);
            return;
        };
        let Some(pending) = self.catalog.instance_mut(instance).probe_mut(probe) else {
            return;
        };
        pending.stage = Stage::Reading;
        if let Some(harness) = self.probe_harness_mut(instance) {
            if let Some(copy) = copy {
                harness.prepare_copy(&copy);
            }
            match &probe.model {
                Some(model) => harness.probe_efforts(&probe.dir, model),
                None => harness.probe_models(&probe.dir),
            }
        }
    }

    fn check_probe_folder(
        &mut self,
        instance: &str,
        probe: Probe,
        reserved: Vec<Folder>,
        answer: Option<Box<ProbeAnswer>>,
    ) {
        self.catalog.next_folder_check += 1;
        let check = self.catalog.next_folder_check;
        let job = ProjectCheck::Probe {
            instance: instance.to_owned(),
            cwd: probe.dir.clone(),
            check,
            reserved,
        };
        if self.start_project_check(None, job).reply.is_some() {
            self.refuse_folder_probe(instance, &probe, FOLDER_BUSY);
        } else if let Some(work) = self.catalog.instance_mut(instance).probe_mut(&probe) {
            work.stage = Stage::Checking(check, answer);
            work.timed_out = false;
        }
    }

    pub(in crate::service) fn check_probe_answer(
        &mut self,
        instance: &str,
        answer: ProbeAnswer,
    ) -> Option<ProbeAnswer> {
        self.expire_model_lookups_for(instance);
        let probe = match &answer {
            ProbeAnswer::Models(dir, _) => Probe::models(dir.clone()),
            ProbeAnswer::Efforts(target, _) => Probe::efforts(target),
        };
        let cat = self.catalog.instance_mut(instance);
        if let Some(pending) = cat.probe_mut(&probe) {
            match pending.stage {
                Stage::Discard => {
                    if pending.readers.is_empty() {
                        cat.take_readers(&probe);
                    } else {
                        pending.stage = Stage::Starting;
                        pending.timed_out = false;
                        self.begin_probe(instance, probe);
                    }
                    return None;
                }
                Stage::Reading => {}
                Stage::Starting | Stage::Checking(..) => return None,
            }
        }
        if probe.dir == default_cwd() {
            return Some(answer);
        }
        let Ok(reserved) = self.recorded().reserved_project_folders() else {
            self.refuse_folder_probe(instance, &probe, FOLDER_BUSY);
            return None;
        };
        if self
            .catalog
            .instance(instance)?
            .probe(&probe)
            .is_some_and(|p| p.expected.is_some())
        {
            self.check_probe_folder(instance, probe, reserved, Some(Box::new(answer)));
            None
        } else if !self.catalog_needs_folder(&reserved) {
            Some(answer)
        } else {
            let reason = if reserved.is_empty() {
                FOLDER_BUSY
            } else {
                "Lever needs to check the working folder for a newly registered project. Try again."
            };
            self.refuse_folder_probe(instance, &probe, reason);
            None
        }
    }

    pub(in crate::service) fn finish_probe_check(
        &mut self,
        instance: &str,
        check: u64,
        folders: Option<StartFolders>,
    ) -> Option<ProbeAnswer> {
        self.expire_model_lookups_for(instance);
        let pending = &self.catalog.instance(instance)?.probes;
        let index = pending
            .iter()
            .position(|p| matches!(p.stage, Stage::Checking(id, _) if id == check))?;
        let work = &pending[index];
        let probe = work.target.clone();
        let Some(folders) = folders.filter(|f| {
            work.expected.as_ref().is_none_or(|expected| *expected == f.session)
                && work
                    .readers
                    .iter()
                    .filter_map(Reader::thread)
                    .all(|thread| self.recorded().catalog_folder_matches(thread, f.projects()))
        }) else {
            self.refuse_folder_probe(instance, &probe, FOLDER_CHANGED);
            return None;
        };
        let work = &mut self.catalog.instance_mut(instance).probes[index];
        let Stage::Checking(_, answer) = &mut work.stage else {
            return None;
        };
        if let Some(answer) = answer.take() {
            Some(*answer)
        } else {
            work.expected = Some(folders.session);
            self.send_probe(instance, &probe);
            None
        }
    }

    pub(in super::super) fn checking_instances(&self) -> bool {
        self.instances.checking()
    }

    pub(in super::super) fn catalog_key_fds(&self) -> impl Iterator<Item = RawFd> {
        self.catalog
            .by_instance
            .values()
            .filter_map(|cat| match cat.reading_keys.as_ref()? {
                ReadingKeys::AfterCheck => None,
                ReadingKeys::Reading { wake, .. } => Some(wake.as_raw_fd()),
            })
    }

    pub(super) fn start_catalog_harnesses(&mut self, wanted: impl Fn(&Reader) -> bool, log: &mut Log) {
        let mut ready = Vec::new();
        for (id, cat) in &mut self.catalog.by_instance {
            if let Some(keys) = &cat.reading_keys
                && cat.probes.iter().any(|p| p.readers.iter().any(&wanted))
            {
                match keys {
                    ReadingKeys::AfterCheck => ready.push((id.clone(), None)),
                    ReadingKeys::Reading { result, .. } => match result.try_recv() {
                        Err(mpsc::TryRecvError::Empty) => continue,
                        Ok(Some(values)) => ready.push((id.clone(), Some(values))),
                        _ => cat.forget_lookups(),
                    },
                }
                cat.reading_keys = None;
            }
        }
        for (id, values) in ready {
            let key = HarnessKey::Probe(id.clone());
            if self.resolve_runnable_instance(&id, false, None).is_err()
                || self.slot_is_stale(&key)
                || self.any_free_models_stale_for(&id)
            {
                self.catalog.instance_mut(&id).forget_lookups();
                continue;
            }
            if !self.harness_would_start(&key, &id) {
                continue;
            }
            let Some(values) = values else {
                if self.open_probe_harness(&id, log).is_err() {
                    self.catalog.instance_mut(&id).forget_lookups();
                }
                continue;
            };
            let starting: Vec<_> = self
                .catalog
                .instance_mut(&id)
                .probes
                .extract_if(.., |probe| matches!(probe.stage, Stage::Starting))
                .collect();
            let config = self.resolve_launch_config(&id, Some(values), log).ok();
            self.catalog.instance_mut(&id).probes.extend(starting);
            if config.is_none() || self.ensure_harness_with_config(key, &id, config, log).is_err() {
                self.catalog.instance_mut(&id).forget_lookups();
            }
        }
    }

    pub(in super::super) fn cancel_catalog_lookup(&mut self, peer: u64) {
        self.catalog.forget_readers(peer, |r| r.lookup() == Some(peer));
    }

    pub(super) fn probe_catalog(
        &mut self,
        peer: u64,
        instance: &str,
        probe: Probe,
        folders: Option<&[Folder]>,
        refresh: bool,
        log: &mut Log,
    ) -> Result<(), RequestOutcome> {
        let failed = |message: &str| error_outcome(ErrorCode::HarnessError, message);
        let busy = || error_outcome(ErrorCode::Working, "The harness is busy. Try again shortly.");
        let key = HarnessKey::Probe(instance.to_owned());
        self.resolve_runnable_instance(instance, false, None)
            .map_err(|_| failed("The harness is unavailable."))?;
        if self.any_free_models_stale_for(instance) || self.slot_is_stale(&key) {
            return Err(failed("The harness is unavailable."));
        }
        let cat = self.catalog.instance_mut(instance);
        let reader = Reader::Lookup { peer, refresh };
        if let Some(pending) = cat.probe(&probe)
            && (pending.readers.iter().any(|r| r.lookup().is_some()) || pending.refreshing())
        {
            if refresh && !pending.refreshing() {
                return Err(busy());
            }
            self.request_probe(instance, probe, folders, reader);
            return Ok(());
        }
        let reread = cat
            .matching_offers(&probe.dir, folders)
            .is_some_and(|offers| match &probe.model {
                Some(model) => offers.efforts().contains_key(model),
                None => offers.models().is_some(),
            });
        if (refresh || reread) && self.probe_harness(instance).is_some() {
            if !self.slot_has_active_work(&key) {
                self.stop_harness_slot(&key, "to read the current harness choices", log);
            } else {
                return Err(busy());
            }
        }
        self.open_probe_harness(instance, log).map_err(failed)?;
        self.request_probe(instance, probe, folders, reader);
        Ok(())
    }

    pub(in super::super) fn start_background_readers(&mut self, log: &mut Log) {
        if !self.checking_instances() {
            self.start_catalog_harnesses(|reader| matches!(reader, Reader::Background(_)), log);
        }
    }

    pub(super) fn open_probe_harness(&mut self, instance: &str, log: &mut Log) -> Result<(), &'static str> {
        let key = HarnessKey::Probe(instance.to_owned());
        let secrets = self
            .instance_config(instance)
            .filter(|config| !config.sensitive_env.is_empty() && self.harness_would_start(&key, instance))
            .map(|config| (config.id.clone(), config.sensitive_env.clone()));
        if let Some((id, names)) = secrets {
            if self.probe_harness(instance).is_some() {
                self.stop_harness_slot(&key, "after harness settings changed", log);
            }
            let cat = self.catalog.instance_mut(instance);
            if cat.reading_keys.is_none() {
                cat.reading_keys = Some(if self.instances.checking() {
                    ReadingKeys::AfterCheck
                } else {
                    ReadingKeys::start(self.instances.keyring(), id, names)?
                });
            }
        } else {
            self.ensure_harness(key.clone(), instance, log)
                .map_err(|_| "The harness could not start.")?;
            self.clear_idle_since(&key);
        }
        Ok(())
    }
}
