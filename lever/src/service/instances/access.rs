use super::super::wire::{Effects, PeerReply, RequestOutcome, default_cwd, error_outcome, error_reply, store_failed};
use super::super::{HarnessKey, Service};
use crate::log::Log;
use crate::{factory, settings};
use crowbar_protocol::lever::{AccessChange, ErrorCode, HarnessInstanceConfig, InstanceAccess, Reply};
use std::sync::mpsc::{Receiver, TryRecvError};

const FAILED: &str = "Lever couldn’t check access. Try again.";

type Answer = Result<(InstanceAccess, Option<crate::harness::AccessBaselines>, Vec<String>), &'static str>;

pub(super) struct Pending {
    peer: u64,
    result: Receiver<Answer>,
}

impl Service {
    pub(in super::super) fn handle_instance_access(
        &mut self,
        peer: u64,
        id: String,
        change: Option<AccessChange>,
    ) -> RequestOutcome {
        if self.instances.access.is_some() {
            return error_outcome(ErrorCode::Working, "Lever is checking access. Try again in a moment.");
        }
        if let Some(outcome) = self.refuse_if_settings_error(true) {
            return outcome;
        }
        let Some(instance) = self.instance_config(&id).cloned() else {
            return error_outcome(ErrorCode::NoInstance, "Choose a saved harness.");
        };
        if !instance.enabled || !instance.kind.configured_access() {
            return error_outcome(
                ErrorCode::Refused,
                "Choose an enabled harness that offers access settings.",
            );
        }
        let Some(wake) = self
            .instances
            .probe_runner
            .as_ref()
            .map(crate::probe::ProbeRunner::wake_sender)
        else {
            return error_outcome(ErrorCode::HarnessError, FAILED);
        };
        let mut targets = Vec::new();
        if change.is_some() {
            for candidate in &self.instances.settings.settings().instances {
                if candidate.kind == instance.kind {
                    let Ok(folders) = self.store.instance_access_folders(&candidate.id) else {
                        return error_outcome(ErrorCode::StorageError, "Lever couldn’t check existing threads. Try again.");
                    };
                    targets.push((candidate.clone(), folders));
                }
            }
        }
        let current = self.instances.settings.check_on_worker();
        let keys = self.instances.keyring();
        let Ok(result) = super::start_worker(wake, move || {
            let resolve = |instance: &HarnessInstanceConfig| {
            let secrets = if instance.sensitive_env.is_empty() {
                Vec::new()
            } else {
                keys.read_env(&instance.id, &instance.sensitive_env)
                    .map_err(|_| "Unlock the keyring and try again.")?
            };
            if instance.sensitive_env.iter().any(|key| {
                factory::describe(instance.kind)
                    .person_settings_variables
                    .contains(&key.as_str())
                    && !secrets.iter().any(|(name, _)| name == key)
            }) {
                return Err("Set the private harness folder before changing access.");
            }
            Ok(settings::to_harness_config_with_secrets(instance, &secrets))
            };
            let config = resolve(&instance)?;
            let folder = |config: &crate::harness::HarnessConfig| {
                (factory::describe(config.kind).person_settings)(config).folders.first()?.canonicalize().ok()
            };
            let home = folder(&config);
            let mut ids = vec![id.clone()];
            let mut folders = std::collections::BTreeSet::new();
            for (candidate, paths) in targets {
                if candidate.id != id {
                    if home.is_none() || resolve(&candidate).ok().and_then(|other| folder(&other)) != home {
                        continue;
                    }
                    ids.push(candidate.id);
                }
                folders.extend(paths);
            }
            let (access, changes) = factory::instance_access(&config, &default_cwd(), change, folders.into_iter().collect(), current)?;
            Ok((access, changes, ids))
        }) else {
            return error_outcome(ErrorCode::HarnessError, FAILED);
        };
        self.instances.access = Some(Pending { peer, result });
        RequestOutcome::default()
    }

    pub(in super::super) fn collect_instance_access(&mut self, log: &mut Log) -> Effects {
        let mut effects = Effects::default();
        let Some(pending) = self.instances.access.take() else {
            return effects;
        };
        let result = match pending.result.try_recv() {
            Ok(result) => result,
            Err(TryRecvError::Empty) => {
                self.instances.access = Some(pending);
                return effects;
            }
            Err(TryRecvError::Disconnected) => Err(FAILED),
        };
        let message = match result {
            Ok((settings, before, ids)) => {
                if before.is_some() || settings.conflict {
                    for id in &ids {
                    self.forget_catalogs(id, log);
                    let key = HarnessKey::Probe(id.clone());
                    if self.probe_harness(id).is_some() && !self.slot_has_active_work(&key) {
                        self.stop_harness_slot(&key, "to check access", log);
                    }
                    }
                }
                if let Some(previous) = before
                    && let Err(err) = self.store.keep_instance_access(&ids, &previous)
                {
                    store_failed(log, &err);
                    error_reply(
                        ErrorCode::StorageError,
                        "Codex saved access. Check existing threads before continuing.",
                    )
                } else {
                    Reply::InstanceAccess(settings).into()
                }
            }
            Err(message) => error_reply(ErrorCode::Refused, message),
        };
        effects.replies.push(PeerReply {
            peer_id: pending.peer,
            message,
            subscribe: None,
        });
        effects
    }
}
