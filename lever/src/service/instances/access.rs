use super::super::Service;
use super::super::instance_resolve::InstanceUse;
use super::super::wire::{Effects, PeerReply, RequestOutcome, error_outcome, error_reply, store_failed};
use crate::log::Log;
use crate::{factory, settings};
use crowbar_protocol::lever::{AccessChange, ErrorCode, HarnessInstanceConfig, Reply};
use std::sync::Arc;
use std::sync::mpsc::{Receiver, TryRecvError};
use std::time::{Duration, Instant};

const FAILED: &str = "Lever couldn’t check access. Try again.";

type Answer = Result<
    (
        crate::harness::AccessReply,
        Option<crate::harness::AccessBaselines>,
        Vec<String>,
    ),
    &'static str,
>;

const TOO_LONG: &str = "Checking the private harness folder took too long. Try again.";

fn private_folders(instance: &HarnessInstanceConfig) -> Vec<String> {
    let variables = factory::describe(instance.kind).person_settings_variables;
    instance
        .sensitive_env
        .iter()
        .filter(|key| variables.contains(&key.as_str()))
        .cloned()
        .collect()
}

fn read_folders(
    keys: Arc<dyn crate::keyring::Keyring>,
    instance: String,
    names: Vec<String>,
    deadline: Instant,
    wake: crate::sys::WakeSender,
) -> Result<Vec<(String, crowbar_protocol::lever::SecretValue)>, &'static str> {
    if Instant::now() >= deadline {
        return Err(TOO_LONG);
    }
    super::start_worker(wake, move || {
        if Instant::now() >= deadline {
            return Err(TOO_LONG);
        }
        let secrets = keys
            .read_env(&instance, &names)
            .map_err(|_| "Unlock the keyring and try again.")?;
        if names.iter().any(|key| {
            !secrets
                .iter()
                .any(|(name, value)| name == key && !value.as_str().trim().is_empty())
        }) {
            return Err("Set the private harness folder before changing access.");
        }
        Ok(secrets)
    })
    .map_err(|_| FAILED)?
    .recv_timeout(deadline.saturating_duration_since(Instant::now()))
    .map_err(|_| TOO_LONG)?
}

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
    let started = Instant::now();
    let deadline = started + Duration::from_secs(13);
    let check_by = started + Duration::from_secs(7);
    if service.instances.access.is_some() {
        return error_outcome(ErrorCode::Working, "Lever is checking access. Try again in a moment.");
    }
    if let Some(outcome) = service.refuse_if_settings_error(true) {
        return outcome;
    }
    let instance = match service.resolve_instance(&id, false, None, InstanceUse::Access) {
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
    let Ok(result) = super::start_worker(wake.clone(), move || {
        let resolve = |instance: &HarnessInstanceConfig| -> Result<_, &'static str> {
            let private = private_folders(instance);
            let secrets = if private.is_empty() {
                Vec::new()
            } else {
                read_folders(keys.clone(), instance.id.clone(), private, check_by, wake.clone())?
            };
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
            if Instant::now() >= check_by {
                return Err("Checking access took too long. Try again.");
            }
            let other = if candidate.id == id {
                config.clone()
            } else {
                if folders.is_empty() && !private_folders(&candidate).is_empty() {
                    ids.push(candidate.id);
                    continue;
                }
                let other = resolve(&candidate)?;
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn private_folder_checks_stop_at_the_deadline_even_with_a_stalled_keyring() {
        let keys = crate::keyring::MemoryKeyring::unlocked();
        let (release, gate) = std::sync::mpsc::channel();
        keys.delay_next_read(gate);
        let wake = crate::sys::WakePipe::new().unwrap();
        let result = read_folders(
            keys,
            "work".into(),
            vec!["HOME".into()],
            Instant::now() + Duration::from_millis(50),
            wake.sender(),
        );
        assert!(matches!(result, Err(TOO_LONG)));
        drop(release);
    }
}
