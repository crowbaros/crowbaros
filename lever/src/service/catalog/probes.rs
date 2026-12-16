use super::{CatalogState, ErrorCode, HarnessKey, Log, RequestOutcome, Service, error_outcome};
use crate::keyring::Keyring;
use crowbar_protocol::lever::SecretValue;
use std::os::fd::{AsRawFd, RawFd};
use std::os::unix::net::UnixStream;
use std::sync::{Arc, mpsc};

type Secrets = Vec<(String, SecretValue)>;

pub(super) struct ReadingKeys {
    wake: UnixStream,
    result: mpsc::Receiver<Option<Secrets>>,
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
        Ok(Self { wake, result })
    }
}

#[derive(Clone, Eq, Hash, PartialEq)]
pub(super) struct Probe {
    pub(super) dir: String,
    pub(super) model: Option<String>,
}

impl CatalogState {
    pub(super) fn stop_lookup(&mut self, peer: u64) {
        for cat in self.by_instance.values_mut() {
            cat.refreshed.remove(&peer);
            cat.lookups.retain(|_, peers| {
                peers.remove(&peer);
                !peers.is_empty()
            });
            if cat.lookups.is_empty() {
                cat.reading_keys = None;
            }
        }
    }
}

impl Service {
    pub(in super::super) fn checking_instances(&self) -> bool {
        self.instances.checking()
    }

    pub(in super::super) fn catalog_key_fds(&self) -> impl Iterator<Item = RawFd> {
        self.catalog
            .by_instance
            .values()
            .filter_map(|cat| Some(cat.reading_keys.as_ref()?.wake.as_raw_fd()))
    }

    pub(super) fn start_catalog_harnesses(&mut self, peer: u64, log: &mut Log) {
        let mut ready = Vec::new();
        for (id, cat) in &mut self.catalog.by_instance {
            if let Some(keys) = &cat.reading_keys
                && cat.lookups.values().any(|peers| peers.contains_key(&peer))
            {
                match keys.result.try_recv() {
                    Err(mpsc::TryRecvError::Empty) => continue,
                    Ok(Some(values)) => ready.push((id.clone(), values)),
                    _ => cat.lookups.clear(),
                }
                cat.reading_keys = None;
            }
        }
        for (id, values) in ready {
            let key = HarnessKey::Probe(id.clone());
            let config = self
                .resolve_runnable_instance(&id, false, None)
                .ok()
                .filter(|_| !self.slot_is_stale(&key) && !self.any_free_models_stale_for(&id))
                .map(|inst| crate::settings::to_harness_config_with_secrets(&inst, &values));
            if config.is_none() || self.ensure_harness_with_config(key, &id, config, log).is_err() {
                self.catalog.instance_mut(&id).lookups.clear();
            }
        }
    }

    pub(in super::super) fn cancel_catalog_lookup(&mut self, peer: u64) {
        self.catalog.stop_lookup(peer);
    }

    pub(super) fn probe_catalog(
        &mut self,
        peer: u64,
        instance: &str,
        probe: Probe,
        refresh: bool,
        log: &mut Log,
    ) -> Result<(), RequestOutcome> {
        let failed = |message: &str| error_outcome(ErrorCode::HarnessError, message);
        let busy = || error_outcome(ErrorCode::Working, "The harness is busy. Try again shortly.");
        let key = HarnessKey::Probe(instance.to_owned());
        let inst = self
            .resolve_runnable_instance(instance, false, None)
            .map_err(|_| failed("The harness is unavailable."))?;
        if self.any_free_models_stale_for(instance) || self.slot_is_stale(&key) {
            return Err(failed("The harness is unavailable."));
        }
        let pending_selection = self
            .catalog
            .pending_set_models
            .iter()
            .any(|m| !m.in_flight_on_session && m.instance_id == instance && m.dir == probe.dir);
        let cat = self.catalog.instance_mut(instance);
        if let Some(peers) = cat.lookups.get_mut(&probe) {
            if refresh && !peers.values().any(|v| *v) {
                return Err(busy());
            }
            *peers.entry(peer).or_default() |= refresh;
            return Ok(());
        }
        let pending = match &probe.model {
            None => {
                pending_selection
                    || cat.pending_models.iter().any(|(_, _, dir)| *dir == probe.dir)
                    || cat.probe_wanted.contains(&probe.dir)
            }
            Some(model) => {
                let target = super::EffortTarget::new(&probe.dir, model);
                cat.pending_efforts.iter().any(|(_, t)| t == &target) || cat.background_effort_probes.contains(&target)
            }
        };
        let reread = cat.offers.get(&probe.dir).is_some_and(|offers| match &probe.model {
            Some(model) => offers.efforts().contains_key(model),
            None => offers.models().is_some(),
        });
        if (refresh || reread) && self.probe_harness(instance).is_some() {
            if !pending && !self.slot_has_active_work(&key) {
                self.stop_harness_slot(&key, "to read the current harness choices", log);
            } else {
                return Err(busy());
            }
        }
        if self.probe_harness(instance).is_none() && !inst.sensitive_env.is_empty() {
            let cat = self.catalog.instance_mut(instance);
            if cat.reading_keys.is_none() {
                cat.reading_keys =
                    Some(ReadingKeys::start(self.instances.keyring(), inst.id, inst.sensitive_env).map_err(failed)?);
            }
            cat.lookups.entry(probe).or_default().insert(peer, refresh);
            return Ok(());
        }
        self.ensure_harness(key.clone(), instance, log)
            .map_err(|_| failed("The harness could not start."))?;
        self.clear_idle_since(&key);
        self.catalog
            .instance_mut(instance)
            .lookups
            .entry(probe.clone())
            .or_default()
            .insert(peer, refresh);
        if !pending
            && let Some(harness) = self.probe_harness_mut(instance)
            && harness.is_initialized()
        {
            match &probe.model {
                Some(model) => harness.probe_efforts(&probe.dir, model),
                None => harness.probe_models(&probe.dir),
            }
        }
        Ok(())
    }
}
