use super::super::Service;
use super::super::wire::{Effects, PeerReply, RequestOutcome, error_outcome, error_reply, store_failed};
use crate::log::Log;
use crate::{factory, settings};
use crowbar_protocol::lever::{AccessChange, ErrorCode, HarnessInstanceConfig, Reply};
use std::sync::mpsc::{Receiver, TryRecvError};

const FAILED: &str = "Lever couldn’t check access. Try again.";

type Answer = Result<
    (
        crate::harness::AccessReply,
        Option<crate::harness::AccessBaselines>,
        Vec<String>,
    ),
    &'static str,
>;

pub(super) struct Pending {
    peer: u64,
    result: Receiver<Answer>,
}

pub(in super::super) fn handle_instance_access(
    service: &mut Service,
    peer: u64,
    id: String,
    change: Option<AccessChange>,
) -> RequestOutcome {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(13);
    if service.instances.access.is_some() {
        return error_outcome(ErrorCode::Working, "Lever is checking access. Try again in a moment.");
    }
    if let Some(outcome) = service.refuse_if_settings_error(true) {
        return outcome;
    }
    let instance = match service.resolve_send_instance(&id, false, None) {
        Ok(instance) => instance,
        Err(outcome) => return outcome,
    };
    if !instance.kind.configured_access() {
        return error_outcome(
            ErrorCode::Refused,
            "Choose an enabled harness that offers access settings.",
        );
    }
    let Some(wake) = service
        .instances
        .probe_runner
        .as_ref()
        .map(crate::probe::ProbeRunner::wake_sender)
    else {
        return error_outcome(ErrorCode::HarnessError, FAILED);
    };
    let mut targets = Vec::new();
    if change.is_some() {
        for candidate in &service.instances.settings.settings().instances {
            if candidate.kind == instance.kind {
                let Ok(folders) = service.store.instance_access_folders(&candidate.id) else {
                    return error_outcome(
                        ErrorCode::StorageError,
                        "Lever couldn’t check existing threads. Try again.",
                    );
                };
                if candidate.enabled || !folders.is_empty() {
                    targets.push((candidate.clone(), folders));
                }
            }
        }
    }
    let current = service.instances.settings.check_on_worker();
    let keys = service.instances.keyring();
    let Ok(result) = super::start_worker(wake, move || {
        let resolve = |instance: &HarnessInstanceConfig| {
            let private: Vec<_> = instance
                .sensitive_env
                .iter()
                .filter(|key| {
                    factory::describe(instance.kind)
                        .person_settings_variables
                        .contains(&key.as_str())
                })
                .cloned()
                .collect();
            let secrets = if private.is_empty() {
                Vec::new()
            } else {
                keys.read_env(&instance.id, &private)
                    .map_err(|_| "Unlock the keyring and try again.")?
            };
            if private.iter().any(|key| {
                !secrets
                    .iter()
                    .any(|(name, value)| name == key && !value.as_str().trim().is_empty())
            }) {
                return Err("Set the private harness folder before changing access.");
            }
            Ok(settings::to_harness_config_with_secrets(instance, &secrets))
        };
        let config = resolve(&instance)?;
        let folder = |config: &crate::harness::HarnessConfig| {
            (factory::describe(config.kind).person_settings)(config)
                .folders
                .first()?
                .canonicalize()
                .ok()
        };
        let home = folder(&config);
        let mut ids = vec![id.clone()];
        let mut affected = Vec::new();
        for (candidate, folders) in targets {
            let other = if candidate.id == id {
                config.clone()
            } else {
                let other = match resolve(&candidate) {
                    Ok(other) => other,
                    Err(_) if folders.is_empty() => {
                        ids.push(candidate.id);
                        continue;
                    }
                    Err(message) => return Err(message),
                };
                if home.is_none() || folder(&other) != home {
                    continue;
                }
                ids.push(candidate.id);
                other
            };
            if !folders.is_empty() {
                if !candidate.enabled {
                    return Err("Enable the other instance that uses this folder before changing access.");
                }
                affected.push(crate::harness::AccessTarget { config: other, folders });
            }
        }
        let (access, changes) = factory::instance_access(&config, "/", change, affected, current, deadline)?;
        Ok((access, changes, ids))
    }) else {
        return error_outcome(ErrorCode::HarnessError, FAILED);
    };
    service.instances.access = Some(Pending { peer, result });
    RequestOutcome::default()
}

pub(in super::super) fn collect_instance_access(service: &mut Service, log: &mut Log) -> Effects {
    let mut effects = Effects::default();
    let Some(pending) = service.instances.access.take() else {
        return effects;
    };
    let result = match pending.result.try_recv() {
        Ok(result) => result,
        Err(TryRecvError::Empty) => {
            service.instances.access = Some(pending);
            return effects;
        }
        Err(TryRecvError::Disconnected) => Err(FAILED),
    };
    let message = match result {
        Ok((settings, before, ids)) => {
            if before.is_some() || settings.as_ref().ok().is_none_or(|access| access.conflict) {
                for id in &ids {
                    service.forget_catalogs(id, log);
                    service.invalidate_access_probe(id, log);
                }
            }
            let kept = before.map_or(Ok(true), |baselines| {
                service.store.keep_instance_access(&ids, &baselines)
            });
            match kept {
                Err(err) => {
                    store_failed(log, &err);
                    error_reply(
                        ErrorCode::StorageError,
                        "Codex saved access. Check existing threads before continuing.",
                    )
                }
                Ok(false) => error_reply(
                    ErrorCode::Refused,
                    "Codex saved access. Check access in threads whose folders were unavailable before continuing.",
                ),
                Ok(true) => match settings {
                    Ok(settings) => Reply::InstanceAccess(settings).into(),
                    Err(message) => error_reply(ErrorCode::HarnessError, message),
                },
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
